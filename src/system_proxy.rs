//! Optional Windows LAN proxy. Only ProxyServer and ProxyEnable are owned,
//! and only while both still match this session. Never alter bypass rules.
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
#[derive(Default, Clone, PartialEq, Eq)]
struct Pair {
    server: Option<Vec<u8>>,
    enabled: Option<Vec<u8>>,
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

trait Backend {
    // Compare and swap as a single transaction. None means ownership changed.
    fn swap(&self, expected: Option<&Pair>, next: &Pair) -> Result<Option<Pair>, String>;
    fn notify(&self) -> Result<(), String>;
}

pub struct Guard(Lease<Windows>);

pub fn enable(port: u16) -> Result<Guard, String> {
    Lease::start(Windows, port).map(Guard)
}

impl Guard {
    pub fn restore(&mut self) -> Result<(), String> {
        self.0.restore()
    }
}

struct Lease<B: Backend> {
    backend: B,
    installed: Pair,
    original: Option<Pair>,
    pending_notify: bool,
}

impl<B: Backend> Lease<B> {
    fn start(backend: B, port: u16) -> Result<Self, String> {
        if port == 0 {
            return Err("本機代理連接埠無效".into());
        }
        let server = format!("127.0.0.1:{port}\0")
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let installed = Pair {
            server: Some(server),
            enabled: Some(1u32.to_le_bytes().to_vec()),
        };
        let old = backend.swap(None, &installed)?.ok_or(CONFLICT)?;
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

    fn restore(&mut self) -> Result<(), String> {
        if let Some(old) = &self.original {
            self.pending_notify = self.backend.swap(Some(&self.installed), old)?.is_some();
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

struct Windows;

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
    fn swap(&self, expected: Option<&Pair>, next: &Pair) -> Result<Option<Pair>, String> {
        // WinINet can read the registry itself. Query it before opening the transaction.
        let flags = if expected.is_none() { lan_flags()? } else { 0 };
        let tx = Transaction::open()?;
        let old = Pair {
            server: tx.read(w!("ProxyServer"), REG_SZ)?,
            enabled: tx.read(w!("ProxyEnable"), REG_DWORD)?,
        };
        if let Some(ours) = expected {
            if ours != &old {
                return Ok(None);
            }
        } else {
            let pac = tx.read(w!("AutoConfigURL"), REG_SZ)?;
            check_direct(flags, old.enabled.as_deref(), pac.as_deref())?;
        }
        tx.write(w!("ProxyServer"), REG_SZ, next.server.as_deref())?;
        tx.write(w!("ProxyEnable"), REG_DWORD, next.enabled.as_deref())?;
        // SAFETY: the transaction is open, unique to this call and still alive.
        if unsafe { CommitTransaction(tx.handle) } == 0 {
            return Err(WRITE.into());
        }
        Ok(Some(old))
    }

    fn notify(&self) -> Result<(), String> {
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
    fn open() -> Result<Self, String> {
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
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings"),
                0,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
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
        pair: RefCell<Pair>,
        reject_commit: Cell<bool>,
        reject_notify: Cell<bool>,
        writes: Cell<usize>,
    }

    impl Backend for &Fake {
        fn swap(&self, expected: Option<&Pair>, next: &Pair) -> Result<Option<Pair>, String> {
            let mut old = self.pair.borrow_mut();
            match expected {
                Some(e) if e != &*old => return Ok(None),
                None => check_direct(PROXY_TYPE_DIRECT, old.enabled.as_deref(), None)?,
                _ => {}
            }
            if self.reject_commit.replace(false) {
                return Err(WRITE.into());
            }
            self.writes.set(self.writes.get() + 1);
            Ok(Some(std::mem::replace(&mut *old, next.clone())))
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
        drop(Lease::start(&f, 10818).unwrap());
        assert!(*f.pair.borrow() == Pair::default());
        let before = Pair {
            server: Some(vec![97, 0, 0, 0]),
            enabled: Some(vec![0; 4]),
        };
        f.pair.replace(before.clone());
        drop(Lease::start(&f, 10818).unwrap());
        assert!(*f.pair.borrow() == before);
    }

    #[test]
    fn manual_changes_are_preserved() {
        let f = Fake::default();
        let mut g = Lease::start(&f, 10818).unwrap();
        f.pair.borrow_mut().server = Some(vec![98, 0, 0, 0]);
        g.restore().unwrap();
        drop(g);
        assert_eq!(f.writes.get(), 1);
    }

    #[test]
    fn failed_notification_rolls_back_and_restore_can_retry() {
        let f = Fake::default();
        f.reject_notify.set(true);
        assert!(Lease::start(&f, 10818).is_err());
        assert!(*f.pair.borrow() == Pair::default());
        let mut g = Lease::start(&f, 10818).unwrap();
        f.reject_commit.set(true);
        assert!(g.restore().is_err());
        f.reject_notify.set(true);
        assert!(g.restore().is_err());
        g.restore().unwrap();
        drop(g);
        assert!(*f.pair.borrow() == Pair::default());
        assert_eq!(f.writes.get(), 4);
    }
}
