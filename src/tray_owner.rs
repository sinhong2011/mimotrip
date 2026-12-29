//! Style only the tray's TrackPopupMenu, leaving input and commands to USER32 and muda.
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        Controls::{
            DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED,
            ODT_MENU,
        },
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

pub(super) struct Row<'a> {
    pub index: usize,
    pub text: &'a str,
    pub root: bool,
    pub divider: bool,
    pub checked: bool,
    pub disabled: bool,
    pub selected: bool,
    pub dpi: u32,
}

pub(super) fn install(hwnd: HWND, root: HMENU) {
    if !hwnd.is_null() && !root.is_null() {
        // Both handles belong to the tray thread. On failure no items are changed.
        unsafe { SetWindowSubclass(hwnd, Some(menu_proc), 1, root as usize) };
    }
}

fn custom_enabled() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, (&raw mut hc).cast(), 0) != 0
            && hc.dwFlags & HCF_HIGHCONTRASTON == 0
    }
}

// One tray per dedicated thread. Use the taskbar window under the pointer
// when the popup opens, then keep measurement and drawing on the same scale
// even if the mouse moves. The hidden tray owner may be on another monitor.
thread_local! {
    static POPUP_DPI: std::cell::Cell<u32> = const { std::cell::Cell::new(96) };
    static POPUP_DARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn popup_dpi(owner: HWND) -> u32 {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt) != 0 {
            let dpi = GetDpiForWindow(WindowFromPoint(pt));
            if dpi != 0 {
                return dpi;
            }
        }
        GetDpiForWindow(owner).max(96)
    }
}

// WM_MEASUREITEM supplies no HMENU. Encode the parent position + 1 (zero for
// the root) and row in two bytes. Never interpret itemData as an address.
const TAG: usize = 0x4d54_0000;

fn prefix(root: HMENU, menu: HMENU) -> Option<usize> {
    if menu.is_null() {
        return None;
    }
    if root == menu {
        return Some(TAG);
    }
    (0..unsafe { GetMenuItemCount(root) }.min(255))
        .find(|&i| unsafe { GetSubMenu(root, i) } == menu)
        .map(|i| TAG | ((i as usize + 1) << 8))
}

fn item(menu: HMENU, index: u32) -> Option<MENUITEMINFOW> {
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_DATA | MIIM_FTYPE | MIIM_STATE,
        ..Default::default()
    };
    (unsafe { GetMenuItemInfoW(menu, index, 1, &mut info) } != 0).then_some(info)
}

fn label(menu: HMENU, index: u32) -> String {
    // Tray labels are bounded by Model::capture. Keep MIIM_STRING in place
    // throughout the popup so accessibility clients can still read it.
    let mut text = [0u16; 256];
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_STRING,
        dwTypeData: text.as_mut_ptr(),
        cch: text.len() as u32,
        ..Default::default()
    };
    if unsafe { GetMenuItemInfoW(menu, index, 1, &mut info) } == 0 {
        return String::new();
    }
    String::from_utf16_lossy(&text[..info.cch as usize])
}

fn prepare(root: HMENU, menu: HMENU, enable: bool) {
    let Some(base) = prefix(root, menu) else {
        return;
    };
    let count = unsafe { GetMenuItemCount(menu) };
    if count > 256 {
        return;
    }
    for pos in 0..count {
        let Some(mut info) = item(menu, pos as u32) else {
            continue;
        };
        // A row can move after insertion. Clear or refresh our own tag even
        // when its old position no longer matches, never a foreign payload.
        let owned = info.dwItemData & !255 == base && info.fType & MFT_OWNERDRAW != 0;
        if enable
            && (owned || (info.dwItemData == 0 && info.fType & (MFT_OWNERDRAW | MFT_BITMAP) == 0))
        {
            info.fType |= MFT_OWNERDRAW;
            info.dwItemData = base | pos as usize;
        } else if !enable && owned {
            info.fType &= !MFT_OWNERDRAW;
            info.dwItemData = 0;
        } else {
            continue;
        }
        info.fMask = MIIM_DATA | MIIM_FTYPE;
        unsafe { SetMenuItemInfoW(menu, pos as u32, 1, &info) };
    }
}

fn resolve(root: HMENU, token: usize) -> Option<(HMENU, usize, bool)> {
    if token & !0xffff != TAG {
        return None;
    }
    let parent = (token >> 8) & 255;
    let menu = if parent == 0 {
        root
    } else {
        unsafe { GetSubMenu(root, parent as i32 - 1) }
    };
    let index = token & 255;
    let info = item(menu, index as u32)?;
    (info.dwItemData == token && info.fType & MFT_OWNERDRAW != 0).then_some((
        menu,
        index,
        info.fType & MFT_SEPARATOR != 0,
    ))
}

// USER32 requests character matching for owner-drawn labels. The tray has no
// explicit mnemonics. Cycle repeated initials, activate a unique match.
fn shortcut(root: HMENU, menu: HMENU, key: WPARAM) -> Option<LRESULT> {
    let base = prefix(root, menu)?;
    let key = char::from_u32((key & 0xffff) as u32)?;
    let mut matches = Vec::new();
    let mut active = None;
    for pos in 0..unsafe { GetMenuItemCount(menu) } {
        let info = item(menu, pos as u32)?;
        if info.fState & MFS_HILITE != 0 {
            active = Some(pos);
        }
        if info.dwItemData == (base | pos as usize)
            && info.fType & MFT_OWNERDRAW != 0
            && info.fState & MFS_DISABLED == 0
            && info.fType & MFT_SEPARATOR == 0
            && label(menu, pos as u32)
                .chars()
                .next()
                .is_some_and(|first| first.eq_ignore_ascii_case(&key))
        {
            matches.push(pos);
        }
    }
    let first = *matches.first()?;
    let code = if matches.len() == 1 {
        MNC_EXECUTE
    } else {
        MNC_SELECT
    };
    let pos = matches
        .into_iter()
        .find(|&i| Some(i) > active)
        .unwrap_or(first);
    Some(((code << 16) | pos as u32) as LRESULT)
}

unsafe extern "system" fn menu_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let root = data as HMENU;
    // SAFETY: USER32 supplies synchronous MEASUREITEM/DRAWITEM structures for
    // this callback only. Only our own menu tokens can reach the painter.
    unsafe {
        match msg {
            WM_INITMENUPOPUP | WM_UNINITMENUPOPUP => {
                let result = DefSubclassProc(hwnd, msg, wp, lp);
                if msg == WM_INITMENUPOPUP && wp as HMENU == root {
                    POPUP_DPI.set(popup_dpi(hwnd));
                    POPUP_DARK.set(super::paint::dark_mode());
                }
                prepare(
                    root,
                    wp as HMENU,
                    msg == WM_INITMENUPOPUP && custom_enabled(),
                );
                return result;
            }
            WM_MEASUREITEM if wp == 0 && lp != 0 => {
                let m = &mut *(lp as *mut MEASUREITEMSTRUCT);
                if m.CtlType == ODT_MENU
                    && let Some((menu, index, divider)) = resolve(root, m.itemData)
                {
                    (m.itemWidth, m.itemHeight) =
                        super::paint::size(menu == root, index, divider, POPUP_DPI.get());
                    return 1;
                }
            }
            WM_DRAWITEM if wp == 0 && lp != 0 => {
                let d = &*(lp as *const DRAWITEMSTRUCT);
                if d.CtlType == ODT_MENU
                    && !d.hDC.is_null()
                    && let Some((menu, index, divider)) = resolve(root, d.itemData)
                    && d.hwndItem == menu
                {
                    let text = label(menu, index as u32);
                    super::paint::draw(
                        d.hDC,
                        d.rcItem,
                        &Row {
                            index,
                            text: &text,
                            root: menu == root,
                            divider,
                            checked: d.itemState & ODS_CHECKED != 0,
                            disabled: d.itemState & (ODS_DISABLED | ODS_GRAYED) != 0,
                            selected: d.itemState & ODS_SELECTED != 0,
                            dpi: POPUP_DPI.get(),
                        },
                        POPUP_DARK.get(),
                    );
                    return 1;
                }
            }
            WM_MENUCHAR => {
                if let Some(action) = shortcut(root, lp as HMENU, wp) {
                    return action;
                }
            }
            WM_NCDESTROY => {
                RemoveWindowSubclass(hwnd, Some(menu_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
#[test]
fn native_popup_round_trip() {
    use windows_sys::core::w;
    struct Popup(HMENU);
    impl Drop for Popup {
        fn drop(&mut self) {
            unsafe { DestroyMenu(self.0) };
        }
    }
    // No window, message pump, display or interaction with the user's tray.
    unsafe {
        let root = Popup(CreatePopupMenu());
        let child = Popup(CreatePopupMenu());
        let (menu, sub) = (root.0, child.0);
        assert!(!menu.is_null() && !sub.is_null());
        assert_ne!(AppendMenuW(menu, MF_POPUP, sub as usize, w!("Nodes")), 0);
        std::mem::forget(child); // DestroyMenu(menu) owns the subtree.
        assert_ne!(AppendMenuW(sub, MF_GRAYED | MF_CHECKED, 1, w!("Beta")), 0);
        assert_ne!(AppendMenuW(sub, MF_STRING, 2, w!("Alpha\t已選取")), 0);
        prepare(menu, menu, true);
        prepare(menu, sub, true);
        let root_tag = item(menu, 0).unwrap().dwItemData;
        let tag = item(sub, 1).unwrap().dwItemData;
        assert_eq!(resolve(menu, root_tag), Some((menu, 0, false)));
        assert_eq!(resolve(menu, tag), Some((sub, 1, false)));
        assert_eq!(label(sub, 1), "Alpha\t已選取");
        assert_eq!(shortcut(menu, sub, 'b' as usize), None);
        assert_eq!(
            shortcut(menu, sub, 'a' as usize),
            Some(((MNC_EXECUTE << 16) | 1) as isize)
        );

        assert_ne!(InsertMenuW(sub, 0, MF_BYPOSITION, 3, w!("New")), 0);
        assert!(resolve(menu, tag).is_none());
        prepare(menu, sub, true);
        assert_eq!(label(sub, 2), "Alpha\t已選取");
        assert_eq!(
            resolve(menu, item(sub, 2).unwrap().dwItemData),
            Some((sub, 2, false))
        );
        prepare(menu, sub, false);
        prepare(menu, menu, false);
        assert!(resolve(menu, root_tag).is_none());
        let restored = item(sub, 1).unwrap();
        assert_eq!(restored.dwItemData, 0);
        assert_eq!(restored.fType & MFT_OWNERDRAW, 0);
        assert_ne!(restored.fState & MFS_CHECKED, 0);
        assert_ne!(restored.fState & MFS_DISABLED, 0);
    }
}
