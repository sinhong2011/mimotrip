//! Opt-in, per-core, memory-only access history. UTC is recorded on receipt.
//! Xray streams accepted requests. The other controllers expose snapshots, so
//! only first sight of each connection can be recorded, not its exact start.
use super::{Accepted, Core};
use crate::dns_connections::{AccessRow, AccessSource};
use std::{
    collections::{HashSet, VecDeque},
    net::SocketAddr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const LIMIT: usize = 512;

#[derive(Default)]
pub(super) struct Buffer {
    // Odd epochs enable logging. Invalidate in-flight reads on clear or stop.
    epoch: AtomicU64,
    rows: Mutex<VecDeque<Zeroizing<String>>>,
}

fn format_row(
    peer: Option<SocketAddr>,
    inbound: &str,
    host: &str,
    port: u16,
    exit: &str,
) -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = elapsed.as_secs();
    let source = peer
        .map(|addr| addr.to_string())
        .unwrap_or_else(|| "—".into());
    let (left, right) = if host.contains(':') {
        ("[", "]")
    } else {
        ("", "")
    };
    format!(
        "{:02}:{:02}:{:02}.{:03}\t{source}\t{inbound}\t{left}{host}{right}:{port}\t{exit}",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60,
        elapsed.subsec_millis()
    )
}

impl Buffer {
    pub(super) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::Acquire)
    }

    fn enabled(&self) -> bool {
        self.epoch() & 1 != 0
    }

    fn reset(&self, enabled: bool) {
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        let increment = if enabled == self.enabled() { 2 } else { 1 };
        self.epoch.fetch_add(increment, Ordering::Release);
        *rows = VecDeque::new();
    }

    fn push(&self, epoch: u64, row: String) {
        let row = Zeroizing::new(row);
        let mut rows = self.rows.lock().unwrap_or_else(|e| e.into_inner());
        if epoch & 1 == 0 || epoch != self.epoch() {
            return;
        }
        if rows.len() >= LIMIT {
            rows.pop_front();
        }
        rows.push_back(row);
    }

    pub(super) fn accept(&self, epoch: u64, request: &Accepted) {
        if epoch & 1 == 0 {
            return;
        }
        // The desktop "local" SOCKS listener also handles HTTP requests.
        let inbound = if request.transport == "HTTP" {
            "http"
        } else {
            "socks"
        };
        self.push(
            epoch,
            format_row(
                Some(request.peer),
                inbound,
                &request.host,
                request.log_port,
                &request.outbound,
            ),
        );
    }

    fn snapshot(&self, epoch: u64, entries: Vec<AccessRow>, seen: &mut HashSet<String>) {
        let mut current = HashSet::with_capacity(entries.len());
        for row in entries {
            let new = !seen.contains(&row.id);
            if current.insert(row.id) && new {
                self.push(
                    epoch,
                    format_row(row.peer, row.inbound, &row.host, row.port, &row.exit),
                );
            }
        }
        *seen = current;
    }

    fn rows(&self) -> Vec<String> {
        self.rows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|line| line.to_string())
            .collect()
    }
}

pub(super) struct Capture {
    pub(super) buffer: Arc<Buffer>,
    source: Option<AccessSource>,
    worker: OnceLock<Option<SyncSender<()>>>,
}

impl Capture {
    pub(super) fn new(source: Option<AccessSource>) -> Self {
        Self {
            buffer: Arc::default(),
            source,
            worker: OnceLock::new(),
        }
    }

    fn set(&self, enabled: bool) -> bool {
        if enabled == self.buffer.enabled() {
            return true;
        }
        let worker = if let Some(source) = &self.source {
            let Some(tx) = self.worker.get_or_init(|| self.spawn(source.clone())) else {
                return false;
            };
            Some(tx)
        } else {
            None
        };
        self.buffer.reset(enabled);
        if let Some(tx) = worker
            && let Err(mpsc::TrySendError::Disconnected(_)) = tx.try_send(())
        {
            self.buffer.reset(false);
            return false;
        }
        true
    }

    fn spawn(&self, source: AccessSource) -> Option<SyncSender<()>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let buffer = Arc::downgrade(&self.buffer);
        // A pipe may block until child exit. One worker per core, no queued
        // queries or joins from the UI, and no locks held over any I/O.
        thread::Builder::new()
            .name("mimo-access".into())
            .spawn(move || {
                let mut seen = HashSet::new();
                let mut client = None;
                if rx.recv().is_err() {
                    return;
                }
                while let Some(log) = buffer.upgrade() {
                    let epoch = log.epoch();
                    drop(log);
                    if epoch & 1 == 0 {
                        seen.clear();
                        client = None;
                        if rx.recv().is_err() {
                            break;
                        }
                        continue;
                    }
                    if let Ok(rows) = source.fetch(&mut client)
                        && let Some(log) = buffer.upgrade()
                    {
                        log.snapshot(epoch, rows, &mut seen);
                    }
                    if matches!(
                        rx.recv_timeout(Duration::from_millis(750)),
                        Err(RecvTimeoutError::Disconnected)
                    ) {
                        break;
                    }
                }
            })
            .ok()?;
        Some(tx)
    }
}

impl Core {
    pub(crate) fn access_log_available(&self) -> bool {
        self.access.is_some()
    }

    pub(crate) fn access_log_enabled(&self) -> bool {
        self.access.as_ref().is_some_and(|log| log.buffer.enabled())
    }

    /// Disabling capture also erases its rows. This never alters observation.
    pub(crate) fn set_access_log(&self, enabled: bool) -> bool {
        self.access.as_ref().is_some_and(|log| log.set(enabled))
    }

    /// Oldest first. UTC time, loopback peer, inbound, endpoint, outbound.
    pub(crate) fn access_log(&self) -> Vec<String> {
        self.access
            .as_ref()
            .map(|log| log.buffer.rows())
            .unwrap_or_default()
    }

    pub(crate) fn clear_access_log(&self) {
        if let Some(log) = &self.access {
            log.buffer.reset(log.buffer.enabled());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{self, read_access};
    use mimo_engine::{Engine, bench};
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener, TcpStream},
        path::Path,
        time::Instant,
    };

    #[test]
    fn xray_log_is_explicit_bounded_and_never_retains_raw_fields() {
        let capture = Capture::new(None);
        let log = &capture.buffer;
        let feed = |data: &str| read_access(data.as_bytes(), None, log);
        let prefix = "2026/01/01 01:02:03.000000 from tcp:127.0.0.1:42000 accepted ";
        let http = format!(
            "{prefix}https://EXAMPLE.test/private?token=secret [local >> proxy] email: private\n"
        );
        feed(&http);
        assert!(log.rows().is_empty());
        assert!(capture.set(true));
        feed(&http);
        feed(&format!("{prefix}udp:[::1]:53 [local -> direct]\r\n"));
        feed(&format!("{prefix}tcp:host.test:443 [local -> secret]\n"));
        for dirty in [
            "http://secret@target.test/",
            "tcp:host.test:443?secret",
            "udp:target.test:0",
        ] {
            feed(&format!("{prefix}{dirty} [local -> proxy]\n"));
        }
        feed("2026/01/01 01:02:03.000000 DNS:private got answer: secret.test -> [::1]\n");
        feed(&format!("{}{http}", "x".repeat(8192)));
        let rows = log.rows();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].ends_with("\t127.0.0.1:42000\thttp\texample.test:443\tproxy"));
        assert!(rows[1].ends_with("\t127.0.0.1:42000\tsocks\t[::1]:53\tdirect"));
        assert!(rows[2].ends_with("\thost.test:443\t—"));
        assert!(
            rows.iter()
                .all(|s| s.split('\t').count() == 5 && s.as_bytes()[12] == b'\t')
        );
        assert!(!rows.join("").contains("secret"));
        for i in 0..=LIMIT {
            feed(&format!("{prefix}tcp:n{i}.test:80 [local -> direct]\n"));
        }
        let rows = log.rows();
        assert_eq!(rows.len(), LIMIT);
        assert!(rows[0].contains("n1.test:80"));
        assert!(rows.last().unwrap().contains("n512.test:80"));
        let prior = log.epoch();
        log.reset(true);
        log.push(prior, "stale".into());
        assert!(log.rows().is_empty());
        feed(&http);
        assert_eq!(log.rows().len(), 1);
        assert!(capture.set(false));
        feed(&http);
        assert!(log.rows().is_empty());
    }

    #[test]
    fn snapshots_do_not_repeat_live_rows_after_clear() {
        let capture = Capture::new(None);
        let log = &capture.buffer;
        let mut seen = HashSet::new();
        let sample = |id: &str| AccessRow {
            id: id.into(),
            host: "example.test".into(),
            peer: None,
            inbound: "local",
            port: 443,
            exit: "direct".into(),
        };
        capture.set(true);
        log.snapshot(log.epoch(), vec![sample("a"), sample("a")], &mut seen);
        log.snapshot(log.epoch(), vec![sample("a"), sample("b")], &mut seen);
        assert_eq!(log.rows().len(), 2);
        log.reset(true);
        log.snapshot(log.epoch(), vec![sample("b")], &mut seen);
        assert!(log.rows().is_empty());
        log.snapshot(log.epoch(), vec![sample("c")], &mut seen);
        assert_eq!(log.rows().len(), 1);
    }

    #[test]
    #[ignore = "requires four trusted MIMOTRIP_* core paths, TCP loopback only"]
    fn access_log_across_engines_without_restart_or_inspection() {
        for (engine, variable) in [
            (Engine::Xray, "MIMOTRIP_XRAY"),
            (Engine::SingBox, "MIMOTRIP_SING_BOX"),
            (Engine::Mihomo, "MIMOTRIP_MIHOMO"),
            (Engine::RustLite, "MIMOTRIP_XRAY_RUST"),
        ] {
            let exe = std::env::var_os(variable).expect(variable);
            let (port, mut plan) = bench::prepare(engine).unwrap();
            if engine == Engine::Xray {
                runtime::prepare_access_log(&mut plan.config);
            }
            let mut core =
                runtime::start_tracked(engine, Path::new(&exe), &mut plan.config, port).unwrap();
            core.tracker = None;
            let pid = core.id();
            assert!(core.access_log_available());
            assert!(!core.access_log_enabled());
            assert!(core.set_access_log(true));
            let target = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            let dest = target.local_addr().unwrap();
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            client.write_all(&[5, 1, 0]).unwrap();
            let mut reply = [0; 10];
            client.read_exact(&mut reply[..2]).unwrap();
            assert_eq!(reply[..2], [5, 0]);
            let [a, b] = dest.port().to_be_bytes();
            client.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, a, b]).unwrap();
            client.read_exact(&mut reply).unwrap();
            assert_eq!(reply[..2], [5, 0]);
            client.write_all(b"ping").unwrap();
            let deadline = Instant::now() + Duration::from_secs(4);
            while core.access_log().is_empty() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(25));
            }
            let lines = core.access_log();
            println!("{engine:?} {lines:?}");
            assert_eq!(lines.len(), 1, "{engine:?}");
            let fields = lines[0].split('\t').collect::<Vec<_>>();
            assert_eq!(fields.len(), 5);
            assert_eq!(fields[1], client.local_addr().unwrap().to_string());
            assert_ne!(fields[2], "—");
            assert_eq!(fields[3], dest.to_string());
            assert_eq!(fields[4].to_ascii_lowercase(), "direct");
            assert!(core.destinations().is_empty() && core.dns_rows().is_empty());
            assert!(core.recent_requests().is_empty() && core.atlas_requests().is_none());
            core.clear_access_log();
            assert!(core.access_log().is_empty());
            assert!(core.set_access_log(false));
            assert!(!core.access_log_enabled());
            assert!(core.running() && core.id() == pid);
        }
    }
}
