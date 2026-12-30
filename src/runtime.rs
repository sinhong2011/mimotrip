//! An owned proxy process. Settings are provided only through a private stdin pipe.

mod access_log;
#[path = "engine_runtime.rs"]
mod engine_runtime;
pub use engine_runtime::find_engine;
use mimo_engine::Engine;
use serde_json::Value;
use std::process::Command;
use std::{
    collections::{HashMap, VecDeque},
    env,
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

/// The temporary mixed listener needs the same local port for TCP and UDP.
/// A kernel-selected TCP port can already be in use by an unrelated UDP app.
/// Only ephemeral probes use this retry. Never move a user's configured port.
pub(super) fn probe_port() -> std::io::Result<u16> {
    probe_port_with(|| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))
}

fn probe_port_with(
    mut candidate: impl FnMut() -> std::io::Result<TcpListener>,
) -> std::io::Result<u16> {
    let mut retries = 7;
    loop {
        let tcp = candidate()?;
        let port = tcp.local_addr()?.port();
        match std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(_) => return Ok(port),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && retries > 0 => retries -= 1,
            Err(e) => return Err(e),
        }
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_absolute() || !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Never resolve a relative PATH entry against the application's launch directory.
pub fn find_core() -> Option<PathBuf> {
    if let Some(path) = env::var_os("MIMOTRIP_XRAY") {
        let path = PathBuf::from(path);
        return executable(&path).then_some(path);
    }
    let name = if cfg!(windows) { "xray.exe" } else { "xray" };
    if let Ok(app) = env::current_exe()
        && let Some(dir) = app.parent()
    {
        for file in [dir.join("cores").join(name), dir.join(name)] {
            if executable(&file) {
                return Some(file);
            }
        }
    }
    if let Some(file) = crate::components::cached(0).filter(|p| executable(p)) {
        return Some(file);
    }
    if let Some(paths) = env::var_os("PATH")
        && let Some(file) = env::split_paths(&paths)
            .map(|dir| dir.join(name))
            .find(|p| executable(p))
    {
        return Some(file);
    }

    #[cfg(windows)]
    {
        for (var, relative) in [
            ("LOCALAPPDATA", "Programs/v2rayN"),
            ("LOCALAPPDATA", "v2rayN"),
            ("ProgramFiles", "v2rayN"),
            ("ProgramFiles(x86)", "v2rayN"),
            ("USERPROFILE", "scoop/apps/v2rayn/current"),
            ("SCOOP", "apps/v2rayn/current"),
        ] {
            let Some(base) = env::var_os(var) else {
                continue;
            };
            let root = PathBuf::from(base).join(relative);
            for subdir in ["bin/xray", "bin", ""] {
                let file = root.join(subdir).join(name);
                if executable(&file) {
                    return Some(file);
                }
            }
        }
    }
    #[cfg(unix)]
    {
        for dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/opt/v2rayN/bin/xray",
            "/Applications/v2rayN.app/Contents/MacOS/bin/xray",
        ] {
            let file = Path::new(dir).join(name);
            if executable(&file) {
                return Some(file);
            }
        }
    }
    None
}

const DNS_LIMIT: usize = 64;
const RECENT_LIMIT: usize = 64;

struct Accepted {
    received: Instant,
    host: String,
    port: Option<u16>,
    transport: &'static str,
    outbound: String,
    peer: SocketAddr,
    log_port: u16,
}

impl Accepted {
    fn source(&self) -> Option<SocketAddr> {
        (self.transport != "UDP").then_some(self.peer)
    }

    fn row(&self) -> (String, String, String, String) {
        let endpoint = match self.port {
            Some(port) if self.host.contains(':') => format!("[{}]:{port}", self.host),
            Some(port) => format!("{}:{port}", self.host),
            None => self.host.clone(),
        };
        (
            endpoint,
            self.transport.into(),
            self.outbound.clone(),
            self.source().map(|ip| ip.to_string()).unwrap_or_default(),
        )
    }
}

#[derive(Default)]
struct Observations {
    hosts: HashMap<String, u64>,
    dns: VecDeque<(String, String)>,
    recent: VecDeque<Accepted>,
}

type Counts = Mutex<Observations>;

/// Opt in for one startup only. Only lookups already performed by Xray's
/// built-in resolver can appear here. Never change DNS or route settings.
pub fn observe(config: &mut Value) {
    config["log"] = serde_json::json!({"access":"", "error":"none", "dnsLog":true});
}

/// Xray chooses its log sink at startup. Keep stdout private and drain it
/// without parsing or retaining anything until the user opts in. This does
/// not enable DNS logging, destination statistics or the request inspector.
pub(crate) fn prepare_access_log(config: &mut Value) {
    config["log"] = serde_json::json!({"access":"", "error":"none", "dnsLog":false});
}

/// Parse accepted requests from our local inbound once. Never keep the
/// original record, URL, userinfo, path, parameters or trailing fields.
fn accepted(line: &str) -> Option<Accepted> {
    use std::net::IpAddr;
    let (prefix, record) = line.split_once(" from ")?;
    if prefix.split_ascii_whitespace().count() > 2 {
        return None;
    }
    let mut fields = record.split_ascii_whitespace();
    fn strip(s: &str) -> Option<&str> {
        s.strip_prefix("tcp:").or_else(|| s.strip_prefix("udp:"))
    }
    let source = fields.next()?;
    let peer = strip(source).unwrap_or(source).parse::<SocketAddr>().ok()?;
    if !peer.ip().is_loopback() || peer.port() == 0 || fields.next()? != "accepted" {
        return None;
    }
    let target = fields.next()?;
    if fields.next()? != "[local" {
        return None;
    }
    // Xray app/dispatcher/default.go marks selected, default and forced
    // outbound routes differently. Unknown tags may contain private data.
    let outbound = match (fields.next(), fields.next()) {
        (Some("->" | ">>" | "==>"), Some(tag)) => match tag {
            "proxy]" => "proxy",
            "direct]" => "direct",
            "block]" => "block",
            "reject]" => "reject",
            tag if tag
                .strip_suffix(']')
                .and_then(crate::firewall::app_slot)
                .is_some() =>
            {
                &tag[..tag.len() - 1]
            }
            value
                if value
                    .strip_prefix("mimo-group-")
                    .and_then(|s| s.strip_suffix(']'))
                    .is_some_and(|n| {
                        n.len() <= 2
                            && n.bytes().all(|b| b.is_ascii_digit())
                            && matches!(n.parse::<u8>(), Ok(1..=16))
                    }) =>
            {
                &value[..value.len() - 1]
            }
            _ => "—",
        },
        _ => "—",
    };
    let transport = if target.starts_with("udp:") || source.starts_with("udp:") {
        "UDP"
    } else if target.starts_with("tcp:") {
        "TCP"
    } else {
        "HTTP"
    };
    let request = |host, port: Option<u16>| Accepted {
        received: Instant::now(),
        host,
        port,
        transport,
        outbound: outbound.into(),
        peer,
        log_port: port.unwrap_or(if target.starts_with("https://") {
            443
        } else {
            80
        }),
    };
    let endpoint = if let Some(addr) = strip(target).or_else(|| target.strip_prefix("//")) {
        if !addr.contains(':') {
            return None;
        }
        addr
    } else {
        target
            .strip_prefix("http://")
            .or_else(|| target.strip_prefix("https://"))?
            .split(['/', '?', '#'])
            .next()?
    };
    if let Ok(socket) = endpoint.parse::<SocketAddr>() {
        return (socket.port() != 0).then(|| request(socket.ip().to_string(), Some(socket.port())));
    }
    let (host, port) = match endpoint.rsplit_once(':') {
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, Some(port.parse::<u16>().ok().filter(|n| *n > 0)?))
        }
        Some(_) => return None,
        None => (endpoint, None),
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(request(ip.to_string(), port));
    }
    Some(request(domain_name(host)?, port))
}

pub(super) fn domain_name(host: &str) -> Option<String> {
    if host.len() > 253
        || !host.bytes().any(|b| b.is_ascii_alphabetic())
        || host.split('.').any(|s| {
            s.is_empty()
                || s.len() > 63
                || s.starts_with('-')
                || s.ends_with('-')
                || !s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// Xray 26.12.22 common/log/dns.go emits a server, status, name, IP list,
/// optional Go duration and optional error. The original question type is
/// absent. Only label observed answer families, never infer a requested type.
fn dns_row(line: &str) -> Option<(String, String)> {
    let mut fields = line.trim_end_matches('\r').splitn(4, ' ');
    let date = fields.next()?;
    let time = fields.next()?;
    if date.len() != 10 || time.len() != 15 || fields.next()?.is_empty() {
        return None;
    }
    let record = fields.next()?;
    let (query, cache) = if let Some(q) = record.strip_prefix("got answer: ") {
        (q, None)
    } else if let Some(q) = record.strip_prefix("cache HIT: ") {
        (q, Some("Cache"))
    } else {
        (record.strip_prefix("cache OPTIMISTE: ")?, Some("Stale"))
    };
    let (name, response) = query.split_once(" -> [")?;
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.parse::<std::net::IpAddr>().is_ok() {
        return None;
    }
    let host = domain_name(name)?;
    let (answers, tail) = response.split_once(']')?;
    let (duration, failed) = match tail.split_once(" <") {
        Some((d, e)) if e.ends_with('>') => (d, true),
        Some(_) => return None,
        None => (tail, false),
    };
    // Do not retain any resolver, address, error string or free-form suffix.
    let mut v4 = false;
    let mut v6 = false;
    if !answers.is_empty() {
        for answer in answers.split(", ") {
            match answer.parse::<std::net::IpAddr>().ok()? {
                std::net::IpAddr::V4(_) => v4 = true,
                std::net::IpAddr::V6(_) => v6 = true,
            }
        }
    }
    let kind = match (failed, v4, v6) {
        (true, _, _) => "Error",
        (_, true, true) => "A+AAAA",
        (_, true, _) => "A",
        (_, _, true) => "AAAA",
        _ => "Empty",
    };
    let label = if let Some(status) = cache {
        format!("{kind} · {status}")
    } else if duration.is_empty() {
        kind.to_owned()
    } else {
        let text = duration.strip_prefix(' ')?;
        let (value, factor) = [("ns", 0.000001), ("µs", 0.001), ("ms", 1.0), ("s", 1000.0)]
            .into_iter()
            .find_map(|(unit, scale)| Some((text.strip_suffix(unit)?, scale)))?;
        if !value.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return None;
        }
        let ms = value.parse::<f64>().ok()? * factor;
        if !(0.0..=60_000.0).contains(&ms) {
            return None;
        }
        format!("{kind} · {:.0} ms", ms.max(1.0))
    };
    Some((host, label))
}

#[cfg(test)]
fn count_destinations(input: impl Read, counts: Weak<Counts>) {
    let log = access_log::Buffer::default();
    read_access(input, Some(counts), &log);
}

fn read_access(mut input: impl Read, counts: Option<Weak<Counts>>, log: &access_log::Buffer) {
    // Discard oversized lines in full instead of allowing an unbounded read_line.
    let mut buf = Zeroizing::new([0u8; 4096]);
    let mut line = Zeroizing::new([0u8; 1024]);
    let mut used = 0;
    let mut epoch = 0;
    while let Ok(n) = input.read(&mut buf[..]) {
        if n == 0 {
            break;
        }
        let current = log.epoch();
        if counts.is_none() && current & 1 == 0 {
            line[..used].zeroize();
            // A trailing fragment must not become a new event after enabling.
            used = if buf[n - 1] == b'\n' { 0 } else { line.len() };
            buf[..n].zeroize();
            continue;
        }
        for &byte in &buf[..n] {
            if byte != b'\n' {
                if used == 0 {
                    epoch = current;
                }
                if used < line.len() {
                    line[used] = byte;
                    used += 1;
                }
                continue;
            }
            if used < line.len()
                && let Ok(text) = std::str::from_utf8(&line[..used])
            {
                if let Some(request) = accepted(text) {
                    log.accept(epoch, &request);
                    if let Some(totals) = counts.as_ref().and_then(Weak::upgrade) {
                        let Ok(mut totals) = totals.lock() else {
                            return;
                        };
                        if let Some(n) = totals.hosts.get_mut(&request.host) {
                            *n = n.saturating_add(1);
                        } else if totals.hosts.len() < 128 {
                            totals.hosts.insert(request.host.clone(), 1);
                        }
                        if totals.recent.len() == RECENT_LIMIT {
                            totals.recent.pop_back();
                        }
                        totals.recent.push_front(request);
                    }
                } else if let Some(totals) = counts.as_ref().and_then(Weak::upgrade)
                    && let Some(row) = dns_row(text)
                {
                    let Ok(mut totals) = totals.lock() else {
                        return;
                    };
                    if totals.dns.len() == DNS_LIMIT {
                        totals.dns.pop_back();
                    }
                    totals.dns.push_front(row);
                }
            }
            line[..used].zeroize();
            used = 0;
        }
        buf[..n].zeroize();
    }
}

pub struct Core {
    pub(crate) tracker: Option<crate::dns_connections::Tracker>,
    access: Option<access_log::Capture>,
    child: Child,
    #[cfg(unix)]
    tun: bool,
    counts: Option<Arc<Counts>>,
    // Keep caches private, and delete them only after the child is reaped.
    _workspace: Option<tempfile::TempDir>,
    #[cfg(windows)]
    job: std::os::windows::io::OwnedHandle,
    #[cfg(target_os = "linux")]
    _lifetime: std::sync::mpsc::Sender<()>,
    #[cfg(target_os = "macos")]
    supervisor: Option<Child>,
}

impl Core {
    pub(crate) fn poll_tracker(&mut self) {
        if let Some(tracker) = self.tracker.as_mut() {
            tracker.poll();
        }
    }
    pub fn running(&mut self) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(supervisor) = &mut self.supervisor
            && !matches!(supervisor.try_wait(), Ok(None))
        {
            // Do not leave an unguarded proxy running if its supervisor died.
            let _ = self.child.kill();
            let _ = self.child.wait();
            return false;
        }
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    #[cfg(target_os = "macos")]
    pub fn guard_pid(&self) -> Option<u32> {
        self.supervisor.as_ref().map(Child::id)
    }

    pub fn destinations(&self) -> Vec<(String, u64)> {
        let Some(counts) = &self.counts else {
            return vec![];
        };
        let mut result: Vec<_> = match counts.lock() {
            Ok(map) => map
                .hosts
                .iter()
                .map(|(host, n)| (host.clone(), *n))
                .collect(),
            Err(_) => return vec![],
        };
        result.sort_unstable_by(|(a, n), (b, m)| m.cmp(n).then(a.cmp(b)));
        result
    }

    pub fn dns_rows(&self) -> Vec<(String, String)> {
        self.counts
            .as_ref()
            .and_then(|counts| counts.lock().ok())
            .map(|observations| observations.dns.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Newest first. Acceptance does not imply an upstream connection succeeded.
    pub fn recent_requests(&self) -> Vec<(String, String, String, String)> {
        self.counts
            .as_ref()
            .and_then(|counts| counts.lock().ok())
            .map(|observations| observations.recent.iter().map(Accepted::row).collect())
            .unwrap_or_default()
    }

    /// Same opt-in ring as recent_requests, without source addresses, ports or
    /// display formatting. Never wait on the log reader from the UI thread.
    pub(super) fn atlas_requests(&self) -> Option<Vec<crate::atlas_feed::Recent>> {
        let counts = self.counts.as_ref()?;
        let Ok(observations) = counts.try_lock() else {
            return Some(Vec::new());
        };
        Some(
            observations
                .recent
                .iter()
                .map(|r| crate::atlas_feed::Recent {
                    host: r.host.clone(),
                    exit: r.outbound.clone(),
                    source: r.source(),
                    received: r.received,
                })
                .collect(),
        )
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.tun && matches!(self.child.try_wait(), Ok(None)) {
            // Allow the owner of the ephemeral interface to undo its own
            // routes. The existing hard kill still bounds a hung shutdown.
            // SAFETY: this Child is still ours and its PID has not been reaped.
            unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
            let end = Instant::now() + Duration::from_secs(2);
            while Instant::now() < end && matches!(self.child.try_wait(), Ok(None)) {
                thread::sleep(Duration::from_millis(20));
            }
        }
        // Reap before returning, including failed starts. A reconnect can reuse the port.
        let _ = self.child.kill();
        let _ = self.child.wait();
        #[cfg(target_os = "macos")]
        if let Some(supervisor) = &mut self.supervisor {
            // Disarm only after the core exited. wait() also closes the pipe.
            if let Some(pipe) = supervisor.stdin.as_mut() {
                let _ = pipe.write_all(b"done\n");
            }
            let _ = supervisor.wait();
        }
    }
}

// Linux sends PDEATHSIG when the *spawning thread* exits. The GUI worker
// returns immediately after startup, so keep a small parked launcher thread
// for the lifetime of this core. Its stack counts toward the app's own RSS.
#[cfg(target_os = "linux")]
fn spawn_linux(mut cmd: Command) -> std::io::Result<(Child, std::sync::mpsc::Sender<()>)> {
    use std::{io, os::unix::process::CommandExt, sync::mpsc};
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: Only direct syscalls and errno access between fork and exec.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ECHILD));
            }
            Ok(())
        });
    }
    let (ready, result) = mpsc::sync_channel(1);
    let (lifetime, end) = mpsc::channel();
    thread::Builder::new()
        .name("mimo-core".into())
        .spawn(move || {
            let child = cmd.spawn();
            drop(cmd);
            if ready.send(child).is_ok() {
                let _ = end.recv();
            }
        })?;
    let child = result
        .recv()
        .map_err(|_| io::Error::other("launcher stopped"))??;
    Ok((child, lifetime))
}

// Darwin has no PDEATHSIG. Join only our newly created core process group
// and block in the shell's builtin read. Parent death closes the private
// stdin pipe. Group zero is the supervisor's own group, never a stored PID.
// Keeping a group member alive prevents reuse while the guard is armed.
#[cfg(target_os = "macos")]
fn supervise_macos(pid: u32) -> Result<Child, String> {
    use std::os::unix::process::CommandExt;
    Command::new("/bin/sh")
        .env_clear()
        .args(["-c", "read -r done || kill -KILL 0"])
        .process_group(pid as i32)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "無法建立核心監護程序。".into())
}

/// Call on a worker thread. Readiness means a local listener, not upstream connectivity.
pub fn start(exe: &Path, config: &Value, port: u16) -> Result<Core, String> {
    start_engine(Engine::Xray, exe, config, port)
}

#[cfg(test)]
pub(super) fn start_tls_test_site(exe: &Path, config: &Value, port: u16) -> Result<Core, String> {
    start_engine_with(Engine::Xray, exe, config, port, Tracking::Off, |server| {
        // Xray's Linux splice fast path can bypass the TLS wrapper when
        // returning data from this fixture's plain HTTP echo socket. Limit
        // the change to these two servers, never the client under test.
        if cfg!(target_os = "linux") {
            server.env("XRAY_BUF_SPLICE", "disable");
        }
    })
}

/// All engines share the same startup deadline, ownership guard and PID checks.
pub fn start_engine(engine: Engine, exe: &Path, config: &Value, port: u16) -> Result<Core, String> {
    start_engine_with(engine, exe, config, port, Tracking::Off, |_| {})
}

/// Connection tracking never selects a different engine. Only the two Clash
/// controllers use a socket. Rust Lite uses the child's original private pipes.
pub(crate) fn start_tracked(
    engine: Engine,
    exe: &Path,
    config: &mut Value,
    port: u16,
) -> Result<Core, String> {
    use crate::dns_connections::Endpoint;
    let tracking = match engine {
        Engine::Mihomo => Tracking::Http(Endpoint::configure(config, port)?),
        Engine::SingBox => Tracking::Http(Endpoint::configure_sing(config, port)?),
        Engine::RustLite => Tracking::Pipe,
        Engine::Xray => Tracking::Off,
    };
    start_engine_with(engine, exe, config, port, tracking, |_| {})
}

enum Tracking {
    Off,
    Pipe,
    Http(crate::dns_connections::Endpoint),
}

fn start_engine_with(
    engine: Engine,
    exe: &Path,
    config: &Value,
    port: u16,
    tracking: Tracking,
    configure: impl FnOnce(&mut Command),
) -> Result<Core, String> {
    if port == 0 {
        return Err("請指定有效的本機連接埠。".into());
    }
    let tun = crate::desktop_tun::requested(config);
    if tun {
        crate::desktop_tun::preflight()?;
        crate::desktop_tun::trusted(engine, exe)?;
    }
    let check = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .map_err(|_| format!("本機連接埠 {port} 已被佔用或無法使用。"))?;
    let bytes = Zeroizing::new(serde_json::to_vec(config).map_err(|_| "無法建立核心設定。")?);
    let access_pipe = engine == Engine::Xray
        && config["log"]["access"] == ""
        && config["log"]["error"] == "none"
        && config["log"]["dnsLog"].is_boolean();
    let (mut command, mut workspace) = engine_runtime::prepare(engine, exe)?;
    crate::policy::stage(engine, config, exe, &mut command, &mut workspace)?;
    configure(&mut command);
    let lite_pipe = matches!(tracking, Tracking::Pipe);
    if lite_pipe {
        debug_assert_eq!(engine, Engine::RustLite);
        command.env("MIMO_LITE_CONTROL", "1");
    }
    command
        .stdin(Stdio::piped())
        .stdout(if access_pipe || lite_pipe {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null());
    #[cfg(windows)]
    let job = {
        // Explicit pipes and null handles suffice for these console cores.
        // No new private console or conhost is needed for background IO.
        use std::os::windows::process::CommandExt;
        command.creation_flags(windows_sys::Win32::System::Threading::DETACHED_PROCESS);
        windows::new_job()?
    };
    #[cfg(target_os = "macos")]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    drop(check);
    let spawn_error = "無法啟動核心，請檢查執行檔與權限。";
    #[cfg(target_os = "linux")]
    let (child, lifetime) = spawn_linux(command).map_err(|_| spawn_error)?;
    #[cfg(not(target_os = "linux"))]
    let child = command.spawn().map_err(|_| spawn_error)?;
    let mut core = Core {
        tracker: None,
        access: None,
        child,
        #[cfg(unix)]
        tun,
        counts: None,
        _workspace: workspace,
        #[cfg(windows)]
        job,
        #[cfg(target_os = "linux")]
        _lifetime: lifetime,
        #[cfg(target_os = "macos")]
        supervisor: None,
    };
    #[cfg(target_os = "macos")]
    {
        core.supervisor = Some(supervise_macos(core.id())?);
    }
    #[cfg(windows)]
    windows::attach(&core.job, &core.child)?;
    if access_pipe && let Some(output) = core.child.stdout.take() {
        if config["log"]["dnsLog"] == true {
            core.counts = Some(Arc::new(Counts::default()));
        }
        let weak = core.counts.as_ref().map(Arc::downgrade);
        let access = access_log::Capture::new(None);
        let log = access.buffer.clone();
        thread::Builder::new()
            .name("mimo-destinations".into())
            .spawn(move || read_access(output, weak, &log))
            .map_err(|_| "無法啟動目的地統計。")?;
        core.access = Some(access);
    }

    // A broken executable may never read stdin. Keep even a full pipe under the startup deadline.
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut input = core.child.stdin.take().ok_or("無法開啟核心輸入。")?;
    let writer = thread::Builder::new()
        .spawn(move || -> std::io::Result<_> {
            input.write_all(&bytes)?;
            if lite_pipe {
                input.write_all(b"\n")?;
                return Ok(Some(input));
            }
            Ok(None)
        })
        .map_err(|_| "無法啟動核心設定傳輸。")?;
    while !writer.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if !writer.is_finished() {
        return Err("無法傳送核心設定，請檢查核心版本。".into());
    }
    let input = writer
        .join()
        .ok()
        .and_then(Result::ok)
        .ok_or("無法傳送核心設定，請檢查核心版本。")?;
    if let Some(input) = input {
        let output = core
            .child
            .stdout
            .take()
            .ok_or("無法建立本機連線管理介面。")?;
        core.tracker = Some(crate::dns_connections::Tracker::rust_lite(
            input,
            output,
            core.id(),
            port,
        )?);
    }
    let mut mihomo_settled = false;
    let mut waiting_for_api = false;
    while Instant::now() < deadline {
        if !core.running() {
            return Err(format!(
                "{} 啟動失敗，請檢查節點設定、核心版本與本機連接埠。",
                engine.label()
            ));
        }
        if listening(core.id(), port)? {
            // Mihomo can acknowledge CONNECT and immediately abort it while
            // installing the rule table. Allow its listener to settle, then
            // recheck both child health and socket ownership before handoff.
            if engine == Engine::Mihomo && !mihomo_settled {
                let grace = Duration::from_millis(350);
                if grace >= deadline.saturating_duration_since(Instant::now()) {
                    break;
                }
                thread::sleep(grace);
                mihomo_settled = true;
                continue;
            }
            // The mixed and management listeners can start in either order.
            // Wait for both under the original deadline. Never send a token
            // to a socket until we have checked that the child owns it.
            if let Tracking::Http(ref api) = tracking
                && !controller_owned(core.id(), api.port)
            {
                waiting_for_api = true;
                thread::sleep(Duration::from_millis(40));
                continue;
            }
            if let Tracking::Http(api) = tracking {
                core.tracker = Some(crate::dns_connections::Tracker::new(api, core.id()));
            }
            if let Some(tracker) = &core.tracker {
                core.access = Some(access_log::Capture::new(Some(tracker.access_source())));
            }
            if tun {
                crate::desktop_tun::verify_started(&mut core)?;
            }
            return Ok(core);
        }
        waiting_for_api = false;
        mihomo_settled = false;
        thread::sleep(Duration::from_millis(40));
    }
    if waiting_for_api {
        return Err("本機控制埠未就緒，請重試或關閉連線管理。".into());
    }
    if lite_pipe {
        return Err("Rust Lite 連線管理未就緒，請更新核心或關閉連線管理。".into());
    }
    Err(format!("等待 {} 開啟本機連接埠逾時。", engine.label()))
}

pub(crate) fn controller_owned(pid: u32, port: u16) -> bool {
    cfg!(any(windows, target_os = "macos", target_os = "linux")) && listening(pid, port) == Ok(true)
}

// Probing a TCP listener with connect() would send a spurious connection
// through a tunnel. Check the listening socket and its owner instead.
#[cfg(target_os = "linux")]
fn listening(pid: u32, port: u16) -> Result<bool, String> {
    use std::io::{BufRead, BufReader};
    let error = "無法讀取核心監聽狀態，請檢查 /proc 權限。";
    let endpoint = format!(
        "{:08X}:{port:04X}",
        u32::from_ne_bytes(Ipv4Addr::LOCALHOST.octets())
    );
    // net/tcp covers the whole network namespace. Match the inode to this child.
    let tcp = std::fs::File::open(format!("/proc/{pid}/net/tcp")).map_err(|_| error)?;
    for line in BufReader::new(tcp).lines() {
        let line = line.map_err(|_| error)?;
        let mut fields = line.split_ascii_whitespace();
        if fields.nth(1) != Some(endpoint.as_str()) || fields.nth(1) != Some("0A") {
            continue;
        }
        let inode = fields.nth(5).ok_or(error)?;
        let socket = PathBuf::from(format!("socket:[{inode}]"));
        let descriptors = std::fs::read_dir(format!("/proc/{pid}/fd")).map_err(|_| error)?;
        if descriptors
            .flatten()
            .any(|fd| std::fs::read_link(fd.path()).is_ok_and(|p| p == socket))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "macos")]
fn listening(pid: u32, port: u16) -> Result<bool, String> {
    let out = Command::new("/usr/sbin/lsof")
        .args([
            "-nP",
            "-a",
            "-p",
            &pid.to_string(),
            &format!("-iTCP@127.0.0.1:{port}"),
            "-sTCP:LISTEN",
            "-Fp",
        ])
        .output()
        .map_err(|_| "無法查詢核心監聽狀態。")?;
    let expected = format!("p{pid}");
    Ok(out.status.success() && out.stdout.starts_with(expected.as_bytes()))
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn listening(_pid: u32, port: u16) -> Result<bool, String> {
    use std::net::{SocketAddr, TcpStream};
    let local = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    Ok(TcpStream::connect_timeout(&local, Duration::from_millis(100)).is_ok())
}

#[cfg(windows)]
use windows::listening;

#[cfg(windows)]
pub(crate) mod windows {
    use super::*;
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        ptr::null,
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, NO_ERROR},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, MIB_TCPROW_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        },
        Networking::WinSock::AF_INET,
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
    };

    pub(crate) fn new_job() -> Result<OwnedHandle, String> {
        // The unnamed, non-inheritable job handle is unique to each managed process.
        let raw = unsafe { CreateJobObjectW(null(), null()) };
        if raw.is_null() {
            return Err("無法建立核心程序群組。".into());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let ok = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of_val(&limits) as u32,
            )
        };
        if ok == 0 {
            return Err("無法設定核心自動清理。".into());
        }
        Ok(job)
    }

    pub(crate) fn attach(job: &OwnedHandle, child: &std::process::Child) -> Result<(), String> {
        // Both handles stay alive for the duration of the call.
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err("無法管理核心程序，已停止啟動。".into());
        }
        Ok(())
    }

    /// No test connection is sent to another proxy if a process races us for the port.
    pub(super) fn listening(pid: u32, port: u16) -> Result<bool, String> {
        // MIB_TCPTABLE_OWNER_PID consists of a DWORD count and DWORD-aligned rows.
        let mut table = vec![0_u32; 1024];
        loop {
            let mut bytes = (table.len() * size_of::<u32>()) as u32;
            let status = unsafe {
                GetExtendedTcpTable(
                    table.as_mut_ptr().cast(),
                    &mut bytes,
                    0,
                    AF_INET.into(),
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match status {
                ERROR_INSUFFICIENT_BUFFER => table.resize((bytes as usize).div_ceil(4), 0),
                NO_ERROR => break,
                _ => return Err("無法確認 Xray 監聽狀態。".into()),
            }
        }
        let n = table[0] as usize;
        if n > size_of_val(&table[1..]) / size_of::<MIB_TCPROW_OWNER_PID>() {
            return Err("無法讀取本機連接埠。".into());
        }
        // Row layout is repr(C) with six u32 fields, and the count is bounded above.
        let rows = unsafe {
            std::slice::from_raw_parts(table[1..].as_ptr().cast::<MIB_TCPROW_OWNER_PID>(), n)
        };
        Ok(rows.iter().any(|r| {
            r.dwOwningPid == pid
                && r.dwLocalAddr.to_ne_bytes() == Ipv4Addr::LOCALHOST.octets()
                && u16::from_be(r.dwLocalPort as u16) == port
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    #[test]
    fn controller_must_be_listening_and_owned_even_after_mixed_is_ready() {
        let pid = std::process::id();
        let mixed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, probe_port().unwrap()));
        assert!(controller_owned(pid, mixed.local_addr().unwrap().port()));
        assert!(!controller_owned(pid, addr.port()));
        let api = TcpListener::bind(addr).unwrap();
        assert!(controller_owned(pid, addr.port()));
        assert!(!controller_owned(pid.wrapping_add(1), addr.port()));
        drop(api);
        assert!(!controller_owned(pid, addr.port()));
    }

    #[test]
    fn temporary_mixed_probe_skips_tcp_ports_occupied_by_udp() {
        let udp = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, probe_port().unwrap())).unwrap();
        let addr = udp.local_addr().unwrap();
        let mut first = Some(TcpListener::bind(addr).unwrap());
        let selected = probe_port_with(|| match first.take() {
            Some(socket) => Ok(socket),
            None => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)),
        })
        .unwrap();
        assert_ne!(selected, addr.port());
        let mut attempts = 0;
        let err = probe_port_with(|| {
            attempts += 1;
            TcpListener::bind(addr)
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AddrInUse);
        assert_eq!(attempts, 8);
    }

    #[test]
    fn retains_only_accepted_local_destinations_and_bounds_counts() {
        let destination = |text: &str| accepted(text).map(|r| r.host);
        let prefix = "2026/01/01 01:02:03.000000 from tcp:127.0.0.1:34567 accepted ";
        let row = |target: &str| format!("{prefix}{target} [local >> proxy]\n");
        assert_eq!(destination(&row("tcp:[::1]:443")).as_deref(), Some("::1"));
        assert_eq!(
            destination(&row("//EXAMPLE.ORG:443")).as_deref(),
            Some("example.org")
        );
        assert_eq!(
            destination(&row("http://a.test/secret?token=hidden")).as_deref(),
            Some("a.test")
        );
        for target in [
            "tcp:user@host:443",
            "tcp:host:0",
            "tcp:.test:80",
            "http://a:b@host/path",
            "//foo:99999",
            "tcp:x:443/path",
        ] {
            assert!(destination(&row(target)).is_none());
        }
        let valid = row("udp:example.org:53");
        assert_eq!(
            accepted(&valid.replace("proxy]", "mimo-group-16]"))
                .unwrap()
                .outbound,
            "mimo-group-16"
        );
        for unknown in ["mimo-group-17", "mimo-group-private", "mimo-group-0"] {
            assert_eq!(
                accepted(&valid.replace("proxy]", &format!("{unknown}]")))
                    .unwrap()
                    .outbound,
                "—"
            );
        }
        for replaced in [
            valid.replace("accepted", "rejected"),
            valid.replace("[local", "[other"),
            valid.replace("127.0.0.1", "192.0.2.1"),
        ] {
            assert!(destination(&replaced).is_none());
        }
        let mut stream = format!("{}{}{valid}", "x".repeat(5000), row("tcp:dropped.test:80"));
        for n in 0..200 {
            stream.push_str(&row(&format!("tcp:n{n}.test:443")));
        }
        stream.push_str(&valid);
        let counts = Arc::new(Counts::default());
        count_destinations(stream.as_bytes(), Arc::downgrade(&counts));
        let observed = counts.lock().unwrap();
        let map = &observed.hosts;
        assert_eq!(map.len(), 128);
        assert_eq!(map["example.org"], 2);
        assert!(!map.contains_key("dropped.test"));
        assert_eq!(observed.recent.len(), RECENT_LIMIT);
        assert_eq!(observed.recent.front().unwrap().host, "example.org");
        assert_eq!(observed.recent[1].host, "n199.test");
        assert_eq!(observed.recent.back().unwrap().host, "n137.test");
    }

    #[test]
    fn recent_requests_never_keep_urls_or_private_tags() {
        let prefix = "2026/01/01 01:02:03.000000 from tcp:127.0.0.1:4001 accepted ";
        for (item, host, transport, tag, source) in [
            (
                "http://Example.test:8080/secret?q=hidden [local -> proxy] email: secret",
                "example.test:8080",
                "HTTP",
                "proxy",
                "127.0.0.1:4001",
            ),
            (
                "//example.test:443 [local >> direct]",
                "example.test:443",
                "HTTP",
                "direct",
                "127.0.0.1:4001",
            ),
            (
                "https://EXAMPLE.test/#private [local -> private-name]",
                "example.test",
                "HTTP",
                "—",
                "127.0.0.1:4001",
            ),
            (
                "udp:dns.test.:53 [local ==> block]",
                "dns.test:53",
                "UDP",
                "block",
                "",
            ),
            (
                "tcp:[::1]:443 [local -> reject]",
                "[::1]:443",
                "TCP",
                "reject",
                "127.0.0.1:4001",
            ),
            (
                "tcp:example.test:22 [local -> proxy-extra]",
                "example.test:22",
                "TCP",
                "—",
                "127.0.0.1:4001",
            ),
        ] {
            let row = accepted(&format!("{prefix}{item}")).unwrap().row();
            assert_eq!(
                row,
                (host.into(), transport.into(), tag.into(), source.into())
            );
        }
        for item in [
            "http://a:b@host/path",
            "tcp:host.test:+12",
            "//host.test:0",
            "udp:host.test:53?private",
        ] {
            assert!(accepted(&format!("{prefix}{item} [local -> proxy]")).is_none());
        }
    }

    #[test]
    fn dns_keeps_only_valid_names_and_bounded_answer_summaries() {
        let prefix = "2026/01/01 01:02:03.000000 DOH:https://resolver.test/path?query=hidden ";
        for (record, expected) in [
            ("got answer: A.test. -> [192.0.2.1] 2.63ms", "A · 3 ms"),
            ("got answer: A.test. -> [2001:db8::1] 120µs", "AAAA · 1 ms"),
            (
                "got answer: a.test -> [] 1.1s <failed: secret>",
                "Error · 1100 ms",
            ),
            ("cache HIT: a.test. -> [192.0.2.1, ::1]", "A+AAAA · Cache"),
            ("cache OPTIMISTE: a.test. -> [::1]", "AAAA · Stale"),
            ("got answer: a.test. -> []", "Empty"),
        ] {
            assert_eq!(
                dns_row(&format!("{prefix}{record}\r\r")),
                Some(("a.test".into(), expected.into()))
            );
        }
        for name in [
            "user@a.test",
            "a.test/path",
            "a.test?key=h",
            "a.test:443",
            "a..test",
            "127.0.0.1",
            "2001:db8::1",
            "//a.test",
            "-a.test",
            "a.test..",
        ] {
            assert!(dns_row(&format!("{prefix}got answer: {name} -> [::1]")).is_none());
        }
        for body in [
            "[secret]",
            "[::1] token",
            "[::1] 5ms private",
            "[] <not closed",
        ] {
            assert!(dns_row(&format!("{prefix}got answer: a.test -> {body}")).is_none());
        }
        let mut stream = String::new();
        for i in 0..80 {
            stream.push_str(&format!("{prefix}cache HIT: n{i}.test. -> [::1]\r\n"));
        }
        let counts = Arc::new(Counts::default());
        count_destinations(stream.as_bytes(), Arc::downgrade(&counts));
        let data = counts.lock().unwrap();
        assert_eq!(data.dns.len(), DNS_LIMIT);
        assert_eq!(data.dns.front().unwrap().0, "n79.test");
        assert_eq!(data.dns.back().unwrap().0, "n16.test");
        assert!(data.hosts.is_empty());
    }

    #[test]
    #[ignore = "requires a trusted Xray and TCP/UDP loopback only"]
    fn optional_dns_uses_private_xray_pipe() {
        use std::net::{TcpStream, UdpSocket};
        let path = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        let bind = (Ipv4Addr::LOCALHOST, 0);
        let port = TcpListener::bind(bind)
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let dns = UdpSocket::bind(bind).unwrap();
        let dns_port = dns.local_addr().unwrap().port();
        dns.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
        // Only the test's loopback DNS port is reachable. The answer IP is
        // documentation space and all connections to it are blackholed.
        let mut cfg = serde_json::json!({
            "inbounds":[{"tag":"local","protocol":"socks","listen":"127.0.0.1","port":port}],
            "dns":{"servers":[{"address":"127.0.0.1","port":dns_port}],
                "queryStrategy":"UseIPv4","disableFallback":true},
            "routing":{"domainStrategy":"IPOnDemand","rules":[
                {"type":"field","ip":["127.0.0.1/32"],"port":dns_port.to_string(),"outboundTag":"loopback"},
                {"type":"field","ip":["192.0.2.1/32"],"outboundTag":"reject"}
            ]},
            "outbounds":[{"tag":"reject","protocol":"blackhole"},{"tag":"loopback","protocol":"freedom"}]
        });
        let before = cfg.clone();
        observe(&mut cfg);
        assert_eq!(cfg["dns"], before["dns"]);
        assert_eq!(cfg["routing"], before["routing"]);
        let core = start(&path, &cfg, port).unwrap();
        for i in 0..2 {
            let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            client
                .write_all(b"CONNECT demo.test:443 HTTP/1.1\r\nHost: demo.test:443\r\n\r\n")
                .unwrap();
            if i == 0 {
                let mut packet = [0u8; 1024];
                let (n, peer) = dns.recv_from(&mut packet).unwrap();
                assert!(peer.ip().is_loopback());
                let question = b"\x04demo\x04test\0\0\x01\0\x01";
                assert!(packet[12..n].starts_with(question));
                let mut response = packet[..2].to_vec();
                response.extend([0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]);
                response.extend(question);
                response.extend([0xc0, 0x0c, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 192, 0, 2, 1]);
                dns.send_to(&response, peer).unwrap();
            }
            let end = Instant::now() + Duration::from_secs(3);
            while (core.dns_rows().len() <= i
                || core.destinations().first().map(|v| v.1) != Some(i as u64 + 1))
                && Instant::now() < end
            {
                thread::sleep(Duration::from_millis(20));
            }
            let rows = core.dns_rows();
            assert_eq!(rows.len(), i + 1);
            assert_eq!(rows[0].0, "demo.test");
            let recent = core.recent_requests();
            assert_eq!(recent.len(), i + 1);
            assert_eq!(recent[0].2, "reject");
            assert_eq!(recent[0].3, client.local_addr().unwrap().to_string());
            assert!(rows[0].1.starts_with("A · "));
            if i == 1 {
                assert_eq!(rows[0].1, "A · Cache");
            }
        }
        assert_eq!(core.destinations(), vec![("demo.test".into(), 2)]);
    }

    #[test]
    #[ignore = "requires a trusted Xray and permission to use TCP loopback"]
    fn optional_summary_uses_private_xray_pipe() {
        use std::net::TcpStream;
        let path = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        let port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut cfg = serde_json::json!({
            "log": {"access":"none", "loglevel":"warning"},
            "inbounds":[{"tag":"local","protocol":"socks","listen":"127.0.0.1","port":port}],
            "outbounds":[{"tag":"deny","protocol":"blackhole"}]
        });
        let disabled = start(&path, &cfg, port).unwrap();
        assert!(disabled.counts.is_none());
        assert!(disabled.dns_rows().is_empty());
        assert!(disabled.recent_requests().is_empty());
        assert!(disabled.atlas_requests().is_none());
        drop(disabled);
        observe(&mut cfg);
        let core = start(&path, &cfg, port).unwrap();
        let mut peers = Vec::new();
        for dst in ["local.test", "local.test"] {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            peers.push(stream.local_addr().unwrap().to_string());
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            write!(
                stream,
                "CONNECT {dst}:443 HTTP/1.1\r\nHost: {dst}:443\r\n\r\n"
            )
            .unwrap();
            stream.read_exact(&mut [0; 12]).unwrap();
        }
        let mut socks = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        peers.push(socks.local_addr().unwrap().to_string());
        socks
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        socks.write_all(&[5, 1, 0]).unwrap();
        let mut reply = [0; 10];
        socks.read_exact(&mut reply[..2]).unwrap();
        assert_eq!(reply[..2], [5, 0]);
        socks
            .write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 1, 187])
            .unwrap();
        socks.read_exact(&mut reply).unwrap();
        assert_eq!(reply[..2], [5, 0]);
        let end = Instant::now() + Duration::from_secs(3);
        let expected = vec![("local.test".to_owned(), 2), ("127.0.0.1".to_owned(), 1)];
        while core.destinations() != expected && Instant::now() < end {
            thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(core.destinations(), expected);
        let recent = core.recent_requests();
        assert_eq!(recent.len(), 3);
        let routes = core.atlas_requests().unwrap();
        assert_eq!(routes.len(), 3);
        assert!(
            routes
                .iter()
                .any(|r| r.host == "local.test" && r.exit == "—")
        );
        assert!(
            routes
                .iter()
                .any(|r| r.host == "127.0.0.1" && r.exit == "—")
        );
        for (i, peer) in peers.into_iter().enumerate() {
            let (endpoint, protocol) = if i == 2 {
                ("127.0.0.1:443", "TCP")
            } else {
                ("local.test:443", "HTTP")
            };
            assert!(recent.contains(&(endpoint.into(), protocol.into(), "—".into(), peer)));
        }
    }

    #[test]
    fn handle_can_move_to_worker() {
        fn assert_send<T: Send>() {}
        assert_send::<Core>();
    }

    #[test]
    fn occupied_port_is_rejected_before_spawning() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let result = start(Path::new("missing"), &Value::Null, port);
        assert!(result.err().unwrap().contains(&port.to_string()));
    }

    #[test]
    #[ignore = "set MIMOTRIP_XRAY to a trusted Xray executable"]
    fn xray_starts_and_releases_local_port() {
        let file = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        assert!(executable(&file));
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let cfg = serde_json::json!({
            "log": {"loglevel": "none"},
            "inbounds": [{"protocol": "socks", "listen": "127.0.0.1", "port": port}],
            "outbounds": [{"protocol": "blackhole"}]
        });
        // The desktop hands the core from a short-lived worker to its UI thread.
        let mut core = thread::spawn(move || start(&file, &cfg, port))
            .join()
            .unwrap()
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        assert!(core.running());
        drop(core);
        assert!(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn listener_must_belong_to_expected_process() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listening(std::process::id(), port).unwrap());
        assert!(!listening(u32::MAX, port).unwrap());
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn readiness_does_not_open_a_tunnel() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listening(std::process::id(), port).unwrap());
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
