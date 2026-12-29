//! Import only inline proxy entries. We never evaluate Clash profiles or follow providers.
use crate::subscription::{self, Node};
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use serde_json::json;
use std::fmt;

#[derive(Deserialize)]
struct Profile {
    #[serde(deserialize_with = "proxy_list")]
    proxies: Vec<Node>,
}

// Typed string fields also preserve YAML numeric scalars, e.g. a short ID of 0012.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Proxy {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    server: String,
    port: String,
    uuid: String,
    password: String,
    cipher: String,
    plugin: String,
    flow: String,
    encryption: String,
    #[serde(alias = "alterId", alias = "alterid")]
    alter_id: String,
    tls: String,
    servername: String,
    sni: String,
    client_fingerprint: String,
    fingerprint: String,
    alpn: Vec<String>,
    network: String,
    ws_opts: Http,
    ws_path: String,
    ws_headers: Headers,
    grpc_opts: Grpc,
    xhttp_opts: Http,
    reality_opts: Option<Reality>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Reality {
    public_key: String,
    short_id: String,
    spider_x: String,
    mldsa65_verify: String,
    #[serde(deserialize_with = "explicit_bool")]
    support_x25519mlkem768: Option<bool>,
}

// Absent uses the struct default. An explicit null is not a boolean.
fn explicit_bool<'de, D: Deserializer<'de>>(de: D) -> Result<Option<bool>, D::Error> {
    bool::deserialize(de).map(Some)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Http {
    path: String,
    host: String,
    headers: Headers,
    mode: String,
    v2ray_http_upgrade: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Headers {
    #[serde(alias = "Host", alias = "HOST")]
    host: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
struct Grpc {
    grpc_service_name: String,
    grpc_mode: String,
    authority: String,
}

pub fn parse(text: &str) -> Result<Vec<Node>, String> {
    if text.len() > 512 * 1024 {
        return Err("Clash 設定檔超過 512 KiB。".into());
    }
    // Reject anchor/alias indicators at YAML token boundaries *before* deserializing.
    // This deliberately errs on the conservative side for ambiguous scalar contents.
    let mut boundary = true;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if boundary
            && matches!(c, '&' | '*')
            && chars
                .peek()
                .is_some_and(|n| n.is_ascii_alphanumeric() || matches!(n, '-' | '_'))
        {
            return Err("不支援含有 YAML 錨點或別名的設定檔。".into());
        }
        boundary =
            c.is_whitespace() || matches!(c, '[' | ']' | '{' | '}' | ',' | ':' | '?' | '\u{feff}');
    }
    // Do not format the parser's errors: they may contain the original scalar.
    let profile: Profile = serde_yaml_ng::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "Clash 設定格式有誤，請提供單一 YAML 文件，proxies 最多 512 筆。")?;
    if profile.proxies.is_empty() {
        return Err("Clash 設定沒有支援的內嵌代理節點。".into());
    }
    Ok(profile.proxies)
}

fn proxy_list<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Node>, D::Error> {
    struct Entries;
    impl<'de> Visitor<'de> for Entries {
        type Value = Vec<Node>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("proxies 陣列")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Node>, A::Error> {
            let mut nodes = Vec::new();
            let mut count = 0;
            while let Some(proxy) = seq.next_element::<Proxy>()? {
                count += 1;
                if count > 512 {
                    return Err(A::Error::custom("proxies 超過 512 筆"));
                }
                if let Some(node) = proxy.into_node() {
                    nodes.push(node);
                }
            }
            Ok(nodes)
        }
    }
    de.deserialize_seq(Entries)
}

fn first<'a>(values: &[&'a str]) -> &'a str {
    values
        .iter()
        .copied()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

impl Proxy {
    fn into_node(self) -> Option<Node> {
        let port = self.port.parse::<u16>().ok()?;
        if !self.plugin.is_empty() || self.alpn.len() > 16 {
            return None;
        }
        let mut settings = json!({"address":self.server, "port":port});
        let protocol = match self.kind.to_ascii_lowercase().as_str() {
            "vless" => {
                settings["id"] = self.uuid.into();
                settings["flow"] = self.flow.into();
                settings["encryption"] = self.encryption.into();
                "vless"
            }
            "vmess" if matches!(self.alter_id.as_str(), "" | "0") => {
                settings["id"] = self.uuid.into();
                settings["security"] = match self.cipher.as_str() {
                    "" | "auto" => "auto",
                    "aes-128-gcm" => "aes-128-gcm",
                    "chacha20-poly1305" | "chacha20-ietf-poly1305" => "chacha20-poly1305",
                    _ => return None,
                }
                .into();
                "vmess"
            }
            "trojan" => {
                settings["password"] = self.password.into();
                "trojan"
            }
            "ss" | "shadowsocks" => {
                if !matches!(
                    self.cipher.as_str(),
                    "aes-128-gcm"
                        | "aes-256-gcm"
                        | "chacha20-ietf-poly1305"
                        | "chacha20-poly1305"
                        | "xchacha20-ietf-poly1305"
                        | "xchacha20-poly1305"
                        | "2022-blake3-aes-128-gcm"
                        | "2022-blake3-aes-256-gcm"
                        | "2022-blake3-chacha20-poly1305"
                ) {
                    return None;
                }
                settings["method"] = self.cipher.into();
                settings["password"] = self.password.into();
                "shadowsocks"
            }
            _ => return None,
        };
        let mut stream = json!({});
        let network = match self.network.to_ascii_lowercase().as_str() {
            "" | "tcp" | "raw" => "tcp",
            "ws" | "websocket" | "httpupgrade" => {
                let ws = self.ws_opts;
                let upgraded =
                    ws.v2ray_http_upgrade || self.network.eq_ignore_ascii_case("httpupgrade");
                let key = if upgraded {
                    "httpupgradeSettings"
                } else {
                    "wsSettings"
                };
                stream[key] = json!({
                    "path": first(&[&ws.path, &self.ws_path]),
                    "host": first(&[&ws.headers.host, &ws.host, &self.ws_headers.host])
                });
                if upgraded { "httpupgrade" } else { "ws" }
            }
            "grpc" => {
                stream["grpcSettings"] = json!({
                    "serviceName": self.grpc_opts.grpc_service_name,
                    "authority": self.grpc_opts.authority,
                    "multiMode": self.grpc_opts.grpc_mode == "multi"
                });
                "grpc"
            }
            "xhttp" => {
                let opts = self.xhttp_opts;
                stream["xhttpSettings"] = json!({
                    "path": opts.path, "host": first(&[&opts.host, &opts.headers.host]), "mode": opts.mode
                });
                "xhttp"
            }
            _ => return None,
        };
        stream["network"] = network.into();
        let tls = match self.tls.to_ascii_lowercase().as_str() {
            "true" | "1" => true,
            "false" | "0" => false,
            "" => protocol == "trojan" || self.reality_opts.is_some(),
            _ => return None,
        };
        let sni = first(&[&self.servername, &self.sni]);
        if let Some(opts) = self.reality_opts {
            if !tls || protocol != "vless" {
                return None;
            }
            stream["security"] = "reality".into();
            stream["realitySettings"] = json!({
                "serverName": sni, "fingerprint": self.client_fingerprint,
                "password": opts.public_key, "shortId": opts.short_id,
                "spiderX": opts.spider_x, "mldsa65Verify": opts.mldsa65_verify
            });
            if let Some(enabled) = opts.support_x25519mlkem768 {
                stream["realitySettings"][subscription::REALITY_MLKEM] = enabled.into();
            }
        } else if tls {
            stream["security"] = "tls".into();
            stream["tlsSettings"] = json!({
                "serverName": sni, "fingerprint": self.client_fingerprint,
                "alpn": self.alpn, "pinnedPeerCertSha256":self.fingerprint
            });
        } else if protocol == "trojan" || !self.fingerprint.is_empty() {
            return None;
        }
        let client = json!({"remarks":self.name, "outbounds":[{
            "protocol":protocol, "settings":settings, "streamSettings":stream
        }]});
        subscription::parse(&client.to_string()).ok()?.pop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};

    #[test]
    fn vless_reality_preserves_numeric_short_id_and_vision() {
        let key = BASE64_URL_SAFE_NO_PAD.encode([9_u8; 32]);
        let nodes = parse(&format!(
            r#"
proxies:
  - name: 東京
    type: vless
    server: 2001:db8::1
    port: "443"
    uuid: test
    flow: xtls-rprx-vision
    network: tcp
    tls: true
    servername: example.org
    client-fingerprint: firefox
    reality-opts:
      public-key: {key}
      short-id: 0012
"#
        ))
        .unwrap();
        let out = &nodes[0].outbound;
        assert_eq!(nodes[0].name, "東京");
        assert_eq!(nodes[0].security, "reality");
        assert_eq!(out["settings"]["flow"], "xtls-rprx-vision");
        let r = &out["streamSettings"]["realitySettings"];
        assert_eq!(r["shortId"], "0012");
        assert_eq!(r["password"], key);
        assert_eq!(r["fingerprint"], "firefox");
    }

    #[test]
    fn imports_only_supported_inline_proxies() {
        let nodes = parse(r#"
mixed-port: 9012
script: {code: ignored}
proxy-providers:
  other: {type: http, url: 'https://example.org/path?q=1&id=ignored'}
proxies:
  - {name: vm, type: vmess, server: example.org, port: 443, uuid: a, alterId: 0, tls: true, network: ws, ws-opts: {path: /a, headers: {Host: cdn.example.org}}}
  - {name: tg, type: trojan, server: example.org, port: 443, password: 'a&b', sni: cdn.example.org, skip-cert-verify: true, network: grpc, grpc-opts: {grpc-service-name: demo}, alpn: [h2]}
  - {name: ss, type: ss, server: example.org, port: 8443, cipher: aes-256-gcm, password: 00123}
  - {name: bad, type: ss, server: example.org, port: 8443, cipher: aes-256-gcm, password: ignored, plugin: ignored}
  - {name: direct, type: direct}
rules: [ignored]
"#).unwrap();
        assert_eq!(nodes.len(), 3);
        let ws = &nodes[0].outbound["streamSettings"]["wsSettings"];
        assert_eq!(ws["host"], "cdn.example.org");
        assert_eq!(ws["path"], "/a");
        let tg = &nodes[1].outbound;
        assert_eq!(nodes[1].security, "tls");
        assert_eq!(tg["settings"]["password"], "a&b");
        assert_eq!(tg["streamSettings"]["grpcSettings"]["serviceName"], "demo");
        assert_eq!(tg["streamSettings"]["tlsSettings"]["alpn"], json!(["h2"]));
        assert_eq!(nodes[2].outbound["settings"]["password"], "00123");
        let serialized = serde_json::to_string(&nodes).unwrap();
        for bad in ["ignored", "allowInsecure", "skip-cert-verify", "9012"] {
            assert!(!serialized.contains(bad));
        }
    }

    #[test]
    fn rejects_aliases_oversized_or_invalid_profiles_without_echoing_secrets() {
        for input in [
            "proxies: &list [*list]",
            "proxies: [ &v {type: vless, server: test, port: 443, uuid: secret}, *v ]",
            "proxies: [*unknown]",
            "proxy-providers: {x: {url: https://example.org/secret}}",
            "proxies: [{type: trojan, server: test, port: 0, password: secret}]",
            "proxies: [{type: vless, server: host, port: 443, uuid: secret, reality-opts: {public-key: bad}}]",
            "proxies: [{type: trojan, server: test, port: 443, password: secret}]\n---\nproxies: []",
        ] {
            assert!(!parse(input).unwrap_err().contains("secret"));
        }
        assert!(parse(&" ".repeat(512 * 1024 + 1)).is_err());
        assert!(parse(&format!("proxies:\n{}", "  - {}\n".repeat(513))).is_err());
    }
}
