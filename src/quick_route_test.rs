//! Exercise actual routing decisions. Both the direct destination and the VLESS
//! mock terminate TCP locally; the mock never forwards a connection or uses DNS.
use crate::runtime;
use mimo_engine::{Engine, Inbound, Request, Selection};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const LIMIT: Duration = Duration::from_secs(3);
const PING: &[u8; 8] = b"route-v1";

fn accepted(listener: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + LIMIT;
    loop {
        match listener.accept() {
            Ok((s, addr)) => {
                assert!(addr.ip().is_loopback());
                s.set_read_timeout(Some(LIMIT)).unwrap();
                s.set_write_timeout(Some(LIMIT)).unwrap();
                return s;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("expected loopback connection: {e}"),
        }
    }
}

fn run(engine: Engine, stem: &str) {
    let filename = format!("{stem}{}", std::env::consts::EXE_SUFFIX);
    let exe = Path::new("dist/cores").join(filename);
    let mock = TcpListener::bind((LOCAL, 0)).unwrap();
    let echo = TcpListener::bind((LOCAL, 0)).unwrap();
    mock.set_nonblocking(true).unwrap();
    echo.set_nonblocking(true).unwrap();
    let upstream = mock.local_addr().unwrap().port();
    let dst = echo.local_addr().unwrap();
    let link = format!(
        "vless://00000000-0000-4000-a000-000000000001@{LOCAL}:{upstream}?encryption=none&type=tcp&security=none"
    );
    let nodes = mimo_engine::import(&link).unwrap();
    for (specific, fallback, expected) in [
        ("IP-CIDR,127.0.0.1/32,PROXY", "DIRECT", "PROXY"),
        ("IP-CIDR,127.0.0.2/32,PROXY", "DIRECT", "DIRECT"),
        ("IP-CIDR,127.0.0.1/32,REJECT", "DIRECT", "REJECT"),
        ("IP-CIDR,127.0.0.2/32,DIRECT", "PROXY", "PROXY"),
        ("IP-CIDR,127.0.0.2/32,DIRECT", "REJECT", "REJECT"),
        ("IP-CIDR,127.0.0.1/32,DIRECT", "REJECT", "DIRECT"),
        ("DOMAIN,test.localhost,PROXY", "REJECT", "PROXY"),
        ("DOMAIN-SUFFIX,localhost,PROXY", "REJECT", "PROXY"),
        ("DOMAIN,test.localhost,REJECT", "PROXY", "REJECT"),
    ] {
        let port = {
            let tcp = TcpListener::bind((LOCAL, 0)).unwrap();
            let port = tcp.local_addr().unwrap().port();
            let _udp = UdpSocket::bind((LOCAL, port)).unwrap();
            port
        };
        let rules = format!("{specific}\nMATCH,{fallback}");
        eprintln!("{stem} {specific} MATCH,{fallback} => {expected}");
        let plan = Request {
            node: Some(&nodes[0]),
            mode: 1,
            rules: &rules,
            inbound: Inbound::Mixed(port),
            selection: Selection(Some(engine)),
            available: engine.mask(),
            xray_stats: false,
        }
        .plan()
        .unwrap();
        let mut core = runtime::start_engine(engine, &exe, &plan.config, port).unwrap();
        let mut s = TcpStream::connect((LOCAL, port)).unwrap();
        s.set_read_timeout(Some(LIMIT)).unwrap();
        s.set_write_timeout(Some(LIMIT)).unwrap();
        let domain = specific.starts_with("DOMAIN");
        let target = if domain {
            format!("test.localhost:{}", dst.port())
        } else {
            dst.to_string()
        };
        write!(s, "CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").unwrap();
        let mut header = [0; 4096];
        let response = (|| -> io::Result<bool> {
            for n in 0..header.len() {
                s.read_exact(&mut header[n..=n])?;
                if header[..=n].ends_with(b"\r\n\r\n") {
                    return Ok(header.starts_with(b"HTTP/1.1 200 ")
                        || header.starts_with(b"HTTP/1.0 200 "));
                }
            }
            panic!("oversized CONNECT reply");
        })();
        if expected == "REJECT" {
            // Some cores acknowledge CONNECT before evaluating the policy.
            let end = response.and_then(|ok| {
                if !ok {
                    return Ok(0);
                }
                s.write_all(PING)?;
                s.read(&mut [0])
            });
            match end {
                Ok(0) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::UnexpectedEof
                            | io::ErrorKind::BrokenPipe
                            | io::ErrorKind::ConnectionAborted
                    ) => {}
                other => panic!("did not reject CONNECT: {other:?}"),
            }
        } else {
            assert!(response.unwrap(), "unexpected CONNECT rejection");
            s.write_all(PING).unwrap();
            let proxied = expected == "PROXY";
            let mut peer = accepted(if proxied { &mock } else { &echo });
            if proxied {
                // Plain VLESS TCP, no add-ons. Validate destination and return
                // an empty response header followed by the local echo.
                let mut request = [0; 21];
                peer.read_exact(&mut request).unwrap();
                assert_eq!(request[0], 0);
                assert_eq!(request[17..19], [0, 1]);
                assert_eq!(request[19..21], dst.port().to_be_bytes());
                let address: &[u8] = if domain {
                    b"\x02\x0etest.localhost"
                } else {
                    &[1, 127, 0, 0, 1]
                };
                let mut actual = vec![0; address.len()];
                peer.read_exact(&mut actual).unwrap();
                assert_eq!(actual, address);
                peer.write_all(&[0, 0]).unwrap();
            }
            let mut payload = [0; 8];
            peer.read_exact(&mut payload).unwrap();
            assert_eq!(&payload, PING);
            peer.write_all(&payload).unwrap();
            let mut reply = [0; 8];
            s.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, PING);
        }
        assert!(core.running());
        for listener in [&mock, &echo] {
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
        }
        drop(s);
        drop(core);
        TcpListener::bind((LOCAL, port)).unwrap();
    }
}

macro_rules! test_engine {
    ($name:ident, $engine:ident, $stem:literal) => {
        #[test]
        #[ignore = "requires packaged dist/cores executables and local TCP loopback"]
        fn $name() {
            run(Engine::$engine, $stem);
        }
    };
}
test_engine!(xray, Xray, "xray");
test_engine!(sing_box, SingBox, "sing-box");
test_engine!(mihomo, Mihomo, "mihomo");
test_engine!(rust_lite, RustLite, "xray-rust");
