//! The two editors operate on normalized nodes, never on the running core.
use crate::{
    import,
    subscription::{Node, from_json},
};
use std::net::IpAddr;

fn tls_key(node: &Node) -> Option<&'static str> {
    match node.security.as_str() {
        "tls" => Some("tlsSettings"),
        "reality" => Some("realitySettings"),
        _ => None,
    }
}

pub fn sni(node: &Node) -> Option<&str> {
    node.outbound["streamSettings"][tls_key(node)?]["serverName"].as_str()
}

fn address(input: &str) -> Result<&str, String> {
    let name = input.trim();
    if let Some(v6) = name.strip_prefix('[').and_then(|s| s.strip_suffix(']'))
        && v6.parse::<std::net::Ipv6Addr>().is_ok()
    {
        return Ok(v6);
    }
    if name.parse::<IpAddr>().is_ok()
        || (name.len() <= 253
            && name.bytes().any(|b| b.is_ascii_alphabetic())
            && name
                .strip_suffix('.')
                .unwrap_or(name)
                .split('.')
                .all(|label| {
                    (1..=63).contains(&label.len())
                        && !label.starts_with('-')
                        && !label.ends_with('-')
                        && label
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                }))
    {
        return Ok(name);
    }
    Err("請輸入有效的主機名稱或 IP，不含協定、路徑和連接埠。".into())
}

/// A replacement must be a single sharing link. The subscription parser otherwise
/// accepts mixed lists and silently skips unsupported rows.
pub fn replacement(input: &str) -> Result<Node, String> {
    let link = input.trim();
    let invalid = "請提供一條有效的節點分享連結。";
    if link.len() > 65536
        || link.chars().any(char::is_control)
        || !matches!(
            link.split_once("://")
                .map(|(scheme, _)| scheme.to_ascii_lowercase())
                .as_deref(),
            Some("vless" | "vmess" | "trojan" | "ss" | "hy2" | "hysteria2")
        )
    {
        return Err(invalid.into());
    }
    let mut parsed = import(link).map_err(|_| invalid)?;
    if parsed.len() != 1 {
        return Err(invalid.into());
    }
    Ok(parsed.remove(0))
}

/// Preserve every unedited field and send changes through the import allowlist.
/// Credentials are write-only to the form. None always means preserve.
pub fn update(
    original: &Node,
    name: &str,
    host: &str,
    port: u16,
    server_name: Option<&str>,
    credential: Option<&str>,
) -> Result<Node, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("請輸入 1 至 100 個字元的節點名稱。".into());
    }
    if port == 0 {
        return Err("連接埠應介於 1 與 65535。".into());
    }
    let host = address(host)?;
    let mut out = original.outbound.clone();
    if !out["settings"].is_object() || !out["streamSettings"].is_object() {
        return Err("無法編輯此節點，請重新匯入。".into());
    }
    out["settings"]["address"] = host.into();
    out["settings"]["port"] = port.into();
    if let Some(input) = server_name {
        let key = tls_key(original).ok_or("此節點不支援 SNI。")?;
        let input = input.trim();
        let server = if input.is_empty() && original.security == "tls" {
            ""
        } else if Some(input) == sni(original) {
            input
        } else {
            address(input).map_err(|_| "請輸入有效的 SNI 主機名稱。")?
        };
        out["streamSettings"][key]["serverName"] = server.into();
    }
    if let Some(value) = credential {
        if value.trim().is_empty() || value.len() > 8192 || value.chars().any(char::is_control) {
            return Err("新的認證資料無效。".into());
        }
        match original.protocol.as_str() {
            "vless" | "vmess" => {
                if value.chars().any(char::is_whitespace) || value.contains("://") {
                    return Err("請只輸入使用者 ID。".into());
                }
                out["settings"]["id"] = value.into();
            }
            "trojan" | "shadowsocks" => out["settings"]["password"] = value.into(),
            "hysteria" => out["streamSettings"]["hysteriaSettings"]["auth"] = value.into(),
            _ => return Err("不支援此協定的認證資料。".into()),
        }
    }
    from_json(&out, name)
        .filter(|n| n.outbound == out && n.name == name && n.protocol == original.protocol)
        .ok_or_else(|| "無法完整保留原有設定，請檢查 SNI 或改用整條分享連結。".into())
}

/// Construct a normalized node without concatenating unescaped credentials into a URL.
/// All clients use the same transport allowlist and final round-trip validation.
pub fn create(fields: &std::collections::BTreeMap<String, String>) -> Result<Node, String> {
    use serde_json::json;
    let read = |k: &str| fields.get(k).map(|s| s.trim()).unwrap_or_default();
    let protocol = match read("protocol") {
        "hysteria2" | "hy2" | "hysteria" => "hysteria",
        x @ ("vless" | "vmess" | "trojan" | "shadowsocks") => x,
        _ => return Err("請選擇支援的協定。".into()),
    };
    if fields
        .values()
        .any(|s| s.len() > 8192 || s.chars().any(char::is_control))
    {
        return Err("欄位過長或含有控制字元。".into());
    }
    let host = address(read("host"))?;
    let port = read("port")
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or("連接埠應介於 1 與 65535。")?;
    let secret = fields
        .get("credential")
        .filter(|s| !s.trim().is_empty())
        .ok_or("請輸入使用者 ID 或密碼。")?;
    let transport = match (protocol, read("transport")) {
        ("hysteria", "" | "tcp" | "hysteria") => "hysteria",
        ("hysteria", _) => return Err("Hysteria2 使用 QUIC 傳輸。".into()),
        (_, "") => "tcp",
        (_, t) => t,
    };
    let security = match (protocol, read("security")) {
        ("trojan" | "hysteria", "" | "tls") => "tls",
        ("trojan" | "hysteria", _) => return Err("這個協定需要 TLS。".into()),
        (_, "") => "none",
        (_, s) => s,
    };
    if protocol == "shadowsocks" && (security != "none" || transport != "tcp") {
        return Err("Shadowsocks 不支援額外的 TLS 或傳輸封裝。".into());
    }
    let name = read("name");
    if name.chars().count() > 100 {
        return Err("名稱最多 100 個字元。".into());
    }
    let sni = read("sni");
    if !sni.is_empty() {
        address(sni).map_err(|_| "請檢查 SNI 主機名稱。")?;
    }
    if security == "reality" && (protocol != "vless" || sni.is_empty() || read("pbk").is_empty()) {
        return Err("REALITY 需要 VLESS、SNI 與伺服器公鑰。".into());
    }
    if !read("flow").is_empty() && (protocol != "vless" || transport != "tcp" || security == "none")
    {
        return Err("Vision 需要 VLESS、TCP 與 TLS 或 REALITY。".into());
    }
    let allowed = |k: &str| match k {
        "name" | "protocol" | "host" | "port" | "credential" | "transport" | "security" => true,
        "fp" | "sni" => security != "none",
        "alpn" => security == "tls",
        "pbk" | "sid" | "spx" => security == "reality",
        "method" => protocol == "shadowsocks",
        "flow" => protocol == "vless",
        "httpHost" | "path" => matches!(transport, "ws" | "httpupgrade" | "xhttp"),
        "serviceName" | "authority" => transport == "grpc",
        _ => false,
    };
    if fields.iter().any(|(k, v)| !v.is_empty() && !allowed(k)) {
        return Err("部分欄位與所選的協定、傳輸或安全設定不相容。".into());
    }
    let mut opts = json!({"type":transport,"security":security,"host":read("httpHost")});
    for key in [
        "sni",
        "fp",
        "alpn",
        "pbk",
        "sid",
        "spx",
        "path",
        "serviceName",
        "authority",
    ] {
        opts[key] = read(key).into();
    }
    let auth = match protocol {
        "vless" | "vmess" => {
            if secret.chars().any(char::is_whitespace) || secret.contains("://") {
                return Err("請只輸入使用者 ID。".into());
            }
            json!({"id":secret,"flow":read("flow")})
        }
        "hysteria" => {
            opts["auth"] = secret.as_str().into();
            json!({"version":2})
        }
        "shadowsocks" => {
            if !matches!(
                read("method"),
                "aes-128-gcm" | "aes-256-gcm" | "chacha20-ietf-poly1305"
            ) {
                return Err("請選擇 Shadowsocks 加密方式。".into());
            }
            json!({"method":read("method"),"password":secret})
        }
        _ => json!({"password":secret}),
    };
    let node = crate::subscription::make_node(protocol, name, host, port, &auth, &opts).ok_or(
        if security == "reality" {
            "請檢查 REALITY 公鑰、Short ID 和傳輸方式。"
        } else {
            "節點設定不完整或不支援此傳輸方式。"
        },
    )?;
    if node.outbound.to_string().len() > 65536 {
        return Err("節點設定過大。".into());
    }
    Ok(node)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn create_manual_nodes_and_reparse() {
        for protocol in ["vless", "vmess", "trojan", "shadowsocks", "hysteria2"] {
            let mut fields: std::collections::BTreeMap<String, String> = [
                ("name", "Test"),
                ("protocol", protocol),
                ("credential", "example:@#"),
                ("host", "example.test"),
                ("port", "8443"),
            ]
            .into_iter()
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
            if protocol == "shadowsocks" {
                fields.insert("method".into(), "aes-256-gcm".into());
            }
            if protocol == "vless" {
                for (k, v) in [
                    ("security", "reality"),
                    ("sni", "server.test"),
                    ("pbk", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
                    ("sid", "0aff"),
                    ("flow", "xtls-rprx-vision"),
                ] {
                    fields.insert(k.into(), v.into());
                }
            }
            let n = create(&fields).unwrap();
            assert_eq!(n.name, "Test");
            assert_eq!(n.port, 8443);
            assert_eq!(
                import(&n.outbound.to_string()).unwrap()[0].outbound,
                n.outbound
            );
            for (k, v) in [
                ("port", "65536"),
                ("credential", ""),
                ("host", "https://server.test"),
                ("sid", "zz"),
            ] {
                let mut invalid = fields.clone();
                invalid.insert(k.into(), v.into());
                assert!(!create(&invalid).unwrap_err().contains("example:@#"));
            }
        }
    }
    #[test]
    fn editing_never_mutates_the_source_or_drops_reality_options() {
        let n=replacement("vless://sample@old.test:443?security=reality&pbk=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA&sid=01&spx=%2Fdemo&flow=xtls-rprx-vision&support-x25519mlkem768=true&sni=t.test#Before").unwrap();
        let edited = update(
            &n,
            " 台北 ",
            "[2001:db8::5]",
            8443,
            Some("after.test"),
            None,
        )
        .unwrap();
        assert_eq!(sni(&n), Some("t.test"));
        assert_eq!(sni(&edited), Some("after.test"));
        assert_eq!(edited.host, "2001:db8::5");
        assert_eq!(edited.name, "台北");
        assert_eq!(
            update(&edited, "Before", "old.test", 443, Some("t.test"), None)
                .unwrap()
                .outbound,
            n.outbound
        );
        for host in [
            "",
            "invalid:443",
            "http://example.com",
            "a.test/path",
            "1.2.3.900",
            "a..test",
        ] {
            assert!(update(&n, "n", host, 555, None, None).is_err());
        }
        assert!(update(&n, "n", "ok.test", 0, None, None).is_err());
        assert!(update(&n, "n", "ok.test", 1, Some(""), None).is_err());
        assert!(replacement("vless://demo@a.test:443\njunk").is_err());
        assert!(replacement("https://a.test/profile").is_err());
    }
    #[test]
    fn credentials_only_change_explicitly() {
        for (link, path) in [
            ("vless://old@a.test:443", "/settings/id"),
            ("trojan://old@a.test:443", "/settings/password"),
            ("ss://aes-256-gcm:old@a.test:443", "/settings/password"),
            (
                "hy2://old@a.test:443",
                "/streamSettings/hysteriaSettings/auth",
            ),
        ] {
            let n = replacement(link).unwrap();
            let edited = update(&n, "new", "a.test", 443, None, Some("next")).unwrap();
            assert_eq!(edited.outbound.pointer(path).unwrap(), "next");
            assert_eq!(n.outbound.pointer(path).unwrap(), "old");
            assert_eq!(
                update(&n, "new", "a.test", 443, None, None)
                    .unwrap()
                    .outbound,
                n.outbound
            );
            assert!(update(&n, "new", "a.test", 443, None, Some("\n")).is_err());
        }
    }
}
