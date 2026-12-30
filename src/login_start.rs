//! Per-user Windows login preference. Registration is opt-in and points to
//! the tray host only. Never launch a core, unlock a vault or request elevation.
use std::{ffi::OsStr, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::*,
    },
    core::w,
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const FAILED: &str = "無法更新登入啟動設定，請檢查 Windows 權限。";
const CONFLICT: &str = "另一個安裝位置已登記自動啟動。請先在原版本關閉。";

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}
fn command(exe: &Path) -> Option<Vec<u16>> {
    let path = exe.to_str()?;
    if !exe.is_absolute()
        || !exe.file_name()?.eq_ignore_ascii_case("MimoTrip.exe")
        || path.contains(['"', '\0'])
    {
        return None;
    }
    let cmd = wide(OsStr::new(&format!(r#""{path}" --tray"#)));
    (cmd.len() <= 260).then_some(cmd)
}

fn setting(key: &str, exe: &Path, desired: Option<bool>) -> Result<bool, &'static str> {
    let expected = command(exe).ok_or(FAILED)?;
    let path = wide(OsStr::new(key));
    let mut stored = [0u16; 261];
    let mut bytes = size_of_val(&stored) as u32;
    let name = w!("MimoTrip");
    // SAFETY: only the named current-user string is read. All buffers are
    // NUL-terminated and sizes include the terminator, in bytes.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            path.as_ptr(),
            name,
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            stored.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    let registered = match result {
        ERROR_FILE_NOT_FOUND => false,
        ERROR_SUCCESS if bytes as usize == expected.len() * 2 && stored.starts_with(&expected) => {
            true
        }
        ERROR_SUCCESS => return Err(CONFLICT),
        _ => return Err(FAILED),
    };
    let Some(on) = desired.filter(|&on| on != registered) else {
        return Ok(registered);
    };
    // SAFETY: key and command buffers stay live. Never delete a registration
    // owned by another install and never replace unrelated startup commands.
    let code = unsafe {
        if on {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                name,
                REG_SZ,
                expected.as_ptr().cast(),
                (expected.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, path.as_ptr(), name)
        }
    };
    if code != ERROR_SUCCESS || setting(key, exe, None)? != on {
        return Err(FAILED);
    }
    Ok(on)
}

pub(super) fn enabled() -> bool {
    std::env::current_exe()
        .ok()
        .is_some_and(|exe| setting(KEY, &exe, None) == Ok(true))
}

pub(super) fn set(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|_| FAILED)?;
    setting(KEY, &exe, Some(on))
        .map(|_| ())
        .map_err(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quoted_unicode_command_and_isolated_registration() {
        let exe = Path::new(r"C:\Example 資料\App\MimoTrip.exe");
        let cmd = command(exe).unwrap();
        assert_eq!(
            String::from_utf16_lossy(&cmd),
            "\"C:\\Example 資料\\App\\MimoTrip.exe\" --tray\0"
        );
        assert!(command(Path::new("MimoTrip.exe")).is_none());
        assert!(command(Path::new(r"C:\MimoTrip-ui.exe")).is_none());
        // The test never writes a login key.
        let key = format!(r"Software\MimoTripLoginTest-{}", std::process::id());
        assert_eq!(setting(&key, exe, None), Ok(false));
        assert_eq!(setting(&key, exe, Some(true)), Ok(true));
        assert_eq!(setting(&key, exe, None), Ok(true));
        assert_eq!(
            setting(&key, Path::new(r"C:\Other\MimoTrip.exe"), Some(false)),
            Err(CONFLICT)
        );
        assert_eq!(setting(&key, exe, Some(false)), Ok(false));
        assert_eq!(setting(&key, exe, None), Ok(false));
        unsafe {
            RegDeleteKeyW(HKEY_CURRENT_USER, wide(OsStr::new(&key)).as_ptr());
        }
    }
}
