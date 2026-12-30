//! The helper owns the original settings. Closing the GUI's private command
//! pipe (including on abnormal GUI termination) requests restoration.
use base64::prelude::{BASE64_URL_SAFE_NO_PAD, Engine as _};
use ring::rand::{SecureRandom, SystemRandom};
use std::{
    env,
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, ChildStdout, Command, Stdio},
};

const FAILED: &str = "無法與系統代理輔助程式通訊，請檢查系統代理設定。";
// Maximum packet includes 8 KiB of canonical bypass data, base64, and framing.
const LIMIT: usize = 11 * 1024;

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Manual(u16),
    #[cfg(windows)]
    Custom(u16, String),
    #[cfg(windows)]
    Pac(String),
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let port = raw.parse::<u16>().map_err(|_| FAILED)?;
    if port < 1024 || port.to_string() != raw {
        return Err(FAILED.into());
    }
    Ok(port)
}

impl Target {
    fn request(&self, challenge: &str) -> String {
        match self {
            Self::Manual(port) => format!("ENABLE {challenge} {port}"),
            #[cfg(windows)]
            Self::Custom(port, list) => format!(
                "CUSTOM {challenge} {port} {}",
                BASE64_URL_SAFE_NO_PAD.encode(list)
            ),
            #[cfg(windows)]
            Self::Pac(url) => format!("PAC {challenge} {url}"),
        }
    }
    fn parse(line: &str, challenge: &str) -> Result<Self, String> {
        let (action, payload) = line.split_once(' ').ok_or(FAILED)?;
        let raw = payload
            .strip_prefix(challenge)
            .and_then(|x| x.strip_prefix(' '))
            .ok_or(FAILED)?;
        match action {
            "ENABLE" => Ok(Self::Manual(parse_port(raw)?)),
            #[cfg(windows)]
            "CUSTOM" => {
                let (port, data) = raw.split_once(' ').ok_or(FAILED)?;
                let list =
                    String::from_utf8(BASE64_URL_SAFE_NO_PAD.decode(data).map_err(|_| FAILED)?)
                        .map_err(|_| FAILED)?;
                if list.len() > 8192 || list.chars().any(char::is_control) {
                    return Err(FAILED.into());
                }
                Ok(Self::Custom(parse_port(port)?, list))
            }
            #[cfg(windows)]
            "PAC" => Ok(Self::Pac(raw.to_owned())),
            _ => Err(FAILED.into()),
        }
    }

    fn install(self) -> Result<crate::system_proxy::Guard, String> {
        match self {
            Self::Manual(port) => crate::system_proxy::enable(port),
            #[cfg(windows)]
            Self::Custom(port, list) => crate::system_proxy::enable_bypass(port, &list),
            #[cfg(windows)]
            Self::Pac(url) => crate::system_proxy::enable_pac(&url),
        }
    }
}

pub struct Lease {
    child: Child,
    replies: BufReader<ChildStdout>,
    restored: bool,
    #[cfg(windows)]
    pac: Option<crate::pac_server::Server>,
}

fn read(input: &mut impl BufRead) -> Result<Option<String>, String> {
    let mut line = String::new();
    if input
        .take(LIMIT as u64 + 1)
        .read_line(&mut line)
        .map_err(|_| FAILED)?
        == 0
    {
        return Ok(None);
    }
    if line.len() > LIMIT || line.pop() != Some('\n') || line.chars().any(char::is_control) {
        return Err(FAILED.into());
    }
    Ok(Some(line))
}

fn send(output: &mut impl Write, message: &str) -> Result<(), String> {
    if message.len() >= LIMIT || message.chars().any(char::is_control) {
        return Err(FAILED.into());
    }
    writeln!(output, "{message}")
        .and_then(|_| output.flush())
        .map_err(|_| FAILED.into())
}

pub fn enable(port: u16) -> Result<Lease, String> {
    if port < 1024 {
        return Err("無效的本機代理埠。".into());
    }
    start(Target::Manual(port))
}

#[cfg(windows)]
pub(super) fn enable_bypass(port: u16, list: &str) -> Result<Lease, String> {
    start(Target::Custom(port, list.to_owned()))
}

#[cfg(windows)]
pub(super) fn enable_pac(script: String) -> Result<Lease, String> {
    let server = crate::pac_server::Server::start(script)?;
    let mut lease = start(Target::Pac(server.url().to_owned()))?;
    lease.pac = Some(server);
    Ok(lease)
}

fn start(target: Target) -> Result<Lease, String> {
    let exe = env::current_exe()
        .map_err(|_| FAILED)?
        .with_file_name(if cfg!(windows) {
            "mimo-lite.exe"
        } else {
            "mimo-lite"
        });
    let mut command = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command
        .arg("--system-proxy-lease")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "無法啟動系統代理輔助程式，請檢查 mimo-lite。")?;
    let replies = BufReader::new(child.stdout.take().expect("piped stdout"));
    let mut lease = Lease {
        child,
        replies,
        restored: false,
        #[cfg(windows)]
        pac: None,
    };
    let challenge = read(&mut lease.replies)?.ok_or(FAILED)?;
    if !BASE64_URL_SAFE_NO_PAD
        .decode(&challenge)
        .is_ok_and(|b| b.len() == 16)
    {
        return Err(FAILED.into());
    }
    lease.request(&target.request(&challenge))?;
    Ok(lease)
}

impl Lease {
    #[cfg(windows)]
    pub(super) fn refresh_pac(&mut self, script: String) -> Result<(), String> {
        let current = self.pac.as_ref().ok_or(FAILED)?;
        if current.same(&script) {
            return Ok(());
        }
        // Keep the old URL available until the helper commits and notifies.
        let next = crate::pac_server::Server::start(script)?;
        self.request(&format!("REPLACE {}", next.url()))?;
        self.pac = Some(next);
        Ok(())
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    pub fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn request(&mut self, command: &str) -> Result<(), String> {
        send(self.child.stdin.as_mut().ok_or(FAILED)?, command)?;
        match read(&mut self.replies)?.as_deref() {
            Some("OK") => Ok(()),
            Some(s) if s.starts_with("ERR ") => Err(s[4..].to_owned()),
            _ => Err(FAILED.into()),
        }
    }

    pub fn restore(&mut self) -> Result<(), String> {
        if !self.restored {
            self.request("RESTORE")?;
            self.restored = true;
        }
        Ok(())
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

#[cfg(windows)]
fn is_pipe(handle: &impl std::os::windows::io::AsRawHandle) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_PIPE, GetFileType};
    // SAFETY: both standard handles remain borrowed for the call.
    unsafe { GetFileType(handle.as_raw_handle()) == FILE_TYPE_PIPE }
}

#[cfg(unix)]
fn is_pipe(handle: &impl std::os::fd::AsRawFd) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: only inspect a complete stat for the borrowed descriptor.
    unsafe {
        libc::fstat(handle.as_raw_fd(), stat.as_mut_ptr()) == 0
            && stat.assume_init().st_mode & libc::S_IFMT == libc::S_IFIFO
    }
}

pub fn serve() -> Result<(), String> {
    let (input, output) = (io::stdin(), io::stdout());
    if !is_pipe(&input) || !is_pipe(&output) {
        return Err(FAILED.into());
    }
    // The challenge prevents stale requests, pasted commands and redirected
    // files from activating a lease. It is not an OS authentication boundary.
    let mut nonce = [0u8; 16];
    SystemRandom::new().fill(&mut nonce).map_err(|_| FAILED)?;
    session(
        input.lock(),
        output.lock(),
        &BASE64_URL_SAFE_NO_PAD.encode(nonce),
        Target::install,
        crate::system_proxy::Guard::restore,
        #[cfg(windows)]
        crate::system_proxy::Guard::replace_pac,
    )
}

fn session<G>(
    mut input: impl BufRead,
    mut output: impl Write,
    challenge: &str,
    enable: impl FnOnce(Target) -> Result<G, String>,
    mut restore: impl FnMut(&mut G) -> Result<(), String>,
    #[cfg(windows)] mut replace: impl FnMut(&mut G, &str) -> Result<(), String>,
) -> Result<(), String> {
    send(&mut output, challenge)?;
    let line = read(&mut input)?.ok_or(FAILED)?;
    let target = Target::parse(&line, challenge)?;
    #[cfg(windows)]
    let pac = matches!(target, Target::Pac(_));
    let mut guard = match enable(target) {
        Ok(g) => g,
        Err(e) => return send(&mut output, &format!("ERR {e}")),
    };
    // The backend guard also restores on Drop if either pipe fails. A failed
    // explicit restore retains the guard and keeps the retry channel open.
    send(&mut output, "OK")?;
    loop {
        match read(&mut input)?.as_deref() {
            Some("RESTORE") => match restore(&mut guard) {
                Ok(()) => return send(&mut output, "OK"),
                Err(e) => send(&mut output, &format!("ERR {e}"))?,
            },
            #[cfg(windows)]
            Some(command) if pac && command.starts_with("REPLACE ") => {
                match replace(&mut guard, &command[8..]) {
                    Ok(()) => send(&mut output, "OK")?,
                    Err(e) => send(&mut output, &format!("ERR {e}"))?,
                }
            }
            None => return restore(&mut guard),
            _ => return Err(FAILED.into()),
        }
    }
}

// The loopback suite exercises the actual child/pipe lifetime. This test
// process never runs serve() or touches Windows, macOS or Linux settings.
#[cfg(test)]
pub(crate) fn test_lease() -> Lease {
    let mut child = Command::new(env::current_exe().unwrap())
        .args(["--exact", "lease::tests::mock_owner", "--nocapture"])
        .env("MIMO_TEST_OWNER", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut replies = BufReader::new(child.stdout.take().unwrap());
    // Skip the Rust harness banner up to the child readiness marker.
    let mut line = String::new();
    while !line.trim_end().ends_with("OWNER_READY") {
        line.clear();
        assert_ne!(replies.read_line(&mut line).unwrap(), 0);
    }
    Lease {
        child,
        replies,
        restored: false,
        #[cfg(windows)]
        pac: None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mock_owner() {
        if std::env::var("MIMO_TEST_OWNER").as_deref() != Ok("1") {
            return;
        }
        let mut output = std::io::stdout().lock();
        super::send(&mut output, "OWNER_READY").unwrap();
        let mut input = std::io::stdin().lock();
        let mut refreshed = false;
        while let Some(command) = super::read(&mut input).unwrap() {
            if command.starts_with("REPLACE http://127.0.0.1:") {
                super::send(
                    &mut output,
                    if refreshed {
                        "ERR simulated PAC conflict"
                    } else {
                        "OK"
                    },
                )
                .unwrap();
                refreshed = true;
                continue;
            }
            assert_eq!(command, "RESTORE");
            super::send(&mut output, "OK").unwrap();
            break;
        }
    }

    use super::*;

    #[cfg(windows)]
    #[test]
    fn private_requests_are_bounded_and_only_pac_leases_can_refresh() {
        let nonce = "unique";
        for list in ["", "<local>;127.*;[::1];*.example.test", &"x".repeat(8192)] {
            let target = Target::Custom(10818, list.into());
            assert_eq!(
                Target::parse(&target.request(nonce), nonce).unwrap(),
                target
            );
        }
        for invalid in [
            "CUSTOM other 10818 ",
            "CUSTOM unique 0 ",
            "CUSTOM unique 10818 Cg",
            "CUSTOM unique 10818 ?",
            "PAC stale http://localhost",
        ] {
            assert!(Target::parse(invalid, nonce).is_err());
        }
        let mut count = 0;
        let mut output = Vec::new();
        session(
            &b"PAC key foo\nREPLACE bar\nREPLACE baz\nRESTORE\n"[..],
            &mut output,
            "key",
            Ok,
            |t| {
                assert_eq!(*t, Target::Pac("bar".into()));
                Ok(())
            },
            |t, url| {
                count += 1;
                if count == 2 {
                    return Err("changed".into());
                }
                *t = Target::Pac(url.into());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(output, b"key\nOK\nOK\nERR changed\nOK\n");
        assert!(
            session(
                &b"ENABLE key 10818\nREPLACE url\n"[..],
                io::sink(),
                "key",
                Ok,
                |_| Ok(()),
                |_, _| panic!()
            )
            .is_err()
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires trusted Rust Lite in MIMOTRIP_XRAY_RUST, loopback only"]
    fn live_pac_rotates_only_after_commit_and_recovers_from_helper_rejection() {
        use crate::{Engine, Selection, Session, pac_server};
        use std::{
            net::{Ipv4Addr, TcpListener},
            time::{Duration, Instant},
        };
        fn wait(s: &mut Session) {
            let start = Instant::now();
            while s.pending.is_some() {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(15));
                s.poll();
            }
        }
        fn read_url(url: &str) -> Option<String> {
            let client = reqwest::blocking::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap();
            client
                .get(url)
                .send()
                .ok()?
                .error_for_status()
                .ok()?
                .text()
                .ok()
        }
        assert!(std::env::var_os("MIMOTRIP_XRAY_RUST").is_some());
        let mut s = Session::new();
        let upstream = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        s.profile.nodes = crate::session_tests::loopback_nodes(&upstream);
        s.profile.port = crate::runtime::probe_port().unwrap();
        s.profile.engine = Selection(Some(Engine::RustLite));
        s.act(46, 0, "1,1\n2\nPrivate group\nai.example.test")
            .unwrap();
        s.act(77000, 14, "office.example.test").unwrap();
        s.act(4, 0, "").unwrap();
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        let script = s
            .profile
            .system_policy
            .active_script(&s.profile)
            .unwrap()
            .unwrap();
        let server = pac_server::Server::start(script).unwrap();
        let first = server.url().to_owned();
        let mut lease = test_lease();
        let pid = lease.id();
        lease.pac = Some(server);
        s.system = Some(lease);
        assert!(s.act(77000, 0, "").is_err());
        assert!(read_url(&first).unwrap().contains("ai.example.test"));
        s.act(76901, 0, "").unwrap();
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        assert!(!s.profile.lists[0].enabled);
        assert!(read_url(&first).is_none());
        let second = s
            .system
            .as_ref()
            .unwrap()
            .pac
            .as_ref()
            .unwrap()
            .url()
            .to_owned();
        let text = read_url(&second).unwrap();
        assert!(!text.contains("ai.example.test"));
        assert!(text.contains("office.example.test"));
        s.changed = false;
        s.act(13, 0, "").unwrap();
        wait(&mut s);
        assert!(
            s.error && s.status.contains("simulated PAC conflict"),
            "{}",
            s.status
        );
        assert!(!s.changed && s.profile.mode == 1 && s.core.as_mut().unwrap().0.running());
        assert_eq!(s.system.as_ref().unwrap().id(), pid);
        assert_eq!(read_url(&second).unwrap(), text);
        s.act(4, 0, "").unwrap();
        assert!(s.system.is_none() && s.core.is_none());
        assert!(read_url(&second).is_none());
    }

    #[test]
    fn malformed_or_replayed_requests_cannot_activate() {
        for message in [
            "",
            "ENABLE stale 1080\n",
            "ENABLE key 1080",
            "ENABLE key 0\n",
            "ENABLE key 65536\n",
            "ENABLE key +1080\n",
            "ENABLE key 1080 x\n",
            "ENABLE key 1080\r\n",
            &"x".repeat(LIMIT + 1),
        ] {
            assert!(
                session(
                    message.as_bytes(),
                    io::sink(),
                    "key",
                    |_| -> Result<(), String> { panic!("invalid request reached backend") },
                    |_| Ok(()),
                    #[cfg(windows)]
                    |_, _| unreachable!()
                )
                .is_err()
            );
        }
    }

    #[test]
    fn broken_reply_or_invalid_command_drops_the_guard() {
        use std::cell::Cell;
        struct Mock<'a>(&'a Cell<bool>);
        impl Drop for Mock<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        // Four bytes fit only the challenge, simulating a lost reply pipe.
        for capacity in [4, 32] {
            let restored = Cell::new(false);
            let mut output = [0u8; 32];
            let result = session(
                &b"ENABLE key 1080\nBAD\n"[..],
                &mut output[..capacity],
                "key",
                |_| Ok(Mock(&restored)),
                |_| panic!("unexpected explicit restore"),
                #[cfg(windows)]
                |_, _| unreachable!(),
            );
            assert!(result.is_err());
            assert!(restored.get());
        }
    }

    #[test]
    fn eof_and_retry_use_the_original_guard() {
        for explicit in [false, true] {
            let mut input = String::from("ENABLE key 1080\n");
            if explicit {
                input.push_str("RESTORE\nRESTORE\n");
            }
            let mut out = Vec::new();
            let mut calls = 0;
            session(
                input.as_bytes(),
                &mut out,
                "key",
                Ok,
                |port| {
                    assert_eq!(*port, Target::Manual(1080));
                    calls += 1;
                    if explicit && calls == 1 {
                        Err("retry".into())
                    } else {
                        Ok(())
                    }
                },
                #[cfg(windows)]
                |_, _| unreachable!(),
            )
            .unwrap();
            assert_eq!(calls, if explicit { 2 } else { 1 });
            assert_eq!(
                String::from_utf8(out).unwrap(),
                if explicit {
                    "key\nOK\nERR retry\nOK\n"
                } else {
                    "key\nOK\n"
                }
            );
        }
    }
}
