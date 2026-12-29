//! A short-lived SOCKS5 CONNECT relay for one trusted peer. The core remains
//! on loopback. RFC 1929 authenticates the peer but does not encrypt the LAN.
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};
use zeroize::Zeroizing;

const LIFETIME: Duration = Duration::from_secs(15 * 60);
const HANDSHAKE: Duration = Duration::from_secs(4);
// On Windows shutdown() doesn't always wake an already-blocked recv().
const IO_SLICE: Duration = Duration::from_millis(150);
const CONCURRENT: usize = 12;
const BURST: usize = 36;
const WINDOW: Duration = Duration::from_secs(5);
const USER: &[u8] = b"mimo";

pub(super) fn local_ip() -> Option<Ipv4Addr> {
    // UDP connect performs local route selection without sending a packet.
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()? {
        SocketAddr::V4(addr) if addr.ip().is_private() => Some(*addr.ip()),
        _ => None,
    }
}

fn password() -> io::Result<Zeroizing<String>> {
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut out = Zeroizing::new(String::with_capacity(16));
    let mut random = Zeroizing::new([0u8; 32]);
    let rng = SystemRandom::new();
    loop {
        rng.fill(&mut *random)
            .map_err(|_| io::Error::other("No randomness"))?;
        for &b in random.iter().filter(|&&b| b < 248) {
            out.push(CHARS[usize::from(b) % CHARS.len()] as char);
            if out.len() == 16 {
                return Ok(out);
            }
        }
    }
}

pub(super) struct Share {
    addr: SocketAddr,
    password: Zeroizing<String>,
    since: Clock,
    live: Arc<AtomicBool>,
    listener: Option<JoinHandle<()>>,
}

// Some platforms pause their monotonic clocks across sleep. Expire on either
// clock, so a laptop cannot wake into an hours-old sharing session.
#[derive(Clone, Copy)]
struct Clock(Instant, SystemTime);

impl Clock {
    fn remaining(self) -> Duration {
        let elapsed = self.0.elapsed().max(self.1.elapsed().unwrap_or_default());
        LIFETIME.saturating_sub(elapsed)
    }
}

impl Share {
    pub(super) fn start(ip: Ipv4Addr, peer: Ipv4Addr, port: u16) -> io::Result<Self> {
        if !ip.is_private()
            || !peer.is_private()
            || ip == peer
            || port == 0
            || local_ip() != Some(ip)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Self::listen(TcpListener::bind((ip, 0))?, peer, port)
    }

    fn listen(listener: TcpListener, peer: Ipv4Addr, port: u16) -> io::Result<Self> {
        let addr = listener.local_addr()?;
        listener.set_nonblocking(true)?;
        let password = password()?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, password.as_bytes());
        let verifier = hmac::sign(&key, USER);
        let since = Clock(Instant::now(), SystemTime::now());
        let live = Arc::new(AtomicBool::new(true));
        let active = live.clone();
        let worker = thread::Builder::new().spawn(move || {
            let mut workers = Vec::<Worker>::new();
            let mut window = Instant::now();
            let mut attempts = 0;
            while active.load(Ordering::Acquire) && !since.remaining().is_zero() {
                if window.elapsed() >= WINDOW {
                    if !addr.ip().is_loopback()
                        && local_ip().map(std::net::IpAddr::V4) != Some(addr.ip())
                    {
                        break;
                    }
                    window = Instant::now();
                    attempts = 0;
                }
                workers.retain(|w| !w.handle.is_finished());
                match listener.accept() {
                    Ok((socket, remote)) => {
                        if remote.ip() != peer || workers.len() >= CONCURRENT || attempts >= BURST {
                            // Avoid spinning under a flood of refused connections.
                            thread::park_timeout(Duration::from_millis(10));
                            continue;
                        }
                        attempts += 1;
                        if let Ok(w) = Worker::spawn(socket, port, verifier, active.clone()) {
                            workers.push(w);
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        thread::park_timeout(Duration::from_millis(50));
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => break,
                }
            }
            active.store(false, Ordering::Release);
            drop(listener);
            for w in &workers {
                w.sockets.close();
            }
            for w in workers {
                let _ = w.handle.join();
            }
        })?;
        Ok(Self {
            addr,
            password,
            since,
            live,
            listener: Some(worker),
        })
    }

    pub(super) fn address(&self) -> String {
        self.addr.to_string()
    }
    pub(super) fn password(&self) -> &str {
        self.password.as_str()
    }
    pub(super) fn active(&self) -> bool {
        self.live.load(Ordering::Acquire)
            && !self.since.remaining().is_zero()
            && self.listener.as_ref().is_some_and(|h| !h.is_finished())
    }
    pub(super) fn minutes(&self) -> u64 {
        if self.active() {
            self.since.remaining().as_millis().div_ceil(60_000) as u64
        } else {
            0
        }
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        if let Some(h) = self.listener.take() {
            h.thread().unpark();
            let _ = h.join();
        }
    }
}

struct Worker {
    sockets: Arc<Sockets>,
    handle: JoinHandle<()>,
}

impl Worker {
    fn spawn(
        client: TcpStream,
        port: u16,
        verifier: hmac::Tag,
        live: Arc<AtomicBool>,
    ) -> io::Result<Self> {
        client.set_nonblocking(false)?;
        let sockets = Arc::new(Sockets {
            client,
            core: OnceLock::new(),
        });
        let pair = sockets.clone();
        let handle = thread::Builder::new().spawn(move || {
            let _ = pair.serve(port, verifier, &live);
            pair.close();
        })?;
        Ok(Self { sockets, handle })
    }
}

struct Sockets {
    client: TcpStream,
    core: OnceLock<TcpStream>,
}

impl Sockets {
    fn close(&self) {
        let _ = self.client.shutdown(Shutdown::Both);
        if let Some(stream) = self.core.get() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    fn serve(&self, port: u16, verifier: hmac::Tag, live: &AtomicBool) -> io::Result<()> {
        let deadline = Deadline(Instant::now() + HANDSHAKE, live);
        let mut client = &self.client;
        client.set_write_timeout(Some(IO_SLICE))?;
        authenticate(client, verifier, deadline)?;
        let mut request = [0u8; 262];
        read_until(client, &mut request[..4], deadline)?;
        if request[0] != 5 || request[2] != 0 {
            return reject(client, 1);
        }
        if request[1] != 1 {
            return reject(client, 7);
        }
        let n = match address_len(client, &mut request, deadline)? {
            Some(n) => n,
            None => return reject(client, 8),
        };
        if request[n - 2..n] == [0, 0] || !allowed_destination(&request[..n]) {
            return reject(client, 2);
        }
        // The only outgoing socket is to our own loopback SOCKS listener.
        let target = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let Ok(upstream) = TcpStream::connect_timeout(&target, IO_SLICE) else {
            return reject(client, 5);
        };
        let mut core = self.core.get_or_init(|| upstream);
        if !live.load(Ordering::Acquire) {
            return Ok(());
        }
        core.set_write_timeout(Some(IO_SLICE))?;
        core.write_all(&[5, 1, 0])?;
        let mut response = [0u8; 262];
        read_until(core, &mut response[..2], deadline)?;
        if response[..2] != [5, 0] {
            return reject(client, 1);
        }
        core.write_all(&request[..n])?;
        read_until(core, &mut response[..4], deadline)?;
        if response[0] != 5 || response[2] != 0 || response[1] != 0 {
            return reject(
                client,
                if (1..=8).contains(&response[1]) {
                    response[1]
                } else {
                    1
                },
            );
        }
        if address_len(core, &mut response, deadline)?.is_none() {
            return reject(client, 1);
        }
        // Don't disclose the core's local bind address to the peer.
        client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
        for s in [client, core] {
            s.set_read_timeout(Some(IO_SLICE))?;
        }
        thread::scope(|scope| -> io::Result<()> {
            thread::Builder::new().spawn_scoped(scope, || pump(client, core, live))?;
            pump(core, client, live);
            Ok(())
        })
    }
}

fn retry(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
    )
}

fn pump(mut from: &TcpStream, mut to: &TcpStream, live: &AtomicBool) {
    let mut buf = [0u8; 16 * 1024];
    'copy: while live.load(Ordering::Acquire) {
        let n = match from.read(&mut buf) {
            Ok(0) => {
                let _ = to.shutdown(Shutdown::Write);
                return;
            }
            Ok(n) => n,
            Err(e) if retry(&e) => continue,
            _ => break,
        };
        let mut data = &buf[..n];
        let until = Instant::now() + Duration::from_secs(30);
        while !data.is_empty() {
            if !live.load(Ordering::Acquire) || Instant::now() >= until {
                break 'copy;
            }
            match to.write(data) {
                Ok(0) => break 'copy,
                Ok(n) => data = &data[n..],
                Err(e) if retry(&e) => continue,
                Err(_) => break 'copy,
            }
        }
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

fn reject(mut client: &TcpStream, code: u8) -> io::Result<()> {
    client.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0])
}

#[derive(Clone, Copy)]
struct Deadline<'a>(Instant, &'a AtomicBool);

fn read_until(
    mut stream: &TcpStream,
    mut bytes: &mut [u8],
    deadline: Deadline<'_>,
) -> io::Result<()> {
    while !bytes.is_empty() {
        let remaining = deadline.0.saturating_duration_since(Instant::now());
        if remaining.is_zero() || !deadline.1.load(Ordering::Acquire) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(remaining.min(IO_SLICE)))?;
        let n = match stream.read(bytes) {
            Err(e) if retry(&e) => continue,
            other => other?,
        };
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        bytes = &mut bytes[n..];
    }
    Ok(())
}

fn authenticate(
    mut client: &TcpStream,
    verifier: hmac::Tag,
    deadline: Deadline<'_>,
) -> io::Result<()> {
    let mut bytes = Zeroizing::new([0u8; 255]);
    read_until(client, &mut bytes[..2], deadline)?;
    let methods = usize::from(bytes[1]);
    if bytes[0] != 5 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    read_until(client, &mut bytes[..methods], deadline)?;
    if !bytes[..methods].contains(&2) {
        client.write_all(&[5, 255])?;
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    client.write_all(&[5, 2])?;
    read_until(client, &mut bytes[..2], deadline)?;
    let n = usize::from(bytes[1]);
    let valid = bytes[0] == 1;
    read_until(client, &mut bytes[..n], deadline)?;
    let valid = valid && &bytes[..n] == USER;
    read_until(client, &mut bytes[..1], deadline)?;
    let n = usize::from(bytes[0]);
    read_until(client, &mut bytes[..n], deadline)?;
    let key = hmac::Key::new(hmac::HMAC_SHA256, &bytes[..n]);
    if !valid || n != 16 || hmac::verify(&key, USER, verifier.as_ref()).is_err() {
        client.write_all(&[1, 1])?;
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    client.write_all(&[1, 0])
}

fn address_len(
    stream: &TcpStream,
    buf: &mut [u8; 262],
    deadline: Deadline<'_>,
) -> io::Result<Option<usize>> {
    let (start, n) = match buf[3] {
        1 => (4, 10),
        4 => (4, 22),
        3 => {
            read_until(stream, &mut buf[4..5], deadline)?;
            if buf[4] == 0 {
                return Ok(None);
            }
            (5, 7 + usize::from(buf[4]))
        }
        _ => return Ok(None),
    };
    read_until(stream, &mut buf[start..n], deadline)?;
    Ok(Some(n))
}

// Exclude literal local destinations. Domain resolution remains with the core;
// this is a convenience for a trusted device, not a DNS policy sandbox.
fn allowed_destination(request: &[u8]) -> bool {
    match request[3] {
        1 => {
            let ip = Ipv4Addr::new(request[4], request[5], request[6], request[7]);
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.octets()[0] == 0)
        }
        4 => {
            let ip = Ipv6Addr::from(<[u8; 16]>::try_from(&request[4..20]).unwrap());
            !(ip.is_unspecified()
                || ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_multicast()
                || ip.is_unicast_link_local()
                || ip.to_ipv4().is_some())
        }
        3 => {
            let Ok(raw) = std::str::from_utf8(&request[5..request.len() - 2]) else {
                return false;
            };
            let host = raw.trim_end_matches('.').to_ascii_lowercase();
            host.split('.').all(|s| {
                !s.is_empty()
                    && s.len() <= 63
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }) && host
                .rsplit('.')
                .next()
                .is_some_and(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
                && !matches!(host.as_str(), "localhost" | "local")
                && !host.ends_with(".localhost")
                && !host.ends_with(".local")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
    const WAIT: Duration = Duration::from_secs(3);

    // The test seam accepts an already-bound loopback listener. Never call
    // local_ip() or enable a LAN interface from a unit test.
    fn fixture() -> (Share, TcpListener) {
        let core = TcpListener::bind((LOCAL, 0)).unwrap();
        core.set_nonblocking(true).unwrap();
        let listener = TcpListener::bind((LOCAL, 0)).unwrap();
        let share = Share::listen(listener, LOCAL, core.local_addr().unwrap().port()).unwrap();
        assert_eq!(share.addr.ip(), LOCAL);
        assert_eq!(share.password().len(), 16);
        assert!(share.password().bytes().all(|b| b.is_ascii_alphanumeric()));
        (share, core)
    }

    fn connect(share: &Share) -> TcpStream {
        let s = TcpStream::connect_timeout(&share.addr, WAIT).unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        s.set_write_timeout(Some(WAIT)).unwrap();
        s
    }

    fn auth(client: &mut TcpStream, password: &[u8]) -> u8 {
        client.write_all(&[5, 2, 0, 2]).unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 2]);
        client.write_all(b"\x01\x04mimo\x10").unwrap();
        client.write_all(password).unwrap();
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply[0], 1);
        reply[1]
    }

    fn closed(stream: &mut TcpStream) {
        match stream.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted
                ) => {}
            _ => panic!("relay socket still open"),
        }
    }

    #[test]
    fn forwards_domain_to_core_and_stops_open_sessions_on_drop() {
        let (share, core) = fixture();
        assert!(share.active());
        assert_eq!(share.minutes(), 15);
        let addr = share.addr;
        let mut client = connect(&share);
        assert_eq!(auth(&mut client, share.password().as_bytes()), 0);
        let request = b"\x05\x01\x00\x03\x0cedge.invalid\x01\xbb";
        client.write_all(request).unwrap();
        let deadline = Instant::now() + WAIT;
        let mut upstream = loop {
            match core.accept() {
                Ok((s, remote)) => {
                    assert_eq!(remote.ip(), LOCAL);
                    break s;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(_) => panic!("no connection to the loopback core"),
            }
        };
        upstream.set_nonblocking(false).unwrap();
        upstream.set_read_timeout(Some(WAIT)).unwrap();
        let mut greeting = [0; 3];
        upstream.read_exact(&mut greeting).unwrap();
        assert_eq!(greeting, [5, 1, 0]);
        upstream.write_all(&[5, 0]).unwrap();
        let mut received = [0; 19];
        upstream.read_exact(&mut received).unwrap();
        assert_eq!(&received, request);
        upstream
            .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 1, 2])
            .unwrap();
        let mut response = [0; 10];
        client.read_exact(&mut response).unwrap();
        assert_eq!(response, [5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        let mut payload = [0; 4];
        client.write_all(b"ping").unwrap();
        upstream.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"ping");
        upstream.write_all(b"pong").unwrap();
        client.read_exact(&mut payload).unwrap();
        assert_eq!(&payload, b"pong");
        let mut stalled = connect(&share);
        stalled.write_all(&[5, 1, 2]).unwrap();
        stalled.read_exact(&mut payload[..2]).unwrap();
        drop(share);
        closed(&mut stalled);
        closed(&mut client);
        closed(&mut upstream);
        assert!(TcpStream::connect_timeout(&addr, Duration::from_millis(150)).is_err());
    }

    #[test]
    fn requires_auth_and_connect_before_contacting_the_core() {
        let (share, core) = fixture();
        let mut client = connect(&share);
        client.write_all(&[5, 1, 0]).unwrap();
        let mut reply = [0; 2];
        client.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 255]);
        closed(&mut client);
        let mut wrong = connect(&share);
        assert_eq!(auth(&mut wrong, b"!!!!!!!!!!!!!!!!"), 1);
        closed(&mut wrong);
        for (msg, reason) in [
            (&[5, 3, 0, 1][..], 7),
            (&[5, 2, 0, 1][..], 7),
            (&[5, 1, 0, 1, 127, 0, 0, 1, 0, 80][..], 2),
            (&b"\x05\x01\x00\x03\x09localhost\x00\x50"[..], 2),
        ] {
            let mut s = connect(&share);
            assert_eq!(auth(&mut s, share.password().as_bytes()), 0);
            s.write_all(msg).unwrap();
            let mut error = [0; 10];
            s.read_exact(&mut error).unwrap();
            assert_eq!(error[1], reason);
            closed(&mut s);
        }
        assert_eq!(core.accept().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn rejects_other_peers_and_invalid_bind_addresses() {
        let peer = Ipv4Addr::new(192, 168, 1, 2);
        for (ip, remote) in [
            (LOCAL, peer),
            (Ipv4Addr::UNSPECIFIED, peer),
            (peer, peer),
            (peer, LOCAL),
        ] {
            assert!(Share::start(ip, remote, 10818).is_err());
        }
        let listener = TcpListener::bind((LOCAL, 0)).unwrap();
        let share = Share::listen(listener, peer, 10818).unwrap();
        closed(&mut connect(&share));
    }

    #[test]
    fn resume_after_expiry_has_no_remaining_lease() {
        let clock = Clock(Instant::now(), SystemTime::now() - LIFETIME);
        assert!(clock.remaining().is_zero());
    }
}
