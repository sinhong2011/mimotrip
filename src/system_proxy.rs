//! Optional Windows LAN proxy. A manual lease owns the server and switch,
//! and optionally the bypass list. A PAC lease owns only AutoConfigURL.
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE},
    Networking::WinInet::*,
    Storage::FileSystem::{CommitTransaction, CreateTransaction},
    System::Registry::*,
};
use windows_sys::w;

const CONFLICT: &str = "已有系統代理、PAC 或自動偵測設定，未變更 Windows 代理";
const READ: &str = "無法安全備份 Windows 代理設定，未變更設定";
const WRITE: &str = "Windows 無法更新代理設定，請檢查權限及系統設定";
const NOTIFY: &str = "Windows 未能重新載入代理設定，請檢查系統代理";

// Preserve absent values and exact registry bytes, including disabled servers.
type Raw = Option<Vec<u8>>;

#[derive(Clone, PartialEq, Eq)]
enum Owned {
    Manual {
        server: Raw,
        enabled: Raw,
        bypass: Bypass,
    },
    Pac(Raw),
}

#[derive(Clone, PartialEq, Eq)]
enum Bypass {
    Preserve,
    Replace(Raw),
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn decode(bytes: Raw) -> Result<String, String> {
    let Some(bytes) = bytes else {
        return Ok(String::new());
    };
    let words = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect::<Vec<_>>();
    let text = words.strip_suffix(&[0]).ok_or(READ)?;
    if !bytes.len().is_multiple_of(2) || text.contains(&0) {
        return Err(READ.into());
    }
    String::from_utf16(text).map_err(|_| READ.to_owned())
}

impl Owned {
    fn manual(port: u16, list: Option<&str>) -> Result<Self, String> {
        if port < 1024 {
            return Err("本機代理連接埠無效".into());
        }
        let bypass = match list {
            None => Bypass::Preserve,
            Some(text) => {
                // The helper receives an already normalized list. Bound and
                // reject non-host syntax again before crossing into WinINet.
                if text.len() > 8192
                    || (!text.is_empty()
                        && text.split(';').any(|entry| {
                            entry.is_empty()
                                || (entry != "<local>"
                                    && !entry.bytes().all(|b| {
                                        b.is_ascii_alphanumeric() || b"._-*:[]".contains(&b)
                                    }))
                        }))
                {
                    return Err("Windows 代理例外清單無效".into());
                }
                Bypass::Replace(Some(wide(text)))
            }
        };
        Ok(Self::Manual {
            server: Some(wide(&format!("127.0.0.1:{port}"))),
            enabled: Some(1u32.to_le_bytes().to_vec()),
            bypass,
        })
    }

    fn pac(url: &str) -> Result<Self, String> {
        const INVALID: &str = "本機 PAC 位址無效";
        let (port, file) = url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.split_once('/'))
            .ok_or(INVALID)?;
        let number = port.parse::<u16>().map_err(|_| INVALID)?;
        let token = file.strip_suffix(".pac").ok_or(INVALID)?;
        if number < 1024
            || number.to_string() != port
            || token.len() != 32
            || !token.bytes().all(|c| c.is_ascii_hexdigit())
        {
            return Err(INVALID.into());
        }
        Ok(Self::Pac(Some(wide(url))))
    }
}

fn check_direct(flags: u32, enabled: Option<&[u8]>, pac: Option<&[u8]>) -> Result<(), String> {
    if flags != PROXY_TYPE_DIRECT
        || !matches!(enabled, None | Some([0, 0, 0, 0]))
        || !matches!(pac, None | Some([0, 0]))
    {
        return Err(CONFLICT.into());
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Intent<'a> {
    Install,
    Refresh(&'a Owned),
    Restore(&'a Owned),
}

impl<'a> Intent<'a> {
    fn expected(self) -> Option<&'a Owned> {
        match self {
            Self::Install => None,
            Self::Restore(owned) | Self::Refresh(owned) => Some(owned),
        }
    }
}

trait Backend {
    // Compare and swap as a single transaction. None means ownership changed.
    fn swap(&self, intent: Intent<'_>, next: &Owned) -> Result<Option<Owned>, String>;
    fn notify(&self) -> Result<(), String>;
}

pub struct Guard(Lease<Windows>);

pub fn enable(port: u16) -> Result<Guard, String> {
    Lease::start(Windows::default(), Owned::manual(port, None)?).map(Guard)
}

pub fn enable_bypass(port: u16, bypass: &str) -> Result<Guard, String> {
    Lease::start(Windows::default(), Owned::manual(port, Some(bypass))?).map(Guard)
}

pub fn enable_pac(url: &str) -> Result<Guard, String> {
    Lease::start(Windows::default(), Owned::pac(url)?).map(Guard)
}

pub fn current_bypass() -> Result<String, String> {
    Windows::default().bypass()
}

pub fn ensure_direct() -> Result<(), String> {
    let flags = lan_flags()?;
    let tx = Transaction::open(&Windows::default(), KEY_QUERY_VALUE)?;
    tx.require_direct(flags)
}

impl Guard {
    pub fn replace_pac(&mut self, url: &str) -> Result<(), String> {
        self.0.replace_pac(url)
    }

    pub fn restore(&mut self) -> Result<(), String> {
        self.0.restore()
    }
}

struct Lease<B: Backend> {
    backend: B,
    installed: Owned,
    original: Option<Owned>,
    pending_notify: bool,
}

impl<B: Backend> Lease<B> {
    fn start(backend: B, installed: Owned) -> Result<Self, String> {
        let old = backend.swap(Intent::Install, &installed)?.ok_or(CONFLICT)?;
        let mut lease = Self {
            backend,
            installed,
            original: Some(old),
            pending_notify: false,
        };
        if let Err(e) = lease.backend.notify() {
            lease.restore()?;
            return Err(e);
        }
        Ok(lease)
    }

    fn replace_pac(&mut self, url: &str) -> Result<(), String> {
        if self.original.is_none() || !matches!(self.installed, Owned::Pac(_)) {
            return Err(CONFLICT.into());
        }
        let replacement = Owned::pac(url)?;
        let previous = self
            .backend
            .swap(Intent::Refresh(&self.installed), &replacement)?
            .ok_or(CONFLICT)?;
        self.installed = replacement;
        if let Err(error) = self.backend.notify() {
            // The original baseline must survive every failed refresh. If the
            // rollback write fails, a later restore still owns the latest URL.
            self.backend
                .swap(Intent::Restore(&self.installed), &previous)?
                .ok_or(CONFLICT)?;
            self.installed = previous;
            self.backend.notify()?;
            return Err(error);
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<(), String> {
        if let Some(old) = &self.original {
            self.pending_notify = self
                .backend
                .swap(Intent::Restore(&self.installed), old)?
                .is_some();
            self.original = None;
        }
        // On a notification failure retry only the notification, never the write.
        if self.pending_notify {
            self.backend.notify()?;
            self.pending_notify = false;
        }
        Ok(())
    }
}

impl<B: Backend> Drop for Lease<B> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[derive(Default)]
struct Windows {
    #[cfg(test)]
    isolated_key: Option<Vec<u16>>,
}

impl Windows {
    fn bypass(&self) -> Result<String, String> {
        let tx = Transaction::open(self, KEY_QUERY_VALUE)?;
        decode(tx.read(w!("ProxyOverride"), REG_SZ)?)
    }

    fn flags(&self) -> Result<u32, String> {
        #[cfg(test)]
        if self.isolated_key.is_some() {
            return Ok(PROXY_TYPE_DIRECT);
        }
        lan_flags()
    }

    fn path(&self) -> *const u16 {
        #[cfg(test)]
        if let Some(key) = &self.isolated_key {
            return key.as_ptr();
        }
        w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings")
    }
}

fn lan_flags() -> Result<u32, String> {
    let mut option = INTERNET_PER_CONN_OPTIONW {
        dwOption: INTERNET_PER_CONN_FLAGS_UI,
        ..Default::default()
    };
    let mut size = size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32;
    let mut list = INTERNET_PER_CONN_OPTION_LISTW {
        dwSize: size,
        dwOptionCount: 1,
        pOptions: &mut option,
        ..Default::default()
    };
    // SAFETY: the LAN list and its one DWORD option live for the synchronous call.
    unsafe {
        if InternetQueryOptionW(
            null(),
            INTERNET_OPTION_PER_CONNECTION_OPTION,
            (&raw mut list).cast(),
            &mut size,
        ) == 0
        {
            return Err(READ.into());
        }
        Ok(option.Value.dwValue)
    }
}

impl Backend for Windows {
    fn swap(&self, intent: Intent<'_>, next: &Owned) -> Result<Option<Owned>, String> {
        // WinINet can read the registry itself. Query it before opening the transaction.
        let flags = match intent {
            Intent::Install | Intent::Refresh(_) => self.flags()?,
            Intent::Restore(_) => 0,
        };
        let tx = Transaction::open(self, KEY_QUERY_VALUE | KEY_SET_VALUE)?;
        match intent {
            Intent::Install => tx.require_direct(flags)?,
            Intent::Refresh(_) => {
                // Do not republish a PAC over a manually enabled proxy or WPAD.
                // Restoration still removes our own URL without touching theirs.
                if flags == 0
                    || flags & !(PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL) != 0
                    || !matches!(
                        tx.read(w!("ProxyEnable"), REG_DWORD)?.as_deref(),
                        None | Some([0, 0, 0, 0])
                    )
                {
                    return Err(CONFLICT.into());
                }
            }
            Intent::Restore(_) => (),
        }
        let old = match next {
            Owned::Pac(_) => Owned::Pac(tx.read(w!("AutoConfigURL"), REG_SZ)?),
            Owned::Manual { bypass, .. } => Owned::Manual {
                server: tx.read(w!("ProxyServer"), REG_SZ)?,
                enabled: tx.read(w!("ProxyEnable"), REG_DWORD)?,
                bypass: match bypass {
                    Bypass::Preserve => Bypass::Preserve,
                    Bypass::Replace(_) => Bypass::Replace(tx.read(w!("ProxyOverride"), REG_SZ)?),
                },
            },
        };
        // If someone edited only the exceptions while we were running, leave
        // their list intact but still remove our own loopback server.
        let restore_bypass = match (intent.expected(), &old) {
            (Some(ours), current) if ours == current => true,
            (
                Some(Owned::Manual {
                    server, enabled, ..
                }),
                Owned::Manual {
                    server: now,
                    enabled: on,
                    ..
                },
            ) if server == now && enabled == on => false,
            (Some(_), _) => return Ok(None),
            (None, _) => true,
        };
        match next {
            Owned::Pac(url) => tx.write(w!("AutoConfigURL"), REG_SZ, url.as_deref())?,
            Owned::Manual {
                server,
                enabled,
                bypass,
            } => {
                tx.write(w!("ProxyServer"), REG_SZ, server.as_deref())?;
                tx.write(w!("ProxyEnable"), REG_DWORD, enabled.as_deref())?;
                if restore_bypass && let Bypass::Replace(list) = bypass {
                    tx.write(w!("ProxyOverride"), REG_SZ, list.as_deref())?;
                }
            }
        }
        tx.commit()?;
        Ok(Some(old))
    }

    fn notify(&self) -> Result<(), String> {
        #[cfg(test)]
        if self.isolated_key.is_some() {
            return Ok(());
        }
        // SAFETY: both process-wide WinINet notifications take no payload.
        let ok = unsafe {
            let changed = InternetSetOptionW(null(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
            let refreshed = InternetSetOptionW(null(), INTERNET_OPTION_REFRESH, null(), 0);
            changed != 0 && refreshed != 0
        };
        if ok { Ok(()) } else { Err(NOTIFY.into()) }
    }
}

struct Transaction {
    handle: HANDLE,
    key: HKEY,
}

impl Transaction {
    fn require_direct(&self, flags: u32) -> Result<(), String> {
        let enabled = self.read(w!("ProxyEnable"), REG_DWORD)?;
        let pac = self.read(w!("AutoConfigURL"), REG_SZ)?;
        check_direct(flags, enabled.as_deref(), pac.as_deref())
    }

    fn commit(self) -> Result<(), String> {
        // SAFETY: the transaction is open, unique to this call and still alive.
        if unsafe { CommitTransaction(self.handle) } == 0 {
            return Err(WRITE.into());
        }
        Ok(())
    }

    fn open(backend: &Windows, access: u32) -> Result<Self, String> {
        // SAFETY: default transaction options. The existing key is opened for
        // value access only. Never create a key or fall back to partial writes.
        unsafe {
            let handle = CreateTransaction(null_mut(), null_mut(), 0, 0, 0, 5000, null());
            if handle == INVALID_HANDLE_VALUE {
                return Err(WRITE.into());
            }
            let mut tx = Self {
                handle,
                key: null_mut(),
            };
            if RegOpenKeyTransactedW(
                HKEY_CURRENT_USER,
                backend.path(),
                0,
                access,
                &mut tx.key,
                handle,
                null(),
            ) != ERROR_SUCCESS
            {
                return Err(WRITE.into());
            }
            Ok(tx)
        }
    }

    fn read(&self, name: *const u16, kind: u32) -> Result<Option<Vec<u8>>, String> {
        let mut buf = vec![0u8; 65536];
        let mut len = buf.len() as u32;
        let mut actual = 0;
        // SAFETY: all callers pass NUL-terminated w! constants and len bounds the output.
        let status = unsafe {
            RegQueryValueExW(
                self.key,
                name,
                null(),
                &mut actual,
                buf.as_mut_ptr(),
                &mut len,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS || actual != kind {
            return Err(READ.into());
        }
        buf.truncate(len as usize);
        if (kind == REG_SZ && (!buf.len().is_multiple_of(2) || !buf.ends_with(&[0, 0])))
            || (kind == REG_DWORD && buf.len() != 4)
        {
            return Err(READ.into());
        }
        buf.shrink_to_fit();
        Ok(Some(buf))
    }

    fn write(&self, name: *const u16, kind: u32, value: Option<&[u8]>) -> Result<(), String> {
        // SAFETY: name is a w! constant. Bytes are bounded and borrowed for this call.
        let status = unsafe {
            match value {
                Some(v) => RegSetValueExW(self.key, name, 0, kind, v.as_ptr(), v.len() as u32),
                None => RegDeleteValueW(self.key, name),
            }
        };
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(WRITE.into())
        }
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        // SAFETY: both handles belong to this transaction. Closing the last
        // transaction handle rolls back every uncommitted registry write.
        unsafe {
            if !self.key.is_null() {
                RegCloseKey(self.key);
            }
            CloseHandle(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct Fake {
        state: RefCell<Option<Owned>>,
        reject_commit: Cell<bool>,
        reject_notify: Cell<bool>,
        writes: Cell<usize>,
    }

    const FIRST: &str = "http://127.0.0.1:10001/abcdef1234567890abcdef1234567890.pac";
    const SECOND: &str = "http://127.0.0.1:10001/0123456789abcdef0123456789abcdef.pac";

    fn manual() -> Owned {
        Owned::manual(10818, None).unwrap()
    }

    fn absent() -> Owned {
        Owned::Manual {
            server: None,
            enabled: None,
            bypass: Bypass::Preserve,
        }
    }

    impl Backend for &Fake {
        fn swap(&self, intent: Intent<'_>, next: &Owned) -> Result<Option<Owned>, String> {
            let mut state = self.state.borrow_mut();
            let old = state.get_or_insert_with(absent);
            match intent.expected() {
                Some(e) if e != old => return Ok(None),
                None => match old {
                    Owned::Manual { enabled, .. } => {
                        check_direct(PROXY_TYPE_DIRECT, enabled.as_deref(), None)?
                    }
                    Owned::Pac(url) => check_direct(PROXY_TYPE_DIRECT, None, url.as_deref())?,
                },
                _ => {}
            }
            if self.reject_commit.replace(false) {
                return Err(WRITE.into());
            }
            self.writes.set(self.writes.get() + 1);
            Ok(Some(std::mem::replace(old, next.clone())))
        }
        fn notify(&self) -> Result<(), String> {
            if self.reject_notify.replace(false) {
                Err(NOTIFY.into())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn refuse_existing_proxy_or_auto_configuration() {
        for flag in [
            PROXY_TYPE_PROXY,
            PROXY_TYPE_AUTO_PROXY_URL,
            PROXY_TYPE_AUTO_DETECT,
        ] {
            assert!(check_direct(PROXY_TYPE_DIRECT | flag, None, None).is_err());
        }
        assert!(check_direct(PROXY_TYPE_DIRECT, Some(&1u32.to_le_bytes()), None).is_err());
        assert!(check_direct(PROXY_TYPE_DIRECT, None, Some(&[97, 0, 0, 0])).is_err());
    }

    #[test]
    fn drop_restores_absence_and_a_disabled_server() {
        let f = Fake::default();
        drop(Lease::start(&f, manual()).unwrap());
        assert!(*f.state.borrow() == Some(absent()));
        let before = Owned::Manual {
            server: Some(vec![97, 0, 0, 0]),
            enabled: Some(vec![0; 4]),
            bypass: Bypass::Preserve,
        };
        f.state.replace(Some(before.clone()));
        drop(Lease::start(&f, manual()).unwrap());
        assert!(*f.state.borrow() == Some(before));
    }

    #[test]
    fn manual_changes_are_preserved() {
        let f = Fake::default();
        let mut g = Lease::start(&f, manual()).unwrap();
        f.state.replace(Some(Owned::manual(10819, None).unwrap()));
        g.restore().unwrap();
        drop(g);
        assert_eq!(f.writes.get(), 1);
    }

    #[test]
    fn failed_notification_rolls_back_and_restore_can_retry() {
        let f = Fake::default();
        f.reject_notify.set(true);
        assert!(Lease::start(&f, manual()).is_err());
        assert!(*f.state.borrow() == Some(absent()));
        let mut g = Lease::start(&f, manual()).unwrap();
        f.reject_commit.set(true);
        assert!(g.restore().is_err());
        f.reject_notify.set(true);
        assert!(g.restore().is_err());
        g.restore().unwrap();
        drop(g);
        assert!(*f.state.borrow() == Some(absent()));
        assert_eq!(f.writes.get(), 4);
    }

    #[test]
    fn refresh_failure_never_forgets_the_original_pac_value() {
        let f = Fake::default();
        let baseline = Owned::Pac(Some(wide("")));
        f.state.replace(Some(baseline.clone()));
        let first = Owned::pac(FIRST).unwrap();
        let mut g = Lease::start(&f, first.clone()).unwrap();
        f.reject_notify.set(true);
        assert_eq!(g.replace_pac(SECOND).unwrap_err(), NOTIFY);
        assert!(*f.state.borrow() == Some(first.clone()));
        f.reject_commit.set(true);
        assert_eq!(g.replace_pac(SECOND).unwrap_err(), WRITE);
        assert!(*f.state.borrow() == Some(first));
        g.replace_pac(SECOND).unwrap();
        assert!(*f.state.borrow() == Some(Owned::pac(SECOND).unwrap()));
        g.restore().unwrap();
        assert!(*f.state.borrow() == Some(baseline));
        assert!(g.replace_pac(FIRST).is_err());
    }

    #[test]
    fn refresh_and_restore_leave_a_replaced_pac_alone() {
        let f = Fake::default();
        let mut g = Lease::start(&f, Owned::pac(FIRST).unwrap()).unwrap();
        f.state.replace(Some(Owned::Pac(None)));
        assert_eq!(g.replace_pac(SECOND).unwrap_err(), CONFLICT);
        drop(g);
        assert_eq!(f.writes.get(), 1);
        assert!(*f.state.borrow() == Some(Owned::Pac(None)));
    }

    #[test]
    fn only_local_canonical_endpoints_and_bounded_exception_lists_are_accepted() {
        for bad in [
            "01001",
            "+1001",
            "010001",
            "1023",
            "65536",
            "10001@localhost",
        ] {
            assert!(Owned::pac(&FIRST.replace("10001", bad)).is_err());
        }
        for bad in [
            FIRST.replace("127.0.0.1", "localhost"),
            FIRST.replace("127.0.0.1", "127.0.0.2"),
            FIRST.replace("abc", "xyz"),
            FIRST.replace(".pac", ".pac?x"),
            FIRST.replace("abcdef", "abc"),
        ] {
            assert!(Owned::pac(&bad).is_err());
        }
        assert!(Owned::manual(0, None).is_err());
        for bad in [
            "a; b",
            "a\0b",
            "a;;b",
            "a\nb",
            "http://example.org",
            &"x".repeat(8193),
        ] {
            assert!(Owned::manual(10818, Some(bad)).is_err());
        }
        assert!(decode(Some(wide("a\0b"))).is_err());
        assert!(decode(Some(vec![0xff, 0xd8, 0, 0])).is_err());
        assert!(Owned::manual(10818, Some("")).is_ok());
        assert!(Owned::manual(10818, Some("<local>;127.*;[::1];172.16.*;*.example.org")).is_ok());
    }

    // Use a newly created per-test key. This backend never reads WinINet or
    // sends a settings notification and cannot access Internet Settings.
    struct TestKey(Vec<u16>);
    impl TestKey {
        fn create() -> Self {
            let id = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = format!(r"Software\MimoTripProxyTest-{}-{id}", std::process::id())
                .encode_utf16()
                .chain([0])
                .collect::<Vec<_>>();
            let mut key = null_mut();
            let mut disposition = 0;
            // SAFETY: the unique NUL-terminated subkey and out-parameters live for this call.
            unsafe {
                assert_eq!(
                    RegCreateKeyExW(
                        HKEY_CURRENT_USER,
                        path.as_ptr(),
                        0,
                        null(),
                        REG_OPTION_NON_VOLATILE,
                        KEY_QUERY_VALUE | KEY_SET_VALUE,
                        null(),
                        &mut key,
                        &mut disposition
                    ),
                    ERROR_SUCCESS
                );
                RegCloseKey(key);
            }
            assert_eq!(disposition, REG_CREATED_NEW_KEY);
            Self(path)
        }
        fn backend(&self) -> Windows {
            Windows {
                isolated_key: Some(self.0.clone()),
            }
        }
        fn tx(&self) -> Transaction {
            Transaction::open(&self.backend(), KEY_QUERY_VALUE | KEY_SET_VALUE).unwrap()
        }
    }
    impl Drop for TestKey {
        fn drop(&mut self) {
            // SAFETY: created exclusively above. The test never creates children.
            unsafe {
                RegDeleteKeyW(HKEY_CURRENT_USER, self.0.as_ptr());
            }
        }
    }

    #[test]
    fn isolated_windows_manual_preserves_existing_absent_and_external_exceptions() {
        let key = TestKey::create();
        let custom = "localhost;<local>;127.*;*.example.org;dev_box";
        let desired = Owned::manual(10818, Some(custom)).unwrap();
        let g = Lease::start(key.backend(), desired.clone()).unwrap();
        assert_eq!(key.backend().bypass().unwrap(), custom);
        drop(g);
        assert!(
            key.tx()
                .read(w!("ProxyOverride"), REG_SZ)
                .unwrap()
                .is_none()
        );
        let tx = key.tx();
        let existing = "辦公室;*.example.net";
        tx.write(w!("ProxyOverride"), REG_SZ, Some(&wide(existing)))
            .unwrap();
        tx.write(w!("ProxyServer"), REG_SZ, Some(&wide("previous")))
            .unwrap();
        tx.commit().unwrap();
        let legacy = Lease::start(key.backend(), manual()).unwrap();
        assert_eq!(key.backend().bypass().unwrap(), existing);
        drop(legacy);
        let g = Lease::start(key.backend(), desired.clone()).unwrap();
        assert_eq!(key.backend().bypass().unwrap(), custom);
        drop(g);
        assert_eq!(key.backend().bypass().unwrap(), existing);
        let g = Lease::start(key.backend(), desired).unwrap();
        let tx = key.tx();
        tx.write(w!("ProxyOverride"), REG_SZ, Some(&wide("external")))
            .unwrap();
        tx.commit().unwrap();
        drop(g);
        assert_eq!(key.backend().bypass().unwrap(), "external");
        let tx = key.tx();
        assert!(tx.read(w!("ProxyEnable"), REG_DWORD).unwrap().is_none());
        assert_eq!(
            tx.read(w!("ProxyServer"), REG_SZ).unwrap(),
            Some(wide("previous"))
        );
    }

    #[test]
    fn isolated_refresh_does_not_override_a_newly_enabled_manual_proxy() {
        let key = TestKey::create();
        let mut g = Lease::start(key.backend(), Owned::pac(FIRST).unwrap()).unwrap();
        let tx = key.tx();
        tx.write(w!("ProxyEnable"), REG_DWORD, Some(&1u32.to_le_bytes()))
            .unwrap();
        tx.write(w!("ProxyServer"), REG_SZ, Some(&wide("external")))
            .unwrap();
        tx.commit().unwrap();
        assert_eq!(g.replace_pac(SECOND).unwrap_err(), CONFLICT);
        assert_eq!(
            key.tx().read(w!("AutoConfigURL"), REG_SZ).unwrap(),
            Some(wide(FIRST))
        );
        drop(g);
        let tx = key.tx();
        assert!(tx.read(w!("AutoConfigURL"), REG_SZ).unwrap().is_none());
        assert_eq!(
            tx.read(w!("ProxyEnable"), REG_DWORD).unwrap(),
            Some(1u32.to_le_bytes().to_vec())
        );
        assert_eq!(
            tx.read(w!("ProxyServer"), REG_SZ).unwrap(),
            Some(wide("external"))
        );
    }

    #[test]
    fn isolated_windows_pac_owns_only_the_url_and_restores_exact_absence_or_empty() {
        let key = TestKey::create();
        let tx = key.tx();
        tx.write(w!("ProxyOverride"), REG_SZ, Some(&wide("keep")))
            .unwrap();
        tx.commit().unwrap();
        let mut g = Lease::start(key.backend(), Owned::pac(FIRST).unwrap()).unwrap();
        assert!(Lease::start(key.backend(), manual()).is_err());
        g.replace_pac(SECOND).unwrap();
        assert_eq!(
            key.tx().read(w!("AutoConfigURL"), REG_SZ).unwrap(),
            Some(wide(SECOND))
        );
        assert_eq!(key.backend().bypass().unwrap(), "keep");
        drop(g);
        assert!(
            key.tx()
                .read(w!("AutoConfigURL"), REG_SZ)
                .unwrap()
                .is_none()
        );
        let tx = key.tx();
        tx.write(w!("AutoConfigURL"), REG_SZ, Some(&wide("")))
            .unwrap();
        tx.commit().unwrap();
        drop(Lease::start(key.backend(), Owned::pac(FIRST).unwrap()).unwrap());
        let tx = key.tx();
        assert_eq!(
            tx.read(w!("AutoConfigURL"), REG_SZ).unwrap(),
            Some(wide(""))
        );
        assert!(tx.read(w!("ProxyEnable"), REG_DWORD).unwrap().is_none());
        assert!(tx.read(w!("ProxyServer"), REG_SZ).unwrap().is_none());
    }
}
