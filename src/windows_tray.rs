//! The native tray owns Session, the instance lock and all long-lived workers.
//! Blood runs in an expendable child. A private pair of anonymous pipes carries
//! only the existing UI projection and actions. No listener, port or temp file.
use crate::{
    Session,
    runtime::windows,
    tray,
    tray_windows::{self as native, Placement},
    ui_pipe::{ACTION, DISPLAY, FLAG, NUMBER, Request, SNAPSHOT, sibling, snapshot, worker},
};
use std::{
    collections::VecDeque,
    env,
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, GetCurrentThreadId, OpenEventW, SetEvent,
        WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW, PostThreadMessageW, WM_APP},
};

const UI: &str = "MimoTrip-ui.exe";
#[cfg(test)]
#[path = "chart_render_tests.rs"]
mod chart_render_tests;
#[path = "session_pipe.rs"]
mod session_pipe;
// Starting the companion by hand should open the unique native host.
pub(super) fn redirect_ui() -> bool {
    if worker()
        || env::args_os().any(|a| a == "--headless-render")
        || !env::current_exe()
            .is_ok_and(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(UI)))
    {
        return false;
    }
    if sibling("MimoTrip.exe")
        .and_then(|p| Command::new(p).spawn())
        .is_err()
    {
        error("找不到 MimoTrip.exe，請重新解壓縮完整的 Windows 套件。");
    }
    true
}

// Both directions are bounded. Even a hung child that stops reading cannot
// block the Win32 message loop or the core watchdog.
struct Worker {
    child: Child,
    _job: OwnedHandle,
    requests: Receiver<Request>,
    replies: SyncSender<Vec<u8>>,
    booted: bool,
    closing: Option<Instant>,
    events: VecDeque<u64>,
}

impl Worker {
    fn spawn() -> Result<Self, String> {
        let mut command = Command::new(
            sibling(UI).map_err(|_| "找不到 MimoTrip-ui.exe，請重新解壓縮完整套件。")?,
        );
        command
            .arg(FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let job = windows::new_job()?;
        let mut child = command.spawn().map_err(|_| "無法啟動 MimoTrip-ui.exe。")?;
        if let Err(e) = windows::attach(&job, &child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        let mut input = child.stdout.take().unwrap();
        let mut output = child.stdin.take().unwrap();
        let (send, requests) = mpsc::sync_channel(1);
        let (replies, recv) = mpsc::sync_channel::<Vec<u8>>(1);
        // SAFETY: the host initialized this thread's message queue with pump.
        let tid = unsafe { GetCurrentThreadId() };
        thread::Builder::new()
            .name("mimo-ui-pipe".into())
            .spawn(move || {
                while let Ok(request) = Request::read(&mut input) {
                    if send.send(request).is_err() {
                        break;
                    }
                    // Only a wakeup crosses the message queue, never pointers or data.
                    unsafe {
                        PostThreadMessageW(tid, WM_APP + 0x37, 0, 0);
                    }
                    let Ok(reply) = recv.recv() else {
                        break;
                    };
                    if output
                        .write_all(&(reply.len() as u32).to_le_bytes())
                        .is_err()
                        || output.write_all(&reply).is_err()
                    {
                        break;
                    }
                }
                unsafe {
                    PostThreadMessageW(tid, WM_APP + 0x37, 0, 0);
                }
            })
            .map_err(|_| "無法建立視窗通訊。")?;
        Ok(Self {
            child,
            _job: job,
            requests,
            replies,
            booted: false,
            closing: None,
            events: VecDeque::new(),
        })
    }

    fn enqueue(&mut self, op: u64, idx: u64) {
        if self.events.len() < 32 {
            self.events.push_back(op * 1024 + idx);
        }
    }

    fn finished(&mut self) -> bool {
        if self
            .closing
            .is_some_and(|t| t.elapsed() > Duration::from_secs(2))
        {
            return true;
        }
        !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Default)]
struct View {
    page: u64,
    rule_list: Option<String>,
    placement: Option<Placement>,
    reopen: bool,
    restore: bool,
    worker: Option<Worker>,
}

impl View {
    // A dropped text file opens an editable draft, never a live policy.
    fn preview_list(&mut self, s: &mut Session, path: &std::path::Path) -> Result<(), String> {
        const LIMIT: u64 = 128 * 1024;
        let invalid = "請選擇 128 KiB 以內的 UTF-8 純文字清單。";
        let meta = path.symlink_metadata().map_err(|_| invalid)?;
        if !meta.is_file() || meta.len() > LIMIT {
            return Err(invalid.into());
        }
        let mut text = String::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT + 1).read_to_string(&mut text))
            .map_err(|_| invalid)?;
        s.act(58, 1, &text)?;
        let title = path
            .file_stem()
            .and_then(|v| v.to_str())
            .unwrap_or_default();
        self.rule_list = Some(title.chars().filter(|c| !c.is_control()).take(32).collect());
        self.page = 5;
        Ok(())
    }

    fn show(&mut self, s: &mut Session, op: u64) -> Result<(), String> {
        let target = match op {
            54 => Some(1),
            55 => Some(2),
            56 => Some(7),
            _ => None,
        };
        if let Some(ui) = self.worker.as_mut() {
            if ui.closing.is_some() || ui.finished() {
                self.reopen = true;
                if let Some(p) = target {
                    self.page = p;
                }
            } else {
                native::show_window(ui.child.id());
                ui.enqueue(op, 0);
            }
            return Ok(());
        }
        if let Some(p) = target {
            self.page = p;
        }
        self.reopen = false;
        self.restore = self.placement.is_some();
        let ui = Worker::spawn()?;
        s.ui_pid = Some(ui.child.id());
        s.apply(0, 0, &[]);
        self.worker = Some(ui);
        Ok(())
    }

    fn menu(&mut self, s: &mut Session, op: u64, idx: u64) -> Result<bool, String> {
        match op {
            50 | 54..=56 => self.show(s, op)?,
            52 => return Ok(false),
            53 => {
                let ok = native::copy_address(s.profile.port);
                s.notice(
                    if ok {
                        "已複製本機代理位址"
                    } else {
                        "無法寫入剪貼簿"
                    },
                    !ok,
                );
                if let Some(ui) = &mut self.worker {
                    ui.enqueue(0, 1);
                }
            }
            51 => {
                if let Some(ui) = &mut self.worker
                    && ui.closing.is_none()
                {
                    ui.enqueue(51, 0);
                }
            }
            // Never invert a stale menu click after a concurrent state change.
            4 if idx != s.core.is_some() as u64 => (),
            16 if idx != s.system.is_some() as u64 => (),
            _ => {
                s.apply(op, idx, &[]);
                if let Some(ui) = &mut self.worker
                    && ui.closing.is_none()
                {
                    // Refresh only. The tray has already performed the action.
                    ui.enqueue(0, 1);
                }
            }
        }
        Ok(true)
    }

    fn poll(&mut self, s: &mut Session) -> Result<bool, String> {
        let Some(ui) = self.worker.as_mut() else {
            return Ok(true);
        };
        if ui.finished() {
            let booted = ui.booted;
            self.worker = None;
            s.editor = None;
            s.ui_pid = None;
            s.transfer = Default::default();
            s.sync.leave(0);
            s.apply(0, 0, &[]);
            s.diagnosis.clear();
            s.close_atlas();
            s.close_access();
            if !booted {
                return Err("視窗無法啟動，請確認 MimoTrip.exe 和 MimoTrip-ui.exe 版本相同，並檢查顯示卡驅動程式。".into());
            }
            if self.reopen {
                self.show(s, 50)?;
            }
            return Ok(s.tray.is_some() || self.worker.is_some());
        }
        if self.restore && ui.booted && self.placement.is_some_and(|p| p.restore(ui.child.id())) {
            self.restore = false;
        }
        if ui.closing.is_some() {
            return Ok(true);
        }
        let request = match ui.requests.try_recv() {
            Ok(r) => r,
            Err(mpsc::TryRecvError::Empty) => return Ok(true),
            Err(mpsc::TryRecvError::Disconnected) => {
                ui.closing = Some(Instant::now());
                return Ok(true);
            }
        };
        let Request {
            kind,
            key,
            idx,
            input,
        } = request;
        let mut keep = true;
        let reply = match kind {
            SNAPSHOT => snapshot(s),
            NUMBER => {
                let value = match key {
                    18 => self.page,
                    90 => ui.events.pop_front().unwrap_or(0),
                    _ => s.value(key),
                };
                value.to_le_bytes().to_vec()
            }
            DISPLAY if key == 87 => self.rule_list.take().unwrap_or_default().into_bytes(),
            DISPLAY => {
                let mut text = s.display(key, idx as usize);
                text.truncate(
                    text.floor_char_boundary(crate::ui_pipe::display_limit(key).min(text.len())),
                );
                text.into_bytes()
            }
            ACTION => {
                match key {
                    90 => {
                        s.editor = None;
                        ui.booted = true;
                        s.filter("");
                        s.search_requests("");
                    }
                    94 => {
                        s.editor = None;
                        self.page = if idx <= 12 { idx } else { 0 };
                        self.placement = Placement::capture(ui.child.id());
                        ui.closing = Some(Instant::now());
                        // A rapid Show/menu command can arrive between the last
                        // Blood poll and a sidebar detach. Retain its intent.
                        for event in ui.events.drain(..) {
                            match event / 1024 {
                                50 => self.reopen = true,
                                op @ 54..=56 => {
                                    self.page = match op {
                                        54 => 1,
                                        55 => 2,
                                        _ => 7,
                                    };
                                    self.reopen = true;
                                }
                                _ => (),
                            }
                        }
                    }
                    99 => keep = false,
                    _ => s.apply(key, idx, &input),
                }
                Vec::new()
            }
            _ => unreachable!(),
        };
        if ui.replies.try_send(reply).is_err() {
            ui.closing = Some(Instant::now());
        }
        Ok(keep)
    }
}

// The OS file lock is authoritative. This auto-reset event only requests
// activation on a second launch, scoped to this logon and local profile.
fn activation_name() -> Vec<u16> {
    let mut hasher = DefaultHasher::new();
    env::var_os("LOCALAPPDATA").hash(&mut hasher);
    format!("Local\\MimoTrip-Show-{:016x}\0", hasher.finish())
        .encode_utf16()
        .collect()
}
fn activate() -> bool {
    // SAFETY: both calls use a NUL-terminated name and an owned event handle.
    let raw = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, activation_name().as_ptr()) };
    if raw.is_null() {
        return false;
    }
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    unsafe { SetEvent(event.as_raw_handle()) != 0 }
}
fn error(msg: &str) {
    let msg = crate::messages::translate(crate::language::Language::load(), msg);
    let text: Vec<u16> = msg.encode_utf16().chain([0]).collect();
    unsafe {
        MessageBoxW(
            null_mut(),
            text.as_ptr(),
            windows_sys::core::w!("MimoTrip"),
            MB_OK | MB_ICONERROR,
        );
    }
}

fn supervise(s: &mut Session) -> Result<(), String> {
    let quiet = env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--tray")]);
    let handoff = env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--connect-stdin")]);
    if let Err(e) = s.act(90, 0, "") {
        if handoff {
            // Never pass a new session to another instance.
            return Err(e);
        }
        return if s.blocked && (quiet || activate()) {
            Ok(())
        } else {
            Err(e)
        };
    }
    let raw = unsafe { CreateEventW(null(), 0, 0, activation_name().as_ptr()) };
    let event = (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw) });
    s.apply(0, 0, &[]);
    let mut view = View::default();
    if handoff {
        let profile = session_pipe::receive()?;
        s.profile = profile;
        s.changed = true;
        s.revision += 1;
        s.filter("");
        // Use the normal local proxy action. No system proxy, TUN, vault
        // unlock, subscription refresh or autostart changes on handoff.
        if let Err(issue) = s.act(4, 0, "") {
            s.notice(&issue, true);
        }
    }
    let mut args = env::args_os().skip(1);
    if let Some(path) = args.next().map(std::path::PathBuf::from)
        && args.next().is_none()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
        && let Err(issue) = view.preview_list(s, &path)
    {
        view.page = 5;
        s.notice(&issue, true);
    }
    if !native::pump(0) {
        return Ok(());
    }
    if !quiet || s.tray.is_none() {
        view.show(s, 50)?;
    }
    let mut last = Instant::now();
    let mut dialog: Option<thread::JoinHandle<()>> = None;
    loop {
        let interval = if s.pending.is_some() {
            75
        } else if s.debug.running() {
            350
        } else {
            980
        };
        let wait = Duration::from_millis(interval)
            .saturating_sub(last.elapsed())
            .as_millis()
            .min(180);
        if !native::pump(wait as u32) {
            break;
        }
        let mut keep = Ok(true);
        if event
            .as_ref()
            .is_some_and(|e| unsafe { WaitForSingleObject(e.as_raw_handle(), 0) == WAIT_OBJECT_0 })
        {
            keep = view.show(s, 50).map(|_| true);
        }
        if let Some((op, idx)) = s.tray.as_mut().and_then(tray::Tray::next) {
            keep = view.menu(s, op, idx);
        }
        if matches!(keep, Ok(true)) {
            keep = view.poll(s);
        }
        match keep {
            Ok(false) => break,
            Err(e) if s.tray.is_none() => return Err(e),
            Err(e) if dialog.as_ref().is_none_or(thread::JoinHandle::is_finished) => {
                dialog = thread::Builder::new()
                    .name("mimo-message".into())
                    .spawn(move || error(&e))
                    .ok();
            }
            _ => (),
        }
        if last.elapsed() >= Duration::from_millis(interval) {
            last = Instant::now();
            if s.core.is_some() || s.pending.is_some() || s.debug.running() || s.sync_enabled() {
                s.apply(0, 0, &[]);
            }
        }
    }
    Ok(())
}

pub fn run() {
    if env::args_os().any(|a| a == "--headless-render") {
        let status =
            sibling(UI).and_then(|p| Command::new(p).args(env::args_os().skip(1)).status());
        std::process::exit(status.ok().and_then(|s| s.code()).unwrap_or(1));
    }
    // Use the same physical coordinate space as the Blood child. Otherwise
    // DPI virtualization rounds its bounds each time it is restored.
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut session = Session::new();
    let result = supervise(&mut session);
    let _ = session.act(99, 0, "");
    if let Err(e) = result {
        error(&e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_file_opens_a_deduplicated_draft_without_applying() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("AI.txt");
        std::fs::write(&path, "a.test,b.test,\r\nA.test").unwrap();
        let mut s = Session::new();
        let mut view = View::default();
        view.preview_list(&mut s, &path).unwrap();
        assert_eq!(view.rule_list.as_deref(), Some("AI"));
        assert_eq!(view.page, 5);
        assert_eq!(s.value(82), 2);
        assert!(!s.changed && s.profile.lists.is_empty() && s.profile.rules.is_empty());
        std::fs::write(&path, vec![b'a'; 131073]).unwrap();
        assert!(view.preview_list(&mut s, &path).is_err());
        std::fs::write(&path, "https://bad.test/").unwrap();
        assert!(view.preview_list(&mut s, &path).is_err());
        assert_eq!(s.value(82), 2);
    }

    #[test]
    fn no_ui_required_for_tray_mode_and_navigation() {
        let mut session = Session::new();
        let mut view = View::default();
        assert!(view.menu(&mut session, 13, 2).unwrap());
        assert_eq!(session.value(12), 2);
        assert!(view.menu(&mut session, 51, 0).unwrap());
        assert!(view.worker.is_none());
        assert!(session.ui_pid.is_none());
        assert!(!view.menu(&mut session, 52, 0).unwrap());
    }
}
