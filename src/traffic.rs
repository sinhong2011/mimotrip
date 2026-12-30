//! Sample cumulative engine counters independently of the renderer. Xray's
//! expvars endpoint also exposes pprof on the same loopback-only port.
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const PERIOD: Duration = Duration::from_secs(1);
const STALE: Duration = Duration::from_secs(4);

pub fn configure(config: &mut Value) -> Result<u16, String> {
    let inbounds = config["inbounds"].as_array().ok_or("缺少本機代理設定")?;
    if !inbounds.iter().any(|i| i["tag"] == "local") {
        return Err("缺少本機代理入站標籤".into());
    }
    let reserve = || TcpListener::bind((LOCAL, 0)).map_err(|_| "無法分配本機統計埠");
    let mut listener = reserve()?;
    let port = loop {
        let p = listener
            .local_addr()
            .map_err(|_| "無法取得本機統計埠")?
            .port();
        if !inbounds.iter().any(|i| i["port"] == p) {
            break p;
        }
        listener = reserve()?;
    };
    let policy = &mut config["policy"];
    if (!policy.is_null() && !policy.is_object())
        || (!policy["system"].is_null() && !policy["system"].is_object())
    {
        return Err("核心統計政策格式有誤".into());
    }
    policy["system"]["statsInboundUplink"] = true.into();
    policy["system"]["statsInboundDownlink"] = true.into();
    config["stats"] = json!({});
    config["metrics"] = json!({"listen":format!("{LOCAL}:{port}")});
    Ok(port)
}

/// Session totals in bytes. Rates and peaks in bytes/second, oldest sample first.
#[derive(Clone, Copy, Default)]
pub struct Snapshot {
    #[cfg(windows)]
    pub sampled: Option<Instant>,
    last_success: Option<Instant>,
    missed: u8,
    previous: (u64, u64),
    pub up: u64,
    pub down: u64,
    pub up_rate: u64,
    pub down_rate: u64,
    pub peak_up: u64,
    pub peak_down: u64,
    pub intensity: [[u64; 32]; 5],
    pub up_history: [u64; 32],
    pub down_history: [u64; 32],
}

impl Snapshot {
    /// UI protocol: waiting for first poll, valid (including idle), unavailable.
    /// Allow one retry before discarding a recent, known-good sample.
    pub fn status(&self) -> u64 {
        if self.missed >= 2 || self.last_success.is_some_and(|at| at.elapsed() >= STALE) {
            2
        } else {
            self.last_success.is_some() as u64
        }
    }

    fn sample(&mut self, totals: Option<(u64, u64)>, elapsed: Duration) {
        #[cfg(windows)]
        {
            self.sampled = totals.map(|_| Instant::now());
        }
        let Some((up, down)) = totals else {
            self.missed = self.missed.saturating_add(1);
            return;
        };
        self.last_success = Some(Instant::now());
        // If a controller reset either counter, count only its new bytes.
        // Keep session totals monotonic so daily usage never double-counts.
        let du = up.checked_sub(self.previous.0).unwrap_or(up);
        let dd = down.checked_sub(self.previous.1).unwrap_or(down);
        self.previous = (up, down);
        let rate = |n: u64| (n as f64 / elapsed.as_secs_f64().max(0.001)).round() as u64;
        self.up_rate = rate(du);
        self.down_rate = rate(dd);
        self.up = self.up.saturating_add(du);
        self.down = self.down.saturating_add(dd);
        self.peak_up = self.peak_up.max(self.up_rate);
        self.peak_down = self.peak_down.max(self.down_rate);
        // Leave gaps for missed polls when the source recovers. Never shift
        // a flat zero series into the charts while the source is unavailable.
        let slots = usize::from(std::mem::take(&mut self.missed)) + 1;
        let append = |history: &mut [u64], value| {
            let n = history.len();
            let keep = n.saturating_sub(slots);
            history.copy_within(n - keep.., 0);
            history[keep..n - 1].fill(0);
            history[n - 1] = value;
        };
        append(self.up_history.as_mut_slice(), self.up_rate);
        append(self.down_history.as_mut_slice(), self.down_rate);
        append(
            self.intensity.as_flattened_mut(),
            self.up_rate.saturating_add(self.down_rate),
        );
    }
}

pub struct Meter {
    data: Arc<Mutex<Snapshot>>,
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Meter {
    pub fn start(port: u16) -> Option<Self> {
        let mut buf = Vec::with_capacity(8192);
        Self::spawn(move || poll(port, &mut buf))
    }

    pub fn from_source(mut source: crate::dns_connections::TotalsSource) -> Option<Self> {
        Self::spawn(move || source.totals())
    }

    fn spawn(mut read: impl FnMut() -> Option<(u64, u64)> + Send + 'static) -> Option<Self> {
        let data = Arc::new(Mutex::new(Snapshot::default()));
        let shared = Arc::clone(&data);
        let (stop, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("mimo-traffic".into())
            .spawn(move || {
                let mut last = Instant::now();
                let mut wait = PERIOD;
                while let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(wait) {
                    let started = Instant::now();
                    let totals = read();
                    let now = Instant::now();
                    wait = PERIOD.saturating_sub(now - started);
                    let Ok(mut snapshot) = shared.lock() else {
                        break;
                    };
                    snapshot.sample(totals, now - last);
                    // After a missed poll, average over the whole gap.
                    if totals.is_some() {
                        last = now;
                    }
                }
            })
            .ok()?;
        Some(Self {
            data,
            stop,
            worker: Some(worker),
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.data.lock().map(|s| *s).unwrap_or_default()
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn poll(port: u16, buf: &mut Vec<u8>) -> Option<(u64, u64)> {
    // A direct HTTP/1.0 socket avoids proxy discovery, redirects and chunked bodies.
    let timeout = Duration::from_millis(600);
    let deadline = Instant::now() + timeout;
    let mut socket = TcpStream::connect_timeout(&SocketAddr::from((LOCAL, port)), timeout).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    write!(
        socket,
        "GET /debug/vars HTTP/1.0\r\nHost: {LOCAL}:{port}\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    buf.clear();
    let mut chunk = [0; 4096];
    loop {
        socket
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let n = socket.read(&mut chunk).ok()?;
        if n == 0 {
            break;
        }
        if buf.len() + n > 256 * 1024 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    decode(buf)
}

fn decode(response: &[u8]) -> Option<(u64, u64)> {
    // Ignore Go's memstats, cmdline and counters for all other inbounds.
    #[derive(Deserialize)]
    struct Vars {
        stats: Stats,
    }
    #[derive(Deserialize)]
    struct Stats {
        inbound: Inbound,
    }
    #[derive(Deserialize)]
    struct Inbound {
        local: Counters,
    }
    #[derive(Deserialize)]
    struct Counters {
        uplink: u64,
        downlink: u64,
    }
    if !response.starts_with(b"HTTP/1.0 200 ") && !response.starts_with(b"HTTP/1.1 200 ") {
        return None;
    }
    let start = response.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let local = serde_json::from_slice::<Vars>(&response[start..])
        .ok()?
        .stats
        .inbound
        .local;
    Some((local.uplink, local.downlink))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_local_inbound_on_success() {
        let body = r#"{"stats":{"inbound":{"local":{"uplink":7,"downlink":33},"other":{"uplink":92,"downlink":21}}}}"#;
        assert_eq!(
            decode(format!("HTTP/1.0 200 OK\r\n\r\n{body}").as_bytes()),
            Some((7, 33))
        );
        assert_eq!(
            decode(format!("HTTP/1.0 302 Found\r\n\r\n{body}").as_bytes()),
            None
        );
        assert_eq!(decode(b"HTTP/1.1 200 OK\r\n\r\n{}"), None);
    }

    #[test]
    fn distinguishes_startup_failure_idle_and_stale() {
        let mut s = Snapshot::default();
        assert_eq!(s.status(), 0);
        s.sample(None, PERIOD);
        assert_eq!(s.status(), 0);
        s.sample(None, PERIOD * 2);
        assert_eq!(s.status(), 2);
        let idle = decode(
            b"HTTP/1.0 200 OK\r\n\r\n{\"stats\":{\"inbound\":{\"local\":{\"uplink\":0,\"downlink\":0}}}}",
        );
        s.sample(idle, PERIOD * 3);
        assert_eq!(s.status(), 1);
        assert_eq!((s.up_rate, s.down_rate), (0, 0));
        s.last_success = Some(Instant::now() - STALE);
        assert_eq!(s.status(), 2);
    }

    #[test]
    fn failed_reads_preserve_totals_and_average_the_recovered_delta() {
        let mut s = Snapshot::default();
        s.sample(Some((60, 3)), PERIOD);
        s.sample(None, PERIOD);
        assert_eq!(s.status(), 1);
        s.sample(None, PERIOD * 2);
        assert_eq!(s.status(), 2);
        assert_eq!((s.up, s.down), (60, 3));
        assert_eq!(s.up_history[31], 60);
        s.sample(Some((90, 123)), PERIOD * 3);
        assert_eq!(s.status(), 1);
        assert_eq!((s.up, s.down), (90, 123));
        assert_eq!(&s.up_history[28..], &[60, 0, 0, 10]);
        assert_eq!(&s.down_history[28..], &[3, 0, 0, 40]);
        assert_eq!((s.peak_up, s.peak_down), (60, 40));
    }

    #[test]
    fn reset_of_one_counter_keeps_session_totals_monotonic() {
        let mut s = Snapshot::default();
        s.sample(Some((100, 200)), PERIOD);
        s.sample(Some((5, 240)), PERIOD);
        assert_eq!((s.up_rate, s.down_rate), (5, 40));
        assert_eq!((s.up, s.down), (105, 240));
        s.sample(Some((8, 0)), PERIOD);
        assert_eq!((s.up_rate, s.down_rate), (3, 0));
        assert_eq!((s.up, s.down), (108, 240));
    }

    #[test]
    fn recovery_after_a_long_outage_clears_expired_chart_samples() {
        let mut s = Snapshot::default();
        s.sample(Some((1, 2)), PERIOD);
        for i in 1..=300 {
            s.sample(None, PERIOD * i);
        }
        assert_eq!(s.status(), 2);
        s.sample(Some((302, 604)), PERIOD * 301);
        assert_eq!(s.status(), 1);
        assert_eq!(s.intensity.as_flattened()[159], 3);
        assert!(s.intensity.as_flattened()[..159].iter().all(|&v| v == 0));
        assert_eq!(s.up_history.iter().sum::<u64>(), 1);
        assert_eq!(s.down_history.iter().sum::<u64>(), 2);
    }

    #[test]
    fn rates_use_elapsed_time_and_tolerate_missing_or_reset_counters() {
        let mut s = Snapshot::default();
        s.sample(Some((50, 70)), Duration::from_millis(500));
        #[cfg(windows)]
        assert!(s.sampled.is_some());
        s.sample(None, Duration::from_secs(1));
        #[cfg(windows)]
        assert!(s.sampled.is_none());
        s.sample(Some((110, 200)), Duration::from_secs(2));
        assert_eq!(&s.intensity.as_flattened()[157..], &[240, 0, 95]);
        assert_eq!(&s.up_history[29..], &[100, 0, 30]);
        assert_eq!(&s.down_history[29..], &[140, 0, 65]);
        s.sample(Some((0, 0)), Duration::from_secs(1));
        assert_eq!((s.up_rate, s.down_rate), (0, 0));
        assert_eq!((s.peak_up, s.peak_down), (100, 140));
    }

    #[test]
    #[ignore = "requires MIMOTRIP_XRAY and permission to use TCP loopback"]
    fn real_xray_counts_asymmetric_loopback_transfer() {
        let exe = std::path::PathBuf::from(std::env::var_os("MIMOTRIP_XRAY").unwrap());
        assert!(exe.is_absolute());
        let local = TcpListener::bind((LOCAL, 0)).unwrap();
        let port = local.local_addr().unwrap().port();
        let target = TcpListener::bind((LOCAL, 0)).unwrap();
        let dst = target.local_addr().unwrap().port();
        let mut cfg = json!({
            "log":{"loglevel":"none"},
            "inbounds":[{"listen":LOCAL,"port":port,"tag":"local","protocol":"tunnel",
                "settings":{"address":LOCAL,"port":dst,"network":"tcp"}}],
            "outbounds":[{"protocol":"freedom","settings":{"firewall":[
                {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":dst},{"action":"block"}
            ]}}]
        });
        let metrics = configure(&mut cfg).unwrap();
        assert_eq!(cfg["metrics"]["listen"], format!("127.0.0.1:{metrics}"));
        drop(local);
        let _core = crate::runtime::start(&exe, &cfg, port).unwrap();
        let meter = Meter::start(metrics).unwrap();
        let timeout = Duration::from_secs(4);
        let mut c = TcpStream::connect_timeout(&SocketAddr::from((LOCAL, port)), timeout).unwrap();
        c.set_read_timeout(Some(timeout)).unwrap();
        c.write_all(&[1; 1024]).unwrap();
        target.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + timeout;
        let mut peer = loop {
            if let Ok((stream, _)) = target.accept() {
                break stream;
            }
            assert!(
                Instant::now() < deadline,
                "local target connection timed out"
            );
            thread::sleep(Duration::from_millis(10));
        };
        peer.set_nonblocking(false).unwrap();
        peer.set_read_timeout(Some(timeout)).unwrap();
        peer.read_exact(&mut [0; 1024]).unwrap();
        peer.write_all(&[2; 4096]).unwrap();
        c.read_exact(&mut [0; 4096]).unwrap();
        // Linux Xray accounts for partial splice buffers at EOF.
        drop(peer);
        drop(c);
        while meter.snapshot().down == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(50));
        }
        let s = meter.snapshot();
        assert_eq!(s.status(), 1);
        assert_eq!((s.up, s.down), (1024, 4096));
        assert!(s.peak_up > 0 && s.peak_down > s.peak_up);
        let mut app = crate::Session::new();
        app.usage_action(20).unwrap();
        app.meter = Some(meter);
        app.end_meter();
        assert!(app.usage_days(7).ends_with("\t1.0 KB\t4.0 KB\t5.0 KB\n"));
        app.tick_usage();
        assert!(app.usage_text(30).starts_with("1.0 KB\t4.0 KB\t5.0 KB\t"));
    }
}
