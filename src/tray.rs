//! macOS uses the native UI thread. Windows pumps its menu on a dedicated
//! thread so TrackPopupMenu cannot block the core watchdog or Blood IPC.
use crate::subscription::Node;
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu},
};

use crate::language::Language;
const LIMIT: usize = 8;

#[path = "tray_state.rs"]
mod state;
use state::{State, TOGGLE_GROUP};

#[cfg(windows)]
#[path = "tray_dispatch.rs"]
mod dispatch;
#[cfg(windows)]
#[path = "tray_info.rs"]
mod info;
#[cfg(all(test, windows))]
pub(crate) fn assert_chart_snapshot(session: &crate::Session) {
    let tray = info::Info::capture(session);
    let series = tray.traffic.expect("missing tray chart");
    assert!(series.fresh());
    assert_eq!(
        (series.up, series.down),
        (session.traffic.up, session.traffic.down)
    );
    for (i, (&up, &down)) in series.uploads.iter().zip(&series.downloads).enumerate() {
        assert_eq!(up, session.value(2000 + i as u64));
        assert_eq!(down, session.value(2100 + i as u64));
    }
}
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
    show: MenuItem,
    all: MenuItem,
    subs: MenuItem,
    hide: MenuItem,
    quit: MenuItem,
    run: MenuItem,
    system: CheckMenuItem,
    mode: Submenu,
    engine_menu: Submenu,
    engine_options: [CheckMenuItem; 5],
    modes: [CheckMenuItem; 3],
    groups: Vec<(usize, CheckMenuItem)>,
    nodes: Submenu,
    choices: Vec<(usize, CheckMenuItem)>,
    probe: MenuItem,
    traffic: MenuItem,
    last_rates: Option<(String, String)>,
    last_latency: Option<u64>,
    address: MenuItem,
    last: Option<State>,
}

// The Windows painter already draws the plane. Attaching a second bitmap
// via MIIM_BITMAP makes USER32 use its 16px height instead of WM_MEASUREITEM,
// clipping the title, plane and status. Keep the command a text item.
fn open_item(title: &str) -> MenuItem {
    MenuItem::with_id("show", title, true, None)
}

pub fn create_native() -> Option<NativeTray> {
    let lang = Language::load();
    let text = lang.menu();
    let show = open_item(text.open);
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
    let popup = tray_icon::menu::ContextMenu::hpopupmenu(&menu);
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
        modes,
        groups: vec![],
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

impl State {
    fn engine_enabled(self) -> bool {
        self.idle() && !self.system
    }

    // Put the reason in the native label too, for accessibility and high contrast.
    fn busy_reason(self) -> &'static str {
        match self.phase {
            state::Phase::Checking | state::Phase::Switching => self.status(),
            _ => self
                .lang
                .pick("處理中，請稍候", "处理中，请稍候", "Working…"),
        }
    }

    fn engine_detail(self) -> &'static str {
        if !cfg!(windows) || self.engine_enabled() {
            self.lang.core(self.engine)
        } else if !self.idle() {
            self.busy_reason()
        } else {
            self.lang
                .pick("先關閉系統代理", "先关闭系统代理", "Turn off system proxy")
        }
    }

    fn mode_detail(self, name: &'static str) -> &'static str {
        if !cfg!(windows) || self.modes_enabled() {
            name
        } else if !self.idle() {
            self.busy_reason()
        } else {
            self.lang
                .pick("先加入節點", "先添加节点", "Add a node first")
        }
    }
}

fn visible(count: usize, selected: usize) -> impl Iterator<Item = usize> {
    (0..count.min(LIMIT)).chain((selected >= LIMIT && selected < count).then_some(selected))
}

fn label(lang: Language, name: &str, index: usize) -> String {
    #[cfg(windows)]
    let name = name
        .chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        .collect::<String>();
    let text = name.trim();
    if text.is_empty()
        || text.contains("://")
        || text.contains('@')
        || (cfg!(windows) && text.contains('?'))
    {
        return format!("{} {}", lang.menu().node, index + 1);
    }
    // Strip control characters and escape native menu mnemonic markers.
    crate::abbreviate(text, if cfg!(windows) { 56 } else { 28 }).replace('&', "&&")
}

// A bounded projection for the native menu. Do not copy credentials, links,
// the node list or the session into the menu thread.
#[derive(PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
pub struct Model {
    #[cfg(windows)]
    info: info::Info,
    state: State,
    labels: Vec<(usize, String)>,
    groups: Vec<String>,
    rates: Option<(String, String)>,
    latency: Option<u64>,
}
impl Model {
    pub fn capture(s: &crate::Session) -> Self {
        let p = &s.profile;
        let nodes: &[Node] = &p.nodes;
        let selected = p.selected;
        let state = State::capture(s);
        let live = state.live;
        let labels: Vec<_> = visible(nodes.len(), selected)
            .map(|i| {
                let node = &nodes[i];
                let name = if cfg!(windows) && node.name.trim().eq_ignore_ascii_case(&node.host) {
                    ""
                } else {
                    &node.name
                };
                (i, label(s.language, name, i))
            })
            .collect();
        #[cfg(windows)]
        let metered = s.meter.is_some() && live && s.traffic.sampled.is_some();
        #[cfg(not(windows))]
        let metered = s.meter.is_some() && live;
        Self {
            state,
            labels,
            groups: state.group_labels(p),
            #[cfg(windows)]
            info: info::Info::capture(s),
            rates: metered.then(|| {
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
            self.last = None;
            self.last_rates = None;
            self.last_latency = None;
        }
        #[cfg(windows)]
        if self.hide.is_enabled() != model.info.ui_open {
            self.hide.set_enabled(model.info.ui_open);
        }
        self.sync(&model);
        self.activity(
            model.rates.as_ref().map(|(a, b)| (a.as_str(), b.as_str())),
            model.latency,
        );
        #[cfg(windows)]
        info::CURRENT.set(model.info);
    }
    pub fn sync(&mut self, model: &Model) {
        let state = model.state;
        let State {
            lang,
            live,
            mode,
            selected,
            port,
            can_probe,
            ..
        } = state;
        let current = model.labels.iter().find(|(index, _)| *index == selected);
        let old = self.last;
        if old == Some(state) {
            return;
        }
        let live_change = old.is_none_or(|s| s.live != live);
        // Rebuild the bounded choices on a source revision, or when the
        // selected extra slot beyond the first eight enters/leaves the menu.
        let names_change = old.is_none_or(|s| {
            s.revision != state.revision
                || (s.selected != selected && (s.selected >= LIMIT || selected >= LIMIT))
        });
        let phase_change = old.is_none_or(|s| s.phase != state.phase);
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
        if live_change || phase_change || old.is_none_or(|s| (s.mode, s.port) != (mode, port)) {
            let status = state.status();
            let _ = self.icon.set_tooltip(Some(format!(
                "MimoTrip  ·  {status}  ·  {mode_name}  ·  {port}"
            )));
        }
        if live_change || phase_change {
            #[cfg(windows)]
            paint::RUNNING.set(live);
            self.show.set_text(detail(text.open, state.status()));
        }
        let (run, enabled, _) = state.run();
        self.run.set_text(run);
        self.run.set_enabled(enabled);
        self.system.set_enabled(state.system_enabled());
        self.system.set_checked(state.system);
        if old.is_none_or(|s| s.engine_detail() != state.engine_detail()) {
            self.engine_menu
                .set_text(detail(text.core, state.engine_detail()));
        }
        self.engine_menu.set_enabled(state.engine_enabled());
        if old.is_none_or(|s| s.engine != state.engine || s.available != state.available) {
            for (i, option) in self.engine_options.iter().enumerate() {
                option.set_checked(i as u64 == state.engine.index());
                option.set_enabled(i == 0 || state.available & (1 << (i - 1)) != 0);
            }
        }
        self.mode.set_enabled(state.modes_enabled());
        self.mode
            .set_text(detail(text.mode, state.mode_detail(mode_name)));
        for (i, m) in self.modes.iter().enumerate() {
            m.set_checked(mode == i as u64);
            m.set_enabled(state.modes_enabled());
        }
        if old.is_none_or(|s| s.groups.revision != state.groups.revision || s.mode != mode) {
            // Keep the three native mode commands. Replacing the section
            // invalidates native IDs from a previous ordering or profile.
            self.groups.clear();
            for _ in self.modes.len()..self.mode.items().len() {
                self.mode.remove_at(self.modes.len());
            }
            if !model.groups.is_empty() {
                let _ = self.mode.append(&PredefinedMenuItem::separator());
                let _ = self
                    .mode
                    .append(&MenuItem::new(state.group_heading(), false, None));
                for (i, name) in model.groups.iter().enumerate() {
                    let item = CheckMenuItem::new(
                        name,
                        state.modes_enabled(),
                        state.groups.checked(i),
                        None,
                    );
                    if self.mode.append(&item).is_ok() {
                        self.groups.push((i, item));
                    }
                }
            }
        }
        for (i, item) in &self.groups {
            item.set_checked(state.groups.checked(*i));
            item.set_enabled(state.modes_enabled());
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
                    let item = CheckMenuItem::new(name, state.idle(), i == selected, None);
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
        if phase_change {
            for (_, item) in &self.choices {
                item.set_enabled(state.idle());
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

    #[cfg(target_os = "macos")]
    pub(crate) fn accepts(&self, latest: &Model, op: u64) -> bool {
        self.last
            .is_some_and(|shown| latest.state.accepts(shown, op))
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
        MenuEvent::receiver()
            .try_iter()
            .find_map(|event| self.command(event.id()))
    }

    fn command(&self, id: &MenuId) -> Option<(u64, u64)> {
        let state = self.last?;
        // Native check items toggle immediately. Undo that provisional value
        // until the application confirms the action, including on failure.
        let op = match id.as_ref() {
            "show" => 50,
            "hide" => 51,
            "quit" => 52,
            "copy" => 53,
            "all" => 54,
            "subs" => 55,
            "traffic" => 56,
            "run" if self.run.is_enabled() => state.run().2,
            "probe" if state.can_probe => 5,
            "system" if self.system.is_enabled() && (state.system || state.live) => {
                self.system.set_checked(state.system);
                16
            }
            _ => {
                if let Some(i) = self
                    .engine_options
                    .iter()
                    .position(|option| option.id() == id)
                {
                    self.engine_options[i].set_checked(i as u64 == state.engine.index());
                    if state.engine_enabled() && self.engine_options[i].is_enabled() {
                        return Some((29, i as u64));
                    }
                }
                if let Some(i) = self.modes.iter().position(|m| m.id() == id) {
                    self.modes[i].set_checked(state.mode == i as u64);
                    if state.modes_enabled() && state.mode != i as u64 {
                        return Some((13, i as u64));
                    }
                }
                if let Some((i, item)) = self.groups.iter().find(|(_, m)| m.id() == id) {
                    item.set_checked(state.groups.checked(*i));
                    if state.mode == 1 && state.modes_enabled() {
                        return Some((TOGGLE_GROUP, *i as u64));
                    }
                }
                if let Some((i, item)) = self.choices.iter().find(|(_, m)| m.id() == id) {
                    item.set_checked(state.selected == *i);
                    if state.idle() && state.selected != *i {
                        return Some((3, *i as u64));
                    }
                }
                return None;
            }
        };
        Some((op, 0))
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

    #[cfg(windows)]
    #[test]
    fn restricted_submenus_explain_their_own_lock_and_recover() {
        for (lang, system, missing) in [
            (Language::Hant, "先關閉系統代理", "先加入節點"),
            (Language::Hans, "先关闭系统代理", "先添加节点"),
            (Language::En, "Turn off system proxy", "Add a node first"),
        ] {
            let mut s = State {
                lang,
                live: true,
                system: true,
                mode: 2,
                engine: mimo_engine::Selection(Some(mimo_engine::Engine::Xray)),
                ..State::default()
            };
            let direct = lang.menu().modes[2];
            assert!(!s.engine_enabled() && !s.modes_enabled());
            assert_eq!(s.engine_detail(), system);
            assert_eq!(s.mode_detail(direct), missing);
            s.has_node = true;
            assert!(s.modes_enabled() && !s.engine_enabled());
            assert_eq!(s.mode_detail(direct), direct);
            for phase in [
                state::Phase::Busy,
                state::Phase::Checking,
                state::Phase::Switching,
            ] {
                s.phase = phase;
                assert!(!s.engine_enabled() && !s.modes_enabled());
                assert_ne!(s.engine_detail(), system);
                assert_eq!(s.mode_detail(direct), s.engine_detail());
            }
            s.phase = state::Phase::Idle;
            assert_eq!(s.engine_detail(), system);
            s.system = false;
            assert!(s.engine_enabled());
            assert_eq!(s.engine_detail(), lang.core(s.engine));
        }
    }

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
        #[cfg(windows)]
        for name in [
            "https:\t//example.org",
            "service?token=private",
            "\u{202e}\t",
        ] {
            assert_eq!(label(Language::En, name, 0), "Node 1");
        }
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
