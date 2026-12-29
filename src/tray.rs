//! macOS uses the native UI thread. Windows pumps its menu on a dedicated
//! thread so TrackPopupMenu cannot block the core watchdog or Blood IPC.
use crate::subscription::Node;
use std::hash::{DefaultHasher, Hash, Hasher};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{
        self, CheckMenuItem, IconMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
    },
};

use crate::language::Language;
const LIMIT: usize = 8;

#[derive(Copy, Clone, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
struct State {
    lang: Language,
    live: bool,
    system: bool,
    mode: u64,
    selected: usize,
    port: u16,
    names: u64,
    can_probe: bool,
}

#[cfg(windows)]
#[path = "tray_dispatch.rs"]
mod dispatch;
#[cfg(windows)]
#[path = "tray_owner.rs"]
mod owner;
#[cfg(windows)]
#[path = "tray_paint.rs"]
mod paint;
#[cfg(not(windows))]
pub use NativeTray as Tray;
#[cfg(not(windows))]
pub use create_native as create;
#[cfg(windows)]
pub use dispatch::{Tray, create};

pub struct NativeTray {
    icon: TrayIcon,
    show: IconMenuItem,
    all: MenuItem,
    subs: MenuItem,
    hide: MenuItem,
    quit: MenuItem,
    run: MenuItem,
    system: CheckMenuItem,
    mode: Submenu,
    engine_menu: Submenu,
    engine_options: [CheckMenuItem; 5],
    engine_state: Option<(mimo_engine::Selection, u8, bool)>,
    modes: [CheckMenuItem; 3],
    nodes: Submenu,
    choices: Vec<(usize, CheckMenuItem)>,
    probe: MenuItem,
    traffic: MenuItem,
    last_rates: Option<(String, String)>,
    last_latency: Option<u64>,
    address: MenuItem,
    last: Option<State>,
}

pub fn create_native() -> Option<NativeTray> {
    let lang = Language::load();
    let text = lang.menu();
    let mark = if cfg!(windows) {
        menu::Icon::from_rgba(pixels(16, false, false), 16, 16).ok()
    } else {
        None
    };
    let show = IconMenuItem::with_id("show", text.open, true, mark, None);
    let run = MenuItem::with_id("run", text.start, false, None);
    let system = CheckMenuItem::with_id("system", text.system, false, false, None);
    let mode = Submenu::new(text.mode, true);
    let engine_menu = Submenu::new(text.core, true);
    let engine_options = std::array::from_fn(|i| {
        CheckMenuItem::new(
            lang.core(mimo_engine::Selection::at(i).unwrap()),
            true,
            false,
            None,
        )
    });
    for option in &engine_options {
        engine_menu.append(option).ok()?
    }
    let modes = text
        .modes
        .map(|name| CheckMenuItem::new(name, true, false, None));
    for m in &modes {
        mode.append(m).ok()?;
    }
    let all = MenuItem::with_id("all", text.all, true, None);
    let nodes = Submenu::with_items(text.nodes, true, &[&all]).ok()?;
    let probe = MenuItem::with_id("probe", text.latency, false, None);
    let traffic = MenuItem::with_id("traffic", format!("{}…", text.traffic), true, None);
    let address = MenuItem::with_id("copy", text.copy, true, None);
    let hide = MenuItem::with_id("hide", text.hide, true, None);
    let subs = MenuItem::with_id("subs", text.subs, true, None);
    let quit = MenuItem::with_id("quit", text.quit, true, None);
    // Keep the four groups in sync with tray_paint.rs and mac_app.m.
    let menu = Menu::with_items(&[
        &show,
        &PredefinedMenuItem::separator(),
        &run,
        &system,
        &PredefinedMenuItem::separator(),
        &nodes,
        &mode,
        &engine_menu,
        &PredefinedMenuItem::separator(),
        &traffic,
        &probe,
        &address,
        &subs,
        &PredefinedMenuItem::separator(),
        &hide,
        &quit,
    ])
    .ok()?;
    #[cfg(target_os = "macos")]
    if crate::macos_tray::is_menu() {
        let _ = menu.remove(&hide);
    }
    let builder = TrayIconBuilder::new();
    #[cfg(windows)]
    let popup = menu::ContextMenu::hpopupmenu(&menu);
    #[cfg(windows)]
    let builder = builder.with_icon(tray_image(false)?);
    let icon = builder
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .with_tooltip("MimoTrip")
        .build()
        .ok()?;
    #[cfg(windows)]
    owner::install(icon.window_handle().cast(), popup as _);
    #[cfg(target_os = "macos")]
    {
        // The first menu item is the Show command, independent of core state.
        mac_image(&icon, false, true);
        if !mac_image(&icon, false, false) {
            icon.set_icon_with_as_template(Some(tray_image(false)?), true)
                .ok()?;
        }
    }
    Some(NativeTray {
        icon,
        show,
        all,
        subs,
        hide,
        quit,
        run,
        system,
        mode,
        engine_menu,
        engine_options,
        engine_state: None,
        modes,
        nodes,
        choices: vec![],
        probe,
        traffic,
        last_rates: None,
        last_latency: None,
        address,
        last: None,
    })
}

// A tab is a native right-hand column on Windows, including when the
// high-contrast menu is used. AppKit keeps the detail alongside the title.
fn detail(title: &str, value: &str) -> String {
    if cfg!(windows) {
        format!("{title}\t{value}")
    } else {
        format!("{title}　{value}")
    }
}

fn visible(count: usize, selected: usize) -> impl Iterator<Item = usize> {
    (0..count.min(LIMIT)).chain((selected >= LIMIT && selected < count).then_some(selected))
}

fn label(lang: Language, name: &str, index: usize) -> String {
    let text = name.trim();
    if text.is_empty() || text.contains("://") || text.contains('@') {
        return format!("{} {}", lang.menu().node, index + 1);
    }
    // Strip control characters and escape native menu mnemonic markers.
    crate::abbreviate(text, 28).replace('&', "&&")
}

// A bounded projection for the native menu. Do not copy credentials, links,
// the node list or the session into the menu thread.
#[derive(PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
pub struct Model {
    state: State,
    labels: Vec<(usize, String)>,
    engine: mimo_engine::Selection,
    available: u8,
    locked: bool,
    rates: Option<(String, String)>,
    latency: Option<u64>,
}
impl Model {
    pub fn capture(s: &crate::Session) -> Self {
        let p = &s.profile;
        let nodes: &[Node] = &p.nodes;
        let selected = p.selected;
        let live = s.core.is_some();
        let system = s.system.is_some();
        let mode = p.mode;
        let port = p.port;
        let current = nodes.get(selected);
        let can_probe =
            current.is_some_and(|n| !matches!(n.protocol.as_str(), "hysteria" | "hysteria2"));
        let mut names = DefaultHasher::new();
        for i in visible(nodes.len(), selected) {
            i.hash(&mut names);
            nodes[i].name.hash(&mut names);
        }
        let names = names.finish();
        let state = State {
            lang: s.language,
            live,
            system,
            mode,
            selected,
            port,
            names,
            can_probe,
        };
        Self {
            state,
            labels: visible(nodes.len(), selected)
                .map(|i| (i, label(s.language, &nodes[i].name, i)))
                .collect(),
            engine: p.engine,
            available: s.available,
            locked: s.pending.is_some() || system,
            rates: (s.meter.is_some() && live).then(|| {
                (
                    crate::size(s.traffic.up_rate),
                    crate::size(s.traffic.down_rate),
                )
            }),
            latency: s.latency,
        }
    }
}
impl NativeTray {
    pub fn publish(&mut self, model: Model) {
        let lang = model.state.lang;
        if self.last.is_none_or(|s| s.lang != lang) {
            // Retain native item IDs and icons. Repaint every text field even
            // when the selected node, latency and core have not changed.
            let text = lang.menu();
            self.system.set_text(text.system);
            self.all.set_text(text.all);
            self.subs.set_text(text.subs);
            self.hide.set_text(text.hide);
            self.quit.set_text(text.quit);
            self.engine_options[0].set_text(lang.core(Default::default()));
            for (item, title) in self.modes.iter().zip(text.modes) {
                item.set_text(title);
            }
            self.traffic.set_text(format!("{}…", text.traffic));
            self.probe.set_text(text.latency);
            self.engine_state = None;
            self.last = None;
            self.last_rates = None;
            self.last_latency = None;
        }
        self.engines(lang, model.engine, model.available, model.locked);
        self.sync(&model);
        self.activity(
            model.rates.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
            model.latency,
        );
    }
    fn engines(
        &mut self,
        lang: Language,
        selected: mimo_engine::Selection,
        available: u8,
        locked: bool,
    ) {
        let state = (selected, available, locked);
        if self.engine_state == Some(state) {
            return;
        }
        self.engine_state = Some(state);
        self.engine_menu
            .set_text(detail(lang.menu().core, lang.core(selected)));
        self.engine_menu.set_enabled(!locked);
        for (i, option) in self.engine_options.iter().enumerate() {
            option.set_checked(i as u64 == selected.index());
            option.set_enabled(i == 0 || available & (1 << (i - 1)) != 0);
        }
    }
    pub fn sync(&mut self, model: &Model) {
        let state = model.state;
        let State {
            lang,
            live,
            system,
            mode,
            selected,
            port,
            names,
            can_probe,
        } = state;
        let current = model.labels.iter().find(|(index, _)| *index == selected);
        let old = self.last;
        if old == Some(state) {
            return;
        }
        let live_change = old.is_none_or(|s| s.live != live);
        let names_change = old.is_none_or(|s| s.names != names);
        let text = lang.menu();
        let mode_name = text.modes.get(mode as usize).copied().unwrap_or(text.none);
        if old.map_or(live, |s| s.live != live) {
            #[cfg(windows)]
            if let Some(icon) = tray_image(live) {
                let _ = self.icon.set_icon(Some(icon));
            }
            #[cfg(target_os = "macos")]
            if !mac_image(&self.icon, live, false)
                && let Some(icon) = tray_image(live)
            {
                let _ = self.icon.set_icon_with_as_template(Some(icon), !live);
            }
        }
        if live_change || old.is_none_or(|s| (s.mode, s.port) != (mode, port)) {
            let status = if live { text.running } else { text.stopped };
            let _ = self.icon.set_tooltip(Some(format!(
                "MimoTrip  ·  {status}  ·  {mode_name}  ·  {port}"
            )));
        }
        if live_change {
            #[cfg(windows)]
            paint::RUNNING.set(live);
            self.show.set_text(detail(
                text.open,
                if live { text.running } else { text.stopped },
            ));
            self.run.set_text(if live { text.stop } else { text.start });
            self.mode.set_enabled(!live);
        }
        if live_change
            || names_change
            || old.is_none_or(|s| s.mode != mode || s.selected != selected)
        {
            self.run.set_enabled(live || mode == 2 || current.is_some());
        }
        if live_change || old.is_none_or(|s| s.system != system) {
            self.system.set_enabled(live || system);
            self.system.set_checked(system);
        }
        if old.is_none_or(|s| s.mode != mode) {
            self.mode.set_text(detail(text.mode, mode_name));
            for (i, m) in self.modes.iter().enumerate() {
                m.set_checked(mode == i as u64);
            }
        }
        if old.is_none_or(|s| s.port != port) {
            self.address
                .set_text(detail(text.copy, &format!("127.0.0.1:{port}")));
        }
        if old.is_none_or(|s| s.can_probe != can_probe) {
            self.probe.set_enabled(can_probe);
        }
        if names_change {
            if !self.choices.is_empty() {
                for (_, item) in self.choices.drain(..) {
                    let _ = self.nodes.remove(&item);
                }
                self.nodes.remove_at(0); // separator above the permanent list action
            }
            if !model.labels.is_empty() {
                let _ = self.nodes.prepend(&PredefinedMenuItem::separator());
                for &(i, ref name) in &model.labels {
                    let item = CheckMenuItem::new(name, !live, i == selected, None);
                    if self.nodes.insert(&item, self.choices.len()).is_ok() {
                        self.choices.push((i, item));
                    }
                }
            }
        }
        if names_change || old.is_none_or(|s| s.selected != selected) {
            let node = current.map_or(text.none, |(_, title)| title.as_str());
            self.nodes.set_text(detail(text.nodes, node));
            for (i, item) in &self.choices {
                item.set_checked(*i == selected);
            }
        }
        if live_change {
            for (_, item) in &self.choices {
                item.set_enabled(!live);
            }
        }
        self.last = Some(state);
    }

    pub fn activity(&mut self, rates: Option<(&str, &str)>, latency: Option<u64>) {
        let text = self.last.map(|s| s.lang).unwrap_or_default().menu();
        let previous = self
            .last_rates
            .as_ref()
            .map(|(up, down)| (up.as_str(), down.as_str()));
        if rates != previous {
            if let Some((up, down)) = rates {
                let title = format!("↑ {}/s  ↓ {}/s", up.replace(' ', ""), down.replace(' ', ""));
                self.traffic.set_text(detail(text.traffic, &title));
                #[cfg(target_os = "macos")]
                self.icon.set_title(Some(&title));
            } else {
                self.traffic.set_text(format!("{}…", text.traffic));
                // tray-icon leaves the NSStatusItem unchanged for None.
                #[cfg(target_os = "macos")]
                self.icon.set_title(Some(""));
            }
            self.last_rates = rates.map(|(up, down)| (up.to_owned(), down.to_owned()));
        }
        if latency != self.last_latency {
            match latency {
                Some(ms) => self
                    .probe
                    .set_text(detail(text.latency, &format!("{ms} ms"))),
                None => self.probe.set_text(text.latency),
            }
            self.last_latency = latency;
        }
    }

    pub fn next(&mut self) -> Option<(u64, u64)> {
        for event in TrayIconEvent::receiver().try_iter() {
            if let TrayIconEvent::Click {
                id,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && id == self.icon.id()
            {
                return Some((50, 0));
            }
        }
        let state = self.last?;
        for event in MenuEvent::receiver().try_iter() {
            // Native check items toggle immediately. Undo that provisional value
            // until the application confirms the action, including on failure.
            let op = match event.id().as_ref() {
                "show" => 50,
                "hide" => 51,
                "quit" => 52,
                "copy" => 53,
                "all" => 54,
                "subs" => 55,
                "traffic" => 56,
                "run" if self.run.is_enabled() => 4,
                "probe" if state.can_probe => 5,
                "system" if state.system || state.live => {
                    self.system.set_checked(state.system);
                    16
                }
                _ => {
                    if let Some(i) = self
                        .engine_options
                        .iter()
                        .position(|option| option.id() == event.id())
                        && let Some((selected, _, locked)) = self.engine_state
                    {
                        self.engine_options[i].set_checked(i as u64 == selected.index());
                        if !locked && self.engine_options[i].is_enabled() {
                            return Some((29, i as u64));
                        }
                    }
                    if let Some(i) = self.modes.iter().position(|m| m.id() == event.id()) {
                        self.modes[i].set_checked(state.mode == i as u64);
                        if !state.live && state.mode != i as u64 {
                            return Some((13, i as u64));
                        }
                    }
                    if let Some((i, item)) = self.choices.iter().find(|(_, m)| m.id() == event.id())
                    {
                        item.set_checked(state.selected == *i);
                        if !state.live && state.selected != *i {
                            return Some((3, *i as u64));
                        }
                    }
                    continue;
                }
            };
            return Some((op, 0));
        }
        None
    }
}

#[cfg(target_os = "macos")]
fn mac_image(tray: &TrayIcon, live: bool, menu: bool) -> bool {
    unsafe extern "C" {
        fn mimo_mac_image(
            item: *const std::ffi::c_void,
            rgba: *const u8,
            len: usize,
            menu: bool,
            template: bool,
        ) -> bool;
    }
    let Some(item) = tray.ns_status_item() else {
        return false;
    };
    let template = !live && !menu;
    let rgba = pixels(36, live, template);
    // SAFETY: the retained NSStatusItem and RGBA bytes live through the call
    // on the AppKit thread. The native image copies the pixel buffer.
    unsafe {
        mimo_mac_image(
            std::ptr::from_ref(&*item).cast(),
            rgba.as_ptr(),
            rgba.len(),
            menu,
            template,
        )
    }
}

fn tray_image(live: bool) -> Option<Icon> {
    let size = if cfg!(windows) { 32 } else { 36 };
    Icon::from_rgba(
        pixels(size, live, cfg!(target_os = "macos") && !live),
        size,
        size,
    )
    .ok()
}

// The folded paper plane from desktop/landscape.blood, optically adjusted
// for 16–18 pt. Rasterize only at creation and when the core starts or stops.
fn pixels(size: u32, live: bool, template: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut rgb = [0u32; 3];
            let mut count = 0;
            for sample in 0..16 {
                let f = |i: u32, d: u32| (i as f32 + (d as f32 + 0.5) * 0.25) * 32.0 / size as f32;
                if let Some(color) = mark_at(f(x, sample % 4), f(y, sample / 4), live, template) {
                    count += 1;
                    for (sum, channel) in rgb.iter_mut().zip(color) {
                        *sum += u32::from(channel);
                    }
                }
            }
            out.extend(rgb.map(|v| (v / count.max(1)) as u8));
            out.push(((255 * count + 8) / 16) as u8);
        }
    }
    out
}

fn mark_at(x: f32, y: f32, live: bool, template: bool) -> Option<[u8; 3]> {
    let indigo = [0x21, 0x20, 0x44];
    let dot = (x - 25.8).powi(2) + (y - 25.8).powi(2);
    if live && dot < 6.1 * 6.1 {
        return Some(if dot < 4.45 * 4.45 {
            [0x6f, 0xde, 0xc2]
        } else {
            indigo
        });
    }
    let dx = ((x - 16.0).abs() - 7.0).max(0.0);
    let dy = ((y - 16.0).abs() - 7.0).max(0.0);
    let bg = (!template && dx * dx + dy * dy < 8.6 * 8.6).then_some(indigo);
    let scale = if template { 1.08 } else { 1.35 };
    let x = (x - 16.0) * scale + 16.0;
    let y = (y - 16.0) * scale + 14.0;
    let inside = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        let side = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| {
            (x - ax) * (by - ay) - (y - ay) * (bx - ax)
        };
        let (u, v, w) = (side(a, b), side(b, c), side(c, a));
        u.min(v).min(w) >= 0.0 || u.max(v).max(w) <= 0.0
    };
    let tip = (32.0, 0.0);
    if inside((0.0, 12.0), tip, (11.0, 16.0)) {
        Some([0xe2, 0xdf, 0xff])
    } else if inside((15.0, 18.0), tip, (24.0, 28.0)) {
        Some([0xb9, 0xb0, 0xff])
    } else if !template && inside((11.0, 16.0), tip, (12.0, 26.0)) {
        Some([0x80, 0x77, 0xe9])
    } else if !template && inside((12.0, 26.0), (15.0, 18.0), (19.0, 21.0)) {
        Some([0x69, 0x5d, 0xd1])
    } else {
        bg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_list_keeps_selection_once_and_never_indexes_missing_nodes() {
        assert_eq!(visible(3, 2).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(
            visible(20, 15).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 6, 7, 15]
        );
        assert_eq!(visible(20, 20).count(), 8);
        assert_eq!(visible(0, 0).count(), 0);
    }

    #[test]
    fn a_share_link_is_not_a_menu_title() {
        assert_eq!(
            label(Language::Hant, "vless://example@example.org", 7),
            "節點 8"
        );
        assert_eq!(label(Language::Hant, "A & B", 0), "A && B");
    }

    #[test]
    fn language_only_change_refreshes_tray_without_translating_node_names() {
        let mut session = crate::Session::new();
        session.profile.nodes = crate::subscription::parse(
            "vless://test@127.0.0.1:443?encryption=none#%E8%A6%8F%E5%89%87",
        )
        .unwrap();
        session.latency = Some(42);
        let mut previous = None;
        for (index, title) in [(0, "分流模式"), (1, "分流模式"), (2, "Mode")] {
            session.apply(crate::language::LANGUAGE, index, &[]);
            let model = Model::capture(&session);
            assert_eq!(model.state.lang.menu().mode, title);
            assert_eq!(model.latency, Some(42));
            assert_eq!(model.labels[0].1, "規則");
            assert!(previous != Some(model.state));
            #[cfg(target_os = "macos")]
            {
                let data = serde_json::to_vec(&model).unwrap();
                let decoded: Model = serde_json::from_slice(&data).unwrap();
                assert!(decoded == model);
            }
            previous = Some(model.state);
        }
    }

    #[test]
    fn icon_has_a_transparent_margin_and_live_indicator() {
        let idle = pixels(32, false, false);
        let live = pixels(32, true, false);
        let template = pixels(36, false, true);
        assert_eq!(idle.len(), 32 * 32 * 4);
        assert_eq!(idle[3], 0);
        assert_eq!(&live[4 * (25 * 32 + 25)..][..4], &[0x6f, 0xde, 0xc2, 255]);
        assert!(template.as_chunks::<4>().0.iter().any(|p| p[3] == 255));
        assert!(template.as_chunks::<4>().0.iter().any(|p| p[3] == 0));
    }
}
