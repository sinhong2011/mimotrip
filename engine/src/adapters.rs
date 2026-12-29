//! Translate only settings whose meaning we can preserve.
use super::*;
type Result<T> = std::result::Result<T, &'static str>;
fn s(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}
fn set(target: &mut Value, key: &str, v: &Value) {
    if !v.is_null() && v != "" {
        target[key] = v.clone()
    }
}

pub fn compile(e: Engine, r: &Request<'_>, raw: &Value) -> Result<Value> {
    let tunnel = matches!(r.inbound, Inbound::Tunnel);
    if matches!(e, Engine::Xray | Engine::RustLite) {
        let mut cfg = raw.clone();
        if tunnel {
            cfg["log"] = json!({"loglevel":"none"});
            cfg["inbounds"] = json!([{"tag":"tun-in","protocol":"tun","settings":{"mtu":1400}}]);
            if r.mode == 1 {
                cfg["inbounds"][0]["sniffing"] =
                    json!({"enabled":true,"destOverride":["http","tls","quic"],"routeOnly":true})
            }
        }
        if e == Engine::RustLite {
            cfg["log"] = json!({"loglevel":"none"});
            let o = &cfg["outbounds"][0];
            if s(&o["settings"]["password"]).len() > 4096 {
                return Err("密碼超過核心長度限制");
            }
            if !o["streamSettings"]["tlsSettings"]["pinnedPeerCertSha256"].is_null() {
                return Err("目前需要 Xray 的憑證釘選");
            }
            if !tunnel {
                cfg["inbounds"][0]["settings"]
                    .as_object_mut()
                    .unwrap()
                    .remove("ip");
            }
        }
        return Ok(cfg);
    }
    let proxy = if r.mode == 2 {
        None
    } else {
        Some(outbound(r.node.unwrap(), e == Engine::Mihomo)?)
    };
    let mut fallback = if r.mode == 2 { "direct" } else { "proxy" };
    let mut sing_rules = vec![];
    let mut meta_rules = vec![];
    if tunnel && r.mode == 1 {
        sing_rules.push(json!({"action":"sniff","sniffer":["http","tls","quic"]}))
    }
    for rule in raw["routing"]["rules"].as_array().into_iter().flatten() {
        let action = s(&rule["outboundTag"]);
        let label = match action {
            "direct" => "DIRECT",
            "proxy" => "relay",
            "reject" => "REJECT",
            _ => return Err("規則動作無法轉換"),
        };
        if rule["network"] == "tcp,udp" {
            fallback = action;
            if action == "reject" {
                // sing-box final expects a route destination, not an action.
                sing_rules.push(json!({"network":["tcp","udp"],"action":"reject"}));
            }
            continue;
        }
        for kind in ["domain", "ip"] {
            for entry in rule[kind].as_array().into_iter().flatten() {
                let text = s(entry);
                let (field, typ, value) = if kind == "ip" {
                    (
                        "ip_cidr",
                        if text.contains(':') {
                            "IP-CIDR6"
                        } else {
                            "IP-CIDR"
                        },
                        text,
                    )
                } else if let Some(name) = text.strip_prefix("full:") {
                    ("domain", "DOMAIN", name)
                } else if let Some(name) = text.strip_prefix("domain:") {
                    ("domain_suffix", "DOMAIN-SUFFIX", name)
                } else {
                    ("domain_keyword", "DOMAIN-KEYWORD", text)
                };
                let mut line = json!({(field):[value]});
                if action == "reject" {
                    line["action"] = "reject".into()
                } else {
                    line["action"] = "route".into();
                    line["outbound"] = action.into()
                }
                sing_rules.push(line);
                let flag = if kind == "ip" { ",no-resolve" } else { "" };
                meta_rules.push(format!("{typ},{value},{label}{flag}"));
            }
        }
    }
    if e == Engine::SingBox {
        let input = match r.inbound {
            Inbound::Mixed(port) => {
                json!({"type":"mixed","tag":"local","listen":"127.0.0.1","listen_port":port})
            }
            Inbound::Tunnel => {
                json!({"type":"tun","tag":"tun-in","address":["198.18.0.1/30","fd5c:1c55:74c2::1/64"],"mtu":1400,"auto_route":false,"stack":"gvisor"})
            }
        };
        let mut outs: Vec<_> = proxy.into_iter().collect();
        outs.push(json!({"type":"direct","tag":"direct"}));
        Ok(
            json!({"log":{"disabled":true},"inbounds":[input],"outbounds":outs,
            "route":{"rules":sing_rules,"final":if fallback=="direct"{"direct"}else{"proxy"}}}),
        )
    } else {
        meta_rules.push(
            match fallback {
                "direct" => "MATCH,DIRECT",
                "reject" => "MATCH,REJECT",
                _ => "MATCH,relay",
            }
            .into(),
        );
        let mut cfg = json!({"mode":"rule","bind-address":"127.0.0.1","allow-lan":false,"ipv6":true,
            "log-level":"silent","dns":{"enable":false},"proxies":proxy.into_iter().collect::<Vec<_>>(),"rules":meta_rules});
        match r.inbound {
            Inbound::Mixed(port) => cfg["mixed-port"] = port.into(),
            Inbound::Tunnel => {
                cfg["tun"] = json!({"enable":true,"stack":"gvisor","auto-route":false,"auto-detect-interface":false,"mtu":1400,"dns-hijack":[]});
                if r.mode == 1 {
                    cfg["sniffer"] = json!({"enable":true,"override-destination":false,"sniff":{"HTTP":{"ports":["1-65535"]},"TLS":{"ports":["1-65535"]},"QUIC":{"ports":["1-65535"]}}})
                }
            }
        }
        Ok(cfg)
    }
}

fn outbound(n: &Node, meta: bool) -> Result<Value> {
    let a = &n.outbound["settings"];
    let st = &n.outbound["streamSettings"];
    let kind = match n.protocol.as_str() {
        "shadowsocks" if meta => "ss",
        "hysteria" => "hysteria2",
        "vless" | "vmess" | "shadowsocks" | "trojan" => n.protocol.as_str(),
        _ => return Err("不支援這個協定"),
    };
    let mut o = if meta {
        json!({"name":"relay","type":kind,"server":n.host,"port":n.port,"udp":true})
    } else {
        json!({"tag":"proxy","type":kind,"server":n.host,"server_port":n.port})
    };
    match kind {
        "vless" | "vmess" => {
            o["uuid"] = a["id"].clone();
            if kind == "vless" {
                if a["encryption"] != "none" || !matches!(s(&a["flow"]), "" | "xtls-rprx-vision") {
                    return Err("此 VLESS 加密或 flow 需要 Xray");
                }
                set(&mut o, "flow", &a["flow"]);
            } else {
                o[if meta { "cipher" } else { "security" }] = a["security"].clone();
                if meta {
                    o["alterId"] = 0.into()
                }
            }
        }
        "shadowsocks" | "ss" => {
            if n.transport != "tcp" || n.security != "none" {
                return Err("不支援此 Shadowsocks 封裝");
            }
            o[if meta { "cipher" } else { "method" }] = a["method"].clone();
            o["password"] = a["password"].clone();
        }
        "trojan" => {
            if n.security != "tls" {
                return Err("Trojan 需要 TLS");
            }
            o["password"] = a["password"].clone();
        }
        "hysteria2" => o["password"] = st["hysteriaSettings"]["auth"].clone(),
        _ => unreachable!(),
    }
    match n.transport.as_str() {
        "tcp" | "hysteria" => {}
        "ws" => {
            let w = &st["wsSettings"];
            let mut tr = json!({"path":w["path"]});
            if !s(&w["host"]).is_empty() {
                tr["headers"] = json!({"Host":w["host"]})
            }
            if meta {
                o["network"] = "ws".into();
                o["ws-opts"] = tr
            } else {
                tr["type"] = "ws".into();
                o["transport"] = tr
            }
        }
        "grpc" => {
            let g = &st["grpcSettings"];
            if g["multiMode"] == true || !s(&g["authority"]).is_empty() {
                return Err("此 gRPC 設定需要 Xray");
            }
            if meta {
                o["network"] = "grpc".into();
                o["grpc-opts"] = json!({"grpc-service-name":g["serviceName"]})
            } else {
                o["transport"] = json!({"type":"grpc","service_name":g["serviceName"]})
            }
        }
        _ => return Err("此傳輸模式需要 Xray"),
    }
    let reality = n.security == "reality";
    if reality || n.security == "tls" {
        let t = &st[if reality {
            "realitySettings"
        } else {
            "tlsSettings"
        }];
        if !t["pinnedPeerCertSha256"].is_null()
            || !s(&t["mldsa65Verify"]).is_empty()
            || !matches!(s(&t["spiderX"]), "" | "/")
        {
            return Err("憑證釘選或自訂 REALITY 參數需要 Xray");
        }
        if meta {
            if matches!(kind, "vless" | "vmess") {
                o["tls"] = true.into()
            }
            set(
                &mut o,
                if matches!(kind, "vless" | "vmess") {
                    "servername"
                } else {
                    "sni"
                },
                &t["serverName"],
            );
            set(&mut o, "client-fingerprint", &t["fingerprint"]);
            set(&mut o, "alpn", &t["alpn"]);
            if reality {
                o["reality-opts"] = json!({"public-key":t["password"],"short-id":t["shortId"]});
                if let Some(value) = t.get(subscription::REALITY_MLKEM) {
                    o["reality-opts"][subscription::REALITY_MLKEM] =
                        value.as_bool().ok_or("REALITY 選項必須是布林值")?.into();
                }
            }
        } else {
            let mut tls = json!({"enabled":true});
            set(&mut tls, "server_name", &t["serverName"]);
            set(&mut tls, "alpn", &t["alpn"]);
            if !s(&t["fingerprint"]).is_empty() {
                tls["utls"] = json!({"enabled":true,"fingerprint":t["fingerprint"]})
            }
            if reality {
                tls["reality"] =
                    json!({"enabled":true,"public_key":t["password"],"short_id":t["shortId"]})
            }
            o["tls"] = tls;
        }
    }
    Ok(o)
}
