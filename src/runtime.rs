//! An owned proxy process. Settings are provided only through a private stdin pipe.

#[path = "engine_runtime.rs"]
mod engine_runtime;
pub use engine_runtime::find_engine;
use mimo_engine::Engine;
use serde_json::Value;
#[cfg(unix)]
use std::process::Command;
use std::{
    collections::HashMap,
    env,
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Stdio},
    sync::{Arc, Mutex, Weak},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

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

type Counts = Mutex<HashMap<String, u64>>;

/// Opt in for one startup only. Xray sends access records to its private stdout pipe.
pub fn observe(config: &mut Value) {
    config["log"] = serde_json::json!({"access":"", "error":"none", "dnsLog":false});
}

/// Parse just the destination of accepted requests on our local inbound. Ignore
/// messages from other inbounds, userinfo, URL paths, query strings and headers.
fn destination(line: &str) -> Option<String> {
    use std::net::{IpAddr, SocketAddr};
    let (_, record) = line.split_once(" from ")?;
    let mut fields = record.split_ascii_whitespace();
    fn strip(s: &str) -> Option<&str> {
        s.strip_prefix("tcp:").or_else(|| s.strip_prefix("udp:"))
    }
    let source = fields.next()?;
    let peer = strip(source).unwrap_or(source).parse::<SocketAddr>().ok()?;
    if !peer.ip().is_loopback() || fields.next()? != "accepted" {
        return None;
    }
    let target = fields.next()?;
    if fields.next()? != "[local" {
        return None;
    }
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
        return (socket.port() != 0).then(|| socket.ip().to_string());
    }
    let host = match endpoint.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok_and(|p| p > 0) => host,
        Some(_) => return None,
        None => endpoint,
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(ip.to_string());
    }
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

fn count_destinations(mut input: impl Read, counts: Weak<Counts>) {
    // Discard oversized lines in full instead of allowing an unbounded read_line.
    let mut buf = Zeroizing::new([0u8; 4096]);
    let mut line = Zeroizing::new([0u8; 1024]);
    let mut used = 0;
    while let Ok(n) = input.read(&mut buf[..]) {
        if n == 0 {
            break;
        }
        for &byte in &buf[..n] {
            if byte != b'\n' {
                if used < line.len() {
                    line[used] = byte;
                    used += 1;
                }
                continue;
            }
            if used < line.len()
                && let Ok(text) = std::str::from_utf8(&line[..used])
                && let Some(host) = destination(text)
            {
                let Some(totals) = counts.upgrade() else {
                    return;
                };
                let Ok(mut totals) = totals.lock() else {
                    return;
                };
                if let Some(n) = totals.get_mut(&host) {
                    *n = n.saturating_add(1);
                } else if totals.len() < 128 {
                    totals.insert(host, 1);
                }
            }
            line[..used].zeroize();
            used = 0;
        }
        buf[..n].zeroize();
    }
}

pub struct Core {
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
            Ok(map) => map.iter().map(|(host, n)| (host.clone(), *n)).collect(),
            Err(_) => return vec![],
        };
        result.sort_unstable_by(|(a, n), (b, m)| m.cmp(n).then(a.cmp(b)));
        result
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

/// All engines share the same startup deadline, ownership guard and PID checks.
pub fn start_engine(engine: Engine, exe: &Path, config: &Value, port: u16) -> Result<Core, String> {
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
    let observe = engine == Engine::Xray
        && config["log"]["access"] == ""
        && config["log"]["error"] == "none"
        && config["log"]["dnsLog"] == false;
    let (mut command, mut workspace) = engine_runtime::prepare(engine, exe)?;
    crate::policy::stage(engine, config, exe, &mut command, &mut workspace)?;
    command
        .stdin(Stdio::piped())
        .stdout(if observe {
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
    if let Some(output) = core.child.stdout.take() {
        let counts = Arc::new(Counts::default());
        let weak = Arc::downgrade(&counts);
        thread::Builder::new()
            .name("mimo-destinations".into())
            .spawn(move || count_destinations(output, weak))
            .map_err(|_| "無法啟動目的地統計。")?;
        core.counts = Some(counts);
    }

    // A broken executable may never read stdin. Keep even a full pipe under the startup deadline.
    let deadline = Instant::now() + Duration::from_secs(6);
    let mut input = core.child.stdin.take().ok_or("無法開啟核心輸入。")?;
    let writer = thread::Builder::new()
        .spawn(move || input.write_all(&bytes))
        .map_err(|_| "無法啟動核心設定傳輸。")?;
    while !writer.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if !writer.is_finished() || !matches!(writer.join(), Ok(Ok(()))) {
        return Err("無法傳送核心設定，請檢查核心版本。".into());
    }
    let mut mihomo_settled = false;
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
            if tun {
                crate::desktop_tun::verify_started(&mut core)?;
            }
            return Ok(core);
        }
        mihomo_settled = false;
        thread::sleep(Duration::from_millis(40));
    }
    Err(format!("等待 {} 開啟本機連接埠逾時。", engine.label()))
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

    #[test]
    fn retains_only_accepted_local_destinations_and_bounds_counts() {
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
        let map = counts.lock().unwrap();
        assert_eq!(map.len(), 128);
        assert_eq!(map["example.org"], 2);
        assert!(!map.contains_key("dropped.test"));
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
        drop(disabled);
        observe(&mut cfg);
        let core = start(&path, &cfg, port).unwrap();
        for dst in ["local.test", "local.test"] {
            let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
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
