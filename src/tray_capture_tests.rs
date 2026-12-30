//! Opt-in image of the test thread’s own popup on the private desktop.
//! Captures the finished menu including the USER32 frame and deferred arrows.
use super::*;
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::RECT, Graphics::Gdi::*, System::Threading::GetCurrentThreadId,
};

thread_local! {
    static FRAME: std::cell::Cell<Option<image::RgbaImage>> = const { std::cell::Cell::new(None) };
}

pub(super) fn snapshot(menu: HMENU) {
    if std::env::var_os("MIMO_TEST_POPUP_IMAGE").is_none() {
        return;
    }
    // SAFETY: synchronous enumeration on this test thread.
    unsafe {
        EnumThreadWindows(GetCurrentThreadId(), Some(capture), menu as LPARAM);
    }
}

// Run after TrackPopupMenu, never panic or encode an image in a Win32 callback.
pub(super) fn verify(menu: HMENU) {
    if std::env::var_os("MIMO_TEST_POPUP_IMAGE").is_none() {
        return;
    }
    let frame = FRAME
        .take()
        .expect("no capture of the active private popup");
    let (w, h) = frame.dimensions();
    let count = unsafe { GetMenuItemCount(menu) };
    let state = if super::super::info::CURRENT.with_borrow(|i| i.traffic.is_some()) {
        if super::super::info::CURRENT.with_borrow(|i| i.lang == crate::language::Language::En) {
            "meter-en"
        } else {
            "meter"
        }
    } else if super::super::paint::RUNNING.get() {
        "running"
    } else {
        "stopped"
    };
    let palette = if POPUP_DARK.get() { "dark" } else { "light" };
    let path = format!("target/popup-{count}-{w}x{h}-{state}-{palette}.png");
    frame.save(&path).expect("save private tray fixture");

    let [_, r, g, b] = super::super::paint::background(POPUP_DARK.get()).to_be_bytes();
    let check = |x, y| {
        assert_eq!(
            frame.get_pixel(x, y).0,
            [r, g, b, 255],
            "{path} edge ({x}, {y})"
        );
    };
    // Both outer pixel bands must blend into the menu, including the corners.
    assert!(w >= 32 && h >= 32);
    for inset in 0..2 {
        for x in 0..w {
            check(x, inset);
            check(x, h - 1 - inset);
        }
        for y in 0..h {
            check(inset, y);
            check(w - 1 - inset, y);
        }
    }
}

unsafe extern "system" fn capture(hwnd: HWND, param: LPARAM) -> i32 {
    // SAFETY: class name and menu handle identify the test popup on this
    // thread. Copy its own DC into a test-owned, top-down 32-bit DIB.
    unsafe {
        let mut class = [0u16; 16];
        let n = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if n != 6 || !class[..6].iter().copied().eq("#32768".encode_utf16()) {
            return 1;
        }
        let mut info = MENUBARINFO {
            cbSize: size_of::<MENUBARINFO>() as _,
            ..Default::default()
        };
        if GetMenuBarInfo(hwnd, OBJID_CLIENT, 0, &mut info) == 0 || info.hMenu != param as HMENU {
            return 1;
        }
        // Force a non-client-only repaint, e.g. on uncovering a submenu.
        if super::super::paint::RUNNING.get() {
            SendMessageW(hwnd, WM_NCPAINT, 1, 0);
        }
        let mut bounds = RECT::default();
        if GetWindowRect(hwnd, &mut bounds) == 0 {
            return 1;
        }
        let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        if !(1..=4096).contains(&w) || !(1..=4096).contains(&h) {
            return 1;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return 1;
        }
        let mut bmp = BITMAPINFO::default();
        bmp.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as _;
        bmp.bmiHeader.biWidth = w;
        bmp.bmiHeader.biHeight = -h;
        bmp.bmiHeader.biPlanes = 1;
        bmp.bmiHeader.biBitCount = 32;
        let mut buf = null_mut();
        let bitmap = CreateDIBSection(dc, &bmp, DIB_RGB_COLORS, &mut buf, null_mut(), 0);
        if !bitmap.is_null() && !buf.is_null() {
            let old = SelectObject(dc, bitmap);
            let src = GetWindowDC(hwnd);
            let copied = !src.is_null() && BitBlt(dc, 0, 0, w, h, src, 0, 0, SRCCOPY) != 0;
            if !src.is_null() {
                ReleaseDC(hwnd, src);
            }
            GdiFlush();
            if copied {
                let b = std::slice::from_raw_parts_mut(buf.cast::<u8>(), (w * h * 4) as usize);
                for px in b.chunks_exact_mut(4) {
                    px.swap(0, 2);
                    px[3] = 255;
                }
                FRAME.set(image::RgbaImage::from_raw(w as u32, h as u32, b.to_vec()));
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
    }
    0
}
