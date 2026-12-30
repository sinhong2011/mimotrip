//! A local rule preview and two independent, foreground-only HTTPS tests.
//! Never send the user's target to the address service or infer one route
//! from the other. The supervisor keeps only the last result of each test.
use crate::{Session, language::Language, route_explain, service_status};
use reqwest::blocking::Client;
use std::{
    io::Read,
    net::IpAddr,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use url::Host;

const ADDRESS: &str = "api64.ipify.org";

fn hostname(input: &str) -> Option<String> {
    let value = input.trim();
    if value.len() > 1024
        || value.is_empty()
        || value.contains(['/', ':', '?', '#', '@', '\\', '%', '[', ']'])
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let Host::Domain(ascii) = Host::parse(value).ok()? else {
        return None;
    };
    let ascii = ascii.strip_suffix('.').unwrap_or(&ascii);
    if !ascii.contains('.')
        || ascii.len() > 253
        || ascii.split('.').any(|part| {
            part.is_empty()
                || part.len() > 63
                || part.starts_with('-')
                || part.ends_with('-')
                || !part.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
        || matches!(
            ascii.rsplit('.').next()?,
            "local" | "localhost" | "internal" | "lan" | "onion" | "arpa"
        )
    {
        return None;
    }
    Some(ascii.to_owned())
}

fn kind(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "timeout"
    } else {
        "transport"
    }
    .to_owned()
}

/// HEAD only. The client has a fixed loopback HTTP CONNECT proxy, strict
/// certificate verification, no system proxy, redirects, cookies or login.
pub(crate) fn inspect(client: &Client, host: &str) -> Result<(u16, u64), String> {
    let host = hostname(host).ok_or("invalid")?;
    let start = Instant::now();
    let r = client
        .head(format!("https://{host}/"))
        .send()
        .map_err(kind)?;
    Ok((r.status().as_u16(), elapsed(start)))
}

fn elapsed(start: Instant) -> u64 {
    start.elapsed().as_millis().max(1) as u64
}

fn address_body(body: impl Read) -> Option<IpAddr> {
    let mut s = String::new();
    body.take(65).read_to_string(&mut s).ok()?;
    if s.len() > 64 {
        return None;
    }
    s.trim().parse().ok()
}

fn address(client: &Client) -> Result<Reading, String> {
    let start = Instant::now();
    let r = client
        .get(format!("https://{ADDRESS}/"))
        .send()
        .map_err(kind)?;
    if r.status().is_success() && r.status() != 200 {
        return Err("invalid".into());
    }
    if r.status() != 200 {
        return Ok(Reading::Status(r.status().as_u16(), elapsed(start)));
    }
    let ip = address_body(r).ok_or("invalid")?.to_canonical();
    Ok(Reading::Ip(ip, elapsed(start)))
}

fn masked(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(addr) => {
            let [a, b, ..] = addr.octets();
            format!("{a}.{b}.•.•")
        }
        IpAddr::V6(addr) => {
            let [a, b, ..] = addr.segments();
            format!("{a:x}:{b:x}:••••:…")
        }
    }
}

#[derive(Default, Clone, Copy)]
enum Reading {
    #[default]
    Empty,
    Running,
    Status(u16, u64),
    Ip(IpAddr, u64),
    Timeout,
    Invalid,
    Failed,
}
impl Reading {
    fn state(self) -> u64 {
        match self {
            Self::Empty => 0,
            Self::Running => 1,
            Self::Status(200..=299, _) | Self::Ip(..) => 2,
            Self::Status(..) => 3,
            _ => 4,
        }
    }
    fn label(self, l: Language, show: bool) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Running => l.pick("測試中…", "测试中…", "Checking…").into(),
            Self::Status(code, ms) => format!("HTTP {code}  ·  {ms} ms"),
            Self::Ip(ip, _) if show && ip.is_ipv6() => ip.to_string(),
            Self::Ip(ip, ms) => format!(
                "{}  ·  {ms} ms",
                if show { ip.to_string() } else { masked(ip) }
            ),
            Self::Timeout => l.pick("連線逾時", "连接超时", "Timed out").into(),
            Self::Invalid => l
                .pick("回應格式無效", "响应格式无效", "Invalid response")
                .into(),
            Self::Failed => l
                .pick(
                    "未取得 HTTPS 回應",
                    "未取得 HTTPS 响应",
                    "No HTTPS response",
                )
                .into(),
        }
    }
}
struct Job {
    rx: Receiver<Reading>,
    discard: bool,
}
#[derive(Default)]
struct Probe {
    result: Reading,
    job: Option<Job>,
}
impl Probe {
    fn clear(&mut self) {
        self.result = Reading::Empty;
        // Keep the worker slot until the bounded HTTP call returns. Closing
        // and reopening the page cannot queue additional background probes.
        if let Some(job) = &mut self.job {
            job.discard = true
        }
    }
    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let result = match job.rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Reading::Failed,
            Ok(v) => v,
        };
        if !job.discard {
            self.result = result;
        }
        self.job = None;
    }
    fn start(&mut self, port: u16, target: Option<String>) {
        let (tx, rx) = mpsc::sync_channel(1);
        self.job = Some(Job { rx, discard: false });
        self.result = Reading::Running;
        let _ = thread::Builder::new()
            .name("mimo-https-check".into())
            .spawn(move || {
                let result = service_status::client(port)
                    .map_err(kind)
                    .and_then(|client| {
                        if let Some(host) = target {
                            inspect(&client, &host).map(|(code, ms)| Reading::Status(code, ms))
                        } else {
                            address(&client)
                        }
                    });
                let _ = tx.send(result.unwrap_or_else(|e| match e.as_str() {
                    "timeout" => Reading::Timeout,
                    "invalid" => Reading::Invalid,
                    _ => Reading::Failed,
                }));
            });
    }
}

#[derive(Default)]
pub(super) struct Panel {
    host: String,
    route: [String; 3],
    ip_route: [String; 3],
    web: Probe,
    ip: Probe,
    reveal: Option<Instant>,
    error: u64,
}

impl Panel {
    fn clear_host(&mut self) {
        self.host.clear();
        self.route = Default::default();
        self.web.clear();
        self.error = 0;
    }
    pub(super) fn clear(&mut self) {
        self.clear_host();
        self.ip_route = Default::default();
        self.ip.clear();
        self.reveal = None;
    }
    pub(super) fn poll(&mut self) {
        self.web.poll();
        self.ip.poll();
        if !self.visible() {
            self.reveal = None
        }
    }
    fn visible(&self) -> bool {
        self.reveal
            .is_some_and(|t| t.elapsed() < Duration::from_secs(20))
    }
    pub(super) fn number(&self, key: u64) -> u64 {
        match key {
            76500 => self.error,
            76501 => self.web.result.state(),
            76502 => self.ip.result.state(),
            76503 => match self.ip.result {
                Reading::Ip(ip, _) => {
                    if ip.to_canonical().is_ipv4() {
                        4
                    } else {
                        6
                    }
                }
                _ => 0,
            },
            76504 => self.visible() as u64,
            76505 => {
                if let Reading::Status(code, _) = self.web.result {
                    u64::from(code)
                } else {
                    0
                }
            }
            76506 => self.web.job.is_some() as u64,
            76507 => self.ip.job.is_some() as u64,
            _ => 0,
        }
    }
    pub(super) fn text(&self, idx: usize, l: Language) -> String {
        match idx {
            0 => self.host.clone(),
            1..=3 => self.route[idx - 1].clone(),
            4 => self.web.result.label(l, false),
            5 => self.ip.result.label(l, self.visible()),
            6..=8 => self.ip_route[idx - 6].clone(),
            _ => String::new(),
        }
    }
}

impl Session {
    pub(super) fn diagnose(&mut self, op: usize, input: &str) {
        let engine = self.core.as_ref().and(self.active_engine);
        let d = &mut self.diagnosis;
        d.poll();
        d.error = 0;
        match op {
            0 | 1 => {
                let Some(host) = hostname(input) else {
                    d.clear_host();
                    d.error = 1;
                    return;
                };
                if d.host != host {
                    d.clear_host();
                    d.host = host;
                }
                d.route = route_explain::explain(&self.profile, engine, &d.host, self.language);
                if op == 0 {
                    return;
                }
                if self.pending.is_some() || engine.is_none() {
                    d.error = 2;
                    return;
                }
                if d.web.job.is_some() {
                    d.error = 3;
                    return;
                }
                d.web.start(self.profile.port, Some(d.host.clone()));
            }
            2 => {
                if self.pending.is_some() || engine.is_none() {
                    d.error = 2;
                    return;
                }
                if d.ip.job.is_some() {
                    d.error = 3;
                    return;
                }
                d.reveal = None;
                d.ip_route = route_explain::explain(&self.profile, engine, ADDRESS, self.language);
                d.ip.start(self.profile.port, None);
            }
            3 if matches!(d.ip.result, Reading::Ip(..)) => {
                d.reveal = (!d.visible()).then(Instant::now);
            }
            4 => d.clear_host(),
            5 => d.clear(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_individual_host_names_and_canonicalizes_idns() {
        assert_eq!(hostname(" ClAuDe.com. ").as_deref(), Some("claude.com"));
        assert_eq!(
            hostname("bücher.example").as_deref(),
            Some("xn--bcher-kva.example")
        );
        for invalid in [
            "",
            "localhost",
            "localhost.",
            "service.internal",
            "foo.local",
            "foo.lan",
            "a.onion",
            "127.1",
            "127.0.0.1",
            "0x7f000001",
            "2130706433",
            "[::1]",
            "a..org",
            "bad-.org",
            "-.com",
            "one.org/path",
            "user@example.org",
            "a%40site.org",
            "site.org:443",
            "site.org?secret",
            "a.org#data",
            "https://a.org",
            "a.org\\test",
            "a.org\nb.org",
        ] {
            assert_eq!(hostname(invalid), None, "{invalid}");
        }
        assert!(hostname(&format!("{}.example", "x".repeat(64))).is_none());
    }

    #[test]
    fn address_reader_is_bounded_and_never_echoes_error_documents() {
        for addr in ["203.0.113.42", "2001:db8::1"] {
            assert_eq!(
                address_body(format!("{addr}\n").as_bytes()),
                addr.parse().ok()
            );
        }
        for invalid in [
            "",
            "<html>access denied</html>",
            "203.0.113.42 192.0.2.1",
            &format!("203.0.113.42{}", " ".repeat(54)),
        ] {
            assert!(address_body(invalid.as_bytes()).is_none());
        }
    }

    #[test]
    fn reveal_is_opt_in_transient_and_scoped_to_the_diagnostics_screen() {
        let mut s = Session::new();
        for (addr, family) in [("203.0.113.45", 4), ("2001:db8:1013:2233:1111:22:3:4", 6)] {
            s.diagnosis.ip.result = Reading::Ip(addr.parse().unwrap(), 12);
            assert_eq!(s.value(76503), family);
            assert!(!s.diagnosis.text(5, s.language).contains(addr));
            s.act(76500, 3, "").unwrap();
            assert!(s.diagnosis.text(5, s.language).contains(addr));
            s.diagnosis.reveal = Some(Instant::now() - Duration::from_secs(21));
            assert!(!s.diagnosis.text(5, s.language).contains(addr));
            s.act(76500, 3, "").unwrap();
            s.act(96, 0, "").unwrap();
            assert_eq!(s.value(76504), 0);
            assert_eq!(s.diagnosis.text(5, s.language), "");
        }
    }

    #[test]
    fn cleared_jobs_cannot_restore_late_results() {
        let mut d = Panel::default();
        let (tx, rx) = mpsc::sync_channel(1);
        d.web.result = Reading::Running;
        d.web.job = Some(Job { rx, discard: false });
        d.clear();
        assert_eq!(d.number(76506), 1);
        assert_eq!(d.number(76501), 0);
        tx.send(Reading::Status(403, 55)).unwrap();
        d.poll();
        assert_eq!(d.number(76506), 0);
        assert_eq!(d.number(76505), 0);
        assert_eq!(d.number(76501), 0);
    }

    #[test]
    fn stopped_proxy_supports_preview_without_spawning_either_worker() {
        let mut s = Session::new();
        s.language = Language::En;
        s.profile.mode = 1;
        s.profile.rules = "DOMAIN-SUFFIX,claude.com,PROXY\nMATCH,DIRECT".into();
        let before = s.log.len();
        s.act(76500, 0, "Docs.Claude.com").unwrap();
        assert_eq!(s.diagnosis.text(0, s.language), "docs.claude.com");
        assert_eq!(s.diagnosis.text(1, s.language), "Proxy");
        s.act(76500, 0, ADDRESS).unwrap();
        assert_eq!(s.diagnosis.text(1, s.language), "Direct");
        for op in [1, 2] {
            s.act(76500, op, "docs.claude.com").unwrap();
            assert_eq!(s.value(76500), 2);
            assert_eq!(s.value(76506) + s.value(76507), 0);
        }
        s.act(76500, 0, "user@example.org").unwrap();
        assert_eq!(s.value(76500), 1);
        assert_eq!(s.diagnosis.text(0, s.language), "");
        assert_eq!(s.log.len(), before);
    }
}
