//! A foreground-only snapshot of TCP clients of the local mixed proxy.
//! The OS can tell us which app owns the client socket, not its target or byte count.
#[cfg(any(windows, target_os = "linux", test))]
use std::net::Ipv4Addr;
use std::{
    io,
    net::SocketAddrV4,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};

const LIMIT: usize = 100;
const INTERVAL: Duration = Duration::from_secs(2);

#[derive(PartialEq, Eq)]
struct Client {
    app: String,
    local: SocketAddrV4,
}

fn app_name(name: &str) -> String {
    // Process names are untrusted, including when sent to the UI over IPC.
    let clean: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(60)
        .collect();
    if clean.is_empty() {
        "—".into()
    } else {
        clean
    }
}

#[derive(Default)]
pub(super) struct Feed {
    port: u16,
    status: u64,
    last: Option<Instant>,
    pending: Option<Receiver<io::Result<Vec<Client>>>>,
    rows: Vec<Client>,
}

impl Feed {
    pub(super) fn request(&mut self, port: u16) {
        if self.port != port {
            self.reset();
            self.port = port;
        }
        if port == 0 || self.pending.is_some() || self.last.is_some_and(|t| t.elapsed() < INTERVAL)
        {
            return;
        }
        self.last = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        if thread::Builder::new()
            .name("mimo-clients".into())
            .spawn(move || {
                let _ = tx.send(snapshot(port));
            })
            .is_err()
        {
            self.rows.clear();
            self.status = 3;
            return;
        }
        self.pending = Some(rx);
        if self.status == 0 {
            self.status = 1;
        }
    }

    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        let (status, rows) = match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(Ok(mut rows)) => {
                rows.sort_unstable_by(|a, b| a.app.cmp(&b.app).then_with(|| a.local.cmp(&b.local)));
                (2, rows)
            }
            _ => (3, Vec::new()),
        };
        self.pending = None;
        let changed = self.status != status || self.rows != rows;
        self.status = status;
        self.rows = rows;
        changed
    }

    pub(super) fn reset(&mut self) {
        // Dropping the receiver also rejects an in-flight result from an old core.
        *self = Self::default();
    }
    pub(super) fn status(&self) -> u64 {
        self.status
    }
    pub(super) fn len(&self) -> usize {
        self.rows.len()
    }
    pub(super) fn app(&self, i: usize) -> String {
        self.rows.get(i).map(|r| r.app.clone()).unwrap_or_default()
    }
    pub(super) fn endpoint(&self, i: usize) -> String {
        self.rows
            .get(i)
            .map(|r| r.local.to_string())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
fn snapshot(port: u16) -> io::Result<Vec<Client>> {
    use std::collections::HashMap;
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCPROW_OWNER_PID,
            TCP_TABLE_OWNER_PID_CONNECTIONS,
        },
        Networking::WinSock::AF_INET,
    };

    let mut table = vec![0_u32; 4096];
    for _ in 0..4 {
        let mut bytes = size_of_val(table.as_slice()) as u32;
        // DWORD count followed by DWORD-aligned MIB_TCPROW_OWNER_PID entries.
        let status = unsafe {
            GetExtendedTcpTable(
                table.as_mut_ptr().cast(),
                &mut bytes,
                0,
                AF_INET.into(),
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER && bytes <= 4 * 1024 * 1024 {
            table.resize((bytes as usize).div_ceil(4) + 128, 0);
            continue;
        }
        if status != NO_ERROR {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
        let n = table[0] as usize;
        if n > size_of_val(&table[1..]) / size_of::<MIB_TCPROW_OWNER_PID>() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // The row type is repr(C) and consists entirely of six u32 fields.
        let rows = unsafe {
            std::slice::from_raw_parts(table[1..].as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), n)
        };
        let mut names = HashMap::new();
        let mut clients = Vec::new();
        for row in rows {
            let ip = Ipv4Addr::from(row.dwLocalAddr.to_ne_bytes());
            if row.dwState != MIB_TCP_STATE_ESTAB as u32
                || !ip.is_loopback()
                || row.dwRemoteAddr.to_ne_bytes() != Ipv4Addr::LOCALHOST.octets()
                || u16::from_be(row.dwRemotePort as u16) != port
            {
                continue;
            }
            let pid = row.dwOwningPid;
            let app = names.entry(pid).or_insert_with(|| windows_app(pid)).clone();
            clients.push(Client {
                app,
                local: SocketAddrV4::new(ip, u16::from_be(row.dwLocalPort as u16)),
            });
            if clients.len() == LIMIT {
                break;
            }
        }
        return Ok(clients);
    }
    Err(io::ErrorKind::WouldBlock.into())
}

#[cfg(windows)]
fn windows_app(pid: u32) -> String {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            QueryFullProcessImageNameW,
        },
    };
    // Resolve only the matching socket owners, once per PID per snapshot.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if !handle.is_null() {
        let mut name = [0u16; 1024];
        let mut size = name.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, name.as_mut_ptr(), &mut size)
        };
        unsafe { CloseHandle(handle) };
        if ok != 0 {
            return app_name(&String::from_utf16_lossy(&name[..size as usize]));
        }
    }
    format!("PID {pid}")
}

#[cfg(any(target_os = "macos", test))]
fn parse_lsof(data: &[u8], port: u16) -> Vec<Client> {
    // NUL-separated fields keep newlines in a command name from creating fake rows.
    let remote = format!("127.0.0.1:{port}");
    let mut app = String::new();
    let mut clients = Vec::new();
    for field in data.split(|b| *b == 0) {
        let field = field.strip_prefix(b"\n").unwrap_or(field);
        if let Some(pid) = field.strip_prefix(b"p") {
            app = format!("PID {}", String::from_utf8_lossy(pid).trim());
        } else if let Some(name) = field.strip_prefix(b"c") {
            app = app_name(&String::from_utf8_lossy(name));
        } else if let Some(addr) = field.strip_prefix(b"n") {
            let Some((local, peer)) = std::str::from_utf8(addr)
                .ok()
                .and_then(|s| s.split_once("->"))
            else {
                continue;
            };
            let Ok(local) = local.parse::<SocketAddrV4>() else {
                continue;
            };
            if peer == remote && local.ip().is_loopback() {
                clients.push(Client {
                    app: app.clone(),
                    local,
                });
                if clients.len() == LIMIT {
                    break;
                }
            }
        }
    }
    clients
}

#[cfg(target_os = "macos")]
fn snapshot(port: u16) -> io::Result<Vec<Client>> {
    use std::{
        io::Read,
        os::fd::AsRawFd,
        process::{Command, Stdio},
    };
    let mut child = Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "+c",
            "0",
            &format!("-iTCP@127.0.0.1:{port}"),
            "-sTCP:ESTABLISHED,LISTEN",
            "-F0pcn",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let result = (|| {
        let mut pipe = child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
        // Drain without blocking the worker on an unresponsive lsof or a full pipe.
        if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let began = Instant::now();
        let mut bytes = Vec::new();
        let mut buf = [0; 8192];
        while began.elapsed() < Duration::from_millis(1200) {
            match pipe.read(&mut buf) {
                Ok(0) => {
                    if let Some(status) = child.try_wait()? {
                        // The proxy listener is included so an empty client list is still success.
                        if !status.success() {
                            return Err(io::ErrorKind::Other.into());
                        }
                        return Ok(parse_lsof(&bytes, port));
                    }
                }
                Ok(n) => {
                    if bytes.len() + n > 256 * 1024 {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e),
            }
            thread::sleep(Duration::from_millis(10));
        }
        Err(io::ErrorKind::TimedOut.into())
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(any(target_os = "linux", test))]
fn proc_client(line: &str, port: u16) -> Option<(SocketAddrV4, &str)> {
    fn addr(raw: &str) -> Option<SocketAddrV4> {
        let (ip, port) = raw.split_once(':')?;
        // Dual-stack programs can connect to the IPv4 listener via ::ffff:127.0.0.1.
        let ip = match ip.len() {
            8 => ip,
            32 if ip.starts_with(if cfg!(target_endian = "little") {
                "0000000000000000FFFF0000"
            } else {
                "00000000000000000000FFFF"
            }) =>
            {
                &ip[24..]
            }
            _ => return None,
        };
        Some(SocketAddrV4::new(
            Ipv4Addr::from(u32::from_str_radix(ip, 16).ok()?.to_ne_bytes()),
            u16::from_str_radix(port, 16).ok()?,
        ))
    }
    let mut fields = line.split_ascii_whitespace().skip(1);
    let local = fields.next()?;
    let remote = fields.next()?;
    if fields.next()? != "01" || addr(remote)? != SocketAddrV4::new(Ipv4Addr::LOCALHOST, port) {
        return None;
    }
    let local = addr(local)?;
    local.ip().is_loopback().then_some((local, fields.nth(5)?))
}

#[cfg(target_os = "linux")]
fn snapshot(port: u16) -> io::Result<Vec<Client>> {
    use std::{
        collections::HashMap,
        ffi::OsString,
        fs,
        io::{BufRead, BufReader},
        os::unix::fs::MetadataExt,
    };
    let mut clients = Vec::new();
    let mut sockets = HashMap::new();
    for path in ["/proc/self/net/tcp", "/proc/self/net/tcp6"] {
        let file = match fs::File::open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && path.ends_with('6') => continue,
            file => file?,
        };
        for line in BufReader::new(file).lines() {
            let line = line?;
            let Some((local, inode)) = proc_client(&line, port) else {
                continue;
            };
            sockets.insert(OsString::from(format!("socket:[{inode}]")), clients.len());
            clients.push(Client {
                local,
                app: "—".into(),
            });
            if clients.len() == LIMIT {
                break;
            }
        }
        if clients.len() == LIMIT {
            break;
        }
    }

    if sockets.is_empty() {
        return Ok(clients);
    }
    // Process names are optional. Bound the /proc walk and never inspect another user's FDs.
    let uid = fs::metadata("/proc/self")?.uid();
    let began = Instant::now();
    'scan: for proc in fs::read_dir("/proc")?.flatten() {
        if began.elapsed() > Duration::from_millis(80) {
            break;
        }
        if proc.file_name().to_string_lossy().parse::<u32>().is_err()
            || !proc.metadata().is_ok_and(|m| m.uid() == uid)
        {
            continue;
        }
        let Ok(fds) = fs::read_dir(proc.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if began.elapsed() > Duration::from_millis(80) {
                break 'scan;
            }
            let Ok(socket) = fs::read_link(fd.path()) else {
                continue;
            };
            if let Some(index) = sockets.remove(socket.as_os_str()) {
                if let Ok(name) = fs::read_to_string(proc.path().join("comm")) {
                    clients[index].app = app_name(&name);
                }
                if sockets.is_empty() {
                    break 'scan;
                }
            }
        }
    }
    Ok(clients)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn snapshot(_: u16) -> io::Result<Vec<Client>> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_keeps_only_the_client_half_and_never_displays_paths() {
        let rows = parse_lsof(
            b"p21\0c/Applications/Test\t Client\0\nn127.0.0.1:1111->127.0.0.1:8080\0\n\
              n127.0.0.1:8080->127.0.0.1:1111\0\nn127.0.0.1:8080\0\n\
              n127.0.0.1:1112->127.0.0.1:9999\0\nn192.0.2.8:1113->127.0.0.1:8080\0\n",
            8080,
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].app, "Test Client");
        assert_eq!(rows[0].local.port(), 1111);
    }

    #[test]
    fn linux_matches_established_loopback_sockets_and_extracts_the_inode() {
        let ip = format!("{:08X}", u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets()));
        let row = format!("2: {ip}:D00D {ip}:1F90 01 0:0 00:0 0 1000 0 300 1");
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0xd00d);
        assert_eq!(proc_client(&row, 8080), Some((local, "300")));
        assert!(proc_client(&row, 8081).is_none());
        assert!(proc_client(&row.replace(" 01 ", " 06 "), 8080).is_none());
        assert!(proc_client(&row.replace(&ip, "00000000"), 8080).is_none());
        let prefix = u32::from_ne_bytes([0, 0, 255, 255]);
        let dual = row.replace(&ip, &format!("{prefix:024X}{ip}"));
        assert_eq!(proc_client(&dual, 8080), Some((local, "300")));
    }

    #[test]
    fn resetting_rejects_old_work_and_permission_failures_clear_the_view() {
        let (tx, rx) = mpsc::channel();
        let mut feed = Feed {
            port: 8080,
            pending: Some(rx),
            status: 1,
            ..Feed::default()
        };
        assert!(!feed.poll());
        feed.request(0);
        assert!(tx.send(Ok(vec![])).is_err());
        assert_eq!(feed.status(), 0);
        assert!(feed.endpoint(usize::MAX).is_empty());
        let (tx, rx) = mpsc::channel();
        feed.pending = Some(rx);
        feed.rows.push(Client {
            app: "old".into(),
            local: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1111),
        });
        tx.send(Err(io::ErrorKind::PermissionDenied.into()))
            .unwrap();
        assert!(feed.poll());
        assert_eq!(feed.status(), 3);
        assert_eq!(feed.len(), 0);
        assert!(feed.app(0).is_empty());
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    #[test]
    fn disposable_loopback_is_seen_exactly_once_without_sending_any_payload() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let server = listener.local_addr().unwrap();
        let socket = TcpStream::connect(server).unwrap();
        let (_accepted, source) = listener.accept().unwrap();
        assert_eq!(source, socket.local_addr().unwrap());
        let mut feed = Feed::default();
        feed.request(server.port());
        assert_eq!(feed.status(), 1);
        let start = Instant::now();
        while !feed.poll() {
            assert!(start.elapsed() < Duration::from_secs(4));
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(feed.status(), 2);
        assert_eq!(feed.len(), 1);
        assert_eq!(feed.endpoint(0), source.to_string());
        assert!(!feed.app(0).is_empty());
        let last = feed.last;
        feed.request(server.port());
        assert_eq!(feed.last, last);
        feed.reset();
        assert_eq!(feed.len(), 0);
    }
}
