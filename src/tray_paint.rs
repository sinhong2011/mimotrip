//! Owner-drawn contents for the native popup. USER32 still owns the window,
//! positioning, keyboard navigation and command dispatch.
use super::{
    info::{CURRENT, Traffic, uptime},
    owner::Row,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::*,
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
        UI::WindowsAndMessaging::{
            GetClientRect, GetMenuInfo, GetWindowRect, HMENU, MENUINFO, MFS_DISABLED, MFS_HILITE,
            MIM_BACKGROUND, SetMenuInfo,
        },
    },
    core::{PCWSTR, w},
};

// The native popup and its updates share a dedicated thread. The badge
// follows actual proxy state, independent of the translated status label.
thread_local! {
    #[cfg(test)]
    pub(super) static PAINTED_BYTES: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    pub(super) static RUNNING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn px(value: i32, dpi: u32) -> i32 {
    (value * dpi.clamp(96, 768) as i32 + 48) / 96
}

pub(super) fn size(root: bool, index: usize, divider: bool, dpi: u32) -> (u32, u32) {
    let height = if divider {
        11
    } else if root && index == 0 {
        60
    } else if root && matches!(index, 14 | 15) {
        40
    } else if root && index == 5 {
        54
    } else if root && index == 9 && CURRENT.with_borrow(|i| i.traffic.is_some()) {
        98
    } else {
        34
    };
    (
        px(if root { 352 } else { 270 }, dpi) as u32,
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

const NIGHT: u32 = 0x1c1d27;
pub(super) fn background(dark: bool) -> u32 {
    if dark { NIGHT } else { 0xfafafd }
}

const HOVER: u32 = 0x343445;
const MUTED: u32 = 0xb8bcd2;
const DISABLED: u32 = 0x9093a9;

// Both brushes outlive every popup on the dedicated tray thread.
struct Brush(HBRUSH);
impl Drop for Brush {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.0);
        }
    }
}
pub(super) fn frame(menu: HMENU, dark: Option<bool>) {
    thread_local! {
        static BACK: [Brush; 2] = [false, true].map(|dark| {
            Brush(unsafe { CreateSolidBrush(color(background(dark))) })
        });
    }
    // SAFETY: the tray owns this HMENU. Do not replace a foreign brush.
    BACK.with(|brushes| unsafe {
        let mut info = MENUINFO {
            cbSize: size_of::<MENUINFO>() as _,
            fMask: MIM_BACKGROUND,
            ..Default::default()
        };
        if GetMenuInfo(menu, &mut info) != 0
            && (info.hbrBack.is_null() || brushes.iter().any(|brush| info.hbrBack == brush.0))
        {
            info.hbrBack = dark.map_or(std::ptr::null_mut(), |d| brushes[d as usize].0);
            SetMenuInfo(menu, &info);
        }
    });
}

// MIM_BACKGROUND covers the menu gutter, but not the window's outer
// non-client frame. Keep the native dimensions and hit testing untouched.
pub(super) unsafe fn blend_frame(popup: HWND, dark: bool) {
    // SAFETY: the caller verified the popup belongs to this tray thread.
    unsafe {
        let mut window = RECT::default();
        let mut client = RECT::default();
        let mut origin = POINT::default();
        if GetWindowRect(popup, &mut window) == 0
            || GetClientRect(popup, &mut client) == 0
            || ClientToScreen(popup, &mut origin) == 0
        {
            return;
        }
        let x = origin.x - window.left;
        let y = origin.y - window.top;
        let w = window.right - window.left;
        let h = window.bottom - window.top;
        if x < 0
            || y < 0
            || client.right <= 0
            || client.bottom <= 0
            || x + client.right > w
            || y + client.bottom > h
        {
            return;
        }
        let dc = GetWindowDC(popup);
        if !dc.is_null() {
            let saved = SaveDC(dc);
            if saved != 0 {
                if ExcludeClipRect(dc, x, y, x + client.right, y + client.bottom) != 0 {
                    SetDCBrushColor(dc, color(background(dark)));
                    FillRect(
                        dc,
                        &RECT {
                            left: 0,
                            top: 0,
                            right: w,
                            bottom: h,
                        },
                        GetStockObject(DC_BRUSH),
                    );
                }
                RestoreDC(dc, saved);
            }
            ReleaseDC(popup, dc);
        }
    }
}

fn highlight(dark: bool) -> u32 {
    if dark { HOVER } else { 0xe9e9f9 }
}

fn detail_ink(dark: bool, disabled: bool) -> u32 {
    match (dark, disabled) {
        (true, true) => DISABLED,
        (true, false) => MUTED,
        (false, true) => 0x9194a3,
        (false, false) => 0x606478,
    }
}

pub(super) unsafe fn arrow(dc: HDC, bounds: RECT, state: u32, dpi: u32, dark: bool) {
    let c = Canvas { dc, bounds, dpi };
    let disabled = state & MFS_DISABLED != 0;
    let selected = !disabled && state & MFS_HILITE != 0;
    // SAFETY: use the same hover fill, clipped to the reserved gutter.
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        IntersectClipRect(dc, c.x(-31), bounds.top, bounds.right, bounds.bottom);
        c.background(background(dark), selected.then_some(highlight(dark)), false);
        // USER32 paints an arrow even on disabled submenus. Always erase it
        // above, but only offer a chevron when the submenu can be opened.
        if !disabled {
            c.text(
                "\u{e76c}",
                (-29, -9),
                detail_ink(dark, false),
                11,
                600,
                DT_CENTER,
            );
        }
        RestoreDC(dc, saved);
    }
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
    // The main pass and deferred arrow pass must share exactly the same
    // inset and corner radius so the hover highlight has no seam.
    fn background(&self, bg: u32, hover: Option<u32>, header: bool) {
        // SAFETY: caller holds a saved DC clipped to the item's bounds.
        unsafe {
            SetBkMode(self.dc, TRANSPARENT as _);
            SelectObject(self.dc, GetStockObject(NULL_PEN));
            let brush = GetStockObject(DC_BRUSH);
            SelectObject(self.dc, brush);
            SetDCBrushColor(self.dc, color(bg));
            FillRect(self.dc, &self.bounds, brush);
        }
        if let Some(fill) = hover {
            let inset = self.px(if header { 3 } else { 1 });
            // SAFETY: the surrounding draw pass has selected the stock brush.
            unsafe {
                SetDCBrushColor(self.dc, color(fill));
                RoundRect(
                    self.dc,
                    self.x(5),
                    self.bounds.top + inset,
                    self.x(-5),
                    self.bounds.bottom - inset,
                    self.px(14),
                    self.px(14),
                );
            }
        }
    }
    fn band(&self, top: i32, bottom: i32) -> Self {
        Self {
            dc: self.dc,
            dpi: self.dpi,
            bounds: RECT {
                top: self.bounds.top + self.px(top),
                bottom: self.bounds.top + self.px(bottom),
                ..self.bounds
            },
        }
    }

    // Keep both directions visible even when one rate is much higher.
    // Bars are scaled within each series and empty intervals remain blank.
    fn chart(&self, t: &Traffic, dark: bool, muted: u32) {
        #[cfg(test)]
        PAINTED_BYTES.set(Some(t.up));
        let mid = (self.bounds.left + self.bounds.right) / 2;
        for (down, series, total, ink) in [
            (
                false,
                &t.uploads,
                t.up,
                if dark { 0xb9afff } else { 0x5649bf },
            ),
            (
                true,
                &t.downloads,
                t.down,
                if dark { 0x78e2c6 } else { 0x08765f },
            ),
        ] {
            let col = Canvas {
                dc: self.dc,
                dpi: self.dpi,
                bounds: if down {
                    RECT {
                        left: mid,
                        ..self.bounds
                    }
                } else {
                    RECT {
                        right: mid,
                        ..self.bounds
                    }
                },
            };
            let arrow = if down { "↓" } else { "↑" };
            col.band(29, 52).text(
                &format!("{arrow} {}/s", crate::size(series[31])),
                (17, -12),
                ink,
                15,
                600,
                DT_LEFT,
            );
            col.band(51, 70)
                .text(&crate::size(total), (17, -12), muted, 12, 500, DT_LEFT);
            let left = col.x(17);
            let width = col.x(-17) - left;
            let floor = col.bounds.bottom - col.px(9);
            let max = *series.iter().max().unwrap_or(&0);
            for (i, &sample) in series.iter().enumerate() {
                let i = i as i32;
                let h = if sample == 0 {
                    1
                } else {
                    (col.px(17) as f64 * sample as f64 / max as f64)
                        .round()
                        .max(2.0) as i32
                };
                let bar = RECT {
                    left: left + width * i / 32,
                    right: left + width * (i + 1) / 32 - col.px(1),
                    top: floor - h,
                    bottom: floor,
                };
                // SAFETY: the clipped DC and its stock brush belong to draw().
                unsafe {
                    SetDCBrushColor(
                        self.dc,
                        color(if sample > 0 {
                            ink
                        } else if dark {
                            0x55566a
                        } else {
                            0xd1d1de
                        }),
                    );
                    FillRect(self.dc, &bar, GetStockObject(DC_BRUSH));
                }
            }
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
    // Rounded strokes on a 16-unit grid. Draw only the covered pixels
    // inside the footer's solid tile, independent of the Windows icon font.
    fn footer_icon(&self, quit: bool, fg: u32, bg: u32) {
        let segments = if quit {
            [
                (7, 2, 2, 2),
                (2, 2, 2, 14),
                (2, 14, 7, 14),
                (6, 8, 14, 8),
                (11, 5, 14, 8),
                (11, 11, 14, 8),
            ]
        } else {
            [
                (2, 10, 2, 14),
                (2, 14, 14, 14),
                (14, 14, 14, 10),
                (8, 2, 8, 10),
                (5, 7, 8, 10),
                (11, 7, 8, 10),
            ]
        };
        let n = self.px(16);
        let scale = n as f32 / 16.;
        let left = self.x(28) - n / 2;
        let top = (self.bounds.top + self.bounds.bottom - n) / 2;
        let fg = fg.to_be_bytes();
        let bg = bg.to_be_bytes();
        for y in 0..n {
            for x in 0..n {
                let mut dist = f32::MAX;
                for (a, b, c, d) in segments {
                    let dx = (c - a) as f32;
                    let dy = (d - b) as f32;
                    let u = (x as f32 + 0.5) / scale - a as f32;
                    let v = (y as f32 + 0.5) / scale - b as f32;
                    let f = ((u * dx + v * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
                    dist = dist.min((u - f * dx).powi(2) + (v - f * dy).powi(2));
                }
                let coverage = (0.5 + (0.81 - dist.sqrt()) * scale).clamp(0., 1.);
                if coverage > 0. {
                    let rgb = std::array::from_fn(|i| {
                        (fg[i] as f32 * coverage + bg[i] as f32 * (1. - coverage)).round() as u8
                    });
                    // SAFETY: draw() owns the clipped item DC on this thread.
                    unsafe {
                        SetPixelV(self.dc, left + x, top + y, color(u32::from_be_bytes(rgb)));
                    }
                }
            }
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
    let bg = background(dark);
    let hover = highlight(dark);
    let line = theme(0xe1e2eb, 0x3b3c43);
    let accent = theme(0x5348bf, 0xb7adff);
    let muted = detail_ink(dark, false);
    let ink = if row.disabled {
        detail_ink(dark, true)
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
    }
    let header = row.root && row.index == 0;
    let selected = row.selected && !row.disabled && !row.divider;
    c.background(bg, selected.then_some(hover), header);
    if row.divider {
        // A one-pixel RoundRect is empty at 100% and 125%.
        let top = (bounds.top + bounds.bottom) / 2;
        let rule = RECT {
            left: c.x(15),
            right: c.x(-15),
            top,
            bottom: top + 1,
        };
        unsafe {
            SetDCBrushColor(dc, color(line));
            FillRect(dc, &rule, GetStockObject(DC_BRUSH));
        }
    } else {
        let (name, value) = row.text.split_once('\t').unwrap_or((row.text, ""));
        let value = value.replace("&&", "&");
        let name = name.replace("&&", "&");
        if header {
            c.logo(if selected { hover } else { bg });
            let top = c.band(7, 33);
            top.text(&name, (52, -104), ink, 15, 600, DT_LEFT);
            let lower = c.band(33, 54);
            CURRENT.with_borrow(|info| {
                let right = if let Some(start) = info.started {
                    lower.text(
                        &uptime(start.elapsed().as_secs()),
                        (-104, -17),
                        muted,
                        12,
                        600,
                        DT_RIGHT,
                    );
                    -105
                } else {
                    -17
                };
                lower.text(&info.summary(), (52, right), muted, 12, 500, DT_LEFT);
            });
            let live = RUNNING.get();
            if !value.is_empty() {
                let (plate, fg) = if live {
                    (theme(0xdbf4ed, 0x21463f), theme(0x126751, 0x83e5cc))
                } else {
                    (theme(0xececf2, 0x393a44), muted)
                };
                top.box_at(-99, -16, 22, 11, plate);
                top.box_at(-89, -83, 6, 3, fg);
                top.text(&value, (-79, -22), fg, 12, 600, DT_CENTER);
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
                _ => "",
            };
            let glyph = if selected || (row.index == 2 && !row.disabled) {
                accent
            } else {
                sub
            };
            if matches!(row.index, 14 | 15) {
                let quit = row.index == 15;
                let color = if row.disabled {
                    sub
                } else if quit {
                    theme(0xb7394d, 0xffadb2)
                } else {
                    accent
                };
                let plate = if quit {
                    theme(0xfbe9ec, 0x402930)
                } else {
                    theme(0xe9e9fa, 0x31304b)
                };
                c.box_at(16, 40, 24, 7, plate);
                c.footer_icon(quit, color, plate);
                c.text(
                    &name,
                    (52, -147),
                    if selected && quit { color } else { ink },
                    14,
                    600,
                    DT_LEFT,
                );
                CURRENT.with_borrow(|info| {
                    let l = info.lang;
                    let detail = if quit {
                        if info.started.is_some() {
                            l.pick("同時停止代理", "同时停止代理", "Stops proxy")
                        } else {
                            ""
                        }
                    } else if !info.ui_open {
                        l.pick("已收起", "已收起", "Already hidden")
                    } else if info.started.is_some() {
                        l.pick("保持連線", "保持连接", "Stay connected")
                    } else {
                        l.pick("釋放介面記憶體", "释放界面内存", "Unload UI")
                    };
                    c.text(detail, (-146, -17), sub, 12, 500, DT_RIGHT);
                });
            } else if row.index == 5 {
                c.text(icon, (13, 43), accent, 17, 400, DT_CENTER);
                c.band(4, 28).text(&value, (52, -36), ink, 14, 600, DT_LEFT);
                let second = c.band(28, 49);
                CURRENT.with_borrow(|info| {
                    let details = if info.protocol.is_empty() {
                        &name
                    } else {
                        &info.protocol
                    };
                    second.text(details, (52, -118), accent, 12, 500, DT_LEFT);
                    second.text(&info.node_count(), (-117, -36), sub, 12, 500, DT_RIGHT);
                });
            } else if row.index == 9 {
                CURRENT.with_borrow(|info| {
                    let expanded = info.traffic.is_some();
                    let title = if expanded {
                        c.band(1, 30)
                    } else {
                        c.band(0, 34)
                    };
                    title.text(icon, (13, 43), glyph, 16, 400, DT_CENTER);
                    title.text(&name, (52, 159), ink, 14, 500, DT_LEFT);
                    if let Some(data) = info.traffic.as_deref().filter(|t| t.fresh()) {
                        let caption = info.lang.pick("本次連線", "本次连接", "This session");
                        title.text(caption, (160, -17), sub, 12, 500, DT_RIGHT);
                        c.chart(data, dark, muted);
                    } else if expanded {
                        c.band(30, 91)
                            .text(info.no_traffic(), (17, -17), sub, 13, 400, DT_CENTER);
                    } else {
                        title.text(info.no_traffic(), (160, -17), sub, 13, 400, DT_RIGHT);
                    }
                });
            } else {
                c.text(icon, (13, 43), glyph, 16, 400, DT_CENTER);
                let right = match row.index {
                    3 => -62,
                    12 => -131,
                    10 => 164,
                    _ if value.is_empty() => -26,
                    _ => 149,
                };
                c.text(&name, (52, right), ink, 14, 500, DT_LEFT);
            }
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
            } else if row.index == 12 {
                CURRENT
                    .with_borrow(|info| c.text(&info.quota(), (-130, -17), sub, 13, 400, DT_RIGHT));
            } else if row.index == 10 {
                CURRENT.with_borrow(|info| {
                    let l = info.lang;
                    if !value.is_empty() {
                        let last = l.pick("上次", "上次", "Last");
                        c.text(
                            &format!("{last}  {value}"),
                            (166, -17),
                            accent,
                            13,
                            500,
                            DT_RIGHT,
                        );
                    } else {
                        let label = if row.disabled {
                            l.pick("不適用", "不适用", "Unavailable")
                        } else {
                            l.pick("尚未測試", "尚未测试", "Not tested")
                        };
                        c.text(label, (166, -17), sub, 13, 400, DT_RIGHT);
                    }
                });
            } else if row.disabled && matches!(row.index, 6 | 7) {
                c.text(&value, (153, -36), muted, 12, 500, DT_RIGHT);
            } else if !matches!(row.index, 5 | 9) && !value.is_empty() {
                let right = if matches!(row.index, 5..=7) { -36 } else { -17 };
                c.text(&value, (153, right), sub, 13, 400, DT_RIGHT);
            }
        }
    }
    unsafe {
        RestoreDC(dc, saved);
    }
}
