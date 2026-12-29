//! A larger corner radius than the stock DWM frame, applied to the UI
//! worker's own HWND. Blood still owns the caption, hit tests and resizing.
use std::{cell::Cell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{CreateRoundRectRgn, DeleteObject, SetWindowRgn},
    UI::{
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

// SetWindowRgn can synchronously send more window position messages.
thread_local!(static UPDATING: Cell<bool> = const { Cell::new(false) });

fn update(hwnd: HWND) {
    if UPDATING.replace(true) {
        return;
    }
    // SAFETY: the host invokes this on the owner thread of the live HWND.
    unsafe {
        let mut bounds = RECT::default();
        if IsZoomed(hwnd) != 0 || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME == 0 {
            // Maximized and F11 full-screen windows must cover the whole area.
            SetWindowRgn(hwnd, null_mut(), 1);
        } else if IsIconic(hwnd) == 0 && GetWindowRect(hwnd, &mut bounds) != 0 {
            let w = bounds.right - bounds.left;
            let h = bounds.bottom - bounds.top;
            if w > 0 && h > 0 {
                let diameter = (36 * GetDpiForWindow(hwnd).max(96) as i32 + 48) / 96;
                let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter);
                // USER32 takes ownership on success. On allocation or update
                // failure, discard the old clip so a larger window stays usable.
                if region.is_null() || SetWindowRgn(hwnd, region, 1) == 0 {
                    if !region.is_null() {
                        DeleteObject(region);
                    }
                    SetWindowRgn(hwnd, null_mut(), 1);
                }
            }
        }
    }
    UPDATING.set(false);
}

unsafe extern "system" fn corners(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: no state is borrowed across a nested window procedure call.
    unsafe {
        match msg {
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(corners), id);
            }
            WM_SIZE if wp != SIZE_MINIMIZED as usize => update(hwnd),
            WM_DPICHANGED => {
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                if IsWindow(hwnd) != 0 {
                    update(hwnd);
                }
                return result;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn mimo_round_window(handle: u64) {
    let hwnd = handle as HWND;
    // SAFETY: Blood supplies the handle of the window it just opened on this
    // thread. A headless run has no window and skips subclass installation.
    if !hwnd.is_null() && unsafe { SetWindowSubclass(hwnd, Some(corners), 1, 0) } != 0 {
        update(hwnd);
    }
}

#[cfg(test)]
#[test]
fn native_clip_resizes_and_clears_for_full_screen() {
    use windows_sys::{Win32::Graphics::Gdi::*, core::w};
    // SAFETY: an invisible, test-owned HWND. No interaction with the app.
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            w!("STATIC"),
            null_mut(),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            720,
            450,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
        );
        assert!(!hwnd.is_null());
        mimo_round_window(hwnd as u64);
        let region = CreateRectRgn(0, 0, 0, 0);
        assert_ne!(GetWindowRgn(hwnd, region), 0);
        assert_eq!(PtInRegion(region, 0, 0), 0);
        assert_ne!(PtInRegion(region, 360, 0), 0);
        assert_eq!(PtInRegion(region, 800, 100), 0);
        SetWindowPos(
            hwnd,
            null_mut(),
            0,
            0,
            920,
            550,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        assert_ne!(GetWindowRgn(hwnd, region), 0);
        assert_ne!(PtInRegion(region, 800, 100), 0);
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        SetWindowLongW(hwnd, GWL_STYLE, style | WS_MAXIMIZE as i32);
        SendMessageW(hwnd, WM_SIZE, SIZE_MAXIMIZED as usize, 0);
        assert_eq!(GetWindowRgn(hwnd, region), 0);
        SetWindowLongW(hwnd, GWL_STYLE, style);
        SendMessageW(hwnd, WM_SIZE, SIZE_RESTORED as usize, 0);
        assert_ne!(GetWindowRgn(hwnd, region), 0);
        SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_THICKFRAME as i32));
        SendMessageW(hwnd, WM_SIZE, 0, 0);
        assert_eq!(GetWindowRgn(hwnd, region), 0);
        SetWindowLongW(hwnd, GWL_STYLE, style);
        SendMessageW(hwnd, WM_SIZE, 0, 0);
        assert_ne!(GetWindowRgn(hwnd, region), 0);
        DeleteObject(region);
        DestroyWindow(hwnd);
    }
}
