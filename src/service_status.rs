//! On-demand dashboard checks. Enabled targets go through the running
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
pub(super) type Checks = [Option<usize>; TARGETS.len()];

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

pub(crate) fn client(port: u16) -> Result<Client, reqwest::Error> {
    client_builder(port)?.build()
}

pub(crate) fn client_builder(
    port: u16,
) -> Result<reqwest::blocking::ClientBuilder, reqwest::Error> {
    // CONNECT destination.example:443, never a locally resolved address.
    let proxy = Proxy::all(format!("http://127.0.0.1:{port}"))?;
    Ok(Client::builder()
        .https_only(true)
        .no_proxy()
        .proxy(proxy)
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(7))
        .pool_max_idle_per_host(0)
        .user_agent("MimoTrip"))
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
    fn launch(port: u16, checks: Checks) -> Self {
        let (tx, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        // One worker requests services in display order. A disabled service
        // never reaches the client, and reset cancels any remaining requests.
        let _ = thread::Builder::new()
            .name("mimo-services".into())
            .spawn(move || {
                let Ok(client) = client(port) else { return };
                for index in checks.into_iter().flatten() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    if tx
                        .send((index, probe(&client, index, TARGETS[index])))
                        .is_err()
                    {
                        break;
                    }
                }
            });
        Self { rx, cancelled }
    }
}

#[derive(Default)]
pub(super) struct Services {
    rows: [Reading; TARGETS.len()],
    batch: Option<Batch>,
    queued: Option<(u16, Checks)>,
}

impl Services {
    pub(super) fn start(&mut self, port: u16, checks: Checks) {
        if self.busy() {
            return;
        }
        self.rows.fill(Reading::Unset);
        for i in checks.into_iter().flatten() {
            self.rows[i] = if port == 0 {
                Reading::Failed
            } else {
                Reading::Busy
            };
        }
        if !self.busy() {
            return;
        }
        // A route change may leave a previous batch finishing. Never stack
        // unbounded new workers or display readings from the cancelled route.
        if self.batch.is_some() {
            self.queued = Some((port, checks));
            self.poll();
        } else {
            self.batch = Some(Batch::launch(port, checks));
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
        self.batch = self
            .queued
            .take()
            .map(|(port, checks)| Batch::launch(port, checks));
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
        let all = [Some(0), Some(1), Some(2)];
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
        s.start(10818, all);
        assert!(s.queued.is_none());
        s.reset();
        assert!(!s.busy());
        s.start(10819, all);
        tx.send((2, Reading::Healthy(42))).unwrap();
        s.poll();
        assert_eq!(s.state(2), 1);
        assert_eq!(s.queued, Some((10819, all)));
        s.reset();
        drop(tx);
        s.poll();
        assert!(s.batch.is_none());
        assert!(!s.busy());
        assert_eq!(s.state(2), 0);
        s.start(0, all);
        assert!(!s.busy());
        assert_eq!(s.state(1), 3);
    }

    #[test]
    fn service_batch_obeys_order_and_never_contacts_hidden_hosts() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut s = crate::Session::new();
        s.usage_action(30).unwrap();
        s.usage_action(34).unwrap();
        let mut checks = Services::default();
        checks.start(port, s.usage.service_checks());
        assert_eq!(checks.state(0), 0);
        let deadline = Instant::now() + Duration::from_secs(7);
        let mut targets = Vec::new();
        // The last result can arrive before the worker drops its sender.
        // Drain that batch before checking that the disabled view starts none.
        while checks.busy() || checks.batch.is_some() {
            assert!(Instant::now() < deadline, "loopback CONNECT timed out");
            match listener.accept() {
                Ok((mut socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut lines = BufReader::new(&socket).lines();
                    targets.push(lines.next().unwrap().unwrap());
                    for line in lines {
                        if line.unwrap().is_empty() {
                            break;
                        }
                    }
                    socket
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\n")
                        .unwrap();
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("loopback listener failed: {e}"),
            }
            checks.poll();
        }
        assert_eq!(
            targets,
            [
                "CONNECT claude.com:443 HTTP/1.1",
                "CONNECT github.com:443 HTTP/1.1"
            ]
        );
        assert_eq!(checks.state(0), 0);
        s.usage_action(2).unwrap();
        checks.start(port, s.usage.service_checks());
        assert!(checks.batch.is_none());
        assert!(!checks.busy());
        assert_eq!(checks.state(2), 0);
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
