//! Win32 helpers for the resident tray thread. The caller must retain the
//! child process handle while using its PID; no HWND survives an operation.
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{
        Foundation::{
            ERROR_SUCCESS, GetLastError, GlobalFree, HWND, LPARAM, SetLastError, WAIT_FAILED,
        },
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

/// Dispatch the tray icon and menu's queued messages on their owning thread.
/// Bound each batch so a busy queue cannot starve supervisor work.
pub fn pump(timeout_ms: u32) -> bool {
    // SAFETY: no kernel handles, and PeekMessage initializes a local MSG.
    unsafe {
        if MsgWaitForMultipleObjectsEx(0, null(), timeout_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            == WAIT_FAILED
        {
            return false;
        }
        let mut msg = MSG::default();
        for _ in 0..256 {
            if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                break;
            }
            if msg.message == WM_QUIT {
                return false;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    true
}

fn address(port: u16) -> Vec<u16> {
    format!("127.0.0.1:{port}\0").encode_utf16().collect()
}

/// Write only an explicit loopback address. Never read the user's clipboard.
pub fn copy_address(port: u16) -> bool {
    if port == 0 {
        return false;
    }
    let text = address(port);
    // SAFETY: the movable block includes the terminating UTF-16 zero. Prepare
    // it before taking the clipboard, and transfer ownership only on success.
    unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size_of_val(&text[..]));
        if block.is_null() {
            return false;
        }
        let bytes = GlobalLock(block).cast::<u16>();
        if bytes.is_null() {
            GlobalFree(block);
            return false;
        }
        bytes.copy_from_nonoverlapping(text.as_ptr(), text.len());
        SetLastError(ERROR_SUCCESS);
        if GlobalUnlock(block) != 0 || GetLastError() != ERROR_SUCCESS {
            GlobalFree(block);
            return false;
        }

        // OpenClipboard(NULL) would leave EmptyClipboard with no owner.
        // A message-only predefined STATIC window needs no class registration.
        let owner = CreateWindowExW(
            0,
            w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        let mut sent = false;
        if !owner.is_null() {
            if OpenClipboard(owner) != 0 {
                sent = EmptyClipboard() != 0
                    && !SetClipboardData(CF_UNICODETEXT.into(), block).is_null();
                CloseClipboard();
            }
            DestroyWindow(owner);
        }
        if !sent {
            GlobalFree(block);
        }
        sent
    }
}

struct Search {
    pid: u32,
    window: HWND,
}

fn owned_by(window: HWND, pid: u32) -> bool {
    let mut actual = 0;
    // SAFETY: Win32 accepts a possibly stale handle and a writable PID.
    unsafe { GetWindowThreadProcessId(window, &mut actual) != 0 && actual == pid }
}

unsafe extern "system" fn visit(window: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous; data points to our stack-local Search.
    let search = unsafe { &mut *(data as *mut Search) };
    if !owned_by(window, search.pid) {
        return 1;
    }
    // SAFETY: only inspect the child's unowned top-level window. Both UTF-16
    // buffers have space beyond the expected string to reject longer prefixes.
    unsafe {
        if !GetWindow(window, GW_OWNER).is_null()
            || GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
        {
            return 1;
        }
        let mut buf = [0u16; 64];
        let len = GetClassNameW(window, buf.as_mut_ptr(), buf.len() as i32);
        if !buf
            .iter()
            .take(len as usize)
            .copied()
            .eq("BloodUiWindowClass".encode_utf16())
        {
            return 1;
        }
        let len = GetWindowTextW(window, buf.as_mut_ptr(), buf.len() as i32);
        if !buf
            .iter()
            .take(len as usize)
            .copied()
            .eq("MimoTrip".encode_utf16())
        {
            return 1;
        }
    }
    search.window = window;
    0
}

fn main_window(pid: u32) -> Option<HWND> {
    if pid == 0 || pid == std::process::id() {
        return None;
    }
    let mut search = Search {
        pid,
        window: null_mut(),
    };
    // SAFETY: visit cannot retain the pointer beyond EnumWindows.
    unsafe { EnumWindows(Some(visit), (&raw mut search) as LPARAM) };
    (!search.window.is_null() && owned_by(search.window, pid)).then_some(search.window)
}

/// True when the matching UI was found and a needed show request was accepted.
/// Windows may independently deny foreground activation. Never force focus.
pub fn show_window(pid: u32) -> bool {
    let Some(window) = main_window(pid) else {
        return false;
    };
    // SAFETY: post cross-thread show requests only to the identified child.
    unsafe {
        let iconic = IsIconic(window) != 0;
        if iconic || IsWindowVisible(window) == 0 {
            let how = if iconic { SW_RESTORE } else { SW_SHOW };
            if !owned_by(window, pid) || ShowWindowAsync(window, how) == 0 {
                return false;
            }
        }
        if !owned_by(window, pid) {
            return false;
        }
        SetForegroundWindow(window);
    }
    true
}

/// Workspace coordinates stay in WINDOWPLACEMENT, so the OS can adjust
/// off-screen bounds when displays change. Do not retain a child HWND.
#[derive(Clone, Copy)]
pub struct Placement(WINDOWPLACEMENT);

impl Placement {
    fn normalise(mut value: WINDOWPLACEMENT) -> Option<Self> {
        let rect = value.rcNormalPosition;
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        let maximized =
            value.showCmd == SW_SHOWMAXIMIZED as u32 || value.flags & WPF_RESTORETOMAXIMIZED != 0;
        value.showCmd = if maximized {
            SW_SHOWMAXIMIZED
        } else {
            SW_SHOWNORMAL
        } as u32;
        value.flags = WPF_ASYNCWINDOWPLACEMENT;
        Some(Self(value))
    }

    pub fn capture(pid: u32) -> Option<Self> {
        let window = main_window(pid)?;
        let mut value = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY: length matches the writable structure. No process state changes.
        if unsafe { GetWindowPlacement(window, &mut value) } == 0 || !owned_by(window, pid) {
            return None;
        }
        Self::normalise(value)
    }

    pub fn restore(&self, pid: u32) -> bool {
        let Some(window) = main_window(pid) else {
            return false;
        };
        // SAFETY: valid captured placement and freshly revalidated child window.
        unsafe { SetWindowPlacement(window, &self.0) != 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pump_honours_quit_on_its_own_queue() {
        std::thread::spawn(|| {
            assert!(pump(0));
            // SAFETY: this posts only to this test thread's private queue.
            unsafe { PostQuitMessage(0) };
            assert!(!pump(50));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn clipboard_payload_is_terminated_unicode_loopback_only() {
        let text = address(10818);
        assert_eq!(String::from_utf16(&text).unwrap(), "127.0.0.1:10818\0");
    }

    #[test]
    fn placement_preserves_secondary_display_and_never_reopens_minimized() {
        let mut pos = WINDOWPLACEMENT::default();
        assert!(Placement::normalise(pos).is_none());
        pos.rcNormalPosition.left = -1200;
        pos.rcNormalPosition.bottom = 800;
        pos.showCmd = SW_SHOWMINIMIZED as u32;
        let normal = Placement::normalise(pos).unwrap().0;
        assert_eq!(normal.rcNormalPosition.left, -1200);
        assert_eq!(normal.showCmd, SW_SHOWNORMAL as u32);
        assert_eq!(normal.flags, WPF_ASYNCWINDOWPLACEMENT);
        pos.flags = WPF_RESTORETOMAXIMIZED;
        let restored = Placement::normalise(pos).unwrap().0;
        assert_eq!(restored.showCmd, SW_SHOWMAXIMIZED as u32);
    }
}
