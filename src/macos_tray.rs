//! Keep the proxy in one non-graphical supervisor. Only one child instantiates
//! AppKit at a time, either a Blood window with its menu or just a status item.
//! Swapping children returns *all* window, font, runtime and Metal allocations.
use crate::{
    Session, tray,
    ui_pipe::{self as pipe, ACTION, DISPLAY, FLAG, MENU, NUMBER, Request, SNAPSHOT},
};
use std::{
    cell::RefCell,
    collections::VecDeque,
    env,
    ffi::CString,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, SyncSender},
    thread,
    time::{Duration, Instant},
};

const UI: &str = "MimoTrip-ui";
const MENU_PROCESS: &str = "--mimo-menu";

unsafe extern "C" {
    fn mimo_mac_menu_open();
    fn mimo_mac_pump() -> u64;
    fn mimo_mac_window() -> u64;
    fn mimo_mac_show();
    fn mimo_mac_placement(restore: u64);
    fn mimo_mac_copy(port: u16);
    fn mimo_mac_failure(reason: *const libc::c_char);
    fn mimo_pool_begin() -> *mut libc::c_void;
    fn mimo_pool_end(pool: *mut libc::c_void);
    fn notify_register_check(name: *const libc::c_char, token: *mut i32) -> u32;
    fn notify_check(token: i32, pending: *mut i32) -> u32;
    fn notify_post(name: *const libc::c_char) -> u32;
    fn notify_cancel(token: i32) -> u32;
}

// Each ObjC boundary has a short autorelease pool, even while hidden.
// SAFETY: AppKit calls are confined to the main thread of the current child.
fn pooled<T>(f: impl FnOnce() -> T) -> T {
    let p = unsafe { mimo_pool_begin() };
    let value = f();
    unsafe { mimo_pool_end(p) };
    value
}
thread_local! {
    static STATUS: RefCell<Option<tray::Tray>>=const {RefCell::new(None)};
}
fn current_menu() -> Option<tray::Model> {
    let bytes = pipe::client(|c| c.call(MENU, 0, 0, &[]));
    serde_json::from_slice(&bytes).ok()
}
fn refresh_menu() {
    if let Some(model) = current_menu() {
        pooled(|| {
            STATUS.with_borrow_mut(|t| {
                if let Some(t) = t {
                    t.publish(model)
                }
            })
        });
    }
}
fn attach() {
    let tray = pooled(tray::create);
    STATUS.with_borrow_mut(|t| *t = tray);
}
fn command(window: u64) -> u64 {
    let available = STATUS.with_borrow(Option::is_some);
    let answer = pipe::client(|c| c.poll(window | ((available as u64) << 8)));
    if answer != 0 {
        return answer;
    }
    pooled(|| {
        STATUS.with_borrow_mut(|t| {
            let Some(tray) = t.as_mut() else { return 0 };
            let Some((op, i)) = tray.next() else { return 0 };
            // AppKit can keep a modal menu visible across a subscription refresh
            // or a completed switch. Do not run its old choice against a new slot.
            if matches!(op, 3..=5 | 13 | 16 | 29 | 76900 | 76901) {
                let Some(model) = current_menu() else {
                    return 0;
                };
                if !tray.accepts(&model, op) {
                    tray.publish(model);
                    return 0;
                }
            }
            op * 1024 + i
        })
    })
}
pub(super) fn ui_number(key: u64) -> u64 {
    if key == 19 {
        return STATUS.with_borrow(Option::is_some) as u64;
    }
    let window = unsafe { mimo_mac_window() };
    let action = command(window);
    if matches!(action / 1024, 50 | 54..=56) {
        unsafe { mimo_mac_show() };
    }
    if action == 0 && window & 16 != 0 {
        return 51 * 1024;
    }
    action
}
pub(super) fn prepare_action(op: u64, idx: u64) -> u64 {
    if op == 90 {
        unsafe { mimo_mac_placement(1) };
        attach();
    } else if op == 94 {
        unsafe { mimo_mac_placement(0) };
    }
    idx
}
pub(super) fn after_action(op: u64) {
    // Dismissing a notice and resetting a search do not change menu state.
    if !matches!(op, 12 | 20 | 25 | 94 | 96 | 99) {
        refresh_menu();
    }
}
pub(super) fn is_menu() -> bool {
    env::args_os().nth(1).is_some_and(|arg| arg == MENU_PROCESS)
}
fn menu_only() {
    unsafe { mimo_mac_menu_open() };
    attach();
    if !STATUS.with_borrow(Option::is_some) {
        std::process::exit(4);
    }
    refresh_menu();
    let mut refreshed = Instant::now();
    loop {
        let app = unsafe { mimo_mac_pump() };
        let event = if app != 0 { app * 1024 } else { command(0) };
        let (op, idx) = (event / 1024, event % 1024);
        match op {
            50 | 54..=56 | 52 => {
                pipe::client(|c| c.call(ACTION, op, idx, &[]));
                break;
            }
            53 => {
                let port = pipe::number(2) as u16;
                unsafe { mimo_mac_copy(port) };
            }
            3..=5 | 13 | 16 | 29 | 76900 | 76901 => {
                pipe::action(op, idx, &[]);
                refreshed = Instant::now();
            }
            _ => (),
        }
        if refreshed.elapsed() >= Duration::from_millis(900) {
            refresh_menu();
            refreshed = Instant::now();
        }
    }
    pooled(|| STATUS.with_borrow_mut(|t| *t = None));
}

pub(super) fn redirect_ui() -> bool {
    if pipe::worker()
        || env::args_os().any(|a| a == "--headless-render")
        || !env::current_exe().is_ok_and(|p| p.file_name().is_some_and(|n| n == UI))
    {
        return false;
    }
    if pipe::sibling("MimoTrip")
        .and_then(|path| Command::new(path).spawn())
        .is_err()
    {
        error("請重新解壓縮完整的 MimoTrip.app。");
    }
    true
}

struct Worker {
    child: Child,
    input: Receiver<Request>,
    output: SyncSender<Vec<u8>>,
    window: bool,
    status: u64,
    started: Instant,
    closing: bool,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Worker {
    fn spawn(window: bool) -> io::Result<Self> {
        let exe = if window {
            pipe::sibling(UI)?
        } else {
            env::current_exe()?
        };
        // Only the presentation worker draws. Avoid a separate allocator
        // magazine per CPU for this mostly single-threaded workload. Keep
        // user overrides, and never change the proxy or supervisor allocator.
        let mut command = Command::new(exe);
        if env::var_os("MIMOTRIP_SYSTEM_MALLOC").is_none() {
            for (key, value) in [("MallocMaxMagazines", "2"), ("MallocSpaceEfficient", "1")] {
                if env::var_os(key).is_none() {
                    command.env(key, value);
                }
            }
        }
        let mut child = command
            .arg(if window { FLAG } else { MENU_PROCESS })
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut src = child.stdout.take().unwrap();
        let mut dst = child.stdin.take().unwrap();
        let (send, input) = mpsc::sync_channel(1);
        let (output, receive) = mpsc::sync_channel::<Vec<u8>>(1);
        let worker = Self {
            child,
            input,
            output,
            window,
            status: 0,
            started: Instant::now(),
            closing: false,
        };
        thread::Builder::new()
            .name("menu-pipe".into())
            .spawn(move || {
                while let Ok(req) = Request::read(&mut src) {
                    if send.send(req).is_err() {
                        break;
                    }
                    let Ok(reply) = receive.recv() else {
                        break;
                    };
                    if dst.write_all(&(reply.len() as u32).to_le_bytes()).is_err()
                        || dst.write_all(&reply).is_err()
                    {
                        break;
                    }
                }
            })?;
        Ok(worker)
    }
    fn wait_close(&mut self) {
        let start = Instant::now();
        while matches!(self.child.try_wait(), Ok(None))
            && start.elapsed() < Duration::from_millis(850)
        {
            thread::sleep(Duration::from_millis(4));
        }
    }
}

// Finder and launching another copy can only request that the active profile
// be shown. Notifications carry neither credentials nor executable commands.
struct Relaunch(i32);
impl Relaunch {
    fn name(action: &str) -> CString {
        let mut hash = DefaultHasher::new();
        env::var_os("HOME").hash(&mut hash);
        CString::new(format!(
            "user.uid.{}.app.mimotrip.{action}.{:x}",
            unsafe { libc::getuid() },
            hash.finish()
        ))
        .unwrap()
    }
    fn post(action: &str) {
        unsafe { notify_post(Self::name(action).as_ptr()) };
    }
    fn wake_existing() -> bool {
        // A lock could belong to mimo-lite. Only suppress the error if a
        // graphical supervisor answers for this profile.
        let ack = Self::listen("ack");
        Self::post("show");
        let deadline = Instant::now() + Duration::from_millis(700);
        while Instant::now() < deadline {
            if ack.pending() {
                return true;
            }
            thread::sleep(Duration::from_millis(15));
        }
        false
    }
    fn listen(action: &str) -> Self {
        let mut token = -1;
        unsafe { notify_register_check(Self::name(action).as_ptr(), &mut token) };
        let item = Self(token);
        item.pending();
        item
    }
    fn pending(&self) -> bool {
        let mut changed = 0;
        self.0 >= 0 && unsafe { notify_check(self.0, &mut changed) } == 0 && changed != 0
    }
}
impl Drop for Relaunch {
    fn drop(&mut self) {
        if self.0 >= 0 {
            unsafe { notify_cancel(self.0) };
        }
    }
}

#[derive(Default)]
struct View {
    page: u64,
    queue: VecDeque<u64>,
}
impl View {
    fn route(&mut self, op: u64) {
        self.page = match op {
            54 => 1,
            55 => 2,
            56 => 7,
            _ => self.page,
        };
    }
    fn reply(&mut self, s: &mut Session, ui: &mut Worker, r: Request) -> (Vec<u8>, bool) {
        let Request {
            kind,
            key,
            idx,
            input,
        } = r;
        let mut quit = false;
        let data = match kind {
            SNAPSHOT => pipe::frame(s),
            pipe::ACTIVITY => pipe::activity(s),
            MENU => serde_json::to_vec(&tray::Model::capture(s)).unwrap_or_default(),
            NUMBER => {
                let number = match key {
                    18 => self.page,
                    90 => {
                        ui.status = idx;
                        self.queue.pop_front().unwrap_or(0)
                    }
                    _ => s.value(key),
                };
                number.to_le_bytes().to_vec()
            }
            DISPLAY => {
                let mut text = s.display(key, idx as usize);
                text.truncate(text.floor_char_boundary(pipe::display_limit(key).min(text.len())));
                text.into_bytes()
            }
            ACTION if key == 96 => {
                s.apply(key, idx, &input);
                pipe::frame(s)
            }
            ACTION => {
                match key {
                    90 => {
                        s.editor = None;
                        s.filter("");
                        s.search_requests("");
                    }
                    94 if ui.window => {
                        s.editor = None;
                        self.page = if idx <= 12 { idx } else { 0 };
                        ui.closing = true;
                    }
                    50 | 54..=56 if !ui.window => {
                        self.route(key);
                        ui.closing = true;
                    }
                    52 | 99 => quit = true,
                    _ => s.apply(key, idx, &input),
                }
                Vec::new()
            }
            _ => unreachable!(),
        };
        (data, quit)
    }
}
#[cfg(mimo_tray_lab)]
#[path = "tray_lab.rs"]
mod lab;

fn supervise(s: &mut Session) -> Result<(), String> {
    let activation = Relaunch::listen("show");
    s.instance = match crate::vault::instance() {
        Ok(f) => Some(f),
        Err(_) if Relaunch::wake_existing() => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut view = View::default();
    let mut window = true;
    let mut failures = 0;
    let mut last = Instant::now();
    #[cfg(mimo_tray_lab)]
    let lab = lab::start();
    loop {
        let mut ui = match Worker::spawn(window) {
            Ok(ui) => ui,
            Err(_) if window && s.core.is_some() => {
                window = false;
                s.notice("無法重新開啟視窗，已保留代理連線。", true);
                continue;
            }
            Err(_) => return Err("無法啟動選單或視窗，請檢查 MimoTrip.app 套件是否完整。".into()),
        };
        s.ui_pid = Some(ui.child.id());
        loop {
            let interval = if s.pending.is_some() {
                75
            } else if s.debug.running() {
                350
            } else {
                980
            };
            if last.elapsed() >= Duration::from_millis(interval) {
                if s.core.is_some() || s.pending.is_some() || s.debug.running() || s.sync_enabled()
                {
                    s.apply(0, 0, &[]);
                }
                last = Instant::now();
            }
            if activation.pending() {
                Relaunch::post("ack");
                if view.queue.len() < 32 {
                    view.queue.push_back(50 * 1024);
                }
            }
            #[cfg(mimo_tray_lab)]
            lab::poll(&lab, &mut view, s, &ui);
            if ui.closing {
                break;
            }
            if ui.status == 0 && ui.started.elapsed() > Duration::from_secs(20) {
                break;
            }
            let request =
                match ui
                    .input
                    .recv_timeout(Duration::from_millis(if s.pending.is_some() {
                        60
                    } else {
                        180
                    })) {
                    Ok(r) => r,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(_) => break,
                };
            let (response, quit) = view.reply(s, &mut ui, request);
            let sent = ui.output.try_send(response).is_ok();
            if quit {
                ui.wait_close();
                return Ok(());
            }
            if !sent {
                break;
            }
        }
        s.editor = None;
        if ui.closing {
            failures = 0;
            window = !window;
        } else {
            failures += 1;
            if failures >= 3 {
                return Err("選單無法保持執行。已安全停止本機代理。".into());
            }
            window = false;
            s.notice("視窗意外關閉，可從選單列重新開啟。", true);
        }
        ui.wait_close();
        drop(ui);
        s.ui_pid = None;
        s.transfer = Default::default();
        s.sync.leave(0);
        s.diagnosis.clear();
        s.close_atlas();
        s.close_access();
        // A Show request may race the close. Preserve only navigation.
        while let Some(evt) = view.queue.pop_front() {
            if matches!(evt / 1024, 50 | 54..=56) {
                view.route(evt / 1024);
                window = true;
            }
        }
    }
}
fn error(reason: &str) {
    let reason = crate::messages::translate(crate::language::Language::load(), reason);
    if let Ok(reason) = CString::new(reason) {
        unsafe { mimo_mac_failure(reason.as_ptr()) };
    }
}
pub fn run() {
    if is_menu() {
        return menu_only();
    }
    if env::args_os().any(|arg| arg == "--headless-render") {
        use std::os::unix::process::CommandExt;
        if let Ok(path) = pipe::sibling(UI) {
            let _ = Command::new(path).args(env::args_os().skip(1)).exec();
        }
        std::process::exit(1);
    }
    let mut s = Session::new();
    let result = supervise(&mut s);
    let _ = s.act(99, 0, "");
    if let Err(e) = result {
        error(&e);
    }
}
