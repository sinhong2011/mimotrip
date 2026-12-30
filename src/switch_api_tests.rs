//! Exercise the TUN switch health check without creating an adapter. The
//! controller records the requested URL as data and never fetches it.
use super::*;
use mimo_engine::Engine;
use std::io::{self, Write};

fn fixture() -> (Endpoint, TcpListener) {
    let mut api = Endpoint::allocate(10818).unwrap();
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.set_nonblocking(true).unwrap();
    api.port = socket.local_addr().unwrap().port();
    (api, socket)
}

fn probe(engine: Engine, tag: &str, status: &str, body: &str) -> bool {
    let (api, socket) = fixture();
    let token = api.secret.clone();
    thread::scope(|scope| {
        let check =
            scope.spawn(move || Tracker::new(api, std::process::id()).check_outbound(engine));
        let until = Instant::now() + Duration::from_secs(4);
        let mut peer = loop {
            match socket.accept() {
                Ok((peer, _)) => break peer,
                Err(e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        && Instant::now() < until
                        && !check.is_finished() =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{engine:?} did not contact its own controller: {e}"),
            }
        };
        peer.set_nonblocking(false).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut header = Zeroizing::new(Vec::new());
        while !header.ends_with(b"\r\n\r\n") {
            assert!(header.len() < 4096);
            let mut b = [0];
            peer.read_exact(&mut b).unwrap();
            header.push(b[0]);
        }
        let mut lines = std::str::from_utf8(&header).unwrap().lines();
        let line = lines.next().unwrap();
        assert!(!line.contains(token.as_str()));
        let target = line
            .strip_prefix("GET ")
            .unwrap()
            .strip_suffix(" HTTP/1.1")
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://127.0.0.1{target}")).unwrap();
        assert_eq!(url.path(), format!("/proxies/{tag}/delay"));
        let mut query = url.query_pairs().collect::<Vec<_>>();
        query.sort_unstable();
        assert!(query.iter().map(|(k, v)| (k.as_ref(), v.as_ref())).eq([
            ("expected", "204"),
            ("timeout", "6500"),
            ("url", crate::node_health::TARGET),
        ]));
        let mut auth = lines
            .filter_map(|h| h.split_once(':'))
            .filter(|(k, _)| k.eq_ignore_ascii_case("Authorization"));
        let (_, bearer) = auth.next().expect("missing controller authorization");
        assert!(bearer.trim().strip_prefix("Bearer ") == Some(token.as_str()));
        assert!(auth.next().is_none());
        write!(
            peer,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        drop(peer);
        check.join().unwrap()
    })
}

#[test]
fn switch_checks_the_engine_specific_outbound_with_its_private_token() {
    assert!(probe(Engine::SingBox, "proxy", "200 OK", r#"{"delay":18}"#));
    assert!(probe(
        Engine::Mihomo,
        "relay",
        "200 OK",
        r#"{"delay":6500}"#
    ));
}

#[test]
fn switch_rejects_failed_missing_malformed_and_oversized_delay_results() {
    for body in [
        "{",
        "{}",
        r#"{"delay":"5"}"#,
        r#"{"delay":-1}"#,
        r#"{"delay":4.5}"#,
        r#"{"delay":6501}"#,
    ] {
        assert!(!probe(Engine::Mihomo, "relay", "200 OK", body));
    }
    let oversized = format!(r#"{{"delay":5,"pad":"{}"}}"#, "x".repeat(4096));
    assert!(!probe(Engine::SingBox, "proxy", "200 OK", &oversized));
    assert!(!probe(
        Engine::SingBox,
        "proxy",
        "503 Unavailable",
        r#"{"delay":5}"#
    ));
}

#[test]
fn switch_never_sends_a_token_to_a_different_process_or_unsupported_engine() {
    let (api, socket) = fixture();
    // Linux also exposes a process's own threads through /proc/<tid>/fd.
    // PID + 1 may be one of those threads and own the same socket.
    #[cfg(unix)]
    let other = std::os::unix::process::parent_id();
    #[cfg(not(unix))]
    let other = std::process::id().wrapping_add(1);
    let mut tracker = Tracker::new(api, other);
    assert!(!tracker.check_outbound(Engine::Mihomo));
    tracker.pid = std::process::id();
    assert!(!tracker.check_outbound(Engine::RustLite));
    assert!(!tracker.check_outbound(Engine::Xray));
    assert_eq!(
        socket.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}
