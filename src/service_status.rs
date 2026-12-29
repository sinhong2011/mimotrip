//! On-demand dashboard checks. All three targets go through the running
//! core's mixed listener, retaining hostnames for DNS and routing decisions.
use reqwest::{Proxy, blocking::Client, redirect::Policy};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

const TARGETS: [&str; 3] = [
    "https://www.gstatic.com/generate_204",
    "https://github.com/",
    "https://claude.com/",
];

#[derive(Clone, Copy, Default, PartialEq)]
enum Reading {
    #[default]
    Unset,
    Busy,
    Healthy(u64),
    Http(u16),
    Timeout,
    Failed,
}

impl Reading {
    fn response(index: usize, status: u16, ms: u64) -> Self {
        if (index == 0 && status == 204) || (index != 0 && (200..300).contains(&status)) {
            Self::Healthy(ms.max(1))
        } else {
            Self::Http(status)
        }
    }
}

fn client(port: u16) -> Result<Client, reqwest::Error> {
    // CONNECT destination.example:443, never a locally resolved address.
    let proxy = Proxy::all(format!("http://127.0.0.1:{port}"))?;
    Client::builder()
        .https_only(true)
        .no_proxy()
        .proxy(proxy)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(7))
        .pool_max_idle_per_host(0)
        .user_agent("MimoTrip")
        .build()
}

fn probe(client: &Client, index: usize, url: &str) -> Reading {
    let request = if index == 0 {
        client.get(url)
    } else {
        client.head(url)
    };
    let start = Instant::now();
    match request.send() {
        Ok(r) => Reading::response(
            index,
            r.status().as_u16(),
            start.elapsed().as_millis() as u64,
        ),
        Err(e) if e.is_timeout() => Reading::Timeout,
        Err(_) => Reading::Failed,
    }
}

struct Batch {
    rx: Receiver<(usize, Reading)>,
    cancelled: Arc<AtomicBool>,
}

impl Batch {
    fn launch(port: u16) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        // Build TLS state off the UI thread. If launching any worker fails,
        // dropping its sender lets poll() mark the missing reading failed.
        let _ = thread::Builder::new()
            .name("mimo-services".into())
            .spawn(move || {
                let Ok(client) = client(port) else { return };
                for (index, url) in TARGETS.into_iter().enumerate() {
                    let client = client.clone();
                    let tx = tx.clone();
                    let stop = stop.clone();
                    let _ = thread::Builder::new()
                        .name("mimo-https".into())
                        .spawn(move || {
                            if !stop.load(Ordering::Acquire) {
                                let _ = tx.send((index, probe(&client, index, url)));
                            }
                        });
                }
            });
        Self { rx, cancelled }
    }
}

#[derive(Default)]
pub(super) struct Services {
    rows: [Reading; TARGETS.len()],
    batch: Option<Batch>,
    queued: Option<u16>,
}

impl Services {
    pub(super) fn start(&mut self, port: u16) {
        if self.busy() {
            return;
        }
        if port == 0 {
            self.rows.fill(Reading::Failed);
            return;
        }
        self.rows.fill(Reading::Busy);
        // A route change may leave a previous batch finishing. Never stack
        // unbounded new workers or display readings from the cancelled route.
        if self.batch.is_some() {
            self.queued = Some(port);
            self.poll();
        } else {
            self.batch = Some(Batch::launch(port));
        }
    }

    pub(super) fn poll(&mut self) {
        let Some(batch) = &self.batch else { return };
        loop {
            match batch.rx.try_recv() {
                Ok((index, value)) => {
                    if !batch.cancelled.load(Ordering::Acquire) {
                        self.rows[index] = value;
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.batch = self.queued.take().map(Batch::launch);
        if self.batch.is_none() {
            for row in &mut self.rows {
                if *row == Reading::Busy {
                    *row = Reading::Failed;
                }
            }
        }
    }

    pub(super) fn reset(&mut self) {
        if let Some(batch) = &self.batch {
            batch.cancelled.store(true, Ordering::Release);
        }
        self.queued = None;
        self.rows.fill(Reading::Unset);
    }

    pub(super) fn busy(&self) -> bool {
        self.rows.contains(&Reading::Busy)
    }

    pub(super) fn label(&self, i: usize) -> String {
        match self.rows.get(i).copied().unwrap_or_default() {
            Reading::Unset => "—".into(),
            Reading::Busy => "...".into(),
            Reading::Healthy(ms) => format!("{ms} ms"),
            Reading::Http(code) => format!("HTTP {code}"),
            Reading::Timeout => "Timeout".into(),
            Reading::Failed => "Failed".into(),
        }
    }

    pub(super) fn state(&self, i: usize) -> u64 {
        match self.rows.get(i).copied().unwrap_or_default() {
            Reading::Unset => 0,
            Reading::Busy => 1,
            Reading::Healthy(_) => 2,
            _ => 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn status_is_endpoint_specific() {
        let s = Services {
            rows: [
                Reading::response(0, 200, 41),
                Reading::response(1, 200, 39),
                Reading::response(2, 403, 4),
            ],
            ..Default::default()
        };
        assert_eq!((s.state(0), s.label(0).as_str()), (3, "HTTP 200"));
        assert_eq!((s.state(1), s.label(1).as_str()), (2, "39 ms"));
        assert_eq!((s.state(2), s.label(2).as_str()), (3, "HTTP 403"));
        assert_eq!((s.state(99), s.label(99).as_str()), (0, "—"));
        assert!(Reading::response(0, 204, 1) == Reading::Healthy(1));
        assert!(Reading::response(2, 302, 1) == Reading::Http(302));
    }

    #[test]
    fn reset_discards_pending_and_queued_results() {
        let (tx, rx) = mpsc::channel();
        let mut s = Services {
            rows: [Reading::Busy; 3],
            batch: Some(Batch {
                rx,
                cancelled: Default::default(),
            }),
            queued: None,
        };
        tx.send((1, Reading::Healthy(10))).unwrap();
        s.poll();
        assert!(s.busy());
        assert_eq!(s.state(1), 2);
        s.start(10818);
        assert!(s.queued.is_none());
        s.reset();
        assert!(!s.busy());
        s.start(10819);
        tx.send((2, Reading::Healthy(42))).unwrap();
        s.poll();
        assert_eq!(s.state(2), 1);
        assert_eq!(s.queued, Some(10819));
        s.reset();
        drop(tx);
        s.poll();
        assert!(s.batch.is_none());
        assert!(!s.busy());
        assert_eq!(s.state(2), 0);
        s.start(0);
        assert!(!s.busy());
        assert_eq!(s.state(1), 3);
    }

    #[test]
    fn sends_hostname_to_loopback_proxy_and_stops_on_connect_failure() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = client(listener.local_addr().unwrap().port()).unwrap();
        let worker = thread::spawn(move || probe(&client, 2, "https://example.invalid/"));
        listener.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let mut stream = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && start.elapsed() < Duration::from_secs(6) =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(e) => panic!("missing loopback CONNECT: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "CONNECT example.invalid:443 HTTP/1.1\r\n");
        loop {
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            assert!(!line.to_ascii_lowercase().starts_with("cookie:"));
        }
        stream
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
            .unwrap();
        drop(stream);
        assert!(worker.join().unwrap() == Reading::Failed);
    }
}
