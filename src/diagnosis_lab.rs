//! Two separate VLESS routes terminate TLS inside their own Xray server.
//! Only the test client trusts these per-run certificates. No key files,
//! OS trust changes, third-party endpoints or system proxy edits.
use super::*;
use crate::{diagnosis, service_status};
use reqwest::{Certificate, blocking::Client};

#[path = "live_switch_tests.rs"]
mod live_switch_tests;

type LabResult<T> = Result<T, Box<dyn std::error::Error>>;

struct Site {
    host: &'static str,
    root: Certificate,
    http: TcpListener,
    _server: runtime::Core,
}

impl Site {
    fn launch(exe: &Path, host: &'static str, s: &mut crate::Session) -> LabResult<Self> {
        let generated = Command::new(exe)
            .args(["tls", "cert", "--ca", "--expire=1h", "--json", "-file="])
            // Distinct subjects keep the two self-signed test roots unambiguous
            // for native TLS stores that select a trust anchor by issuer name.
            .arg(format!("--name={host}"))
            .arg(format!("--domain={host}"))
            .output()?;
        if !generated.status.success() {
            return Err("Xray TLS fixture generation failed".into());
        }
        let pair: Value = serde_json::from_slice(&generated.stdout)?;
        let pem = pair["certificate"]
            .as_array()
            .ok_or("missing test certificate")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        let root = Certificate::from_pem(pem.as_bytes())?;
        let http = TcpListener::bind((LOCAL, 0))?;
        http.set_nonblocking(true)?;
        let http_port = http.local_addr()?.port();
        let tls_port = vacant_port()?;
        let mut port = vacant_port()?;
        while port == tls_port {
            port = vacant_port()?
        }
        let (mut inbound, node) = fixture(exe, "vless", port)?;
        inbound["tag"] = "node".into();
        let mut tls_only = echo_only(LOCAL.into(), tls_port, "tcp");
        tls_only["redirect"] = format!("{LOCAL}:{tls_port}").into();
        let cfg = json!({
            "log":{"loglevel":"none"},
            "inbounds":[inbound,{"protocol":"tunnel","tag":"site","listen":LOCAL,"port":tls_port,
                "settings":{"address":LOCAL,"port":http_port,"network":"tcp"},
                "streamSettings":{"security":"tls","tlsSettings":{"alpn":["http/1.1"],"certificates":[pair]}}}],
            "outbounds":[{"protocol":"blackhole","tag":"reject"},
                {"protocol":"freedom","tag":"tls","settings":tls_only},
                {"protocol":"freedom","tag":"http","settings":echo_only(LOCAL.into(),http_port,"tcp")}],
            "routing":{"domainStrategy":"AsIs","rules":[
                {"type":"field","inboundTag":["node"],"domain":[format!("full:{host}")],"port":443,"outboundTag":"tls"},
                {"type":"field","inboundTag":["site"],"outboundTag":"http"}]}
        });
        let server = runtime::start_tls_test_site(exe, &cfg, port)?;
        let i = s.profile.nodes.len();
        s.profile.nodes.push(node);
        let id = s
            .group_text(76300, i)
            .split('\t')
            .next()
            .unwrap()
            .to_owned();
        s.act(46, i, &format!("1,3;{id}\n2\nSite {i}\n{host}"))?;
        Ok(Self {
            host,
            root,
            http,
            _server: server,
        })
    }

    fn check(&self, client: &Client, status: u16) -> LabResult<()> {
        thread::scope(|scope| -> LabResult<()> {
            let probe = scope.spawn(|| diagnosis::inspect(client, self.host));
            let start = Instant::now();
            let mut socket = loop {
                match self.http.accept() {
                    Ok((peer, _)) => break peer,
                    Err(e)
                        if e.kind() == io::ErrorKind::WouldBlock
                            && !probe.is_finished()
                            && start.elapsed() < TIMEOUT =>
                    {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(e) => {
                        return Err(format!(
                            "{}: no HEAD reached site ({e}); {:?}",
                            self.host,
                            probe.join().unwrap()
                        )
                        .into());
                    }
                }
            };
            socket.set_nonblocking(false)?;
            socket.set_read_timeout(Some(TIMEOUT))?;
            socket.set_write_timeout(Some(TIMEOUT))?;
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") && header.len() < 4096 {
                let mut b = [0];
                if let Err(e) = socket.read_exact(&mut b) {
                    return Err(format!(
                        "{}: incomplete HEAD ({e}), client result {:?}",
                        self.host,
                        probe.join().unwrap()
                    )
                    .into());
                }
                header.push(b[0]);
            }
            let head = std::str::from_utf8(&header)?.to_ascii_lowercase();
            assert!(head.starts_with("head / http/1.1\r\n"));
            assert!(head.contains(&format!("\r\nhost: {}\r\n", self.host)));
            let answer = if status == 302 {
                "302 Found\r\nLocation: /must-not-follow"
            } else {
                "403 Forbidden"
            };
            write!(
                socket,
                "HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )?;
            drop(socket);
            let (result, _) = probe.join().unwrap()?;
            assert_eq!(result, status);
            Ok(())
        })
    }
}

#[test]
#[ignore = "requires four trusted local cores and Xray TLS fixtures, loopback only"]
fn four_core_https_routing() -> LabResult<()> {
    let xray = runtime::find_core().ok_or("missing Xray")?;
    for engine in mimo_engine::ALL {
        let mut s = crate::Session::new();
        let denied = Site::launch(&xray, "denied.example.test", &mut s)?;
        let moved = Site::launch(&xray, "moved.example.test", &mut s)?;
        let exe = runtime::find_engine(engine).ok_or("missing engine")?;
        let port = vacant_port()?;
        s.profile.port = port;
        let cfg = s
            .profile
            .plan(mimo_engine::Selection(Some(engine)), 15, false, false, None)?
            .config;
        let _core = runtime::start_engine(engine, &exe, &cfg, port)?;
        let trusted = service_status::client_builder(port)?
            .add_root_certificate(denied.root.clone())
            .add_root_certificate(moved.root.clone())
            .build()?;
        moved.check(&trusted, 302)?;
        denied.check(&trusted, 403)?;
        let ordinary = service_status::client(port)?;
        assert_eq!(
            diagnosis::inspect(&ordinary, denied.host),
            Err("transport".to_owned())
        );
        println!(
            "{}: 302, 403, untrusted certificate rejected",
            engine.label()
        );
    }
    Ok(())
}
