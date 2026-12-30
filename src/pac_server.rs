//! One private, immutable PAC document per lease. No routing of arbitrary
//! requests, file access, request logging, CORS, DNS or outbound connections.
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    fmt::Write as _,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MAX_HEADER: usize = 8192;
const MAX_SCRIPT: usize = 512 * 1024;
const START_FAILED: &str = "無法啟動本機 PAC 服務。";
const TIMEOUT: Duration = Duration::from_millis(1200);

pub(crate) struct Server {
    addr: SocketAddr,
    url: String,
    script: Arc<Zeroizing<String>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    pub(crate) fn start(script: String) -> Result<Self, String> {
        if script.is_empty() || script.len() > MAX_SCRIPT {
            return Err("PAC 內容為空或超過 512 KiB。".into());
        }
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| START_FAILED)?;
        let addr = listener.local_addr().map_err(|_| START_FAILED)?;
        let mut nonce = [0; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| START_FAILED)?;
        let mut path = String::from("/");
        for byte in nonce {
            write!(path, "{byte:02x}").expect("writing a String cannot fail");
        }
        path.push_str(".pac");
        let url = format!("http://{addr}{path}");
        let script = Arc::new(Zeroizing::new(script));
        let stop = Arc::new(AtomicBool::new(false));
        let (body, stopping) = (Arc::clone(&script), Arc::clone(&stop));
        // Serve serially. A busy peer gets a hard deadline for both directions.
        // Idle leases park in accept() and retain no per-request threads.
        let worker = thread::Builder::new()
            .name("mimo-pac".into())
            .spawn(move || {
                let host = addr.to_string();
                while !stopping.load(Ordering::Acquire) {
                    let mut stream = match listener.accept() {
                        Ok((stream, peer)) if peer.ip().is_loopback() => stream,
                        Ok(_) => continue,
                        // A client can give up before we accept it. A single
                        // aborted request must not retire the system PAC URL.
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::Interrupted
                                    | io::ErrorKind::ConnectionAborted
                                    | io::ErrorKind::ConnectionReset
                            ) =>
                        {
                            continue;
                        }
                        Err(_) => break,
                    };
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = serve(&mut stream, &host, &path, body.as_str());
                }
            })
            .map_err(|_| START_FAILED)?;
        Ok(Self {
            addr,
            url,
            script,
            stop,
            worker: Some(worker),
        })
    }

    pub(crate) fn url(&self) -> &str {
        &self.url
    }

    pub(crate) fn same(&self, script: &str) -> bool {
        self.script.as_str() == script && self.worker.as_ref().is_some_and(|h| !h.is_finished())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Wake a blocked accept. If the backlog is full the worker will
        // already be woken or in a bounded read/write.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

// Return whether to include the document body. An explicit, matching Host
// is required even on HTTP/1.0 to reject DNS rebinding and proxy requests.
fn request(bytes: &[u8], host: &str, path: &str) -> Option<bool> {
    let mut lines = std::str::from_utf8(bytes)
        .ok()?
        .strip_suffix("\r\n\r\n")?
        .split("\r\n");
    let mut first = lines.next()?.split(' ');
    let body = match first.next()? {
        "GET" => true,
        "HEAD" => false,
        _ => return None,
    };
    if first.next()? != path
        || !matches!(first.next()?, "HTTP/1.1" | "HTTP/1.0")
        || first.next().is_some()
    {
        return None;
    }
    let mut found = false;
    for line in lines {
        let (key, value) = line.split_once(':')?;
        if key.is_empty()
            || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || value.chars().any(|c| c.is_control() && c != '\t')
        {
            return None;
        }
        let value = value.trim_matches([' ', '\t']);
        if key.eq_ignore_ascii_case("host") {
            if found || value != host {
                return None;
            }
            found = true;
        } else if key.eq_ignore_ascii_case("transfer-encoding")
            || (key.eq_ignore_ascii_case("content-length") && value != "0")
        {
            return None;
        }
    }
    found.then_some(body)
}

fn serve(stream: &mut TcpStream, host: &str, path: &str, script: &str) -> io::Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    let mut header = [0; MAX_HEADER];
    let mut n = 0;
    while n < MAX_HEADER {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let len = stream.read(&mut header[n..])?;
        if len == 0 {
            return Ok(());
        }
        let from = n.saturating_sub(3);
        n += len;
        if header[from..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
    }
    let body = request(&header[..n], host, path);
    let response = if body.is_some() {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\n",
            script.len()
        )
    } else {
        "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n".into()
    };
    let security = "Cache-Control: no-store, no-cache, must-revalidate\r\nPragma: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n";
    for part in [
        response.as_str(),
        security,
        if body == Some(true) { script } else { "" },
    ] {
        let mut bytes = part.as_bytes();
        while !bytes.is_empty() {
            stream.set_write_timeout(Some(remaining(deadline)?))?;
            let written = stream.write(bytes)?;
            if written == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            bytes = &bytes[written..];
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const DOC: &str = "function FindProxyForURL(url,host){return 'DIRECT';}";

    fn get(server: &Server, text: &str) -> String {
        let mut peer = TcpStream::connect_timeout(&server.addr, TIMEOUT).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        peer.write_all(text.as_bytes()).unwrap();
        let mut result = String::new();
        peer.read_to_string(&mut result).unwrap();
        result
    }

    #[test]
    fn loopback_document_is_immutable_private_and_not_cacheable() {
        let srv = Server::start(DOC.into()).unwrap();
        let second = Server::start(DOC.into()).unwrap();
        assert!(srv.same(DOC) && !srv.same("different"));
        assert_eq!(srv.addr.ip(), Ipv4Addr::LOCALHOST);
        let path = srv
            .url()
            .strip_prefix(&format!("http://{}", srv.addr))
            .unwrap();
        assert!(path.starts_with('/') && path.ends_with(".pac"));
        assert_eq!(path.len(), 37);
        assert!(
            path[1..33]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert!(!second.url().ends_with(path));
        for (method, version) in [("GET", "1.1"), ("HEAD", "1.0")] {
            let response = get(
                &srv,
                &format!(
                    "{method} {path} HTTP/{version}\r\nhOsT: {}\r\n\r\n",
                    srv.addr
                ),
            );
            let (header, body) = response.split_once("\r\n\r\n").unwrap();
            assert!(header.starts_with("HTTP/1.1 200 OK\r\n"));
            assert!(header.contains("Content-Type: application/x-ns-proxy-autoconfig\r\n"));
            assert!(header.contains("Cache-Control: no-store"));
            assert!(header.contains(&format!("Content-Length: {}\r\n", DOC.len())));
            assert!(!header.contains("Access-Control") && !header.contains("Location:"));
            assert_eq!(body, if method == "GET" { DOC } else { "" });
        }
        let addr = srv.addr;
        drop(srv);
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_err());
    }

    #[test]
    fn invalid_requests_do_not_disclose_pac() {
        assert!(Server::start(String::new()).is_err());
        assert!(Server::start("a".repeat(MAX_SCRIPT + 1)).is_err());
        let srv = Server::start(DOC.into()).unwrap();
        let host = srv.addr;
        let path = srv.url().strip_prefix(&format!("http://{host}")).unwrap();
        for req in [
            format!("GET / HTTP/1.1\r\nHost: {host}"),
            format!("GET {path}?extra HTTP/1.1\r\nHost: {host}"),
            format!("GET {path} HTTP/1.1\r\nHost: test.invalid"),
            format!("GET {path} HTTP/1.0"),
            format!("POST {path} HTTP/1.1\r\nHost: {host}"),
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nHost: {host}"),
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nTransfer-Encoding: chunked"),
            format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: 1"),
        ] {
            let response = get(&srv, &format!("{req}\r\n\r\n"));
            assert!(response.starts_with("HTTP/1.1 404"));
            assert!(!response.contains(DOC));
        }
        assert!(!get(&srv, &"x".repeat(MAX_HEADER)).contains(DOC));
    }
}
