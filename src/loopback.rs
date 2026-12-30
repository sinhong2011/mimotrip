//! Real Xray interoperability tests. Each fixture listens exclusively on
//! loopback and only permits connections to its own ephemeral echo port.
use crate::{routing, runtime, subscription};
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD, Engine as _};
use serde_json::{Value, json};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
const TIMEOUT: Duration = Duration::from_secs(3);
const ID: &str = "a5ad7fcf-b51d-4bf0-a393-342569d91944";
const PASSWORD: &str = "loopback-fixture-only";

#[path = "diagnosis_lab.rs"]
mod diagnosis_lab;

fn vacant_port() -> io::Result<u16> {
    runtime::probe_port()
}

fn echo_only(ip: IpAddr, port: u16, network: &str) -> Value {
    let subnet = if ip.is_ipv4() {
        "127.0.0.1/32"
    } else {
        "::1/128"
    };
    json!({"firewall":[
        {"action":"allow", "network":network, "ip":[subnet], "port":port},
        {"action":"block"}
    ]})
}

fn fixture(exe: &Path, protocol: &str, port: u16) -> Result<(Value, subscription::Node), String> {
    let mut inbound = json!({"listen": LOCAL, "port":port, "protocol":protocol});
    let link = match protocol {
        "vless" => {
            inbound["settings"] = json!({"clients":[{"id":ID}], "decryption":"none"});
            format!("vless://{ID}@{LOCAL}:{port}?encryption=none&type=tcp&security=none#Loopback")
        }
        "vmess" => {
            inbound["settings"] = json!({"clients":[{"id":ID}]});
            inbound["streamSettings"] = json!({"network":"ws","wsSettings":{"path":"/echo"}});
            let raw = json!({"v":"2","add":LOCAL,"port":port,"id":ID,"net":"ws",
                "path":"/echo","scy":"auto","ps":"Loopback"});
            format!("vmess://{}", BASE64_STANDARD.encode(raw.to_string()))
        }
        "shadowsocks" => {
            inbound["settings"] =
                json!({"method":"aes-256-gcm","password":PASSWORD,"network":"tcp,udp"});
            let auth = BASE64_URL_SAFE_NO_PAD.encode(format!("aes-256-gcm:{PASSWORD}"));
            format!("ss://{auth}@{LOCAL}:{port}/#Loopback")
        }
        "trojan" => {
            // An ephemeral self-signed localhost certificate, generated in
            // memory. No key file, OS trust-store edits or insecure TLS flags.
            let output = Command::new(exe)
                .args([
                    "tls",
                    "cert",
                    "--domain=localhost",
                    "--expire=1h",
                    "--json",
                    "-file=",
                ])
                .output()
                .map_err(|_| "無法建立本機測試憑證")?;
            let pair: Value =
                serde_json::from_slice(&output.stdout).map_err(|_| "測試憑證格式錯誤")?;
            if !output.status.success()
                || !pair["certificate"].is_array()
                || !pair["key"].is_array()
            {
                return Err("無法取得本機測試憑證".into());
            }
            inbound["settings"] = json!({"clients":[{"password":PASSWORD}]});
            inbound["streamSettings"] = json!({"network":"tcp", "security":"tls",
                "tlsSettings":{"certificates":[pair]}});
            format!("trojan://{PASSWORD}@{LOCAL}:{port}?security=tls&sni=localhost#Loopback")
        }
        _ => unreachable!(),
    };
    let mut node = subscription::parse(&link)?.remove(0);
    assert_eq!(node.protocol, protocol);
    if protocol == "trojan" {
        let cert = &inbound["streamSettings"]["tlsSettings"]["certificates"][0]["certificate"];
        let tls = &mut node.outbound["streamSettings"]["tlsSettings"];
        assert_eq!(tls["serverName"], "localhost");
        tls["disableSystemRoot"] = true.into();
        tls["certificates"] = json!([{"usage":"verify","certificate":cert}]);
    }
    Ok((inbound, node))
}

pub fn verify() -> Result<(), String> {
    protocol_test("vless", false)
}

fn protocol_test(protocol: &str, udp: bool) -> Result<(), String> {
    let exe = runtime::find_core().ok_or("找不到 Xray 核心。")?;
    let bind_error = |_| "無法建立本機測試服務。";
    let (tcp_echo, udp_echo, target, network) = if udp {
        let echo = UdpSocket::bind((LOCAL, 0)).map_err(bind_error)?;
        let target = echo.local_addr().map_err(bind_error)?.port();
        (None, Some(echo), target, "udp")
    } else {
        let echo = TcpListener::bind((LOCAL, 0)).map_err(bind_error)?;
        let target = echo.local_addr().map_err(bind_error)?.port();
        (Some(echo), None, target, "tcp")
    };
    let server_port = vacant_port().map_err(bind_error)?;
    let (inbound, node) = fixture(&exe, protocol, server_port)?;
    let server_config = json!({
        "log": {"loglevel":"none"},
        "inbounds": [inbound],
        "outbounds": [
            {"protocol":"blackhole", "tag":"deny"},
            {"protocol":"freedom", "tag":"echo", "settings":echo_only(LOCAL.into(),target,network)}
        ],
        "routing": {"rules": [{
            "type":"field", "network":network, "ip":["127.0.0.1/32"],
            "port":target, "outboundTag":"echo"
        }]}
    });
    let server = runtime::start(&exe, &server_config, server_port)
        .map_err(|e| format!("本機 {protocol} 伺服器啟動失敗。{e}"))?;
    let local = vacant_port().map_err(bind_error)?;
    let client = runtime::start(&exe, &subscription::config(&node, local), local)?;
    if let Some(echo) = tcp_echo {
        for (name, handshake) in [("HTTP CONNECT", http as Handshake), ("SOCKS5", socks)] {
            exchange(&echo, local, target, handshake)
                .map_err(|e| format!("{protocol} {name} 回環測試失敗。{e}"))?;
        }
    }
    if let Some(echo) = udp_echo {
        udp_exchange(echo, local, target)
            .map_err(|e| format!("{protocol} UDP 回環測試失敗。{e}"))?;
    }
    drop(client);
    drop(server);
    for p in [local, server_port] {
        TcpListener::bind((LOCAL, p)).map_err(|_| format!("測試埠 {p} 尚未釋放。"))?;
    }
    Ok(())
}

type Handshake = fn(&mut TcpStream, u16) -> io::Result<()>;

fn http(s: &mut TcpStream, port: u16) -> io::Result<()> {
    http_connect(s, (LOCAL, port).into())
}

fn http_connect(s: &mut TcpStream, dst: SocketAddr) -> io::Result<()> {
    write!(s, "CONNECT {dst} HTTP/1.1\r\nHost: {dst}\r\n\r\n")?;
    let mut header = [0; 4096];
    for n in 0..header.len() {
        s.read_exact(&mut header[n..=n])?;
        if header[..=n].ends_with(b"\r\n\r\n") {
            if header.starts_with(b"HTTP/1.1 200 ") || header.starts_with(b"HTTP/1.0 200 ") {
                return Ok(());
            }
            break;
        }
    }
    Err(io::Error::other("未收到 HTTP 200 回應。"))
}

fn socks(s: &mut TcpStream, port: u16) -> io::Result<()> {
    socks_command(s, 1, port).map(|_| ())
}

fn socks_command(s: &mut TcpStream, command: u8, port: u16) -> io::Result<[u8; 10]> {
    socks_request(s, command, port)?;
    let mut reply = [0; 10];
    s.read_exact(&mut reply)?;
    if reply[..4] != [5, 0, 0, 1] {
        return Err(io::Error::other("SOCKS5 未建立 IPv4 通道。"));
    }
    Ok(reply)
}

fn socks_request(s: &mut TcpStream, command: u8, port: u16) -> io::Result<()> {
    s.write_all(&[5, 1, 0])?;
    let mut reply = [0; 2];
    s.read_exact(&mut reply)?;
    if reply != [5, 0] {
        return Err(io::Error::other("SOCKS5 協商失敗。"));
    }
    let [hi, lo] = port.to_be_bytes();
    s.write_all(&[5, command, 0, 1, 127, 0, 0, 1, hi, lo])
}

fn control(local: u16) -> io::Result<TcpStream> {
    let s = TcpStream::connect_timeout(&SocketAddr::from((LOCAL, local)), TIMEOUT)?;
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    Ok(s)
}

fn udp_exchange(echo: UdpSocket, local: u16, target: u16) -> io::Result<()> {
    let mut control = control(local)?;
    let client = UdpSocket::bind((LOCAL, 0))?;
    client.set_read_timeout(Some(TIMEOUT))?;
    echo.set_read_timeout(Some(TIMEOUT))?;
    // RFC 1928 UDP ASSOCIATE. The TCP control channel remains open until the reply.
    let reply = socks_command(&mut control, 3, client.local_addr()?.port())?;
    assert_eq!(&reply[4..8], &LOCAL.octets());
    // Xray may allocate a separate UDP relay for each association.
    let relay = u16::from_be_bytes([reply[8], reply[9]]);
    assert_ne!(relay, 0);
    client.connect((LOCAL, relay))?;
    let [hi, lo] = target.to_be_bytes();
    let mut frame = vec![0, 0, 0, 1, 127, 0, 0, 1, hi, lo];
    frame.extend_from_slice(b"MimoTrip UDP\x00\xff");
    client.send(&frame)?;
    let mut buf = [0u8; 256];
    let (n, from) = echo.recv_from(&mut buf)?;
    assert_eq!(from.ip(), IpAddr::V4(LOCAL));
    assert_eq!(&buf[..n], &frame[10..]);
    echo.send_to(&buf[..n], from)?;
    let n = client.recv(&mut buf)?;
    assert_eq!(&buf[..n], &frame);
    Ok(())
}

fn exchange(echo: &TcpListener, local: u16, target: u16, handshake: Handshake) -> io::Result<()> {
    let mut s = control(local)?;
    handshake(&mut s, target)?;
    echo_exchange(echo, s)
}

fn echo_exchange(echo: &TcpListener, mut s: TcpStream) -> io::Result<()> {
    const MSG: &[u8] = b"MimoTrip loopback";
    s.write_all(MSG)?;

    // Bound the wait for the outbound connection without leaving a background thread.
    echo.set_nonblocking(true)?;
    let until = Instant::now() + TIMEOUT;
    let mut peer = loop {
        match echo.accept() {
            Ok((peer, _)) => break peer,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err(e),
        }
    };
    peer.set_nonblocking(false)?;
    peer.set_read_timeout(Some(TIMEOUT))?;
    peer.set_write_timeout(Some(TIMEOUT))?;
    let mut data = [0; MSG.len()];
    peer.read_exact(&mut data)?;
    peer.write_all(&data)?;
    s.read_exact(&mut data)?;
    if data != MSG {
        return Err(io::Error::other("回傳資料不符。"));
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "requires a trusted local Xray executable"]
fn vless_http_and_socks_loopback() {
    verify().unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn vmess_websocket_http_and_socks_loopback() {
    protocol_test("vmess", false).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn shadowsocks_http_and_socks_loopback() {
    protocol_test("shadowsocks", false).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn trojan_tls_http_and_socks_loopback() {
    protocol_test("trojan", false).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn vless_socks_udp_loopback() {
    protocol_test("vless", true).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn shadowsocks_socks_udp_loopback() {
    protocol_test("shadowsocks", true).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn vmess_websocket_socks_udp_loopback() {
    protocol_test("vmess", true).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn trojan_tls_socks_udp_loopback() {
    protocol_test("trojan", true).unwrap();
}

fn ordered_rules(ip: IpAddr) -> io::Result<()> {
    let exe = runtime::find_core().ok_or_else(|| io::Error::other("找不到 Xray 核心。"))?;
    let echo = TcpListener::bind((ip, 0))?;
    echo.set_nonblocking(true)?;
    let dst = echo.local_addr()?;
    let rule = if ip.is_ipv4() {
        "IP-CIDR,127.0.0.1/32"
    } else {
        "IP-CIDR6,::1/128"
    };
    for (first, second) in [("DIRECT", "REJECT"), ("REJECT", "DIRECT")] {
        let local = vacant_port()?;
        let mut cfg = json!({
            "log":{"loglevel":"none"},
            "inbounds":[{"listen":LOCAL,"port":local,"protocol":"socks","settings":{"auth":"noauth","udp":false}}],
            "outbounds":[{"tag":"proxy","protocol":"blackhole"}]
        });
        routing::apply(&mut cfg, 1, &format!("{rule},{first}\n{rule},{second}"))
            .map_err(io::Error::other)?;
        assert_eq!(cfg["outbounds"][1]["tag"], "direct");
        cfg["outbounds"][1]["settings"] = echo_only(ip, dst.port(), "tcp");
        let _client = runtime::start(&exe, &cfg, local).map_err(io::Error::other)?;
        let mut s = control(local)?;
        http_connect(&mut s, dst)?;
        if first == "DIRECT" {
            echo_exchange(&echo, s)?;
        } else {
            // Xray acknowledges CONNECT before routing. Rejection must close
            // the tunnel without a single connection to the echo service.
            let result = s
                .write_all(b"MimoTrip reject")
                .and_then(|_| s.read(&mut [0]));
            match result {
                Ok(0) => (),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionReset
                            | io::ErrorKind::ConnectionAborted
                            | io::ErrorKind::BrokenPipe
                    ) => {}
                _ => return Err(io::Error::other(format!("未拒絕連線。{result:?}"))),
            }
            assert_eq!(echo.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires a trusted local Xray executable"]
fn ordered_direct_reject_ipv4_loopback() {
    ordered_rules(LOCAL.into()).unwrap();
}

#[test]
#[ignore = "requires a trusted local Xray executable and IPv6 loopback"]
fn ordered_direct_reject_ipv6_loopback() {
    ordered_rules(Ipv6Addr::LOCALHOST.into()).unwrap();
}

fn vless_reflector(
    server_exe: &Path,
) -> Result<(runtime::Core, TcpListener, subscription::Node), Box<dyn std::error::Error>> {
    let echo = TcpListener::bind((LOCAL, 0))?;
    echo.set_nonblocking(true)?;
    let redirect = echo.local_addr()?;
    let port = vacant_port()?;
    let (inbound, node) = fixture(server_exe, "vless", port)?;
    let mut settings = echo_only(LOCAL.into(), redirect.port(), "tcp");
    settings["redirect"] = redirect.to_string().into();
    let server = runtime::start(
        server_exe,
        &json!({"log":{"loglevel":"none"},"inbounds":[inbound],
            "outbounds":[{"protocol":"freedom","settings":settings}]}),
        port,
    )?;
    Ok((server, echo, node))
}

fn domain_peer(local: u16, host: &str) -> io::Result<TcpStream> {
    let mut peer = control(local)?;
    peer.write_all(&[5, 1, 0])?;
    let mut buf = [0; 2];
    peer.read_exact(&mut buf)?;
    assert_eq!(buf, [5, 0]);
    let mut cmd = vec![5, 1, 0, 3, host.len() as u8];
    cmd.extend(host.as_bytes());
    cmd.extend(443_u16.to_be_bytes());
    peer.write_all(&cmd)?;
    let mut reply = [0; 4];
    peer.read_exact(&mut reply)?;
    assert_eq!(reply[..2], [5, 0]);
    let n = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut n = [0];
            peer.read_exact(&mut n)?;
            n[0] as usize
        }
        _ => unreachable!(),
    };
    peer.read_exact(&mut vec![0; n + 2])?;
    Ok(peer)
}

fn start_map_client(
    s: &mut crate::Session,
    engine: mimo_engine::Engine,
) -> Result<u16, Box<dyn std::error::Error>> {
    use mimo_engine::{Engine, Selection};
    let exe = runtime::find_engine(engine).ok_or("core missing")?;
    let local = vacant_port()?;
    s.profile.port = local;
    let mut cfg = s
        .profile
        .plan(Selection(Some(engine)), 15, false, false, None)?
        .config;
    if engine == Engine::Xray {
        runtime::observe(&mut cfg);
    }
    let client = runtime::start_tracked(engine, &exe, &mut cfg, local)?;
    s.core = Some((client, Instant::now()));
    s.active_engine = Some(engine);
    Ok(local)
}

#[test]
#[ignore = "requires local Xray and all four trusted desktop cores"]
fn two_group_exits_on_each_engine() -> Result<(), Box<dyn std::error::Error>> {
    use mimo_engine::Engine;
    let server_exe = runtime::find_core().ok_or("Xray missing")?;
    let mut s = crate::Session::new();
    let mut servers = vec![];
    // Each VLESS server can only send to its own, different loopback socket.
    // Observe which socket received the bytes instead of trusting a route log.
    for _ in 0..2 {
        let (server, echo, node) = vless_reflector(&server_exe)?;
        s.profile.nodes.push(node);
        servers.push((server, echo));
    }
    for (node, label) in s.profile.nodes.iter_mut().zip(["HK-01", "JP-02"]) {
        node.name = label.into();
    }
    for idx in 0..2 {
        let id = s
            .group_text(76300, idx)
            .split('\t')
            .next()
            .unwrap()
            .to_owned();
        s.act(
            46,
            idx,
            &format!("1,3;{id}\n2\nTest {idx}\nroute{idx}.test"),
        )?;
    }
    for engine in mimo_engine::ALL {
        let local = start_map_client(&mut s, engine)?;
        let mut streams = vec![];
        for idx in [1, 0, 1] {
            let mut peer = domain_peer(local, &format!("sub.route{idx}.test"))?;
            let mut buf = [0; 2];
            peer.write_all(b"group")?;
            let t = Instant::now();
            let mut upstream = loop {
                if let Ok((sock, _)) = servers[idx].1.accept() {
                    break sock;
                }
                if t.elapsed() > TIMEOUT {
                    return Err(format!("{engine:?}: expected {idx}").into());
                }
                thread::sleep(Duration::from_millis(10));
            };
            upstream.set_nonblocking(false)?;
            upstream.set_read_timeout(Some(TIMEOUT))?;
            let mut msg = [0; 5];
            upstream.read_exact(&mut msg)?;
            assert_eq!(&msg, b"group");
            upstream.write_all(b"OK")?;
            peer.read_exact(&mut buf)?;
            assert_eq!(&buf, b"OK");
            // Hold both ends until the active controller snapshot has arrived.
            streams.push((peer, upstream));
        }
        {
            let end = Instant::now() + Duration::from_secs(6);
            loop {
                s.refresh_atlas(2, "");
                let wire = &s.atlas.wire;
                if wire.contains("\t1\tHK\t")
                    && wire.contains("\t1\tJP\t")
                    && wire.contains("\tsub.route0.test\tHK-01\t×1")
                    && wire.contains("\tsub.route1.test\tJP-02\t×2")
                {
                    break;
                }
                assert!(
                    Instant::now() < end,
                    "{engine:?} map disagrees with echo servers: {wire}"
                );
                thread::sleep(Duration::from_millis(30));
            }
            s.refresh_atlas(4, "0\t0\tJP\t");
            assert!(s.atlas.wire.contains("\tsub.route1.test\tJP-02\t×2"));
            assert!(!s.atlas.wire.contains("sub.route0.test"));
            println!(
                "{}: map matched both VLESS exits and filtered the snapshot",
                engine.label()
            );
            if engine != Engine::Xray {
                // Two connections to this group, each carrying five bytes up
                // and two down. The snapshot must not double-count refreshes.
                assert!(
                    s.atlas.wire.contains("×2  ↓ 4 B  ↑ 10 B"),
                    "{}",
                    s.atlas.wire
                );
            }
        }
        s.close_atlas();
        if engine == Engine::RustLite {
            let deadline = Instant::now() + Duration::from_secs(6);
            let id = loop {
                s.connection_action(76120, "")?;
                s.core.as_mut().unwrap().0.poll_tracker();
                let rows = s.connection_rows();
                if let Some(id) = rows
                    .lines()
                    .find(|r| r.starts_with("sub.route0.test\t"))
                    .and_then(|r| r.split('\t').nth(4))
                {
                    break id.to_owned();
                }
                assert!(Instant::now() < deadline, "missing active Lite rows");
                thread::sleep(Duration::from_millis(35));
            };
            s.connection_action(76121, &id)?;
            while s.connection_state() == 4 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(15));
                s.core.as_mut().unwrap().0.poll_tracker();
            }
            assert_eq!(s.connection_state(), 2);
            // A targeted disconnect must leave the other two flows intact.
            let mut byte = [0u8; 1];
            for (i, (peer, echo)) in streams.iter_mut().enumerate() {
                use std::io::ErrorKind;
                peer.set_read_timeout(Some(TIMEOUT))?;
                if i == 1 {
                    match peer.read(&mut byte) {
                        Ok(0) => (),
                        Err(e)
                            if matches!(
                                e.kind(),
                                ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
                            ) => {}
                        other => panic!("selected stream still open: {other:?}"),
                    }
                } else {
                    peer.write_all(b"a")?;
                    echo.read_exact(&mut byte)?;
                    assert_eq!(byte, [b'a']);
                }
            }
            println!("Rust Lite: closed only the selected connection via private pipe");
        }
        drop(streams);
        s.core = None;
        s.active_engine = None;
        println!("{}: two independent VLESS exits passed", engine.label());
    }
    Ok(())
}

// Keep the executable names below Linux's 15-byte comm limit. Each client
// reaches the same domain, port and proxy node. Only the process distinguishes
// them, and asymmetric payloads expose swapped ownership or duplicate totals.
const APP_CLIENTS: [(&str, usize, usize); 2] = [("AtlasFox", 71, 251), ("AtlasMail", 113, 383)];
const APP_HOST: &str = "shared.route.test";

struct TestClient(std::process::Child);

fn copy_app_clients(dir: &Path) -> io::Result<[std::path::PathBuf; 2]> {
    let exe = std::env::current_exe()?;
    let paths =
        APP_CLIENTS.map(|(app, _, _)| dir.join(format!("{app}{}", std::env::consts::EXE_SUFFIX)));
    for path in &paths {
        std::fs::copy(&exe, path)?;
    }
    Ok(paths)
}

fn app_command(path: &Path, test: &str, local: u16) -> Command {
    let mut command = Command::new(path);
    command
        .args(["--ignored", "--exact", test, "--nocapture"])
        .env("MIMO_TEST_APP_PORT", local.to_string())
        .env_remove("MIMO_TEST_MAP_FRAME")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    command
}

impl Drop for TestClient {
    fn drop(&mut self) {
        // Reap even on a timeout or failed assertion.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn app_client(local: u16, exe: &Path) -> io::Result<()> {
    let (_, up, down) = APP_CLIENTS
        .into_iter()
        .find(|(app, _, _)| exe.file_stem().and_then(|s| s.to_str()) == Some(*app))
        .expect("unexpected app fixture name");
    let mut peer = domain_peer(local, APP_HOST)?;
    peer.set_read_timeout(Some(Duration::from_secs(25)))?;
    peer.write_all(&vec![b'u'; up])?;
    let mut reply = vec![0; down];
    peer.read_exact(&mut reply)?;
    assert_eq!(reply, vec![b'd'; down]);
    // Hold the socket while the parent observes both clients and filters them.
    let mut end = [0];
    peer.read_exact(&mut end)?;
    assert_eq!(end, [b'!']);
    Ok(())
}

fn map_app<'a>(wire: &'a str, app: &str, up: usize, down: usize) -> Option<&'a str> {
    let suffix = format!("\t1\t{down}\t{up}");
    wire.lines().find_map(|line| {
        let name = line.strip_prefix("A\t")?.strip_suffix(&suffix)?;
        let stem = name.strip_suffix(".exe").unwrap_or(name);
        stem.eq_ignore_ascii_case(app).then_some(name)
    })
}

#[test]
#[ignore = "requires local Xray and all four trusted desktop cores"]
fn per_application_routes() -> Result<(), Box<dyn std::error::Error>> {
    use mimo_engine::Engine;
    use std::{env, fs};

    if let Ok(port) = env::var("MIMO_TEST_APP_PORT") {
        return Ok(app_client(port.parse()?, &env::current_exe()?)?);
    }
    let clients = tempfile::tempdir()?;
    let paths = copy_app_clients(clients.path())?;
    let server = runtime::find_core().ok_or("Xray missing")?;
    let (_server, echo, mut node) = vless_reflector(&server)?;
    node.name = "HK-01".into();
    for engine in mimo_engine::ALL {
        let mut s = crate::Session::new();
        s.profile.nodes.push(node.clone());
        let local = start_map_client(&mut s, engine)?;
        let mut peers = Vec::new();
        for ((app, up, down), path) in APP_CLIENTS.into_iter().zip(&paths) {
            let mut child =
                TestClient(app_command(path, "loopback::per_application_routes", local).spawn()?);
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut peer = loop {
                match echo.accept() {
                    Ok((socket, _)) => break socket,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        assert!(
                            child.0.try_wait()?.is_none(),
                            "{engine:?} {app} exited early"
                        );
                        assert!(
                            Instant::now() < deadline,
                            "{engine:?} {app} did not reach the echo server"
                        );
                        thread::sleep(Duration::from_millis(15));
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            peer.set_nonblocking(false)?;
            peer.set_read_timeout(Some(TIMEOUT))?;
            peer.set_write_timeout(Some(TIMEOUT))?;
            let mut buf = vec![0; up];
            peer.read_exact(&mut buf)?;
            assert_eq!(buf, vec![b'u'; up]);
            peer.write_all(&vec![b'd'; down])?;
            peers.push((child, peer));
        }
        let xray = engine == Engine::Xray;
        let expected =
            APP_CLIENTS.map(|(name, up, down)| if xray { (name, 0, 0) } else { (name, up, down) });
        let deadline = Instant::now() + Duration::from_secs(9);
        loop {
            s.refresh_atlas(2, "");
            let wire = &s.atlas.wire;
            if expected
                .iter()
                .all(|&(name, up, down)| map_app(wire, name, up, down).is_some())
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{engine:?}: missing app or mismatched byte counts: {wire}"
            );
            thread::sleep(Duration::from_millis(35));
        }
        let snapshot = s.atlas.wire.clone();
        let rows = |text: &str| text.lines().filter(|r| r.starts_with("R\t")).count();
        assert_eq!(
            rows(&snapshot),
            2,
            "{engine:?}: shared destination collapsed: {snapshot}"
        );
        assert!(
            snapshot.starts_with(if xray { "H\t2\t1\t" } else { "H\t2\t2\t" }),
            "{snapshot}"
        );
        for (name, up, down) in expected {
            let app = map_app(&snapshot, name, up, down).unwrap();
            s.refresh_atlas(4, &format!("0\t0\t\t\t{app}"));
            let wire = &s.atlas.wire;
            assert_eq!(rows(wire), 1, "{engine:?} {app}: {wire}");
            assert_eq!(wire.split('\t').nth(4), Some("1"), "{wire}");
            let info = if xray {
                "×1".into()
            } else {
                format!("×1  ↓ {down} B  ↑ {up} B")
            };
            assert!(
                wire.contains(&format!("\t{APP_HOST}\tHK-01\t{info}\nD\t{app}\t")),
                "{engine:?} {app}: {wire}"
            );
            assert!(
                wire.lines()
                    .any(|line| line == format!("S\t2\t0\t{down}\t{up}")),
                "{wire}"
            );
        }
        for (mut child, mut peer) in peers {
            peer.write_all(b"!")?;
            assert!(
                child.0.wait()?.success(),
                "{engine:?}: incorrect app payload"
            );
        }
        if engine == Engine::RustLite
            && let Some(file) = env::var_os("MIMO_TEST_MAP_FRAME")
        {
            fs::File::create_new(file)?.write_all(snapshot.as_bytes())?;
        }
        println!(
            "{}: two distinct TCP clients, shared host and independent app filters passed",
            engine.label()
        );
    }
    Ok(())
}

// SOCKS clients always request the very same numeric loopback address. Direct
// connects there, while the two VLESS fixtures redirect to different sockets.
// A refusal must be explicit or close a negotiated socket, never just time out.
fn firewall_client(local: u16, target: u16, block: bool) -> io::Result<()> {
    let mut peer = control(local)?;
    socks_request(&mut peer, 1, target)?;
    let mut exchange = || -> io::Result<()> {
        let mut reply = [0; 10];
        peer.read_exact(&mut reply)?;
        assert_eq!(reply[0], 5);
        if reply[1] != 0 {
            assert!(block, "unexpected SOCKS refusal: {reply:?}");
            return Ok(());
        }
        assert_eq!(reply[3], 1);
        peer.write_all(b"q")?;
        let mut byte = [0];
        peer.read_exact(&mut byte)?;
        assert!(!block);
        assert_eq!(byte, [b'r']);
        Ok(())
    };
    match exchange() {
        Err(e)
            if block
                && matches!(
                    e.kind(),
                    io::ErrorKind::UnexpectedEof
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::BrokenPipe
                ) =>
        {
            Ok(())
        }
        other => other,
    }
}

#[test]
#[ignore = "requires all four trusted desktop cores on loopback"]
fn per_application_firewall() -> Result<(), Box<dyn std::error::Error>> {
    use mimo_engine::{Engine, Selection};
    use std::env;
    if let Ok(port) = env::var("MIMO_TEST_APP_PORT") {
        return Ok(firewall_client(
            port.parse()?,
            env::var("MIMO_TEST_ECHO_PORT")?.parse()?,
            env::var_os("MIMO_TEST_BLOCK").is_some(),
        )?);
    }
    let clients = tempfile::tempdir()?;
    let paths = copy_app_clients(clients.path())?;
    let selected = paths[0].file_name().unwrap().to_str().unwrap();
    let xray = runtime::find_core().ok_or("Xray missing")?;
    let (_primary, primary, first) = vless_reflector(&xray)?;
    let (_secondary, secondary, second) = vless_reflector(&xray)?;
    let direct = TcpListener::bind((LOCAL, 0))?;
    direct.set_nonblocking(true)?;
    let target = direct.local_addr()?.port();
    let sinks = [
        ("direct", direct),
        ("default", primary),
        ("pinned", secondary),
    ];

    for engine in mimo_engine::ALL {
        let mut s = crate::Session::new();
        let local = vacant_port()?;
        s.profile.port = local;
        s.profile.nodes = vec![first.clone(), second.clone()];
        s.profile.mode = 1;
        s.profile.rules = "MATCH,PROXY".into();
        s.profile.engine = Selection(Some(engine));
        s.profile.metered = false;
        let options = s.group_text(76300, 0);
        let binding = options.lines().nth(1).unwrap().split('\t').next().unwrap();

        // Verify both programs after each live edit, including unchanged
        // fallback behaviour for the program not selected in the map.
        let verify = |s: &mut crate::Session, expected: &str| -> io::Result<()> {
            let deadline = Instant::now() + Duration::from_secs(15);
            while s.pending.is_some() {
                assert!(Instant::now() < deadline, "{engine:?} {}", s.status);
                thread::sleep(Duration::from_millis(15));
                s.poll();
            }
            assert!(!s.error && s.core.is_some(), "{engine:?} {}", s.status);
            assert_eq!(s.profile.engine, Selection(Some(engine)));
            assert_eq!(s.profile.rules, "MATCH,PROXY");
            assert_eq!(s.profile.port, local);
            if engine == Engine::RustLite && expected != "default" {
                assert!(matches!(
                    s.active_engine,
                    Some(Engine::Xray | Engine::SingBox | Engine::Mihomo)
                ));
            } else {
                assert_eq!(s.active_engine, Some(engine));
            }
            if s.active_engine == Some(Engine::Mihomo) {
                // The mixed port is bound before the rule table is installed.
                thread::sleep(Duration::from_millis(350));
            }
            for (path, route) in paths.iter().zip([expected, "default"]) {
                let mut cmd = app_command(path, "loopback::per_application_firewall", local);
                cmd.env("MIMO_TEST_ECHO_PORT", target.to_string())
                    .env_remove("MIMO_TEST_BLOCK");
                if route == "block" {
                    cmd.env("MIMO_TEST_BLOCK", "1");
                }
                let mut child = TestClient(cmd.spawn()?);
                let until = Instant::now() + Duration::from_secs(8);
                let mut arrived = false;
                loop {
                    let exited = child.0.try_wait()?;
                    for (name, listener) in &sinks {
                        let mut sock = match listener.accept() {
                            Ok((sock, _)) => sock,
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                            Err(e) => return Err(e),
                        };
                        assert_eq!(*name, route, "{engine:?} {path:?} misrouted");
                        assert!(!arrived, "{engine:?} duplicate connection");
                        arrived = true;
                        sock.set_nonblocking(false)?;
                        sock.set_read_timeout(Some(TIMEOUT))?;
                        sock.set_write_timeout(Some(TIMEOUT))?;
                        let mut byte = [0];
                        sock.read_exact(&mut byte)?;
                        assert_eq!(byte, [b'q']);
                        sock.write_all(b"r")?;
                    }
                    if let Some(status) = exited {
                        assert!(status.success(), "{engine:?} {path:?} {route}: {status}");
                        assert_eq!(arrived, route != "block", "{engine:?} {path:?} {route}");
                        break;
                    }
                    assert!(Instant::now() < until, "{engine:?} {path:?} {route}");
                    thread::sleep(Duration::from_millis(10));
                }
            }
            Ok(())
        };
        s.act(4, 0, "")?;
        verify(&mut s, "default")?;
        let original = s.core.as_ref().unwrap().0.id();
        let app = format!("{selected}\t");
        if let Err(e) = s.act(76700, 13, &app) {
            if cfg!(target_os = "macos")
                && matches!(engine, Engine::Mihomo | Engine::SingBox)
                && e.contains("macOS")
                || cfg!(target_os = "linux")
                    && matches!(engine, Engine::Mihomo | Engine::Xray)
                    && e.contains("Linux")
            {
                assert!(s.pending.is_none() && s.app_rules_wire().is_empty());
                assert_eq!(s.core.as_ref().unwrap().0.id(), original);
                verify(&mut s, "default")?;
                println!(
                    "{}: unsupported process lookup refused without changing routes",
                    engine.label()
                );
                continue;
            }
            return Err(e.into());
        }
        verify(&mut s, "block")?;
        let enforcing = s.active_engine.unwrap();
        if engine == Engine::RustLite && std::env::var_os("MIMO_TEST_WALL_TIMER").is_some() {
            let start = Instant::now();
            while !s.profile.apps.empty() {
                assert!(start.elapsed() < Duration::from_secs(325));
                thread::sleep(Duration::from_millis(250));
                s.poll();
            }
            assert!(start.elapsed() >= Duration::from_secs(280));
            println!(
                "Live five-minute expiry and restart took {:?} after initial verification",
                start.elapsed()
            );
        } else {
            s.expire_app_rules(Instant::now() + Duration::from_secs(310));
        }
        verify(&mut s, "default")?;
        if engine == Engine::RustLite {
            println!(
                "Rust Lite preference: {} enforced the timed block, then Rust Lite resumed",
                enforcing.label()
            );
            continue;
        }
        s.act(76700, 1, &app)?;
        verify(&mut s, "direct")?;
        s.act(76700, 2, &format!("{app}{binding}"))?;
        verify(&mut s, "pinned")?;
        s.act(76700, 13, &app)?;
        verify(&mut s, "block")?;
        s.expire_app_rules(Instant::now() + Duration::from_secs(310));
        verify(&mut s, "pinned")?;
        s.act(76700, 0, &app)?;
        verify(&mut s, "default")?;
        println!(
            "{}: direct, pinned, block, expiry and removal isolated by app",
            engine.label()
        );
    }
    Ok(())
}
