//! Private request/response protocol between a Rust supervisor and its UI.
//! Only the native child inherits the pipes. No listening socket or profile file.
use crate::{MAX_INPUT, Session};
#[cfg(target_os = "macos")]
use std::os::fd::AsFd;
#[cfg(windows)]
use std::os::windows::io::AsHandle;
use std::{
    env,
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
    sync::OnceLock,
};
use zeroize::Zeroizing;
pub(crate) const FLAG: &str = "--mimo-ui-worker";
pub(crate) const NUMBER: u8 = 1;
pub(crate) const DISPLAY: u8 = 2;
pub(crate) const ACTION: u8 = 3;
pub(crate) const SNAPSHOT: u8 = 4;
pub(crate) const MAGIC: &[u8; 3] = b"MT1";
pub(crate) const HEADER: usize = 24;
pub(crate) const SNAP_KEYS: usize = 50;
pub(crate) const SNAP_LEN: usize = SNAP_KEYS + 64 + 160;
pub(crate) const MAX_REPLY: usize = SNAP_LEN * 8;

// List edits, share links and QR bitmaps can exceed the display label limit.
pub(crate) fn display_limit(key: u64) -> usize {
    match key {
        10 | 14 | 70013 => crate::NODE_NAME_BYTES,
        65 | 81 | 83 | 70005 => 128 * 1024,
        70003 => 1024,
        70008 => 65536,
        70004 | 70009 => 177 * 178 - 1,
        crate::activity::BATCH => 64 * 512,
        77100 => 512 * 512,
        75040 | 76600 => 24 * 1024,
        75041 | 76120 | 76700 => 64 * 1024,
        76300 | 76303 | 76400 | 76401 => 8192,
        77000 => 8192,
        77001 => 1024,
        77002 => 512 * 1024,
        77003 => 128 * 1024,
        76103 => 4096,
        94 => crate::quick_rules::MAX_QR_LINK,
        95 => 177 * 178 - 1, // Maximum QR dimension, including row separators.
        _ => 512,
    }
}

pub(crate) fn sibling(name: &str) -> io::Result<PathBuf> {
    let path = env::current_exe()?.with_file_name(name);
    if !path.symlink_metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(path)
}

pub(super) fn worker() -> bool {
    static IS_WORKER: OnceLock<bool> = OnceLock::new();
    *IS_WORKER.get_or_init(|| env::args_os().nth(1).is_some_and(|arg| arg == FLAG))
}

#[cfg(target_os = "macos")]
pub(crate) const MENU: u8 = 5;
#[cfg(target_os = "macos")]
pub(crate) const ACTIVITY: u8 = 6;
#[cfg(target_os = "macos")]
const LOG_LIMIT: usize = crate::activity::LIMIT;
#[cfg(target_os = "macos")]
pub(crate) const MENU_MAX: usize = 16 * 1024;
fn valid_kind(kind: u8) -> bool {
    #[cfg(target_os = "macos")]
    if matches!(kind, MENU | ACTIVITY) {
        return true;
    }
    matches!(kind, NUMBER | DISPLAY | ACTION | SNAPSHOT)
}

fn header(kind: u8, key: u64, idx: u64, len: usize) -> [u8; HEADER] {
    let mut h = [0; HEADER];
    h[..3].copy_from_slice(MAGIC);
    h[3] = kind;
    h[4..12].copy_from_slice(&key.to_le_bytes());
    h[12..20].copy_from_slice(&idx.to_le_bytes());
    h[20..].copy_from_slice(&(len as u32).to_le_bytes());
    h
}

pub(crate) struct Request {
    pub(crate) kind: u8,
    pub(crate) key: u64,
    pub(crate) idx: u64,
    pub(crate) input: Zeroizing<Vec<u8>>,
}

impl Request {
    pub(crate) fn read(mut src: impl Read) -> io::Result<Self> {
        let mut h = [0; HEADER];
        src.read_exact(&mut h)?;
        let kind = h[3];
        let len = u32::from_le_bytes(h[20..].try_into().unwrap()) as usize;
        if &h[..3] != MAGIC || !valid_kind(kind) || len > MAX_INPUT || (kind != ACTION && len != 0)
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut input = Zeroizing::new(vec![0; len]);
        src.read_exact(&mut input)?;
        Ok(Self {
            kind,
            key: u64::from_le_bytes(h[4..12].try_into().unwrap()),
            idx: u64::from_le_bytes(h[12..20].try_into().unwrap()),
            input,
        })
    }
}

// A single UI refresh reads hundreds of chart samples. Transfer numerical
// state in one consistent snapshot. Invalidated by every action and tray poll.
fn snapshot_slot(key: u64) -> Option<usize> {
    let k = key as usize;
    match key {
        0..=49 => Some(k),
        2000..=2031 => Some(SNAP_KEYS + k - 2000),
        2100..=2131 => Some(SNAP_KEYS + 32 + k - 2100),
        5200..=5359 => Some(SNAP_KEYS + 64 + k - 5200),
        _ => None,
    }
}

pub(crate) fn snapshot(session: &Session) -> Vec<u8> {
    let mut out = Vec::with_capacity(MAX_REPLY);
    for key in (0..50)
        .chain(2000..2032)
        .chain(2100..2132)
        .chain(5200..5360)
    {
        out.extend_from_slice(&session.value(key).to_le_bytes());
    }
    out
}

// The Mac view reads these fields on every refresh. Return the exact same
// bounded strings alongside the numeric frame rather than making 17 more
// synchronous round trips on the AppKit thread. Never include raw node data.
#[cfg(any(target_os = "macos", test))]
const FIELDS: [u64; 17] = [0, 1, 2, 3, 4, 5, 9, 11, 14, 20, 21, 22, 23, 24, 25, 37, 38];

// Two length bytes per field. Only the selected name can exceed 512 bytes.
#[cfg(any(target_os = "macos", test))]
const MAX_FRAME: usize = MAX_REPLY + 514 * FIELDS.len() + (crate::NODE_NAME_BYTES - 512);

#[cfg(any(target_os = "macos", test))]
pub(crate) fn frame(session: &Session) -> Vec<u8> {
    let mut bytes = snapshot(session);
    bytes.reserve(1024);
    for key in FIELDS {
        let index = if matches!(key, 11 | 14) {
            session.profile.selected
        } else {
            0
        };
        let text = session.display(key, index);
        push_text(&mut bytes, &text, display_limit(key));
    }
    bytes
}

#[cfg(any(target_os = "macos", test))]
fn push_text(bytes: &mut Vec<u8>, text: &str, limit: usize) {
    let size = text.floor_char_boundary(text.len().min(limit));
    bytes.extend_from_slice(&(size as u16).to_le_bytes());
    bytes.extend_from_slice(&text.as_bytes()[..size]);
}

// Only Overview and Logs need the event history. Read once per refresh
// instead of blocking AppKit for up to 64 separate pipe round trips.
#[cfg(target_os = "macos")]
pub(crate) fn activity(session: &Session) -> Vec<u8> {
    let mut data = Vec::new();
    for i in 0..session.log.len().min(LOG_LIMIT) {
        push_text(&mut data, &session.display(8, i), 512);
    }
    data
}

#[cfg(any(target_os = "macos", test))]
fn field(bytes: &[u8], key: u64, idx: u64) -> Option<&[u8]> {
    let data = bytes.get(MAX_REPLY..)?;
    let selected = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    if idx != if matches!(key, 11 | 14) { selected } else { 0 } {
        return None;
    }
    let slot = FIELDS.iter().position(|&k| k == key)?;
    text_at(data, slot, &FIELDS)
}

#[cfg(any(target_os = "macos", test))]
fn text_at<'a>(mut data: &'a [u8], slot: usize, fields: &[u64]) -> Option<&'a [u8]> {
    for i in 0..=slot {
        let length = u16::from_le_bytes(data.get(..2)?.try_into().ok()?) as usize;
        if length > fields.get(i).map_or(512, |&key| display_limit(key)) {
            return None;
        }
        let value = data.get(2..2 + length)?;
        if i == slot {
            return Some(value);
        }
        data = &data[2 + length..];
    }
    None
}

pub(crate) struct Client {
    to_host: File,
    from_host: File,
    cache: Vec<u8>,
    #[cfg(target_os = "macos")]
    log: Option<Vec<u8>>,
    // Only a navigation action includes the next refresh in its response.
    #[cfg(target_os = "macos")]
    navigation_frame: bool,
}
impl Client {
    fn open() -> io::Result<Self> {
        Ok(Self {
            #[cfg(target_os = "macos")]
            to_host: io::stdout().as_fd().try_clone_to_owned()?.into(),
            #[cfg(target_os = "macos")]
            from_host: io::stdin().as_fd().try_clone_to_owned()?.into(),
            #[cfg(windows)]
            to_host: io::stdout().as_handle().try_clone_to_owned()?.into(),
            #[cfg(windows)]
            from_host: io::stdin().as_handle().try_clone_to_owned()?.into(),
            cache: Vec::new(),
            #[cfg(target_os = "macos")]
            log: None,
            #[cfg(target_os = "macos")]
            navigation_frame: false,
        })
    }
    pub(crate) fn call(
        &mut self,
        kind: u8,
        key: u64,
        idx: u64,
        input: &[u8],
    ) -> io::Result<Vec<u8>> {
        #[cfg(target_os = "macos")]
        if matches!(kind, SNAPSHOT | ACTION) || (kind == NUMBER && key == 90) {
            self.log = None;
            self.navigation_frame = false;
        }
        self.to_host
            .write_all(&header(kind, key, idx, input.len()))?;
        self.to_host.write_all(input)?;
        let mut size = [0; 4];
        self.from_host.read_exact(&mut size)?;
        let n = u32::from_le_bytes(size) as usize;
        if !match kind {
            NUMBER => n == 8,
            DISPLAY => n <= display_limit(key),
            #[cfg(target_os = "macos")]
            ACTION if key == 96 => (MAX_REPLY..=MAX_FRAME).contains(&n),
            ACTION => n == 0,
            #[cfg(windows)]
            SNAPSHOT => n == MAX_REPLY,
            #[cfg(target_os = "macos")]
            SNAPSHOT => (MAX_REPLY..=MAX_FRAME).contains(&n),
            #[cfg(target_os = "macos")]
            MENU => n <= MENU_MAX,
            #[cfg(target_os = "macos")]
            ACTIVITY => n <= LOG_LIMIT * 514,
            _ => false,
        } {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut out = vec![0; n];
        self.from_host.read_exact(&mut out)?;
        Ok(out)
    }
    #[cfg(target_os = "macos")]
    pub(crate) fn poll(&mut self, window: u64) -> io::Result<u64> {
        self.cache.clear();
        Ok(u64::from_le_bytes(
            self.call(NUMBER, 90, window, &[])?.try_into().unwrap(),
        ))
    }
    fn number(&mut self, key: u64) -> io::Result<u64> {
        if key == 90 {
            self.cache.clear();
        }
        if key == 0 {
            #[cfg(target_os = "macos")]
            let prefetched = std::mem::take(&mut self.navigation_frame);
            #[cfg(windows)]
            let prefetched = false;
            if !prefetched {
                self.cache = self.call(SNAPSHOT, 0, 0, &[])?;
            }
        }
        if let Some(i) = snapshot_slot(key)
            && !self.cache.is_empty()
        {
            return Ok(u64::from_le_bytes(
                self.cache[8 * i..8 * i + 8].try_into().unwrap(),
            ));
        }
        Ok(u64::from_le_bytes(
            self.call(NUMBER, key, 0, &[])?.try_into().unwrap(),
        ))
    }
}

// A broken pipe means this renderer no longer has an owner. Never create a
// second local Session in response to a transport failure.
pub(crate) fn client<T>(call: impl FnOnce(&mut Client) -> io::Result<T>) -> T {
    thread_local! {
        static PIPE:std::cell::RefCell<Client>=std::cell::RefCell::new(Client::open().unwrap_or_else(|_|std::process::exit(3)));
    }
    PIPE.with_borrow_mut(call)
        .unwrap_or_else(|_| std::process::exit(3))
}
pub(super) fn number(key: u64) -> u64 {
    match key {
        91 => crate::clock_ms(),
        93 => 1,
        #[cfg(target_os = "macos")]
        19 | 90 => crate::macos_tray::ui_number(key),
        _ => client(|c| c.number(key)),
    }
}
pub(super) fn display(key: u64, idx: u64) -> String {
    client(|c| {
        #[cfg(target_os = "macos")]
        if key == 8 && idx < LOG_LIMIT as u64 && !c.cache.is_empty() {
            if c.log.is_none() {
                c.log = Some(c.call(ACTIVITY, 0, 0, &[])?);
            }
            let value = c
                .log
                .as_deref()
                .and_then(|data| text_at(data, idx as usize, &[]));
            return Ok(std::str::from_utf8(value.unwrap_or_default())
                .unwrap_or_default()
                .to_owned());
        }
        #[cfg(target_os = "macos")]
        if let Some(value) = field(&c.cache, key, idx) {
            return Ok(std::str::from_utf8(value).unwrap_or_default().to_owned());
        }
        Ok(String::from_utf8(c.call(DISPLAY, key, idx, &[])?).unwrap_or_default())
    })
}
pub(super) fn action(op: u64, idx: u64, input: &[u8]) {
    #[cfg(target_os = "macos")]
    let idx = crate::macos_tray::prepare_action(op, idx);
    client(|c| {
        c.cache.clear();
        let reply = c.call(ACTION, op, idx, input)?;
        #[cfg(target_os = "macos")]
        if op == 96 {
            c.cache = reply;
            c.navigation_frame = true;
        }
        #[cfg(windows)]
        drop(reply);
        Ok(())
    });
    #[cfg(target_os = "macos")]
    crate::macos_tray::after_action(op);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batched_text_is_bounded_and_uses_the_correct_selected_index() {
        let mut session = Session::new();
        session.profile.selected = 4;
        session.status = "測".repeat(200);
        let bytes = frame(&session);
        assert_eq!(field(&bytes, 0, 0).unwrap().len(), 510);
        assert_eq!(field(&bytes, 11, 4), Some(&[][..]));
        assert_eq!(field(&bytes, 11, 0), None);
        assert_eq!(field(&bytes, 8, 0), None);
        assert_eq!(
            field(&bytes, 38, 0),
            Some(session.display(38, 0).as_bytes())
        );
        for n in [0, 2, MAX_REPLY, MAX_REPLY + 1, bytes.len() - 1] {
            assert_eq!(field(&bytes[..n], 38, 0), None);
        }
        session.profile.nodes = crate::session_tests::paired_nodes();
        session.profile.selected = 1;
        let name = "🪁".repeat(256);
        session.profile.nodes[1].name = name.clone();
        let frame = frame(&session);
        assert!(frame.len() <= MAX_FRAME);
        assert_eq!(field(&frame, 14, 1), Some(name.as_bytes()));
        assert_eq!(field(&frame, 14, 0), None);
        assert_eq!(
            field(&frame, 38, 0),
            Some(session.display(38, 0).as_bytes())
        );
        for key in [10, 14, 70013] {
            assert_eq!(display_limit(key), name.len());
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn activity_is_bounded_ordered_and_utf8_safe() {
        let mut s = Session::new();
        s.log.clear();
        assert!(activity(&s).is_empty());
        for i in 0..LOG_LIMIT + 1 {
            let mut event = crate::activity::Event::new("MimoTrip 已啟動", false);
            event.message = format!("{i}{}", "流".repeat(200));
            s.log.push_back(event);
        }
        let data = activity(&s);
        assert!(data.len() <= LOG_LIMIT * 514);
        for i in 0..LOG_LIMIT {
            let expected = s.display(8, i);
            let truncated = &expected[..expected.floor_char_boundary(512)];
            assert_eq!(text_at(&data, i, &[]), Some(truncated.as_bytes()));
        }
        assert_eq!(text_at(&data, LOG_LIMIT, &[]), None);
        assert_eq!(text_at(&data[..data.len() - 1], LOG_LIMIT - 1, &[]), None);
        assert_eq!(text_at(&[1, 2, 3], 0, &[]), None);
    }

    #[test]
    fn only_actions_may_carry_a_bounded_payload() {
        for h in [
            header(77, 0, 0, 0),
            header(NUMBER, 0, 0, 1),
            header(DISPLAY, 0, 0, 4),
            header(SNAPSHOT, 0, 0, 8),
            header(ACTION, 1, 0, MAX_INPUT + 1),
            [0; HEADER],
        ] {
            assert!(
                matches!(Request::read(&h[..]), Err(e) if e.kind()==io::ErrorKind::InvalidData)
            );
        }
        let mut data = header(ACTION, 13, 2, 4).to_vec();
        data.extend_from_slice(b"ab");
        assert!(
            matches!(Request::read(&data[..]),Err(e) if e.kind()==io::ErrorKind::UnexpectedEof)
        );
        data.extend_from_slice(b"cd");
        let req = Request::read(&data[..]).unwrap();
        assert_eq!((req.kind, req.key, req.idx), (ACTION, 13, 2));
        assert_eq!(req.input.as_slice(), b"abcd");
    }

    #[test]
    fn chart_ranges_match_session_and_do_not_alias_reserved_commands() {
        let mut session = Session::new();
        session.traffic.up_history[31] = 867;
        session.traffic.down_history[0] = 49;
        session.traffic.intensity.as_flattened_mut()[159] = 93;
        let bytes = snapshot(&session);
        assert_eq!(bytes.len(), MAX_REPLY);
        let mut used = [false; SNAP_LEN];
        for key in 0..7000 {
            if let Some(i) = snapshot_slot(key) {
                assert!(!used[i]);
                used[i] = true;
                if key != 21 {
                    assert_eq!(&bytes[i * 8..i * 8 + 8], &session.value(key).to_le_bytes());
                }
            }
        }
        assert!(used.iter().all(|u| *u));
        assert!(snapshot_slot(90).is_none());
        assert!(snapshot_slot(94).is_none());
    }
}
