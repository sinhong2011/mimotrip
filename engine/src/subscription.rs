//! Proxy subscriptions. All formats pass through the same outbound allowlist.
//! Never run a downloaded config, even when the input is already Xray JSON.

use base64::prelude::{BASE64_STANDARD_NO_PAD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize, de::IgnoredAny};
use serde_json::{Value, json};
use url::Url;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Node {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub protocol: String,
    pub transport: String,
    pub security: String,
    pub outbound: Value,
}

const NO_NODES: &str = "找不到支援的節點。請使用分享連結、Base64、SIP008 或 Xray JSON 訂閱。";
pub const BYTE_LIMIT: usize = 2 * 1024 * 1024;
const NODE_LIMIT: usize = 512;
const TOO_MANY: &str = "單次最多匯入 512 個節點。";
const INVALID_JSON: &str = "訂閱 JSON 格式有誤。";
// Retained in the normalized node (including the Swift bridge's JSON link).
// This switch belongs only to mihomo's REALITY client.
pub(crate) const REALITY_MLKEM: &str = "support-x25519mlkem768";

// IgnoredAny is zero-sized. Count records before allocating a tree for a large
// paste, even if the sender places 'version' after the list of servers.
fn check_record_count(body: &str) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Envelope {
        servers: Option<Vec<IgnoredAny>>,
        outbounds: Option<Vec<IgnoredAny>>,
    }
    let records = if body.starts_with('[') {
        serde_json::from_str::<Vec<IgnoredAny>>(body).map_err(|_| INVALID_JSON)?
    } else {
        let envelope = serde_json::from_str::<Envelope>(body).map_err(|_| INVALID_JSON)?;
        envelope.servers.or(envelope.outbounds).unwrap_or_default()
    };
    if records.len() > NODE_LIMIT {
        return Err(TOO_MANY.into());
    }
    Ok(())
}

pub fn parse(text: &str) -> Result<Vec<Node>, String> {
    if text.len() > BYTE_LIMIT {
        return Err("訂閱內容超過 2 MiB。".into());
    }
    let text = clean(text);
    if text.is_empty() {
        return Err("請貼上訂閱或節點連結。".into());
    }
    let decoded;
    let body = if text.starts_with(['[', '{']) || text.contains("://") {
        text
    } else {
        let compact: String = text.split_ascii_whitespace().collect();
        decoded = decode64(&compact).ok_or(NO_NODES)?;
        clean(&decoded)
    };
    // Subscriptions can include other protocols or informational placeholders.
    let mut nodes = Vec::new();
    let mut push = |node| {
        if let Some(node) = node {
            if nodes.len() == NODE_LIMIT {
                return Err(TOO_MANY.to_owned());
            }
            nodes.push(node);
        }
        Ok(())
    };
    if body.starts_with(['[', '{']) {
        check_record_count(body)?;
        let root: Value = serde_json::from_str(body).map_err(|_| INVALID_JSON)?;
        let sip008 = root.get("servers").is_some();
        let entries = if sip008 {
            if root["version"] != 1 {
                return Err("僅支援 SIP008 第 1 版訂閱。".into());
            }
            root["servers"]
                .as_array()
                .ok_or("SIP008 伺服器清單格式有誤。")?
                .as_slice()
        } else {
            root.as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(&root))
        };
        for entry in entries {
            // Also accept a bare array of legacy Shadowsocks server records.
            if sip008 || (entry.get("server_port").is_some() && entry.get("type").is_none()) {
                push(from_sip008(entry))?;
                continue;
            }
            let Some(outbounds) = entry["outbounds"].as_array() else {
                push(from_json(entry, ""))?;
                continue;
            };
            for out in outbounds {
                push(from_json(out, field(entry, "remarks")))?;
            }
        }
    } else {
        for line in body
            .lines()
            .map(str::trim)
            .filter(|line| line.len() <= 65536)
        {
            push(from_link(line))?;
        }
    }
    if nodes.is_empty() {
        Err(NO_NODES.into())
    } else {
        Ok(nodes)
    }
}

pub fn config(node: &Node, port: u16) -> Value {
    // Xray's SOCKS server also dispatches HTTP and HTTP CONNECT on this port.
    let mut config = json!({
        "log": {"access": "none", "loglevel": "warning"},
        "inbounds": [{
            "tag": "local", "listen": "127.0.0.1", "port": port,
            "protocol": "socks", "settings": {"auth": "noauth", "udp": true, "ip": "127.0.0.1"}
        }],
        "outbounds": [node.outbound]
    });
    if let Some(opts) = config
        .pointer_mut("/outbounds/0/streamSettings/realitySettings")
        .and_then(Value::as_object_mut)
    {
        opts.remove(REALITY_MLKEM);
    }
    config
}

fn clean(text: &str) -> &str {
    text.trim().trim_start_matches('\u{feff}').trim()
}

fn decode64(text: &str) -> Option<String> {
    let input = text.trim_end_matches('=');
    let bytes = BASE64_STANDARD_NO_PAD
        .decode(input)
        .or_else(|_| BASE64_URL_SAFE_NO_PAD.decode(input))
        .ok()?;
    String::from_utf8(bytes).ok()
}

fn decode(text: &str) -> Option<String> {
    Some(percent_decode_str(text).decode_utf8().ok()?.into_owned())
}

fn field<'a>(object: &'a Value, key: &str) -> &'a str {
    object[key].as_str().unwrap_or_default()
}

fn or<'a>(text: &'a str, fallback: &'a str) -> &'a str {
    if text.is_empty() { fallback } else { text }
}

fn read_port(value: &Value) -> Option<u16> {
    match value {
        Value::Number(n) => n.as_u64()?.try_into().ok(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

// Older panels return arrays for some options that also accept CSV strings.
fn csv(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some(String::new()),
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => Some(
            items
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()?
                .join(","),
        ),
        _ => None,
    }
}

fn from_link(line: &str) -> Option<Node> {
    let (scheme, rest) = line.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme == "vmess" {
        let decoded = decode64(rest.split('#').next()?)?;
        let v: Value = serde_json::from_str(&decoded).ok()?;
        v.as_object()?;
        let mut opts = v.clone();
        opts["type"] = field(&v, "net").into();
        opts["security"] = field(&v, "tls").into();
        if field(&v, "net") == "grpc" {
            opts["serviceName"] = field(&v, "path").into();
            opts["mode"] = field(&v, "type").into();
        }
        let auth = json!({"id": field(&v, "id"), "security": field(&v, "scy")});
        return make_node(
            "vmess",
            field(&v, "ps"),
            field(&v, "add"),
            read_port(&v["port"])?,
            &auth,
            &opts,
        );
    }
    if !matches!(
        scheme.as_str(),
        "vless" | "trojan" | "ss" | "hy2" | "hysteria2"
    ) {
        return None;
    }
    let (rest, name) = rest.split_once('#').unwrap_or((rest, ""));
    let name = decode(name)?;
    let (server, query) = rest.split_once('?').unwrap_or((rest, ""));
    // SIP002 encodes the userinfo. Some older clients encode the whole authority.
    let legacy;
    let (userinfo, server) = match server.rsplit_once('@') {
        Some(parts) => (decode(parts.0)?, parts.1),
        None if scheme == "ss" => {
            legacy = decode64(server)?;
            let (credentials, server) = legacy.rsplit_once('@')?;
            (credentials.to_owned(), server)
        }
        None => return None,
    };
    let endpoint = Url::parse(&format!("proxy://{server}")).ok()?;
    if !matches!(endpoint.path(), "" | "/") {
        return None;
    }
    let host = endpoint.host_str()?;
    let mut opts = json!({});
    // The form decoder would otherwise silently replace invalid UTF-8 with U+FFFD.
    percent_decode_str(query).decode_utf8().ok()?;
    for (key, val) in url::form_urlencoded::parse(query.as_bytes()) {
        if opts.get(key.as_ref()).is_some() {
            return None;
        }
        opts[key.as_ref()] = if key == REALITY_MLKEM {
            match val.as_ref() {
                "true" | "1" => true.into(),
                "false" | "0" => false.into(),
                _ => return None,
            }
        } else {
            val.into_owned().into()
        };
    }
    let (protocol, auth) = match scheme.as_str() {
        "vless" => (
            "vless",
            json!({"id": userinfo, "flow": opts["flow"], "encryption": opts["encryption"]}),
        ),
        "trojan" => {
            if field(&opts, "security").is_empty() {
                opts["security"] = "tls".into();
            }
            ("trojan", json!({"password": userinfo}))
        }
        "hy2" | "hysteria2" => {
            if !field(&opts, "obfs").is_empty() {
                return None;
            }
            opts["type"] = "hysteria".into();
            opts["security"] = "tls".into();
            opts["auth"] = userinfo.into();
            opts["pcs"] = field(&opts, "pinSHA256").into();
            return make_node(
                "hysteria",
                &name,
                host,
                endpoint.port().unwrap_or(443),
                &json!({"version": 2}),
                &opts,
            );
        }
        "ss" => {
            if !field(&opts, "plugin").is_empty() {
                return None;
            }
            let creds = if userinfo.contains(':') {
                userinfo
            } else {
                decode64(&userinfo)?
            };
            let (method, password) = creds.split_once(':')?;
            (
                "shadowsocks",
                json!({"method": method, "password": password}),
            )
        }
        _ => return None,
    };
    make_node(protocol, &name, host, endpoint.port()?, &auth, &opts)
}

pub(crate) fn from_json(out: &Value, name: &str) -> Option<Node> {
    if let Some(kind) = out["type"].as_str() {
        if kind == "shadowsocks" {
            return from_sip008(out);
        }
        if !matches!(kind, "vless" | "vmess" | "trojan")
            || [
                "detour",
                "multiplex",
                "packet_encoding",
                "plugin",
                "network_strategy",
                "dialer",
            ]
            .iter()
            .any(|k| !out[*k].is_null())
        {
            return None;
        }
        let tls = &out["tls"];
        if !tls.is_null()
            && (!tls.is_object()
                || tls["enabled"] != true
                || tls["insecure"] == true
                || tls["ech"]["enabled"] == true
                || [
                    "certificate",
                    "certificate_path",
                    "certificate_public_key_sha256",
                    "client_certificate",
                ]
                .iter()
                .any(|k| !tls[*k].is_null()))
        {
            return None;
        }
        let tr = &out["transport"];
        let network = if tr.is_null() {
            "tcp"
        } else {
            tr["type"].as_str()?
        };
        if !matches!(network, "tcp" | "ws" | "grpc" | "httpupgrade") {
            return None;
        }
        let r = &tls["reality"];
        let security = if r["enabled"] == true {
            "reality"
        } else if tls["enabled"] == true {
            "tls"
        } else {
            "none"
        };
        if kind == "trojan" && security == "none" {
            return None;
        }
        let auth = json!({"id":field(out,"uuid"),"password":field(out,"password"),"flow":field(out,"flow"),"security":field(out,"security"),"encryption":"none"});
        let opts = json!({"type":network,"security":security,"path":field(tr,"path"),"host":field(&tr["headers"],"Host"),
            "serviceName":field(tr,"service_name"),"sni":field(tls,"server_name"),"alpn":csv(&tls["alpn"])?,
            "fp":field(&tls["utls"],"fingerprint"),"pbk":field(r,"public_key"),"sid":field(r,"short_id")});
        return make_node(
            kind,
            field(out, "tag"),
            field(out, "server"),
            read_port(&out["server_port"])?,
            &auth,
            &opts,
        );
    }
    let s = &out["settings"];
    let (server, auth) = if let Some(server) = s["vnext"].get(0) {
        (server, server["users"].get(0)?)
    } else if let Some(server) = s["servers"].get(0) {
        (server, server)
    } else {
        (s, s)
    };
    let opts = stream_options(&out["streamSettings"])?;
    make_node(
        field(out, "protocol"),
        name,
        field(server, "address"),
        read_port(&server["port"])?,
        auth,
        &opts,
    )
}

fn stream_options(stream: &Value) -> Option<Value> {
    let network = or(field(stream, "method"), field(stream, "network"));
    let t = match network {
        "ws" | "websocket" => &stream["wsSettings"],
        "grpc" => &stream["grpcSettings"],
        "httpupgrade" => &stream["httpupgradeSettings"],
        "xhttp" | "splithttp" => stream
            .get("xhttpSettings")
            .unwrap_or(&stream["splithttpSettings"]),
        _ => &Value::Null,
    };
    if !stream["security"].is_null() && !stream["security"].is_string() {
        return None;
    }
    let security = field(stream, "security");
    let tls = if security == "reality" {
        &stream["realitySettings"]
    } else {
        &stream["tlsSettings"]
    };
    let mut opts = json!({
        "type": network, "security": security,
        "path": field(t, "path"), "host": or(field(t, "host"), field(&t["headers"], "Host")),
        "mode": if t["multiMode"] == true { "multi" } else { field(t, "mode") },
        "serviceName": field(t, "serviceName"), "authority": field(t, "authority"),
        "sni": field(tls, "serverName"), "fp": field(tls, "fingerprint"), "alpn": csv(&tls["alpn"])?,
        "pbk": or(field(tls, "password"), field(tls, "publicKey")),
        "sid": field(tls, "shortId"), "spx": field(tls, "spiderX"),
        "pqv": field(tls, "mldsa65Verify"), "pcs": csv(&tls["pinnedPeerCertSha256"])?,
        "auth": field(&stream["hysteriaSettings"], "auth")
    });
    if let Some(value) = stream["realitySettings"].get(REALITY_MLKEM) {
        opts[REALITY_MLKEM] = value.as_bool()?.into();
    }
    Some(opts)
}

fn escape(value: &str) -> String {
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    const COMPONENT: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    utf8_percent_encode(value, COMPONENT).to_string()
}

impl Node {
    /// Export one normalized endpoint. Refuse a lossy conversion, including
    /// future transport settings the URI encoder does not know how to express.
    pub fn share_link(&self) -> Option<String> {
        use base64::prelude::BASE64_STANDARD;
        let auth = &self.outbound["settings"];
        let mut opts = stream_options(&self.outbound["streamSettings"])?;
        let params = opts.as_object_mut()?;
        params.retain(|_, v| v != "");
        let proto = self.protocol.as_str();
        let link = if proto == "vmess" {
            params.remove("security");
            if self.transport == "grpc" {
                let path = params.remove("serviceName").unwrap_or_else(|| "".into());
                let mode = params.remove("mode").unwrap_or_else(|| "gun".into());
                opts["path"] = path;
                opts["type"] = mode;
            } else {
                opts["type"] = "none".into();
            }
            opts["v"] = "2".into();
            opts["ps"] = self.name.clone().into();
            opts["add"] = self.host.clone().into();
            opts["port"] = self.port.to_string().into();
            opts["id"] = auth["id"].clone();
            opts["aid"] = "0".into();
            opts["scy"] = auth["security"].clone();
            opts["net"] = self.transport.clone().into();
            opts["tls"] = self.security.clone().into();
            format!("vmess://{}", BASE64_STANDARD.encode(opts.to_string()))
        } else {
            let (scheme, user) = match proto {
                "vless" => {
                    params.insert("encryption".into(), auth["encryption"].clone());
                    if auth["flow"] != "" {
                        params.insert("flow".into(), auth["flow"].clone());
                    }
                    ("vless", escape(auth["id"].as_str()?))
                }
                "trojan" => ("trojan", escape(auth["password"].as_str()?)),
                "shadowsocks" if self.transport == "tcp" && self.security == "none" => {
                    let cipher = auth["method"].as_str()?;
                    let key = auth["password"].as_str()?;
                    params.clear();
                    let user = if cipher.starts_with("2022-") {
                        format!("{}:{}", escape(cipher), escape(key))
                    } else {
                        BASE64_URL_SAFE_NO_PAD.encode(format!("{cipher}:{key}"))
                    };
                    ("ss", user)
                }
                "hysteria" => {
                    let user = escape(params.remove("auth")?.as_str()?);
                    params.remove("security");
                    params.remove("type");
                    if let Some(pin) = params.remove("pcs") {
                        params.insert("pinSHA256".into(), pin);
                    }
                    ("hysteria2", user)
                }
                _ => return None,
            };
            let host = if self.host.contains(':') {
                format!("[{}]", self.host)
            } else {
                self.host.clone()
            };
            let mut uri = format!("{scheme}://{user}@{host}:{}", self.port);
            for (i, (key, val)) in params.iter().enumerate() {
                let value = match val {
                    Value::String(s) => escape(s),
                    Value::Bool(b) => b.to_string(),
                    _ => return None,
                };
                uri.push(if i == 0 { '?' } else { '&' });
                uri.push_str(key);
                uri.push('=');
                uri.push_str(&value);
            }
            uri.push('#');
            uri.push_str(&escape(&self.name));
            uri
        };
        if link.len() > 65536 {
            return None;
        }
        let check = from_link(&link)?;
        (check.outbound == self.outbound && check.name == self.name).then_some(link)
    }
}

fn from_sip008(server: &Value) -> Option<Node> {
    // Never drop a requested plugin and silently switch to plain Shadowsocks.
    for key in ["plugin", "plugin_opts", "plugin_args"] {
        if !server[key].is_null() && server[key] != "" {
            return None;
        }
    }
    let method = field(server, "method");
    if !matches!(
        method,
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
    let password = server["password"].as_str()?;
    if password.len() > 8192 || password.chars().any(char::is_control) {
        return None;
    }
    make_node(
        "shadowsocks",
        field(server, "remarks"),
        field(server, "server"),
        read_port(&server["server_port"])?,
        &json!({"method":method,"password":password}),
        &json!({}),
    )
}

pub(crate) fn make_node(
    protocol: &str,
    name: &str,
    host: &str,
    port: u16,
    auth: &Value,
    opts: &Value,
) -> Option<Node> {
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if port == 0
        || host.is_empty()
        || host.len() > 253
        || !(host.parse::<std::net::Ipv6Addr>().is_ok()
            || host
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_')))
    {
        return None;
    }
    if auth
        .as_object()?
        .values()
        .chain(opts.as_object()?.values())
        .filter_map(Value::as_str)
        .any(|value| value.len() > 8192 || value.contains(['\r', '\n', '\0']))
    {
        return None;
    }
    let q = |key| field(opts, key);
    let network = match q("type") {
        "" | "tcp" | "raw" => "tcp",
        "ws" | "websocket" => "ws",
        "grpc" => "grpc",
        "xhttp" | "splithttp" => "xhttp",
        "httpupgrade" => "httpupgrade",
        "hysteria" if protocol == "hysteria" && q("security") == "tls" => "hysteria",
        _ => return None,
    };
    let security = or(q("security"), "none");
    let mut stream = json!({"network": network, "security": security});
    let path = or(q("path"), "/");
    match network {
        "ws" => stream["wsSettings"] = json!({"path": path, "host": q("host")}),
        "httpupgrade" => stream["httpupgradeSettings"] = json!({"path": path, "host": q("host")}),
        "xhttp" => {
            stream["xhttpSettings"] =
                json!({"path": path, "host": q("host"), "mode": or(q("mode"), "auto")})
        }
        "grpc" => {
            stream["grpcSettings"] = json!({
                "serviceName": q("serviceName"), "authority": q("authority"), "multiMode": q("mode") == "multi"
            })
        }
        _ if !matches!(q("headerType"), "" | "none") => return None,
        _ => {}
    }
    match security {
        "none" => {}
        "tls" => {
            let mut tls = json!({"serverName": or(q("sni"), q("host"))});
            if !q("fp").is_empty() {
                tls["fingerprint"] = q("fp").into();
            }
            if !q("alpn").is_empty() {
                tls["alpn"] = q("alpn")
                    .split(',')
                    .map(str::trim)
                    .collect::<Vec<_>>()
                    .into();
            }
            if !q("pcs").is_empty() {
                tls["pinnedPeerCertSha256"] = q("pcs").into();
            }
            stream["tlsSettings"] = tls;
        }
        "reality" if matches!(network, "tcp" | "grpc" | "xhttp") => {
            let sid = q("sid");
            let pbk = q("pbk").trim_end_matches('=');
            if sid.len() > 16
                || !sid.len().is_multiple_of(2)
                || !sid.bytes().all(|c| c.is_ascii_hexdigit())
                || BASE64_URL_SAFE_NO_PAD.decode(pbk).ok()?.len() != 32
            {
                return None;
            }
            stream["realitySettings"] = json!({
                "serverName": or(q("sni"), host), "fingerprint": or(q("fp"), "chrome"),
                "password": pbk, "shortId": sid, "spiderX": or(q("spx"), "/"),
                "mldsa65Verify": q("pqv")
            });
        }
        _ => return None,
    }
    if let Some(value) = opts.get(REALITY_MLKEM) {
        if protocol != "vless" || security != "reality" {
            return None;
        }
        stream["realitySettings"][REALITY_MLKEM] = value.as_bool()?.into();
    }
    let mut settings = json!({"address": host, "port": port});
    let a = |key| field(auth, key);
    match protocol {
        "vless" | "vmess" if !a("id").is_empty() => {
            settings["id"] = a("id").into();
            if protocol == "vless" {
                let flow = a("flow");
                if !matches!(flow, "" | "xtls-rprx-vision" | "xtls-rprx-vision-udp443") {
                    return None;
                }
                settings["flow"] = flow.into();
                settings["encryption"] = or(a("encryption"), "none").into();
            } else {
                settings["security"] = or(a("security"), "auto").into();
            }
        }
        "trojan" | "shadowsocks" if !a("password").is_empty() => {
            settings["password"] = a("password").into();
            if protocol == "shadowsocks" {
                if a("method").is_empty() {
                    return None;
                }
                settings["method"] = a("method").into();
            }
        }
        "hysteria" if network == "hysteria" && auth["version"] == 2 && !q("auth").is_empty() => {
            settings["version"] = 2.into();
            stream["hysteriaSettings"] = json!({"version": 2, "auth": q("auth")});
        }
        _ => return None,
    }
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(100)
        .collect();
    Some(Node {
        name: or(&name, host).to_owned(),
        host: host.to_owned(),
        port,
        protocol: protocol.to_owned(),
        transport: network.to_owned(),
        security: security.to_owned(),
        outbound: json!({"protocol": protocol, "tag": "proxy", "settings": settings, "streamSettings": stream}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::prelude::BASE64_STANDARD;

    #[test]
    fn reality_vision_with_ipv6_and_escaped_name() {
        let key = BASE64_URL_SAFE_NO_PAD.encode([7_u8; 32]);
        let url = format!(
            "vless://example@[2001:db8::1]:443?type=raw&security=reality&pbk={key}&sid=bf01&spx=%2Ft&flow=xtls-rprx-vision&sni=example.com#%E5%8F%B0%E5%8C%97%2001"
        );
        let node = &parse(&url).unwrap()[0];
        assert_eq!(node.name, "台北 01");
        assert_eq!(node.host, "2001:db8::1");
        assert_eq!(node.outbound["settings"]["flow"], "xtls-rprx-vision");
        let settings = &node.outbound["streamSettings"]["realitySettings"];
        assert_eq!(settings["serverName"], "example.com");
        assert_eq!(settings["password"], key);
        assert_eq!(settings["spiderX"], "/t");
        assert_eq!(settings["shortId"], "bf01");
        let conf = config(node, 18080);
        assert_eq!(conf["inbounds"].as_array().unwrap().len(), 1);
        assert_eq!(conf["inbounds"][0]["listen"], "127.0.0.1");
        assert_eq!(conf["inbounds"][0]["port"], 18080);
        assert_eq!(conf["log"]["access"], "none");
    }

    #[test]
    fn mixed_base64_list() {
        let body = "trojan://a%40b%3Ac@example.org:443?type=ws&path=%2Fws&host=cdn.example.org&allowInsecure=1#Example\r\ninvalid://ignored\r\nvless://abc@example.org:1234?type=grpc&serviceName=rpc&mode=multi";
        for encoded in [
            BASE64_STANDARD.encode(body),
            BASE64_URL_SAFE_NO_PAD.encode(body),
        ] {
            let nodes = parse(&format!("\u{feff}{}\n{}", &encoded[..16], &encoded[16..])).unwrap();
            assert_eq!(nodes.len(), 2);
            assert_eq!(nodes[0].outbound["settings"]["password"], "a@b:c");
            let stream = &nodes[0].outbound["streamSettings"];
            assert_eq!(stream["security"], "tls");
            assert_eq!(stream["wsSettings"]["path"], "/ws");
            assert_eq!(stream["tlsSettings"]["serverName"], "cdn.example.org");
            assert!(stream["tlsSettings"].get("allowInsecure").is_none());
            let grpc = &nodes[1].outbound["streamSettings"]["grpcSettings"];
            assert_eq!(grpc["serviceName"], "rpc");
            assert_eq!(grpc["multiMode"], true);
        }
    }

    #[test]
    fn removes_untrusted_config_and_normalizes_legacy_settings() {
        let body = json!([{
            "remarks": "Test",
            "inbounds": [{"listen": "0.0.0.0"}],
            "routing": {"rules": [{"outboundTag": "direct"}]},
            "outbounds": [
                {"protocol": "freedom"},
                {"protocol": "vless", "settings": {
                    "vnext": [{"address": "example.org", "port": "443", "users": [{"id": "test", "reverse": {"tag":"removed"}}]}]
                }, "streamSettings": {
                    "security":"tls", "network":"xhttp", "sockopt":{"dialerProxy":"ignored"},
                    "xhttpSettings":{"path":"/foo","extra":{"downloadSettings":{"port": 1234}}},
                    "tlsSettings":{"serverName":"front.example.org", "masterKeyLog": "removed", "certificates": [{"keyFile":"removed"}]}
                }}
            ]
        }, {"outbounds": [{"protocol":"trojan", "settings": {"address":"test.local", "port": 1234, "password": "abc"}}]}]);
        let nodes = parse(&body.to_string()).unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].name, "Test");
        let conf = config(&nodes[0], 18081);
        assert_eq!(
            conf["outbounds"][0]["settings"],
            json!({"address":"example.org","port":443,"id":"test","encryption":"none","flow":""})
        );
        assert_eq!(
            conf["outbounds"][0]["streamSettings"]["xhttpSettings"]["path"],
            "/foo"
        );
        for unwanted in [
            "0.0.0.0",
            "freedom",
            "removed",
            "sockopt",
            "downloadSettings",
            "routing",
        ] {
            assert!(!conf.to_string().contains(unwanted));
        }
        assert_eq!(nodes[1].protocol, "trojan");
        assert_eq!(nodes[1].port, 1234);
    }

    #[test]
    fn vmess_and_both_ss_encodings() {
        let vmess = BASE64_STANDARD.encode(
            json!({
                "add":"example.org", "port":"8443", "id":"abc", "net":"ws", "tls":"tls",
                "scy":"auto", "ps":"Demo", "path":"/p", "host":"cdn.example.org", "alpn":"http/1.1"
            })
            .to_string(),
        );
        let ss = BASE64_URL_SAFE_NO_PAD.encode("aes-256-gcm:p@ss");
        let legacy = BASE64_STANDARD.encode("aes-256-gcm:p@ss@example.org:8443");
        let nodes = parse(&format!(
            "vmess://{vmess}\nss://{ss}@example.org:8443/#Demo\nss://{legacy}"
        ))
        .unwrap();
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].security, "tls");
        assert_eq!(nodes[0].transport, "ws");
        assert_eq!(
            nodes[0].outbound["streamSettings"]["tlsSettings"]["alpn"],
            json!(["http/1.1"])
        );
        assert_eq!(nodes[1].outbound["settings"]["password"], "p@ss");
        assert_eq!(nodes[1].outbound, nodes[2].outbound);
    }

    #[test]
    fn hysteria2_uri_round_trips_through_xray_json() {
        let node = &parse("hy2://a%40b@example.org/?sni=cdn.example.org#Demo").unwrap()[0];
        assert_eq!(node.port, 443);
        assert_eq!(node.outbound["settings"]["version"], 2);
        assert_eq!(
            node.outbound["streamSettings"]["hysteriaSettings"]["auth"],
            "a@b"
        );
        let out = config(node, 10801).to_string();
        assert_eq!(parse(&out).unwrap()[0].outbound, node.outbound);
    }

    #[test]
    fn sip008_imports_only_supported_shadowsocks_fields() {
        let server = json!({
            "remarks":"香港 🌊", "server":"[2001:db8::1]", "server_port":8443,
            "password":"中文:🙂", "method":"aes-256-gcm", "plugin":"", "plugin_opts":"",
            "settings":{"password":"untrusted"}, "streamSettings":{"network":"ws"}
        });
        let legacy = json!([server]);
        let body =
            json!({"version":1, "servers":legacy, "bytes_used":500, "outbounds":[{}]}).to_string();
        for input in [
            body.clone(),
            BASE64_STANDARD.encode(body),
            legacy.to_string(),
        ] {
            let nodes = parse(&input).unwrap();
            assert_eq!(nodes.len(), 1);
            let node = &nodes[0];
            assert_eq!(node.name, "香港 🌊");
            assert_eq!(node.host, "2001:db8::1");
            assert_eq!(node.port, 8443);
            assert_eq!(node.protocol, "shadowsocks");
            assert_eq!(node.transport, "tcp");
            assert_eq!(node.outbound["settings"]["password"], "中文:🙂");
            assert_eq!(node.outbound["settings"]["method"], "aes-256-gcm");
        }
        for (key, value) in [
            ("plugin", json!("external")),
            ("plugin_opts", json!("external")),
            ("plugin", json!({})),
            ("method", json!("none")),
            ("server_port", json!(65536)),
            ("server", json!("bad/host")),
            ("password", json!("secret\u{0}")),
            ("password", json!("")),
            ("password", json!(42)),
        ] {
            let mut modified = server.clone();
            modified[key] = value;
            let input = json!({"version":1, "servers":[modified]}).to_string();
            assert!(!parse(&input).unwrap_err().contains("secret"));
        }
        assert!(parse(&json!({"version":2,"servers":legacy}).to_string()).is_err());
    }

    #[test]
    fn rejects_malformed_input_without_disclosing_credentials() {
        for bad in [
            "",
            "  ",
            "{}",
            "vmess://W10=",
            "vmess://MTIz",
            "trojan://secret@example.org:0",
            "vless://secret@host:443?type=bogus",
            "vless://secret@host:443?security=reality",
            "trojan://secret@host:443?path=%0D%0A",
            "ss://secret@host:443?plugin=bad",
            "trojan://secret%FF@example.org:443",
            "vless://secret@example.org:443#%ED%A0%80",
            "vless://secret@example.org:443?type=ws&path=%ff",
            "/w==",
            r#"{"version":1,"servers":[{"password":"secret\ud800"}]}"#,
            r#"{"version":1,"servers":"secret"}"#,
            r#"{"version":1,"servers":[{"password":"secret""#,
            "{\"outbounds\":[{\"protocol\":\"freedom\"}]}",
        ] {
            assert!(!parse(bad).unwrap_err().contains("secret"));
        }
        assert!(parse(&"vless://secret@host:443\n".repeat(513)).is_err());
    }

    #[test]
    #[ignore = "Set MIMOTRIP_XRAY to an absolute path to a trusted Xray executable"]
    fn xray_accepts_generated_configs() {
        use std::{
            env,
            io::Write,
            path::PathBuf,
            process::{Command, Stdio},
        };
        let exe = PathBuf::from(env::var_os("MIMOTRIP_XRAY").expect("MIMOTRIP_XRAY"));
        assert!(exe.is_absolute());
        let key = BASE64_URL_SAFE_NO_PAD.encode([7_u8; 32]);
        let vmess = BASE64_STANDARD.encode(
            json!({
                "add":"example.org", "port":443, "id":"example", "net":"ws",
                "tls":"tls", "scy":"auto", "host":"example.org", "path":"/ws"
            })
            .to_string(),
        );
        let links = [
            format!(
                "vless://example@example.org:443?flow=xtls-rprx-vision&security=reality&sni=example.org&pbk={key}&sid=1234"
            ),
            "vless://example@example.org:443?security=tls&type=xhttp&path=%2Fproxy".into(),
            "trojan://example@example.org:443?type=grpc&serviceName=demo".into(),
            "trojan://example@example.org:443?type=httpupgrade&path=%2Fhttp".into(),
            format!("vmess://{vmess}"),
            "ss://aes-256-gcm:example@example.org:4443".into(),
            r#"{"version":1,"servers":[{"server":"example.org","server_port":4443,"method":"aes-256-gcm","password":"example"}]}"#.into(),
            "hysteria2://example@example.org:443?sni=example.org".into(),
        ];
        for link in links {
            let node = &parse(&link).unwrap()[0];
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
                .write_all(config(node, 18080).to_string().as_bytes())
                .unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{} / {}\n{}\n{}",
                node.protocol,
                node.transport,
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::*;

    #[test]
    fn node_urls_round_trip_credentials_transport_and_name() {
        let vmess = json!({"ps":"Demo", "add":"server.example", "port":443,"id":"sample", "net":"grpc","tls":"tls","path":"a/b","type":"multi","authority":"edge.example"});
        let reality = format!(
            "vless://demo@host.example:1443?security=reality&flow=xtls-rprx-vision&type=tcp&pbk={}&spx=%2Fx&sid=00&support-x25519mlkem768=true&sni=s.example#中文%20%23%2B",
            BASE64_URL_SAFE_NO_PAD.encode([3; 32])
        );
        for raw in [
            reality,
            format!("vmess://{}",BASE64_STANDARD_NO_PAD.encode(vmess.to_string())),
            "hy2://a%3Ab%21%2B@hy.test?sni=s.test&pinSHA256=x%2By".into(),
            "ss://aes-128-gcm:a%3Ab@ss.test:8080#Tag".into(),
            "ss://2022-blake3-aes-128-gcm:a%3Ab@ss.test:8080#Tag".into(),
            "trojan://hello%23%40%2F%25%3F%20@server.test:443?type=ws&host=d.test&path=%2Fabc%3Fx%3D1&alpn=h2,http%2F1.1".into(),
            "vless://user@[2001:db8::1]:443?type=xhttp&security=tls&mode=stream-up&path=%2Fpath#IPv6".into(),
        ] {
            let original = from_link(&raw).unwrap();
            let url = original.share_link().unwrap();
            assert!(url.is_ascii() && !url.contains(' '));
            let copy = parse(&url).unwrap().remove(0);
            assert_eq!(original.name,copy.name);
            assert_eq!(original.outbound,copy.outbound);
        }
    }

    #[test]
    fn no_lossy_or_multiline_links() {
        let mut node = from_link("vless://guest@edge.test:443#A").unwrap();
        node.outbound["streamSettings"]["unhandled"] = true.into();
        assert!(node.share_link().is_none());
        node.outbound["streamSettings"]
            .as_object_mut()
            .unwrap()
            .remove("unhandled");
        node.name = "A\nB".into();
        assert!(node.share_link().is_none());
    }
}
