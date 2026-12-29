//! Owner-drawn contents for the native popup. USER32 still owns the window,
//! positioning, submenu arrows, keyboard navigation and command dispatch.
use super::owner::Row;
use windows_sys::{
    Win32::{
        Foundation::RECT,
        Graphics::Gdi::*,
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::{PCWSTR, w},
};

// The native popup and its updates share a dedicated thread. The badge
// follows actual proxy state, independent of the translated status label.
thread_local! {
    pub(super) static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn px(value: i32, dpi: u32) -> i32 {
    (value * dpi.clamp(96, 768) as i32 + 48) / 96
}

pub(super) fn size(root: bool, index: usize, divider: bool, dpi: u32) -> (u32, u32) {
    let height = if divider {
        11
    } else if root && index == 0 {
        50
    } else {
        34
    };
    (
        px(if root { 336 } else { 246 }, dpi) as u32,
        px(height, dpi) as u32,
    )
}

pub(super) fn dark_mode() -> bool {
    let mut light = 1u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: read only a fixed-size user preference, defaulting to light.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&raw mut light).cast(),
            &mut len,
        ) == 0
            && light == 0
    }
}

// All palette constants use RGB order. GDI expects COLORREF (BGR).
fn color(rgb: u32) -> u32 {
    rgb.swap_bytes() >> 8
}

struct Canvas {
    dc: HDC,
    bounds: RECT,
    dpi: u32,
}
impl Canvas {
    fn px(&self, n: i32) -> i32 {
        px(n, self.dpi)
    }

    // Left offsets are relative to the row, negative offsets count from the right.
    fn x(&self, n: i32) -> i32 {
        if n < 0 {
            self.bounds.right - self.px(-n)
        } else {
            self.bounds.left + self.px(n)
        }
    }
    fn box_at(&self, left: i32, right: i32, height: i32, radius: i32, fill: u32) {
        let h = self.px(height);
        let y = (self.bounds.top + self.bounds.bottom - h) / 2;
        let d = self.px(2 * radius);
        // SAFETY: draw() saved this DC and selected stock pen and brush.
        unsafe {
            SetDCBrushColor(self.dc, color(fill));
            RoundRect(self.dc, self.x(left), y, self.x(right), y + h, d, d);
        }
    }
    // Reuse the tray's folded plane. Composite the transparent corners against
    // the row fill and cache the resulting top-down BGR bitmap at this DPI.
    fn logo(&self, fill: u32) {
        thread_local! {
            static LOGO: std::cell::RefCell<(i32, u32, Vec<u8>)> = const {
                std::cell::RefCell::new((0, 0, Vec::new()))
            };
        }
        let size = self.px(28);
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = size;
        info.bmiHeader.biHeight = -size;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        LOGO.with_borrow_mut(|cache| {
            if (cache.0, cache.1) != (size, fill) {
                let mut bytes = super::pixels(size as u32, false, false);
                let bg = fill.to_be_bytes();
                for pixel in bytes.chunks_exact_mut(4) {
                    let a = u32::from(pixel[3]);
                    for i in 0..3 {
                        pixel[i] =
                            ((u32::from(pixel[i]) * a + u32::from(bg[i + 1]) * (255 - a) + 127)
                                / 255) as u8;
                    }
                    pixel.swap(0, 2);
                }
                *cache = (size, fill, bytes);
            }
            // SAFETY: the vector holds exactly size² 32-bit pixels for this call.
            unsafe {
                SetDIBitsToDevice(
                    self.dc,
                    self.x(14),
                    (self.bounds.top + self.bounds.bottom - size) / 2,
                    size as u32,
                    size as u32,
                    0,
                    0,
                    0,
                    size as u32,
                    cache.2.as_ptr().cast(),
                    &info,
                    DIB_RGB_COLORS,
                );
            }
        });
    }
    fn text(&self, text: &str, range: (i32, i32), ink: u32, size: i32, weight: i32, align: u32) {
        let family: PCWSTR = if matches!(text.chars().next(), Some('\u{e000}'..='\u{f8ff}')) {
            w!("Segoe MDL2 Assets")
        } else if text.is_ascii() {
            w!("Segoe UI")
        } else {
            w!("Microsoft JhengHei UI")
        };
        let mut rect = RECT {
            left: self.x(range.0),
            right: self.x(range.1),
            ..self.bounds
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        if units.is_empty() || rect.right <= rect.left {
            return;
        }
        // SAFETY: text and font arguments are live for the calls, no DT_MODIFYSTRING.
        // Deselect before deleting. Do not retain a font or a DC between menu opens.
        unsafe {
            let font = CreateFontW(
                -self.px(size),
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                CLEARTYPE_QUALITY as _,
                0,
                family,
            );
            let old = if !font.is_null() {
                SelectObject(self.dc, font)
            } else {
                std::ptr::null_mut()
            };
            SetTextColor(self.dc, color(ink));
            DrawTextW(
                self.dc,
                units.as_ptr(),
                units.len() as _,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX | align,
            );
            if !old.is_null() {
                SelectObject(self.dc, old);
            }
            if !font.is_null() {
                DeleteObject(font);
            }
        }
    }
}

pub(super) unsafe fn draw(dc: HDC, bounds: RECT, row: &Row<'_>, dark: bool) {
    let c = Canvas {
        dc,
        bounds,
        dpi: row.dpi,
    };
    let theme = |light, night| if dark { night } else { light };
    let bg = theme(0xfafafd, 0x222329);
    let hover = theme(0xe9e9f9, 0x383945);
    let line = theme(0xe1e2eb, 0x3b3c43);
    let accent = theme(0x5348bf, 0xb7adff);
    let muted = theme(0x606478, 0xb1b5c6);
    let ink = if row.disabled {
        theme(0x9194a3, 0x878995)
    } else {
        theme(0x20212c, 0xf2f2f6)
    };
    let sub = if row.disabled { ink } else { muted };
    // SAFETY: only stock objects are selected for fills. Restore even for separators.
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return;
    }
    unsafe {
        IntersectClipRect(dc, bounds.left, bounds.top, bounds.right, bounds.bottom);
        SetBkMode(dc, TRANSPARENT as _);
        SelectObject(dc, GetStockObject(NULL_PEN));
        let brush = GetStockObject(DC_BRUSH);
        SelectObject(dc, brush);
        SetDCBrushColor(dc, color(bg));
        FillRect(dc, &bounds, brush);
    }
    if row.divider {
        c.box_at(15, -15, 1, 0, line);
    } else {
        let header = row.root && row.index == 0;
        let selected = row.selected && !row.disabled;
        if selected {
            c.box_at(5, -5, if header { 44 } else { 32 }, 6, hover);
        }
        let (name, value) = row.text.split_once('\t').unwrap_or((row.text, ""));
        let value = value.replace("&&", "&");
        let name = name.replace("&&", "&");
        if header {
            c.logo(if selected { hover } else { bg });
            c.text(&name, (53, -93), ink, 15, 600, DT_LEFT);
            let live = RUNNING.get();
            if !value.is_empty() {
                let (plate, fg) = if live {
                    (theme(0xdbf4ed, 0x21463f), theme(0x126751, 0x83e5cc))
                } else {
                    (theme(0xececf2, 0x393a44), muted)
                };
                c.box_at(-99, -16, 22, 11, plate);
                c.box_at(-89, -83, 6, 3, fg);
                c.text(&value, (-79, -22), fg, 12, 600, DT_CENTER);
            }
        } else if !row.root {
            if row.checked {
                c.text(
                    "\u{e73e}",
                    (10, 38),
                    if row.disabled { sub } else { accent },
                    14,
                    600,
                    DT_CENTER,
                );
            }
            c.text(
                &name,
                (42, -16),
                ink,
                14,
                if row.checked { 600 } else { 400 },
                DT_LEFT,
            );
        } else {
            // Segoe MDL2 Assets ships with Windows. Glyphs never enter item labels.
            let icon = match row.index {
                2 => "\u{e7e8}",
                3 => "\u{e770}",
                5 => "\u{e774}",
                6 => "\u{e8ab}",
                7 => "\u{e950}",
                9 => "\u{e9d9}",
                10 => "\u{e701}",
                11 => "\u{e8c8}",
                12 => "\u{e8f1}",
                14 => "\u{e921}",
                15 => "\u{e8bb}",
                _ => "",
            };
            let glyph = if selected || (row.index == 2 && !row.disabled) {
                accent
            } else {
                sub
            };
            c.text(icon, (13, 43), glyph, 16, 400, DT_CENTER);
            let right = if value.is_empty() { -26 } else { 149 };
            c.text(&name, (52, right), ink, 14, 400, DT_LEFT);
            if row.index == 3 {
                let active = row.checked;
                let track = if active {
                    theme(0x6356ce, 0xb7adff)
                } else {
                    theme(0xc5c7d1, 0x5d606b)
                };
                c.box_at(-51, -17, 18, 9, track);
                let x = if active { -33 } else { -49 };
                c.box_at(
                    x,
                    x + 14,
                    14,
                    7,
                    if active && dark { 0x272330 } else { 0xffffff },
                );
            } else if !value.is_empty() {
                let right = if matches!(row.index, 5..=7) { -36 } else { -17 };
                c.text(&value, (153, right), sub, 13, 400, DT_RIGHT);
            }
        }
    }
    unsafe {
        RestoreDC(dc, saved);
    }
}
