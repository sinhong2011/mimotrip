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

fn vacant_port() -> io::Result<u16> {
    // The application's HTTP/SOCKS listener needs both TCP and UDP.
    let tcp = TcpListener::bind((LOCAL, 0))?;
    let port = tcp.local_addr()?.port();
    let _udp = UdpSocket::bind((LOCAL, port))?;
    Ok(port)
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
    s.write_all(&[5, 1, 0])?;
    let mut reply = [0; 10];
    s.read_exact(&mut reply[..2])?;
    if reply[..2] != [5, 0] {
        return Err(io::Error::other("SOCKS5 協商失敗。"));
    }
    let [hi, lo] = port.to_be_bytes();
    s.write_all(&[5, command, 0, 1, 127, 0, 0, 1, hi, lo])?;
    s.read_exact(&mut reply)?;
    if reply[..4] != [5, 0, 0, 1] {
        return Err(io::Error::other("SOCKS5 未建立 IPv4 通道。"));
    }
    Ok(reply)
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
