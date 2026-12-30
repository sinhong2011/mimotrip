//! Blocking operations for the import and connection-test workers.
use crate::subscription::{BYTE_LIMIT as BODY_LIMIT, Node};
use reqwest::{Url, blocking::Client, header::ACCEPT, redirect::Policy};
use std::{
    io::Read,
    net::{TcpStream, ToSocketAddrs},
    time::{Duration, Instant},
};

const TOO_LARGE: &str = "訂閱內容超過 2 MiB。";
const BAD_URL: &str = "請使用完整的 HTTPS 訂閱網址，網址中不可包含帳號或密碼。";

fn decode(text: &str) -> Result<Vec<Node>, String> {
    mimo_engine::import(text)
}

pub fn read(raw: &str) -> Result<(Vec<Node>, Option<String>), String> {
    if raw.len() > BODY_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let (nodes, url, _) = read_source(raw)?;
    Ok((nodes, url))
}

#[derive(serde::Deserialize, serde::Serialize, Default, Clone, Debug)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<crate::sync_desktop::Schedule>,
    pub remaining: Option<u64>,
    pub total: Option<u64>,
    pub expiry: Option<u64>,
    pub interval: Option<u64>,
}
impl Usage {
    fn from_headers(headers: &reqwest::header::HeaderMap) -> Self {
        let info = headers
            .get("subscription-userinfo")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        let get = |key: &str| {
            info.split(';')
                .filter_map(|v| v.split_once('='))
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
                .and_then(|(_, v)| v.trim().parse::<u64>().ok())
        };
        let total = get("total").filter(|&x| x > 0);
        let remaining = total
            .zip(get("upload"))
            .zip(get("download"))
            .map(|((t, u), d)| t.saturating_sub(u).saturating_sub(d));
        let expiry = get("expire").filter(|&x| (1..=253402300799).contains(&x));
        let interval = headers
            .get("profile-update-interval")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse().ok())
            .filter(|&x| (1..=8760).contains(&x));
        Self {
            refresh: None,
            total,
            remaining,
            expiry,
            interval,
        }
    }
    pub fn summary(&self) -> String {
        let mut fields = vec![];
        if let (Some(left), Some(total)) = (self.remaining, self.total) {
            fields.push(format!(
                "剩餘 {} / {}",
                super::size(left),
                super::size(total)
            ));
        }
        if let Some(ts) = self.expiry {
            fields.push(format!("{} 到期（UTC）", utc_date(ts)));
        }
        if let Some(hours) = self.interval {
            fields.push(format!("建議每 {hours} 小時更新"));
        }
        fields.join("   ·   ")
    }
}
// Gregorian civil date from whole days since 1970-01-01, shifted to a March epoch.
pub(super) fn utc_date(ts: u64) -> String {
    let days = ts / 86400 + 719468;
    let d = days % 146097;
    let y = (d - d / 1460 + d / 36524 - d / 146096) / 365;
    let offset = d - (365 * y + y / 4 - y / 100);
    let m = (5 * offset + 2) / 153;
    let day = offset - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = days / 146097 * 400 + y + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}
pub fn read_source(raw: &str) -> Result<(Vec<Node>, Option<String>, Usage), String> {
    if raw.len() > BODY_LIMIT {
        return Err(TOO_LARGE.into());
    }
    let text = raw.trim().trim_start_matches('\u{feff}').trim();
    let Some(url) = subscription_url(text)? else {
        return decode(text).map(|nodes| (nodes, None, Usage::default()));
    };
    let (body, meta) = download(url)?;
    Ok((decode(&body)?, Some(text.to_owned()), meta))
}

pub(super) fn subscription_url(text: &str) -> Result<Option<Url>, String> {
    // Never follow a link embedded in a list, JSON document or HTML page.
    if text.contains(['\n', '\r']) {
        return Ok(None);
    }
    let Some((scheme, tail)) = text.split_once("://") else {
        return Ok(None);
    };
    if scheme.eq_ignore_ascii_case("http") {
        return Err("為保護訂閱金鑰，請使用 HTTPS 或直接貼上節點內容。".into());
    }
    if !scheme.eq_ignore_ascii_case("https") {
        return Ok(None);
    }
    if text.len() > 8192 {
        return Err("訂閱網址過長。".into());
    }
    let authority = tail.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || text.contains('\\')
        || text.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BAD_URL.into());
    }
    let url = Url::parse(text).map_err(|_| BAD_URL)?;
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return Err(BAD_URL.into());
    }
    Ok(Some(url))
}

fn download(url: Url) -> Result<(String, Usage), String> {
    let client = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(10))
        .user_agent(concat!("MimoTrip/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| "無法建立 HTTPS 用戶端。")?;
    fetch_info(client.get(url))
}

#[cfg(test)]
fn fetch(request: reqwest::blocking::RequestBuilder) -> Result<String, String> {
    fetch_info(request).map(|(text, _)| text)
}
fn fetch_info(request: reqwest::blocking::RequestBuilder) -> Result<(String, Usage), String> {
    let deadline = Instant::now() + Duration::from_secs(20);
    // Error values from reqwest may include the original URL and its secret token.
    let response = request
        .header(ACCEPT, "text/plain, application/json")
        .send()
        .map_err(|err| {
            if err.is_timeout() {
                "訂閱下載逾時，請稍後重試。"
            } else {
                "無法下載訂閱，請檢查網路、網址與 HTTPS 憑證。"
            }
        })?;
    let status = response.status();
    if status.is_redirection() {
        return Err("訂閱網址要求重新導向，請直接貼上最終的 HTTPS 網址。".into());
    }
    if !status.is_success() {
        return Err(format!("訂閱伺服器回傳 HTTP {}。", status.as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|n| n > BODY_LIMIT as u64)
    {
        return Err(TOO_LARGE.into());
    }
    let usage = Usage::from_headers(response.headers());
    Ok((read_body(response, deadline)?, usage))
}

fn read_body(reader: impl Read, deadline: Instant) -> Result<String, String> {
    // Bound chunked replies as well as responses that advertise a length.
    let mut reader = reader.take(BODY_LIMIT as u64 + 1);
    let mut bytes = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        let count = reader
            .read(&mut chunk)
            .map_err(|_| "讀取訂閱失敗或逾時。")?;
        if Instant::now() >= deadline {
            return Err("訂閱下載逾時。".into());
        }
        if count == 0 {
            break;
        }
        if bytes.len() + count > BODY_LIMIT {
            return Err(TOO_LARGE.into());
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    String::from_utf8(bytes).map_err(|_| "訂閱內容並非有效的 UTF-8 文字。".into())
}

/// TCP handshake time for a single selected node. DNS and failed attempts are
/// excluded. No application data is sent and no third-party test site is used.
pub fn probe(host: &str, port: u16) -> Result<u64, String> {
    if host.is_empty() || port == 0 {
        return Err("節點位址或連接埠無效。".into());
    }
    let addresses = (host, port)
        .to_socket_addrs()
        .map_err(|_| "無法解析節點位址。")?;
    let deadline = Instant::now() + Duration::from_secs(5);
    for address in addresses {
        let start = Instant::now();
        let Some(remaining) = deadline.checked_duration_since(start) else {
            break;
        };
        if TcpStream::connect_timeout(&address, remaining.min(Duration::from_secs(2))).is_ok() {
            return Ok(start.elapsed().as_micros().div_ceil(1000).max(1) as u64);
        }
    }
    Err("節點未接受 TCP 連線或連線逾時。".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn only_a_single_https_url_can_trigger_download() {
        let url = subscription_url("HTTPS://example.org:2096/sub/token?id=a@b")
            .unwrap()
            .unwrap();
        assert_eq!(url.host_str(), Some("example.org"));
        assert_eq!(url.port(), Some(2096));
        for invalid in [
            "http://example.org/secret",
            "https://user:secret@example.org/",
            "https://@example.org/secret",
            "https://secret@example.org",
            "https://bad url/secret",
            "https:///example.org/secret",
        ] {
            assert!(!subscription_url(invalid).unwrap_err().contains("secret"));
        }
        let (nodes, link) =
            read("https://example.org/secret\nvless://user@example.org:443").unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(link.is_none());
    }

    #[test]
    fn response_is_bounded_and_validated() {
        let deadline = Instant::now() + Duration::from_secs(5);
        let bytes = vec![b'a'; BODY_LIMIT + 1];
        assert_eq!(
            read_body(&bytes[..BODY_LIMIT], deadline).unwrap().len(),
            BODY_LIMIT
        );
        assert_eq!(read_body(&bytes[..], deadline).unwrap_err(), TOO_LARGE);
        assert!(read_body(&[0xff][..], deadline).is_err());
        assert!(read_body(&bytes[..10], Instant::now()).is_err());
        assert_eq!(read(&" ".repeat(BODY_LIMIT + 1)).unwrap_err(), TOO_LARGE);
        assert!(read(&format!("https://example.org/{}", "x".repeat(8192))).is_err());
    }

    #[test]
    #[ignore = "requires permission to connect to a loopback listener"]
    fn mock_subscription_errors_are_local_and_redacted() {
        use std::{
            io::{BufRead, BufReader, Write},
            thread,
        };
        // Plain HTTP is confined to this test. Production always builds an HTTPS-only client.
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap();
        for (response, expected) in [
            (Some("404 Not Found"), "HTTP 404"),
            (Some("500 Internal Server Error"), "HTTP 500"),
            (Some("302 Found\r\nLocation: /secret"), "重新導向"),
            (Some("200 OK"), "UTF-8"),
            (None, "逾時"),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let url = format!("http://{}/secret", listener.local_addr().unwrap());
            let request = client.get(url);
            let worker = thread::spawn(move || fetch(request));
            listener.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            let (mut socket, peer) = loop {
                match listener.accept() {
                    Ok(pair) => break pair,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until =>
                    {
                        thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("accept failed {e}"),
                }
            };
            assert!(peer.ip().is_loopback());
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            for line in BufReader::new((&socket).take(4096)).lines() {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            if let Some(status) = response {
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: 7\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                socket.write_all(b"secret\xff").unwrap();
            }
            // Withhold all bytes in the timeout case until the client gives up.
            let error = worker.join().unwrap().unwrap_err();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("secret"));
        }
    }

    fn sip008(count: usize) -> String {
        use std::fmt::Write;
        let mut body = String::from(r#"{"version":1,"servers":["#);
        for i in 0..count {
            if i != 0 {
                body.push(',')
            }
            write!(body, r#"{{"server":"s{i}.example.org","server_port":443,"method":"aes-256-gcm","password":"sample","remarks":"測試 {i}","plugin":"","plugin_opts":""}}"#).unwrap();
        }
        body.push_str("]}");
        body
    }

    #[test]
    fn import_never_truncates_large_subscriptions() {
        let (nodes, link) = read(&sip008(512)).unwrap();
        assert!(link.is_none());
        assert_eq!(nodes.len(), 512);
        assert_eq!(nodes[511].name, "測試 511");
        for count in [513, 1000, 1024, 10000] {
            assert!(read(&sip008(count)).unwrap_err().contains("512"));
        }
        assert!(
            read(&"vless://sample@example.org:443\n".repeat(1024))
                .unwrap_err()
                .contains("512")
        );
    }

    // Run individually in a fresh release test process. After includes any returned
    // nodes and memory retained by the allocator, not the transient peak.
    fn measure(count: usize) {
        let body = sip008(count);
        let rss = || crate::memory::rss_kib(std::process::id()).unwrap();
        let before = rss();
        let start = Instant::now();
        let result = read(&body);
        let elapsed = start.elapsed();
        let after = rss();
        println!(
            "SIP008 count={count} bytes={} elapsed={elapsed:?} RSS before={before} KiB after={after} KiB",
            body.len()
        );
        if count <= 512 {
            assert_eq!(result.unwrap().0.len(), count);
        } else {
            assert!(result.unwrap_err().contains("512"));
        }
    }

    #[test]
    #[ignore = "run separately for wall time and working-set measurements"]
    fn measure_import_512() {
        measure(512)
    }

    #[test]
    #[ignore = "run separately for wall time and working-set measurements"]
    fn measure_import_1024() {
        measure(1024)
    }

    #[test]
    #[ignore = "requires permission to connect to a loopback listener"]
    fn probe_only_connects_to_the_selected_local_listener() {
        let local = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        assert!(probe("127.0.0.1", local.local_addr().unwrap().port()).unwrap() > 0);
        local.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let (mut socket, peer) = loop {
            match local.accept() {
                Ok(pair) => break pair,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("accept failed {e}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        assert!(peer.ip().is_loopback());
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        assert!(probe("127.0.0.1", 0).is_err());
    }
}

#[test]
#[ignore = "run via python lab/services.py --cargo"]
fn lab_subscription() {
    let port = std::env::var("MIMO_LAB_PORT")
        .unwrap()
        .parse::<u16>()
        .unwrap();
    let client = Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .redirect(Policy::none())
        .build()
        .unwrap();
    let fixture = |p: &str| client.get(format!("http://127.0.0.1:{port}/{p}"));
    for format in ["base64", "clash", "xray", "singbox", "sip008"] {
        let (body, usage) = fetch_info(fixture(&format!("sub/{format}"))).unwrap();
        assert_eq!(decode(&body).unwrap().len(), 1, "{format}");
        assert_eq!(usage.remaining, Some(7 << 20));
        assert_eq!(usage.interval, Some(12));
        assert_eq!(usage.expiry, Some(2051222400));
        assert!(usage.summary().contains("2035-01-01"));
    }
    for path in ["301", "302", "404", "500", "truncated", "sub/garbage"] {
        assert!(fetch(fixture(path)).is_err(), "{path}");
    }
    assert!(fetch(fixture("timeout").timeout(Duration::from_millis(180))).is_err());
    for path in ["sub/invalid", "sub/oversize", "sub/empty"] {
        let body = fetch(fixture(path)).unwrap();
        let started = Instant::now();
        let before = crate::memory::rss_kib(std::process::id());
        assert!(decode(&body).is_err());
        println!(
            "{path} bytes={} elapsed={:?} rss_kib={before:?} -> {:?}",
            body.len(),
            started.elapsed(),
            crate::memory::rss_kib(std::process::id())
        );
    }
}
