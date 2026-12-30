//! Foreground-only connection inspection and optional aggregate metering.
//! The per-launch API token
//! never crosses UI IPC. No arbitrary API endpoint or bulk-close operation.
use crate::{
    Session,
    atlas_feed::Sample,
    dashboard_feed::{self, Feed},
    runtime, size,
};
use reqwest::{blocking::Client, redirect::Policy};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Deserialize;
use serde_json::Value;
use std::{
    io::Read,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "switch_api_tests.rs"]
mod switch_api_tests;

#[path = "lite_connections.rs"]
mod lite;

const INVALID: &str = "無法建立本機連線管理介面。";
const LIMIT: u64 = 2 * 1024 * 1024;

pub(crate) struct Endpoint {
    pub(crate) port: u16,
    mixed: u16,
    secret: Zeroizing<String>,
}

impl Endpoint {
    pub fn configure(config: &mut Value, mixed: u16) -> Result<Self, String> {
        if config["allow-lan"] != false
            || config["bind-address"] != "127.0.0.1"
            || config["mixed-port"] != mixed
            || !config["external-controller"].is_null()
            || !config["secret"].is_null()
        {
            return Err(INVALID.into());
        }
        let endpoint = Self::allocate(mixed)?;
        config["external-controller"] = format!("127.0.0.1:{}", endpoint.port).into();
        config["secret"] = endpoint.secret.as_str().into();
        Ok(endpoint)
    }

    pub fn configure_sing(config: &mut Value, mixed: u16) -> Result<Self, String> {
        // Only the local desktop plan and its optional TUN overlay qualify.
        // Never replace a supplied controller, even if it is currently disabled.
        let inbounds = config["inbounds"].as_array().ok_or(INVALID)?;
        let (local, others) = inbounds.split_first().ok_or(INVALID)?;
        if local["type"] != "mixed"
            || local["tag"] != "local"
            || local["listen"] != "127.0.0.1"
            || local["listen_port"] != mixed
            || others.len() > 1
            || others.first().is_some_and(|tun| {
                tun["type"] != "tun"
                    || tun["tag"] != "mimo-tun"
                    || tun["auto_route"] != true
                    || tun["strict_route"] != true
            })
            || config
                .get("experimental")
                .is_some_and(|v| !v.is_object() || v.get("clash_api").is_some())
        {
            return Err(INVALID.into());
        }
        let endpoint = Self::allocate(mixed)?;
        let api = &mut config["experimental"]["clash_api"];
        api["external_controller"] = format!("127.0.0.1:{}", endpoint.port).into();
        api["secret"] = endpoint.secret.as_str().into();
        Ok(endpoint)
    }

    fn allocate(mixed: u16) -> Result<Self, String> {
        if mixed < 1024 {
            return Err(INVALID.into());
        }
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .and_then(|l| l.local_addr())
            .map_err(|_| INVALID)?
            .port();
        if port == mixed {
            return Err(INVALID.into());
        }
        let mut bytes = Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(bytes.as_mut())
            .map_err(|_| INVALID)?;
        use base64::Engine;
        let secret =
            Zeroizing::new(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&bytes[..]));
        Ok(Self {
            port,
            mixed,
            secret,
        })
    }

    fn fetch(&self, pid: u32, close: Option<&str>) -> Result<Vec<Row>, ()> {
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_millis(1500))
            .connect_timeout(Duration::from_millis(350))
            .build()
            .map_err(|_| ())?;
        if let Some(id) = close {
            if !valid_id(id) || !runtime::controller_owned(pid, self.port) {
                return Err(());
            }
            let response = client
                .delete(format!("http://127.0.0.1:{}/connections/{id}", self.port))
                .bearer_auth(self.secret.as_str())
                .send()
                .map_err(|_| ())?;
            if response.status() != 204 {
                return Err(());
            }
        }
        parse(&self.read_connections(pid, &client)?, self.mixed)
    }

    fn read_connections(&self, pid: u32, client: &Client) -> Result<Zeroizing<Vec<u8>>, ()> {
        if !runtime::controller_owned(pid, self.port) {
            return Err(());
        }
        let response = client
            .get(format!("http://127.0.0.1:{}/connections", self.port))
            .bearer_auth(self.secret.as_str())
            .send()
            .map_err(|_| ())?;
        if response.status() != 200 || response.content_length().is_some_and(|n| n > LIMIT) {
            return Err(());
        }
        let mut data = Zeroizing::new(Vec::new());
        response
            .take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| ())?;
        if data.len() as u64 > LIMIT {
            return Err(());
        }
        Ok(data)
    }
}

fn valid_id(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

#[derive(Deserialize)]
struct Snapshot {
    connections: Option<Vec<Entry>>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    id: String,
    metadata: Metadata,
    chains: Option<Vec<String>>,
    rule: String,
    upload: u64,
    download: u64,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Metadata {
    network: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(rename = "sourceIP")]
    source_ip: String,
    #[serde(rename = "sourcePort")]
    source_port: Value,
    #[serde(rename = "inboundName")]
    inbound_name: String,
    #[serde(rename = "inboundIP")]
    inbound_ip: String,
    #[serde(rename = "inboundPort")]
    inbound_port: Value,
    #[serde(skip)]
    lite_peer: Option<SocketAddr>,
    process: String,
    #[serde(rename = "processPath")]
    process_path: String,
    host: String,
    #[serde(rename = "destinationIP")]
    address: String,
    #[serde(rename = "destinationPort")]
    port: String,
}

fn api_port(value: &Value) -> Option<u16> {
    match value {
        Value::String(n) => n.parse().ok(),
        Value::Number(n) => u16::try_from(n.as_u64()?).ok(),
        _ => None,
    }
}

impl Metadata {
    fn local_peer(&self, mixed: u16) -> Option<SocketAddr> {
        if mixed < 1024 || !self.network.eq_ignore_ascii_case("tcp") {
            return None;
        }
        if let Some(peer) = self.lite_peer {
            return (peer.ip().is_loopback() && peer.port() != 0).then_some(peer);
        }
        // sing-box uses "mixed/local" for our sole local listener. Mihomo
        // also exposes its actual inbound address and port. Never match a
        // TUN packet to a local program on the strength of a source port.
        if !matches!(
            self.kind.as_str(),
            "mixed/local"
                | "Socks5"
                | "Socks4"
                | "HTTP"
                | "HTTPS"
                | "Http"
                | "Https"
                | "HTTP CONNECT"
        ) || !matches!(self.inbound_name.as_str(), "" | "local" | "DEFAULT-MIXED")
            || (!self.inbound_ip.is_empty() && self.inbound_ip != "127.0.0.1")
            || (!self.inbound_port.is_null() && api_port(&self.inbound_port) != Some(mixed))
        {
            return None;
        }
        let ip = self.source_ip.parse::<IpAddr>().ok()?.to_canonical();
        let port = api_port(&self.source_port)?;
        (ip.is_loopback() && port != 0).then_some(SocketAddr::new(ip, port))
    }

    fn application(&self, mixed: u16, clients: &mut Option<Feed>) -> String {
        // Some cores truncate the task name. When both fields are present,
        // use the executable basename and never send the path to the UI.
        for value in [&self.process_path, &self.process] {
            let app = dashboard_feed::app_name(value);
            if app != "—" {
                return app;
            }
        }
        self.local_peer(mixed)
            .and_then(|peer| {
                clients
                    .get_or_insert_with(|| Feed::capture(mixed))
                    .app_for(peer)
            })
            .unwrap_or_default()
    }
}

struct Row {
    id: String,
    wire: String,
    sample: Sample,
}

fn rule_label(rule: &str) -> &str {
    // sing-box embeds the domain, IP or program in its rule description.
    // Only forward a known rule kind, never the matching operand.
    if let Some((kind, _)) = rule.split_once('=') {
        return match kind {
            "domain" | "domain_suffix" | "domain_keyword" | "ip_cidr" | "process_name"
            | "process_path" | "inbound" | "network" | "port" => kind,
            _ => "—",
        };
    }
    if !rule.is_empty()
        && rule.len() <= 32
        && rule.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    {
        rule
    } else {
        "—"
    }
}

fn entries(bytes: &[u8]) -> Result<impl Iterator<Item = Entry>, ()> {
    if bytes.len() as u64 > LIMIT {
        return Err(());
    }
    let snapshot: Snapshot = serde_json::from_slice(bytes).map_err(|_| ())?;
    Ok(snapshot
        .connections
        .into_iter()
        .flatten()
        .filter(|e| valid_id(&e.id)))
}

fn parse(bytes: &[u8], mixed: u16) -> Result<Vec<Row>, ()> {
    Ok(rows_from(entries(bytes)?, mixed))
}

fn outbound(chains: Option<&[String]>) -> &str {
    let chain = chains
        .and_then(|c| c.first())
        .map(String::as_str)
        .unwrap_or_default();
    match chain {
        "relay" | "DIRECT" | "REJECT" | "proxy" | "direct" | "block" | "reject" => chain,
        g if crate::firewall::app_slot(g).is_some() => g,
        g if g.strip_prefix("mimo-group-").is_some_and(|n| {
            n.len() <= 2
                && n.bytes().all(|b| b.is_ascii_digit())
                && n.parse::<u8>().is_ok_and(|i| (1..=16).contains(&i))
        }) =>
        {
            g
        }
        _ => "—",
    }
}

fn rows_from(entries: impl Iterator<Item = Entry>, mixed: u16) -> Vec<Row> {
    let mut clients = None;
    let mut rows = Vec::new();
    for entry in entries.take(100) {
        let meta = entry.metadata;
        let app = meta.application(mixed, &mut clients);
        let network = if meta.network.eq_ignore_ascii_case("tcp") {
            "TCP"
        } else if meta.network.eq_ignore_ascii_case("udp") {
            "UDP"
        } else {
            "—"
        };
        let host = if !meta.host.is_empty()
            && meta.host.len() <= 253
            && meta
                .host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
        {
            meta.host
        } else if let Ok(ip) = meta.address.parse::<std::net::IpAddr>() {
            ip.to_string()
        } else {
            "—".into()
        };
        let port = meta.port.parse::<u16>().unwrap_or_default();
        let rule = rule_label(&entry.rule);
        let exit = outbound(entry.chains.as_deref());
        let app_label = if app.is_empty() { "—" } else { &app };
        let id = entry.id;
        let wire = format!(
            "{host}\t{network} · {port}\t↓ {}   ↑ {}\t-\t{id}\t{app_label}\t{rule} → {exit}\n",
            size(entry.download),
            size(entry.upload)
        );
        // Keep counters at their original precision, separate from the
        // localized inspector text. No raw path, source socket or ID on the map.
        let sample = Sample {
            app,
            rule: if rule == "—" {
                String::new()
            } else {
                rule.to_owned()
            },
            host,
            ip: meta.address.parse().ok(),
            exit: exit.to_owned(),
            up: entry.upload,
            down: entry.download,
        };
        rows.push(Row { id, wire, sample });
    }
    rows.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    rows
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    upload_total: u64,
    download_total: u64,
}

fn parse_totals(data: &[u8]) -> Option<(u64, u64)> {
    // These counters include completed transfers. Ignore individual rows,
    // which are transient and can include private destination information.
    let totals: Totals = serde_json::from_slice(data).ok()?;
    Some((totals.upload_total, totals.download_total))
}

type CounterReply = mpsc::Sender<Option<(u64, u64)>>;

pub(crate) struct TotalsSource(TotalsBackend);
enum TotalsBackend {
    Http(Arc<Source>, u32, Client),
    Pipe(mpsc::SyncSender<CounterReply>),
}

impl TotalsSource {
    pub(crate) fn totals(&mut self) -> Option<(u64, u64)> {
        match &self.0 {
            TotalsBackend::Http(source, pid, client) => {
                let Source::Http(api) = source.as_ref() else {
                    return None;
                };
                parse_totals(&api.read_connections(*pid, client).ok()?)
            }
            TotalsBackend::Pipe(query) => {
                let (tx, rx) = mpsc::channel();
                query.try_send(tx).ok()?;
                rx.recv_timeout(Duration::from_millis(350)).ok()?
            }
        }
    }
}

enum Source {
    Http(Endpoint),
    Lite(lite::Pipe),
}

/// Read-only view of the existing controller. Never request process attribution,
/// expose ID/secret, or build an inspector row for a log-only snapshot.
#[derive(Clone)]
pub(crate) struct AccessSource(Arc<Source>, u32);

pub(crate) struct AccessRow {
    pub id: String,
    pub peer: Option<SocketAddr>,
    pub inbound: &'static str,
    pub host: String,
    pub port: u16,
    pub exit: String,
}

fn access_row(entry: Entry, lite: bool) -> Option<AccessRow> {
    let meta = entry.metadata;
    let host = meta
        .host
        .parse::<IpAddr>()
        .ok()
        .map(|ip| ip.to_string())
        .or_else(|| runtime::domain_name(meta.host.strip_suffix('.').unwrap_or(&meta.host)))
        .or_else(|| meta.address.parse::<IpAddr>().ok().map(|ip| ip.to_string()))?;
    let port = meta.port.parse::<u16>().ok().filter(|&n| n != 0)?;
    let peer = meta
        .lite_peer
        .or_else(|| {
            Some(SocketAddr::new(
                meta.source_ip.parse::<IpAddr>().ok()?.to_canonical(),
                api_port(&meta.source_port)?,
            ))
        })
        .filter(|addr| addr.ip().is_loopback() && addr.port() != 0);
    let inbound = match meta.kind.as_str() {
        "mixed/local" => "mixed",
        "Socks4" | "Socks5" => "socks",
        "HTTP" | "HTTPS" | "Http" | "Https" | "HTTP CONNECT" => "http",
        "Tun" | "TUN" | "tun/mimo-tun" => "tun",
        _ if lite => "local",
        _ => "—",
    };
    Some(AccessRow {
        id: entry.id,
        peer,
        inbound,
        host,
        port,
        exit: outbound(entry.chains.as_deref()).to_owned(),
    })
}

impl AccessSource {
    pub(crate) fn fetch(&self, client: &mut Option<Client>) -> Result<Vec<AccessRow>, ()> {
        match self.0.as_ref() {
            Source::Http(api) => {
                if client.is_none() {
                    *client = Some(
                        Client::builder()
                            .no_proxy()
                            .redirect(Policy::none())
                            .timeout(Duration::from_millis(750))
                            .build()
                            .map_err(|_| ())?,
                    );
                }
                let data = api.read_connections(self.1, client.as_ref().ok_or(())?)?;
                Ok(entries(&data)?
                    .take(512)
                    .filter_map(|e| access_row(e, false))
                    .collect())
            }
            Source::Lite(pipe) => Ok(pipe
                .snapshot()?
                .into_iter()
                .filter_map(|e| access_row(e, true))
                .collect()),
        }
    }
}
impl Source {
    fn fetch(&self, pid: u32, close: Option<&str>) -> Result<Vec<Row>, ()> {
        match self {
            Self::Http(api) => api.fetch(pid, close),
            Self::Lite(pipe) => pipe.fetch(close),
        }
    }

    fn valid(&self, id: &str) -> bool {
        match self {
            Self::Http(_) => valid_id(id),
            Self::Lite(pipe) => pipe.connection_id(id).is_some(),
        }
    }
}

// Dropping a core also drops the receiver. A delayed response can never
// replace a newer core's list, and old IDs are never forwarded to a new core.
pub(crate) struct Tracker {
    api: Arc<Source>,
    pid: u32,
    rows: Vec<Row>,
    poll: Option<Receiver<Result<Vec<Row>, ()>>>,
    next: Instant,
    state: u64,
    map_active: bool,
}
impl Tracker {
    pub(crate) fn access_source(&self) -> AccessSource {
        AccessSource(self.api.clone(), self.pid)
    }

    pub(crate) fn totals_source(&self) -> Option<TotalsSource> {
        let source = Arc::clone(&self.api);
        Some(TotalsSource(match source.as_ref() {
            Source::Http(_) => {
                let client = Client::builder()
                    .no_proxy()
                    .redirect(Policy::none())
                    .timeout(Duration::from_millis(600))
                    .build()
                    .ok()?;
                TotalsBackend::Http(source, self.pid, client)
            }
            Source::Lite(_) => {
                // Inherited pipes can block until child exit. One reader,
                // no queued polls, and a bounded wait for the meter worker.
                let (query, requests) = mpsc::sync_channel::<CounterReply>(0);
                thread::Builder::new()
                    .name("mimo-lite-totals".into())
                    .spawn(move || {
                        let Source::Lite(pipe) = source.as_ref() else {
                            return;
                        };
                        for reply in requests {
                            let Ok(totals) = pipe.totals() else { break };
                            let _ = reply.send(totals);
                        }
                    })
                    .ok()?;
                TotalsBackend::Pipe(query)
            }
        }))
    }

    /// Check the named outbound directly, independently of MATCH or DNS routing.
    /// Only used after the replacement owns the TUN address and controller.
    pub(crate) fn check_outbound(&self, engine: mimo_engine::Engine) -> bool {
        let Source::Http(api) = self.api.as_ref() else {
            return false;
        };
        let tag = match engine {
            mimo_engine::Engine::SingBox => "proxy",
            mimo_engine::Engine::Mihomo => "relay",
            _ => return false,
        };
        let Ok(client) = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(8))
            .build()
        else {
            return false;
        };
        let request = client
            .get(format!("http://127.0.0.1:{}/proxies/{tag}/delay", api.port))
            .query(&[
                ("url", crate::node_health::TARGET),
                ("timeout", "6500"),
                ("expected", "204"),
            ])
            .bearer_auth(api.secret.as_str());
        if !runtime::controller_owned(self.pid, api.port) {
            return false;
        }
        let Ok(response) = request.send() else {
            return false;
        };
        if response.status() != 200 {
            return false;
        }
        let mut data = Vec::new();
        if response.take(4097).read_to_end(&mut data).is_err() || data.len() > 4096 {
            return false;
        }
        serde_json::from_slice::<Value>(&data)
            .ok()
            .and_then(|v| v["delay"].as_u64())
            .is_some_and(|ms| ms <= 6500)
    }

    pub(crate) fn new(api: Endpoint, pid: u32) -> Self {
        Self::with_source(Source::Http(api), pid)
    }
    pub(crate) fn rust_lite(
        input: std::process::ChildStdin,
        output: std::process::ChildStdout,
        pid: u32,
        mixed: u16,
    ) -> Result<Self, String> {
        Ok(Self::with_source(
            Source::Lite(lite::Pipe::new(input, output, mixed)?),
            pid,
        ))
    }
    fn with_source(api: Source, pid: u32) -> Self {
        Self {
            api: Arc::new(api),
            pid,
            rows: vec![],
            poll: None,
            next: Instant::now(),
            state: 1,
            map_active: false,
        }
    }
    fn query(&mut self, close: Option<&str>) -> Result<(), ()> {
        if let Some(id) = close {
            if self.poll.is_some() || !self.api.valid(id) || !self.rows.iter().any(|r| r.id == id) {
                return Err(());
            }
        } else if self.poll.is_some() || self.next > Instant::now() {
            return Ok(());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let api = self.api.clone();
        let pid = self.pid;
        let selected = close.map(str::to_owned);
        thread::Builder::new()
            .name("mimo-connections".into())
            .spawn(move || {
                let _ = tx.send(api.fetch(pid, selected.as_deref()));
            })
            .map_err(|_| ())?;
        self.poll = Some(rx);
        self.next = Instant::now() + Duration::from_secs(2);
        if close.is_some() {
            self.state = 4;
        }
        Ok(())
    }
    pub fn poll(&mut self) {
        let Some(rx) = &self.poll else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) if Instant::now() < self.next => return,
            Ok(Ok(rows)) => {
                self.rows = rows;
                self.state = 2;
            }
            _ => {
                self.rows.clear();
                self.state = 3;
            }
        }
        self.poll = None;
    }
    fn clear(&mut self) {
        self.rows.clear();
        self.poll = None;
        self.state = 1;
        self.map_active = false;
    }

    pub(super) fn map_samples(&mut self) -> Result<Vec<Sample>, ()> {
        if !self.map_active {
            self.clear();
            self.map_active = true;
        }
        self.poll();
        self.query(None)?;
        if self.state == 3 {
            return Err(());
        }
        Ok(self.rows.iter().map(|r| r.sample.clone()).collect())
    }

    pub(super) fn leave_map(&mut self) {
        if self.map_active {
            self.clear();
        }
    }
}

impl Session {
    pub(super) fn connection_state(&self) -> u64 {
        self.core
            .as_ref()
            .and_then(|(core, _)| core.tracker.as_ref())
            .map_or(0, |t| t.state)
    }
    pub(super) fn connection_rows(&self) -> String {
        let Some(tracker) = self.core.as_ref().and_then(|(c, _)| c.tracker.as_ref()) else {
            return String::new();
        };
        tracker.rows.iter().map(|r| r.wire.as_str()).collect()
    }
    pub(super) fn connection_action(&mut self, op: u64, input: &str) -> Result<(), String> {
        let message = self.language.pick(
            "連線已變動或讀取中，請更新後重試。",
            "连接已变动或读取中，请刷新后重试。",
            "Connections changed or are refreshing. Try again.",
        );
        let tracker = self.core.as_mut().and_then(|(c, _)| c.tracker.as_mut());
        if op == 76122 {
            if let Some(t) = tracker {
                t.clear()
            }
            return Ok(());
        }
        let tracker = tracker.ok_or(message)?;
        tracker.leave_map();
        match op {
            76120 => tracker.query(None).map_err(|_| message.to_string()),
            76121 => tracker.query(Some(input)).map_err(|_| message.to_string()),
            _ => Err("未知操作".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mimo_engine::{Engine, Inbound, Plan, Request, Selection};
    use serde_json::json;
    #[test]
    fn totals_ignore_active_rows_and_reject_missing_or_invalid_fields() {
        assert_eq!(
            parse_totals(
                br#"{"downloadTotal":700,"connections":[{"upload":75}],"uploadTotal":111}"#
            ),
            Some((111, 700))
        );
        assert_eq!(
            parse_totals(br#"{"uploadTotal":0,"downloadTotal":0}"#),
            Some((0, 0))
        );
        for data in [
            r#"{"connections":[]}"#,
            r#"{"downloadTotal":1}"#,
            r#"{"uploadTotal":-1,"downloadTotal":5}"#,
            r#"{"uploadTotal":5,"downloadTotal":null}"#,
        ] {
            assert!(parse_totals(data.as_bytes()).is_none());
        }
    }
    const ID: &str = "00000000-0000-4000-a000-000000000001";

    #[test]
    fn access_snapshots_drop_unsafe_targets_and_unrecognized_labels() {
        let item = |host: &str| -> Entry {
            serde_json::from_value(json!({
                "id": ID,
                "metadata": {
                    "type": "private\tinbound", "host": host, "destinationPort":"443",
                    "sourceIP":"192.0.2.42", "sourcePort":"1234",
                    "processPath":"/private/application"
                },
                "chains":["private\toutbound"], "rule":"domain=private"
            }))
            .unwrap()
        };
        for host in [
            "bad@host.test",
            "a.test/path",
            "a.test?key=private",
            "a.test\tsecret",
            "https://a.test",
        ] {
            assert!(access_row(item(host), false).is_none());
        }
        let row = access_row(item("EXAMPLE.test."), false).unwrap();
        assert_eq!(row.host, "example.test");
        assert_eq!(row.inbound, "—");
        assert_eq!(row.exit, "—");
        assert_eq!(row.peer, None);
        let mut hidden = item("https://private");
        hidden.metadata.address = "2001:db8::1".into();
        assert_eq!(access_row(hidden, false).unwrap().host, "2001:db8::1");
    }

    fn endpoint() -> Endpoint {
        let mut cfg = json!({"allow-lan":false,"bind-address":"127.0.0.1","mixed-port":51002});
        let endpoint = Endpoint::configure(&mut cfg, 51002).unwrap();
        assert_eq!(
            cfg["external-controller"],
            format!("127.0.0.1:{}", endpoint.port)
        );
        assert!(cfg["secret"].as_str().unwrap().len() >= 40);
        endpoint
    }
    fn direct_plan(engine: Engine, mixed: u16) -> Plan {
        Request {
            node: None,
            mode: 2,
            rules: "",
            inbound: Inbound::Mixed(mixed),
            selection: Selection(Some(engine)),
            available: engine.mask(),
            xray_stats: false,
        }
        .plan()
        .unwrap()
    }

    #[test]
    fn sing_api_preserves_tun_and_issues_a_fresh_loopback_secret() {
        let mut plan = direct_plan(Engine::SingBox, 10818);
        let first = Endpoint::configure_sing(&mut plan.config.clone(), 10818).unwrap();
        crate::desktop_tun::configure(&mut plan).unwrap();
        plan.config["experimental"]["cache_file"]["enabled"] = false.into();
        let before = plan.config.clone();
        let second = Endpoint::configure_sing(&mut plan.config, 10818).unwrap();
        let api = plan.config["experimental"]
            .as_object_mut()
            .unwrap()
            .remove("clash_api")
            .unwrap();
        assert_eq!(before, plan.config);
        assert_eq!(
            api["external_controller"],
            format!("127.0.0.1:{}", second.port)
        );
        assert_ne!(second.port, 10818);
        assert!(second.secret.len() >= 40);
        assert!(api["secret"] == second.secret.as_str());
        assert!(first.secret.as_str() != second.secret.as_str());
    }

    #[test]
    fn sing_api_rejects_ambiguous_inbounds_and_existing_control_settings() {
        let mut plan = direct_plan(Engine::SingBox, 10818);
        crate::desktop_tun::configure(&mut plan).unwrap();
        for (path, value) in [
            ("/inbounds/0/listen", json!("0.0.0.0")),
            ("/inbounds/0/listen_port", json!(10819)),
            ("/inbounds/0/type", json!("http")),
            ("/inbounds/0/tag", json!("other")),
            ("/inbounds/1/type", json!("mixed")),
            ("/inbounds/1/strict_route", json!(false)),
            ("/inbounds", json!([])),
            ("/inbounds", json!([{}, {}, {}])),
            ("/experimental", json!([])),
            ("/experimental", json!({"clash_api":{}})),
            ("/experimental", json!({"clash_api":{"secret":"set"}})),
        ] {
            let mut cfg = plan.config.clone();
            cfg["experimental"] = json!({});
            *cfg.pointer_mut(path).unwrap() = value;
            let original = cfg.clone();
            assert!(Endpoint::configure_sing(&mut cfg, 10818).is_err(), "{path}");
            assert_eq!(cfg, original);
        }
    }

    #[test]
    fn only_the_mixed_inbound_can_trigger_local_tcp_lookup() {
        let mut meta = json!({
            "network":"tcp","sourceIP":"127.0.0.1","sourcePort":"40001",
            "type":"Socks5","inboundName":"DEFAULT-MIXED",
            "inboundIP":"127.0.0.1","inboundPort":"10818"
        });
        let peer = |data: &Value| {
            serde_json::from_value::<Metadata>(data.clone())
                .unwrap()
                .local_peer(10818)
        };
        assert_eq!(peer(&meta), "127.0.0.1:40001".parse().ok());
        for (field, value) in [
            ("network", json!("udp")),
            ("sourceIP", json!("192.0.2.1")),
            ("sourcePort", json!("65536")),
            ("sourcePort", json!(0)),
            ("type", json!("tun/mimo-tun")),
            ("type", json!("Tun")),
            ("inboundName", json!("mimo-tun")),
            ("inboundIP", json!("192.0.2.1")),
            ("inboundPort", json!(10819)),
        ] {
            let mut invalid = meta.clone();
            invalid[field] = value;
            assert!(peer(&invalid).is_none(), "{field}");
        }
        meta = json!({"network":"TCP","sourceIP":"::ffff:127.0.0.1","sourcePort":40001,"type":"mixed/local"});
        assert_eq!(peer(&meta), "127.0.0.1:40001".parse().ok());
    }

    #[test]
    fn process_names_are_sanitized_before_the_inspector_and_map() {
        let snapshot = json!({"connections":[{"id":ID,"metadata":{
            "host":"example.test","type":"tun/mimo-tun","network":"udp",
            "process":"/private/hidden/Browser\t\u{202e}App"
        },"chains":["direct"],"rule":"process_name=secret.exe => private"}]});
        let rows = parse(&serde_json::to_vec(&snapshot).unwrap(), 10818).unwrap();
        assert_eq!(rows[0].sample.app, "BrowserApp…");
        assert_eq!(rows[0].sample.rule, "process_name");
        assert_eq!(rows[0].wire.split('\t').count(), 7);
        assert!(!rows[0].wire.contains("private") && !rows[0].wire.contains("secret"));
    }

    #[test]
    fn executable_basename_wins_over_a_truncated_task_name() {
        let full = format!("{} Helper.exe", "Browser".repeat(6));
        let path_meta = Metadata {
            process: "BrowserBrowserB".into(),
            process_path: format!(r"C:\private\{full}"),
            ..Default::default()
        };
        let long_meta = Metadata {
            process: "A".repeat(61),
            ..Default::default()
        };
        for (metadata, expected) in [
            (path_meta, full),
            (long_meta, format!("{}…", "A".repeat(59))),
        ] {
            let rows = rows_from(
                std::iter::once(Entry {
                    metadata,
                    ..Default::default()
                }),
                0,
            );
            assert_eq!(rows[0].sample.app, expected);
            assert!(rows[0].wire.contains(&expected));
            assert!(!rows[0].wire.contains("private"));
        }
    }

    #[test]
    fn sing_snapshot_retains_route_kind_and_discards_rule_contents() {
        for tag in [
            "proxy",
            "direct",
            "mimo-group-2",
            "mimo-app-1",
            "mimo-app-64",
        ] {
            let data = json!({"connections":[{
                "id": ID, "metadata":{
                    "network":"tcp","host":"sub.route.test","destinationPort":"443",
                    "processPath":"C:\\private\\app.exe"
                },
                "rule":"domain_suffix=hidden.test => route(private)",
                "chains":[tag], "upload":4, "download":5
            }]});
            let rows = parse(&serde_json::to_vec(&data).unwrap(), 0).unwrap();
            assert_eq!(rows[0].sample.exit, tag);
            assert_eq!(rows[0].sample.host, "sub.route.test");
            assert_eq!(rows[0].sample.app, "app.exe");
            assert_eq!(rows[0].sample.rule, "domain_suffix");
            assert_eq!((rows[0].sample.up, rows[0].sample.down), (4, 5));
            assert!(rows[0].wire.contains("app.exe\tdomain_suffix → "));
            assert!(!rows[0].wire.contains("private") && !rows[0].wire.contains("hidden"));
        }
        assert_eq!(rule_label("private=value"), "—");
        assert_eq!(rule_label("final"), "final");
    }

    #[test]
    fn invalid_application_tags_do_not_reach_map_or_inspector() {
        for tag in [
            "mimo-app-0",
            "mimo-app-01",
            "mimo-app-65",
            "mimo-app-private",
        ] {
            let rows = rows_from(
                std::iter::once(Entry {
                    chains: Some(vec![tag.into()]),
                    ..Default::default()
                }),
                0,
            );
            assert_eq!(rows[0].sample.exit, "—");
            assert!(!rows[0].wire.contains("mimo-app-"));
        }
    }

    #[test]
    #[ignore = "requires the verified MIMOTRIP_MIHOMO binary, uses loopback only"]
    fn real_mihomo_closes_only_selected_connection() {
        closes_only_selected_connection(Engine::Mihomo, "MIMOTRIP_MIHOMO");
    }

    #[test]
    #[ignore = "requires the verified MIMOTRIP_SING_BOX binary, uses loopback only"]
    fn real_sing_box_closes_only_selected_connection() {
        closes_only_selected_connection(Engine::SingBox, "MIMOTRIP_SING_BOX");
    }

    fn closes_only_selected_connection(engine: Engine, variable: &str) {
        use std::{io::Write, net::TcpStream, path::Path};
        let exe = std::env::var_os(variable).unwrap();
        crate::desktop_tun::trusted(engine, Path::new(&exe)).unwrap();
        let local = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mixed = local.local_addr().unwrap().port();
        let mut plan = direct_plan(engine, mixed);
        drop(local);
        let mut core =
            runtime::start_tracked(engine, Path::new(&exe), &mut plan.config, mixed).unwrap();
        let (controller, direct) = match engine {
            Engine::Mihomo => (&plan.config["external-controller"], "DIRECT"),
            Engine::SingBox => (
                &plan.config["experimental"]["clash_api"]["external_controller"],
                "direct",
            ),
            _ => unreachable!(),
        };
        let endpoint = format!("http://{}/connections", controller.as_str().unwrap());
        let tracker = core.tracker.as_mut().unwrap();
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap();
        let unauth = client.get(&endpoint).send().unwrap();
        assert_eq!(unauth.status(), 401);
        let open = || {
            let sock = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let port = sock.local_addr().unwrap().port();
            let mut c = TcpStream::connect((Ipv4Addr::LOCALHOST, mixed)).unwrap();
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            c.write_all(&[5, 1, 0]).unwrap();
            let mut buf = [0; 2];
            c.read_exact(&mut buf).unwrap();
            assert_eq!(buf, [5, 0]);
            let [p, q] = port.to_be_bytes();
            c.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, p, q]).unwrap();
            let mut ack = [0; 10];
            c.read_exact(&mut ack).unwrap();
            assert_eq!(ack[1], 0);
            c.write_all(b"ping").unwrap();
            sock.set_nonblocking(true).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            let mut peer = loop {
                if let Ok((stream, _)) = sock.accept() {
                    break stream;
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(15));
            };
            peer.set_nonblocking(false).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let mut data = [0; 4];
            peer.read_exact(&mut data).unwrap();
            assert_eq!(&data, b"ping");
            (port, c, peer)
        };
        let (port, mut first, _peer) = open();
        let (_, mut second, mut untouched) = open();
        tracker.rows = tracker.api.fetch(tracker.pid, None).unwrap();
        let id = tracker
            .rows
            .iter()
            .find(|r| r.wire.contains(&format!("TCP · {port}")))
            .unwrap()
            .id
            .clone();
        assert_eq!(tracker.rows.len(), 2);
        assert!(
            tracker
                .rows
                .iter()
                .all(|row| !row.sample.app.is_empty() && row.wire.contains(&row.sample.app))
        );
        let unauth = client.delete(format!("{endpoint}/{id}")).send().unwrap();
        assert_eq!(unauth.status(), 401);
        assert_eq!(tracker.api.fetch(tracker.pid, None).unwrap().len(), 2);
        tracker.query(Some(&id)).unwrap();
        let until = Instant::now() + Duration::from_secs(4);
        while tracker.poll.is_some() {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(30));
            tracker.poll();
        }
        assert_eq!(tracker.state, 2);
        match first.read(&mut [0]) {
            Ok(0) => (),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            result => panic!("first connection was not closed: {result:?}"),
        }
        second.write_all(b"live").unwrap();
        let mut data = [0; 4];
        untouched.read_exact(&mut data).unwrap();
        assert_eq!(&data, b"live");
        let rows = tracker.api.fetch(tracker.pid, None).unwrap();
        assert_eq!(rows.len(), 1);
        assert_ne!(rows[0].id, id);
        assert_eq!(rows[0].sample.ip, Some(Ipv4Addr::LOCALHOST.into()));
        assert_eq!(rows[0].sample.exit, direct);
        if engine == Engine::SingBox {
            assert_eq!(rows[0].sample.up, 8);
        }
    }

    #[test]
    fn map_keeps_accurate_counters_and_drops_late_controller_replies() {
        let site = json!({
            "id": ID,
            "metadata": {
                "host":"example.test",
                "destinationIP":"2001:db8::1",
                "destinationPort":"443",
                "process":"private.exe"
            },
            "chains":["mimo-group-12", "private-chain"],
            "download":194358,
            "upload":31571
        });
        let data = serde_json::to_vec(&json!({"connections":[site]})).unwrap();
        let mut tracker = Tracker::new(endpoint(), std::process::id());
        // Prevent real API calls; feed this controller only synthetic responses.
        tracker.next = Instant::now() + Duration::from_secs(60);
        tracker.rows = parse(&data, 0).unwrap();
        tracker.leave_map();
        assert_eq!(tracker.rows.len(), 1);
        assert!(tracker.map_samples().unwrap().is_empty());
        let (tx, rx) = mpsc::sync_channel(1);
        tracker.poll = Some(rx);
        tx.send(parse(&data, 0)).unwrap();
        let rows = tracker.map_samples().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].host, "example.test");
        assert_eq!(rows[0].ip, "2001:db8::1".parse().ok());
        assert_eq!(rows[0].exit, "mimo-group-12");
        assert_eq!((rows[0].up, rows[0].down), (31571, 194358));
        let (tx, rx) = mpsc::sync_channel(1);
        tracker.poll = Some(rx);
        tx.send(Err(())).unwrap();
        assert!(tracker.map_samples().is_err());
        assert!(tracker.rows.is_empty());
        let (tx, rx) = mpsc::sync_channel(1);
        tracker.poll = Some(rx);
        tracker.leave_map();
        assert!(tx.send(parse(&data, 0)).is_err());
        assert!(tracker.map_samples().unwrap().is_empty());
    }

    #[test]
    fn only_current_rows_with_valid_ids_can_be_closed() {
        let mut tracker = Tracker::new(endpoint(), std::process::id());
        let Source::Http(api) = tracker.api.as_ref() else {
            unreachable!()
        };
        assert_ne!(api.secret.as_str(), endpoint().secret.as_str());
        let data = json!({"connections":[{"id":ID,"metadata":{"network":"tcp","destinationPort":"443","host":"one.test","inboundUser":"usersecret","process":"c:/private/app.exe"},"chains":["relay"],"download":123,"upload":10,"rule":"Domain","rulePayload":"secret.example","providerChains":["private"]}]});
        let rows = parse(&serde_json::to_vec(&data).unwrap(), 0).unwrap();
        assert!(
            rows[0].wire.contains("app.exe")
                && rows[0].wire.contains("123 B")
                && !rows[0].wire.contains("private")
                && !rows[0].wire.contains("secret")
        );
        for id in ["", "../", "?", "/", "all", ID] {
            assert!(tracker.query(Some(id)).is_err());
        }
        tracker.rows = rows;
        for id in [
            "..",
            "/",
            "a/../a",
            concat!("12345678-", "0000-4000-0000-000000000000"),
        ] {
            assert!(tracker.query(Some(id)).is_err())
        }
        assert!(parse(&vec![b' '; LIMIT as usize + 1], 0).is_err());
        tracker.clear();
        assert!(tracker.query(Some(ID)).is_err());
    }
}
