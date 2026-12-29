//! Synthetic loopback-only test. No saved profiles, DNS, VPN or external endpoints.
use super::*;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
    thread,
    time::{Duration, Instant},
};
const LO: Ipv4Addr = Ipv4Addr::LOCALHOST;
const BLOCK: usize = 65536;
const N: usize = 512;
const TIME: Duration = Duration::from_secs(4);

pub fn prepare(e: Engine) -> Result<(u16, Plan), String> {
    let port = (0..8)
        .find_map(|_| {
            let listener = TcpListener::bind((LO, 0)).ok()?;
            let port = listener.local_addr().ok()?.port();
            UdpSocket::bind((LO, port)).ok().map(|_| port)
        })
        .ok_or("無法分配本機 TCP 和 UDP 埠")?;
    let mut plan = Request {
        node: None,
        mode: 2,
        rules: "",
        inbound: Inbound::Mixed(port),
        selection: Selection(Some(e)),
        available: e.mask(),
        xray_stats: false,
    }
    .plan()?;
    // Even another local process that reaches the ephemeral port may not send traffic off-device.
    let cfg = &mut plan.config;
    match e {
        Engine::Xray | Engine::RustLite => {
            cfg["outbounds"] = json!([{"protocol":"blackhole","tag":"deny"},{"protocol":"freedom","tag":"direct"}]);
            cfg["routing"] = json!({"domainStrategy":"AsIs","rules":[{"type":"field","ip":["127.0.0.1/32"],"outboundTag":"direct"}]});
        }
        Engine::SingBox => {
            cfg["route"]["rules"] = json!([{"ip_cidr":["127.0.0.1/32"],"action":"route","outbound":"direct"},{"action":"reject"}])
        }
        Engine::Mihomo => {
            cfg["rules"] = json!(["IP-CIDR,127.0.0.1/32,DIRECT,no-resolve", "MATCH,REJECT"])
        }
    }
    Ok((port, plan))
}
const CONNECT: u8 = 1;
const UDP_ASSOCIATE: u8 = 3;
const UDP_WAIT: Duration = Duration::from_secs(1);
fn socks(port: u16, command: u8, peer: u16) -> io::Result<(TcpStream, u16)> {
    let timeout = if command == UDP_ASSOCIATE {
        UDP_WAIT
    } else {
        TIME
    };
    let mut c = TcpStream::connect_timeout(&(LO, port).into(), timeout)?;
    c.set_read_timeout(Some(timeout))?;
    c.set_write_timeout(Some(timeout))?;
    c.write_all(&[5, 1, 0])?;
    let mut ack = [0u8; 2];
    c.read_exact(&mut ack)?;
    if ack != [5, 0] {
        return Err(io::Error::other("SOCKS greeting"));
    }
    c.write_all(&[
        5,
        command,
        0,
        1,
        127,
        0,
        0,
        1,
        (peer >> 8) as u8,
        peer as u8,
    ])?;
    let mut head = [0u8; 4];
    c.read_exact(&mut head)?;
    if head[..3] != [5, 0, 0] {
        return Err(if command == UDP_ASSOCIATE {
            io::Error::new(io::ErrorKind::Unsupported, "核心拒絕 SOCKS5 UDP ASSOCIATE")
        } else {
            io::Error::other("SOCKS denied")
        });
    }
    let mut buf = [0u8; 257];
    let len = match head[3] {
        1 => 6,
        4 => 18,
        3 => {
            c.read_exact(&mut buf[..1])?;
            buf[0] as usize + 2
        }
        _ => return Err(io::Error::other("SOCKS ATYP")),
    };
    c.read_exact(&mut buf[..len])?;
    let bound = u16::from_be_bytes([buf[len - 2], buf[len - 1]]);
    // Never resolve a relay hostname or send packets to the address supplied
    // by the core. A wildcard bound address means the same local control peer.
    if command == UDP_ASSOCIATE
        && (head[3] != 1 || bound < 1024 || (buf[..4] != LO.octets() && buf[..4] != [0; 4]))
    {
        return Err(io::Error::other("核心未提供可用的本機 UDP 中繼埠"));
    }
    Ok((c, bound))
}

/// Measure one full round trip per packet. The responder runs inline so no
/// thread can outlive the association. Count payload bytes once, excluding
/// SOCKS headers and the return leg.
pub fn udp(port: u16) -> io::Result<Value> {
    use std::hash::{BuildHasher, RandomState};
    const PACKETS: usize = 31;
    const PAYLOAD: usize = 1024;
    const HEADER: usize = 10;
    let client = UdpSocket::bind((LO, 0))?;
    let echo = UdpSocket::bind((LO, 0))?;
    for socket in [&client, &echo] {
        socket.set_read_timeout(Some(UDP_WAIT))?;
        socket.set_write_timeout(Some(UDP_WAIT))?;
    }
    let (_control, relay) = socks(port, UDP_ASSOCIATE, client.local_addr()?.port())?;
    client.connect((LO, relay))?;
    let [hi, lo] = echo.local_addr()?.port().to_be_bytes();
    let mut frame = [0xa5; HEADER + PAYLOAD];
    frame[..HEADER].copy_from_slice(&[0, 0, 0, 1, 127, 0, 0, 1, hi, lo]);
    let seed = RandomState::new();
    let mut buf = [0; HEADER + PAYLOAD + 1];
    let mut samples = [0u64; PACKETS];
    let deadline = Instant::now() + TIME;
    for (seq, sample) in samples.iter_mut().enumerate() {
        if Instant::now() >= deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        frame[HEADER..HEADER + 8].copy_from_slice(&seed.hash_one(seq).to_be_bytes());
        let start = Instant::now();
        client.send(&frame)?;
        let (n, from) = echo.recv_from(&mut buf)?;
        if from.ip() != LO || buf[..n] != frame[HEADER..] {
            return Err(io::Error::other("UDP 來源或內容不符"));
        }
        echo.send_to(&buf[..n], from)?;
        let n = client.recv(&mut buf)?;
        if buf[..n] != frame {
            return Err(io::Error::other("UDP 回應標頭或內容不符"));
        }
        *sample = start.elapsed().as_micros() as u64;
    }
    samples.sort_unstable();
    Ok(
        json!({"udp_packets":PACKETS,"udp_bytes":PACKETS*PAYLOAD,"udp_median_us":samples[PACKETS/2]}),
    )
}

pub fn transfer(port: u16) -> io::Result<Value> {
    let listener = TcpListener::bind((LO, 0))?;
    listener.set_nonblocking(true)?;
    let start = Instant::now();
    let dst = listener.local_addr()?.port();
    let (mut client, mut peer) = 'ready: loop {
        if start.elapsed() >= TIME {
            return Err(io::Error::other("readiness timeout"));
        }
        if let Ok((mut c, _)) = socks(port, CONNECT, dst) {
            let _ = c.write_all(b"MIMO");
            let wait = Instant::now();
            while wait.elapsed() < Duration::from_millis(200) {
                if let Ok((mut p, _)) = listener.accept() {
                    p.set_nonblocking(false)?;
                    p.set_read_timeout(Some(TIME))?;
                    p.set_write_timeout(Some(TIME))?;
                    let mut token = [0; 4];
                    p.read_exact(&mut token)?;
                    if &token != b"MIMO" {
                        return Err(io::Error::other("unexpected peer"));
                    }
                    break 'ready (c, p);
                }
                thread::sleep(Duration::from_millis(1));
            }
        }
        thread::sleep(Duration::from_millis(20));
    };
    let ready = start.elapsed().as_micros() as u64;
    let clock = Instant::now();
    let writer = thread::spawn(move || -> io::Result<()> {
        let mut data = vec![0; BLOCK];
        for i in 0..N {
            data.fill(i as u8);
            data[..8].copy_from_slice(&(i as u64).to_be_bytes());
            peer.write_all(&data)?
        }
        Ok(())
    });
    let mut got = vec![0; BLOCK];
    let verified = (|| -> io::Result<()> {
        for i in 0..N {
            client.read_exact(&mut got)?;
            if got[..8] != (i as u64).to_be_bytes() || got[8..].iter().any(|b| *b != i as u8) {
                return Err(io::Error::other("invalid bytes"));
            }
        }
        Ok(())
    })();
    drop(client);
    let written = writer.join().map_err(|_| io::Error::other("writer"))?;
    verified?;
    written?;
    let elapsed = clock.elapsed();
    Ok(
        json!({"bytes":BLOCK*N,"transfer_us":elapsed.as_micros() as u64,"mib_per_s":32.0/elapsed.as_secs_f64(),"connect_us":ready}),
    )
}
