//! Optional Xray expvars sampling. Enabling metrics also opens Xray's pprof
//! endpoints on the same loopback-only port.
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
    fn sample(&mut self, totals: Option<(u64, u64)>, elapsed: Duration) {
        let (up, down) = totals.unwrap_or((self.up, self.down));
        let rate = |n: u64| (n as f64 / elapsed.as_secs_f64().max(0.001)).round() as u64;
        self.up_rate = rate(up.saturating_sub(self.up));
        self.down_rate = rate(down.saturating_sub(self.down));
        self.up = up;
        self.down = down;
        self.peak_up = self.peak_up.max(self.up_rate);
        self.peak_down = self.peak_down.max(self.down_rate);
        let heat = self.intensity.as_flattened_mut();
        heat.rotate_left(1);
        heat[159] = self.up_rate.saturating_add(self.down_rate);
        self.up_history.rotate_left(1);
        self.down_history.rotate_left(1);
        self.up_history[31] = self.up_rate;
        self.down_history[31] = self.down_rate;
    }
}

pub struct Meter {
    data: Arc<Mutex<Snapshot>>,
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Meter {
    pub fn start(port: u16) -> Option<Self> {
        let data = Arc::new(Mutex::new(Snapshot::default()));
        let shared = Arc::clone(&data);
        let (stop, rx) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("mimo-traffic".into())
            .spawn(move || {
                let mut last = Instant::now();
                let mut buf = Vec::with_capacity(8192);
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    rx.recv_timeout(Duration::from_secs(1))
                {
                    let totals = poll(port, &mut buf);
                    let now = Instant::now();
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
    let timeout = Duration::from_millis(300);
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
        if buf.len() + n > 65536 {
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
    fn rates_use_elapsed_time_and_tolerate_missing_or_reset_counters() {
        let mut s = Snapshot::default();
        s.sample(Some((50, 70)), Duration::from_millis(500));
        s.sample(None, Duration::from_secs(1));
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
        assert_eq!((s.up, s.down), (1024, 4096));
        assert!(s.peak_up > 0 && s.peak_down > s.peak_up);
    }
}
