//! Compile a small, ordered rule list. No GeoIP files, remote lists or DNS lookups.
use serde_json::{Value, json};
use std::net::IpAddr;
use url::Host;
#[path = "routing_share.rs"]
mod exchange;
pub use exchange::{merge, shared};

const LAN_NETS: [&str; 8] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "169.254.0.0/16",
    "127.0.0.0/8",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

/// Call once on a fresh subscription::config. Errors leave the input untouched.
pub fn apply(config: &mut Value, mode: u64, rules: &str) -> Result<(), String> {
    let config = config.as_object_mut().ok_or("Xray 設定格式錯誤")?;
    let direct = json!({"tag":"direct","protocol":"freedom"});
    match mode {
        0 | 1 => {
            let routing = if mode == 1 {
                Some(compile(rules)?)
            } else {
                None
            };
            let proxy = config
                .get_mut("outbounds")
                .and_then(Value::as_array_mut)
                .and_then(|outs| outs.iter_mut().find(|out| out["tag"] == "proxy"))
                .ok_or("找不到代理出站設定")?;
            let mut outbounds = vec![proxy.take()];
            if let Some(routes) = routing {
                outbounds.push(direct);
                if routes.iter().any(|rule| rule["outboundTag"] == "reject") {
                    // A core that lacks a firewall setting could silently treat a
                    // freedom-based block as DIRECT. Use a dedicated deny outbound.
                    outbounds.push(json!({"tag":"reject","protocol":"blackhole"}));
                }
                let mut routing = json!({"domainStrategy":"AsIs"});
                routing["rules"] = Value::Array(routes);
                config.insert("routing".into(), routing);
            } else {
                config.remove("routing");
            }
            config.insert("outbounds".into(), Value::Array(outbounds));
        }
        2 => {
            // Keep the local listener but send no node credentials to the core.
            config.remove("routing");
            config.insert("outbounds".into(), Value::Array(vec![direct]));
        }
        _ => return Err("未知的分流模式".into()),
    }
    Ok(())
}

pub fn validate(rules: &str) -> Result<(), String> {
    compile(rules).map(|_| ())
}

fn compile(rules: &str) -> Result<Vec<Value>, String> {
    let mut routes: Vec<Value> = Vec::new();
    let mut count = 0;
    let mut fallback = None;
    for (index, line) in rules.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        count += 1;
        if count > 4096 {
            return Err("最多支援 4096 條自訂規則".into());
        }
        if fallback.is_some() {
            return Err(format!(
                "規則第 {} 行位於 MATCH 之後，永遠不會生效",
                index + 1
            ));
        }
        if let Some((kind, target)) = line.split_once(',')
            && kind.trim().eq_ignore_ascii_case("MATCH")
        {
            fallback = Some(match target.trim().to_ascii_uppercase().as_str() {
                "DIRECT" => "direct",
                "PROXY" => "proxy",
                "REJECT" | "BLOCK" => "reject",
                _ => {
                    return Err(format!(
                        "規則第 {} 行的動作必須是 DIRECT、PROXY 或 REJECT",
                        index + 1
                    ));
                }
            });
            continue;
        }
        let (key, value, tag) =
            parse_line(line).map_err(|reason| format!("規則第 {} 行{reason}", index + 1))?;
        // Combine adjacent OR conditions only. Crossing an intervening rule
        // would change the first-match ordering.
        if let Some(last) = routes.last_mut()
            && last["outboundTag"] == tag
            && let Some(values) = last.get_mut(key).and_then(Value::as_array_mut)
        {
            values.push(Value::String(value));
        } else {
            routes.push(json!({"type":"field", (key):[value], "outboundTag":tag}));
        }
    }
    if let Some(target) = fallback {
        routes.push(json!({"type":"field","network":"tcp,udp","outboundTag":target}));
        return Ok(routes);
    }
    routes.push(json!({
        "type":"field", "outboundTag":"direct",
        "domain":["domain:localhost","domain:local","domain:lan","domain:home.arpa"]
    }));
    routes.push(json!({"type":"field","ip":LAN_NETS,"outboundTag":"direct"}));
    routes.push(json!({"type":"field","network":"tcp,udp","outboundTag":"proxy"}));
    Ok(routes)
}

type Rule = (&'static str, String, &'static str);

fn parse_line(line: &str) -> Result<Rule, &'static str> {
    let mut fields = line.split(',').map(str::trim);
    let (Some(kind), Some(value), Some(target), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err("應包含類型、目標及動作，以半形逗號分隔");
    };
    let tag = match target.to_ascii_uppercase().as_str() {
        "DIRECT" => "direct",
        "PROXY" => "proxy",
        "REJECT" | "BLOCK" => "reject",
        _ => return Err("的動作必須是 DIRECT、PROXY 或 REJECT"),
    };
    let kind = kind.to_ascii_uppercase();
    let (key, pattern) = match kind.as_str() {
        "DOMAIN" | "DOMAIN-SUFFIX" => {
            let name = domain(value).ok_or("的網域名稱無效")?;
            let matcher = if kind == "DOMAIN" { "full" } else { "domain" };
            ("domain", format!("{matcher}:{name}"))
        }
        "DOMAIN-KEYWORD" => {
            // Xray treats unprefixed strings as substrings. Never allow arbitrary
            // prefixes such as geosite:, regexp: or ext: in the pattern.
            if value.len() > 253
                || !value.bytes().any(|b| b.is_ascii_alphanumeric())
                || !value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
            {
                return Err("的網域關鍵字無效");
            }
            ("domain", value.to_ascii_lowercase())
        }
        "IP-CIDR" | "IP-CIDR6" => {
            if !network(value, kind == "IP-CIDR6") {
                return Err("的 IP 版本、網段位址或前綴長度無效");
            }
            ("ip", value.to_owned())
        }
        _ => return Err("的規則類型不受支援"),
    };
    Ok((key, pattern, tag))
}

fn domain(value: &str) -> Option<String> {
    if value.contains('%') || value.chars().any(char::is_control) {
        return None;
    }
    let Host::Domain(ascii) = Host::parse(value).ok()? else {
        return None;
    };
    let name = ascii.strip_suffix('.').unwrap_or(&ascii);
    let valid = name.len() <= 253
        && name.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    valid.then(|| name.to_owned())
}

fn network(value: &str, ipv6: bool) -> bool {
    let Some((addr, bits)) = value.split_once('/') else {
        return false;
    };
    let (Ok(addr), Ok(prefix)) = (addr.parse::<IpAddr>(), bits.parse::<u32>()) else {
        return false;
    };
    if ipv6 != addr.is_ipv6() || prefix.to_string() != bits {
        return false;
    }
    // Reject host bits instead of silently widening a rule to a whole subnet.
    match addr {
        IpAddr::V4(ip) => prefix <= 32 && ip.to_bits().trailing_zeros() >= 32 - prefix,
        IpAddr::V6(ip) => {
            prefix <= 128
                && ip.to_ipv4_mapped().is_none()
                && ip.to_bits().trailing_zeros() >= 128 - prefix
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "# local override\n DOMAIN,admin.example.com,REJECT\n\
        domain-suffix, Example.COM ,DIRECT\nDOMAIN-KEYWORD,Test,PROXY\n\
        IP-CIDR,192.0.2.0/24,REJECT\nIP-CIDR6,2001:db8::/32,PROXY";

    fn base() -> Value {
        json!({
            "inbounds":[{"listen":"127.0.0.1","port":18080,"protocol":"socks"}],
            "outbounds":[{"tag":"proxy","protocol":"vless","settings":{
                "address":"127.0.0.1","port":15001,"id":"example","encryption":"none"
            }}]
        })
    }

    #[test]
    fn ordered_rules_then_local_then_proxy() {
        let mut cfg = base();
        apply(&mut cfg, 1, RULES).unwrap();
        assert_eq!(cfg["routing"]["domainStrategy"], "AsIs");
        let list = cfg["routing"]["rules"].as_array().unwrap();
        assert_eq!(list[0]["domain"][0], "full:admin.example.com");
        assert_eq!(list[0]["outboundTag"], "reject");
        assert_eq!(list[1]["domain"][0], "domain:example.com");
        assert_eq!(list[2]["domain"][0], "test");
        assert_eq!(list[3]["ip"][0], "192.0.2.0/24");
        assert_eq!(list[4]["ip"][0], "2001:db8::/32");
        assert_eq!(list[5]["outboundTag"], "direct");
        assert_eq!(list[6]["ip"], json!(LAN_NETS));
        assert_eq!(list[7]["outboundTag"], "proxy");
        assert_eq!(cfg["outbounds"][2]["protocol"], "blackhole");
        assert!(!cfg.to_string().contains("geoip"));
    }

    #[test]
    fn global_and_direct_ignore_custom_rules() {
        let mut cfg = base();
        apply(&mut cfg, 0, "unknown").unwrap();
        assert_eq!(cfg, base());
        apply(&mut cfg, 2, "unknown").unwrap();
        assert_eq!(
            cfg["outbounds"],
            json!([{"tag":"direct","protocol":"freedom"}])
        );
        assert_eq!(cfg["inbounds"], base()["inbounds"]);
    }

    #[test]
    fn invalid_rules_never_partially_apply() {
        let mut cfg = base();
        assert!(apply(&mut cfg, 3, "").is_err());
        for bad in [
            "DOMAIN,foo",
            "DOMAIN,foo,DIRECT,extra",
            "UNKNOWN,a,PROXY",
            "DOMAIN,foo,IGNORE",
            "DOMAIN,,DIRECT",
            "DOMAIN,*.example.org,PROXY",
            "DOMAIN,127.0.0.1,DIRECT",
            "DOMAIN,https://example.org,DIRECT",
            "DOMAIN-KEYWORD,ext:rules,DIRECT",
            "IP-CIDR,192.0.2.1/24,DIRECT",
            "IP-CIDR,1.2.3.4/33,DIRECT",
            "IP-CIDR6,2001:db8::/129,DIRECT",
            "IP-CIDR6,1.2.3.4/32,PROXY",
            "IP-CIDR,::1/128,PROXY",
            "IP-CIDR,192.0.2.0,PROXY",
        ] {
            let error =
                apply(&mut cfg, 1, &format!("DOMAIN,example.com,DIRECT\n{bad}")).unwrap_err();
            assert!(error.contains("第 2 行"));
            assert_eq!(cfg, base());
        }
    }

    #[test]
    fn normalization_and_adjacent_matchers() {
        let list = compile("DOMAIN,例子.測試,DIRECT\nDOMAIN,example.org.,DIRECT").unwrap();
        assert_eq!(
            list[0]["domain"],
            json!(["full:xn--fsqu00a.xn--g6w251d", "full:example.org"])
        );
        validate("IP-CIDR,0.0.0.0/0,PROXY\nIP-CIDR6,::/0,PROXY").unwrap();
        assert!(validate(&"DOMAIN,example.org,PROXY\n".repeat(4097)).is_err());
    }

    #[test]
    #[ignore = "Set MIMOTRIP_XRAY to an absolute path to a trusted Xray executable"]
    fn xray_validates_all_modes_without_starting_a_listener() {
        use std::{
            env,
            io::Write,
            path::PathBuf,
            process::{Command, Stdio},
        };
        let exe = PathBuf::from(env::var_os("MIMOTRIP_XRAY").expect("MIMOTRIP_XRAY"));
        assert!(exe.is_absolute());
        for mode in 0..=2 {
            let mut cfg = base();
            apply(&mut cfg, mode, RULES).unwrap();
            let mut child = Command::new(&exe)
                .args(["run", "-test", "-format=json", "-config=stdin:"])
                .env_remove("xray.location.confdir")
                .env_remove("XRAY_LOCATION_CONFDIR")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(cfg.to_string().as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "mode {mode}\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
