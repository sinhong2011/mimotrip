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
const LIMIT: usize = 512;

pub struct Lease {
    child: Child,
    replies: BufReader<ChildStdout>,
    restored: bool,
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
    };
    let challenge = read(&mut lease.replies)?.ok_or(FAILED)?;
    if !BASE64_URL_SAFE_NO_PAD
        .decode(&challenge)
        .is_ok_and(|b| b.len() == 16)
    {
        return Err(FAILED.into());
    }
    lease.request(&format!("ENABLE {challenge} {port}"))?;
    Ok(lease)
}

impl Lease {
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
        crate::system_proxy::enable,
        crate::system_proxy::Guard::restore,
    )
}

fn session<G>(
    mut input: impl BufRead,
    mut output: impl Write,
    challenge: &str,
    enable: impl FnOnce(u16) -> Result<G, String>,
    mut restore: impl FnMut(&mut G) -> Result<(), String>,
) -> Result<(), String> {
    send(&mut output, challenge)?;
    let line = read(&mut input)?.ok_or(FAILED)?;
    let port = line
        .strip_prefix(&format!("ENABLE {challenge} "))
        .ok_or(FAILED)?;
    let number = port.parse::<u16>().map_err(|_| FAILED)?;
    if number < 1024 || number.to_string() != port {
        return Err(FAILED.into());
    }
    let mut guard = match enable(number) {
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
            None => return restore(&mut guard),
            _ => return Err(FAILED.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                    |_| Ok(())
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
            session(input.as_bytes(), &mut out, "key", Ok, |port| {
                assert_eq!(*port, 1080);
                calls += 1;
                if explicit && calls == 1 {
                    Err("retry".into())
                } else {
                    Ok(())
                }
            })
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
