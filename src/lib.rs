//! The Blood UI owns interaction and layout. Rust owns the secrets, workers and Xray process.
//! The UI requests a single credential URI only on explicit plain sharing.
use mimo_engine::{Engine, Selection, routing, subscription};
mod activity;
mod app_update;
mod components;
mod config_share;
mod dashboard;
mod dashboard_feed;
mod desktop_tun;
mod har;
mod import;
mod inspect;
mod lan_share;
mod language;
mod lease;
pub mod lite;
#[cfg(test)]
mod loopback;
#[cfg(target_os = "macos")]
pub mod macos_tray;
mod memory;
mod messages;
mod node_editor;
mod policy;
mod profile_card;
mod quick_rules;
mod runtime;
mod service_status;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod stability;
#[cfg(windows)]
mod system_proxy;
#[cfg(unix)]
#[path = "desktop_proxy.rs"]
mod system_proxy;
mod traffic;
mod transfer_scan;
#[cfg_attr(target_os = "linux", path = "tray_linux.rs")]
mod tray;
#[cfg(windows)]
mod tray_windows;
#[cfg(any(windows, target_os = "macos"))]
mod ui_pipe;
mod update_task;
mod vault;
#[cfg(windows)]
mod window_corners;
#[cfg(windows)]
pub mod windows_tray;

use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Instant,
};
use subscription::Node;
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize, Clone)]
struct Group {
    #[serde(default)]
    usage: import::Usage,
    nodes: Vec<Node>,
    selected: usize,
    url: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Profile {
    #[serde(default)]
    engine: Selection,
    #[serde(default)]
    usage: import::Usage,
    #[serde(default)]
    history: Vec<Group>,
    #[serde(default)]
    mode: u64,
    #[serde(default)]
    rules: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lists: Vec<quick_rules::List>,
    #[serde(default = "default_metered")]
    metered: bool,
    nodes: Vec<Node>,
    selected: usize,
    url: Option<String>,
    port: u16,
}
fn default_metered() -> bool {
    true
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            engine: Selection::default(),
            usage: import::Usage::default(),
            nodes: vec![],
            history: vec![],
            mode: 0,
            rules: String::new(),
            lists: Vec::new(),
            metered: default_metered(),
            selected: 0,
            url: None,
            port: 10818,
        }
    }
}

impl Profile {
    fn activate(&mut self, mut group: Group) -> Group {
        std::mem::swap(&mut self.usage, &mut group.usage);
        std::mem::swap(&mut self.nodes, &mut group.nodes);
        std::mem::swap(&mut self.selected, &mut group.selected);
        std::mem::swap(&mut self.url, &mut group.url);
        group
    }

    fn install(
        &mut self,
        nodes: Vec<Node>,
        url: Option<String>,
        usage: import::Usage,
    ) -> Result<(), String> {
        let same = url.is_some() && self.url == url;
        let existing = self
            .history
            .iter()
            .position(|g| url.is_some() && g.url == url);
        if !same && existing.is_none() && self.history.len() >= 15 {
            return Err("最多保留 16 組來源，請先移除一組".into());
        }
        let old = existing.map(|i| self.history.remove(i));
        let preferred = match &old {
            Some(group) => group.nodes.get(group.selected),
            None => self.nodes.get(self.selected),
        };
        let selected = preferred
            .and_then(|prev| nodes.iter().position(|n| n.outbound == prev.outbound))
            .unwrap_or(0);
        let last = self.activate(Group {
            usage,
            nodes,
            selected,
            url,
        });
        if !same && (!last.nodes.is_empty() || last.url.is_some()) {
            self.history.insert(0, last);
        }
        Ok(())
    }
    fn plan(
        &self,
        selection: Selection,
        available: u8,
        stats: bool,
        tun: bool,
        pending_rules: Option<&str>,
    ) -> Result<mimo_engine::Plan, String> {
        let available = if tun {
            let capable = Engine::SingBox.mask() | Engine::Mihomo.mask();
            if stats || selection.0.is_some_and(|e| e.mask() & capable == 0) {
                return Err("TUN 需要 sing-box 或 mihomo，請關閉目的地觀察".into());
            }
            if available & capable == 0 {
                return Err("請先安裝 sing-box 或 mihomo".into());
            }
            available & capable
        } else {
            available
        };
        // Compile an uncommitted edit against the current node without copying
        // the subscription, history or credentials into a second profile.
        let effective;
        let (mode, rules) = if let Some(rules) = pending_rules {
            (1, rules)
        } else {
            effective = self.effective_rules()?;
            (self.mode, effective.as_str())
        };
        let request = mimo_engine::Request {
            node: self.nodes.get(self.selected),
            mode,
            rules,
            inbound: mimo_engine::Inbound::Mixed(self.port),
            selection,
            available,
            xray_stats: stats,
        };
        let mut plan = policy::plan(&request, tun)?;
        if tun {
            desktop_tun::configure(&mut plan)?;
        }
        Ok(plan)
    }
}

fn installed() -> u8 {
    mimo_engine::ALL
        .into_iter()
        .filter(|&e| runtime::find_engine(e).is_some())
        .fold(0, |a, e| a | e.mask())
}
struct Launch {
    plan: mimo_engine::Plan,
    path: std::path::PathBuf,
    port: u16,
    metered: bool,
    observing: bool,
    selection: Selection,
}
enum StartReason {
    Normal,
    Groups(quick_rules::Change),
    Rollback(&'static str),
}
impl Launch {
    fn start(mut self, reason: StartReason) -> Result<Done, String> {
        let config = &mut self.plan.config;
        // Optional counters must never block startup or change the chosen engine.
        // configure() only mutates the config after its fallible checks succeed.
        let metrics = if self.metered && self.plan.engine == Engine::Xray {
            traffic::configure(config).ok()
        } else {
            None
        };
        if self.observing {
            runtime::observe(config)
        }
        let core = runtime::start_engine(self.plan.engine, &self.path, config, self.port)?;
        Ok(Done::Started(
            core,
            metrics,
            self.plan.engine,
            self.selection,
            reason,
        ))
    }
}
enum Done {
    Installed(&'static str),
    Health(u64),
    Imported(Vec<Node>, Option<String>, import::Usage),
    Restored(Profile),
    Saved,
    Started(runtime::Core, Option<u16>, Engine, Selection, StartReason),
    Latency(u64),
}
// One process sample feeds the labels, total and progress indicator. Do not
// add private commit or system-wide usage to the process working sets.
#[derive(Clone, Copy)]
struct MemorySample {
    at: Instant,
    pids: [Option<u32>; 4],
    app: Option<u64>,
    worker: Option<u64>,
    owner: Option<u64>,
    core: Option<u64>,
    helper: Option<u64>,
    total: Option<u64>,
}

struct Session {
    dashboard: dashboard::Dashboard,
    update: update_task::Update,
    transfer: config_share::Transfer,
    language: language::Language,
    memory_sample: std::cell::Cell<Option<MemorySample>>,
    // Routing changes and HTTPS debugging always require an explicit foreground action.
    tun: bool,
    debug: inspect::Inspector,
    #[cfg(any(windows, target_os = "macos"))]
    ui_pid: Option<u32>,
    instance: Option<std::fs::File>,
    blocked: bool,
    observing: bool,
    destinations: Vec<(String, u64)>,
    requests: Vec<har::Entry>,
    found: Vec<usize>,
    tray: Option<tray::Tray>,
    meter: Option<traffic::Meter>,
    traffic: traffic::Snapshot,
    system: Option<lease::Lease>,
    log: std::collections::VecDeque<activity::Event>,
    matches: Vec<usize>,
    profile: Profile,
    list_draft: Vec<String>,
    qr_preview: quick_rules::QrPreview,
    editor: Option<node_editor::Editor>,
    core: Option<(runtime::Core, Instant)>,
    pending: Option<Receiver<Result<Done, String>>>,
    latency: Option<u64>,
    status: String,
    error: bool,
    unlocked: bool,
    exists: bool,
    available: u8,
    active_engine: Option<Engine>,
    revision: u64,
    changed: bool,
}

impl Session {
    fn new() -> Self {
        Self {
            dashboard: Default::default(),
            update: Default::default(),
            transfer: Default::default(),
            language: language::Language::load(),
            memory_sample: std::cell::Cell::new(None),
            tun: false,
            debug: Default::default(),
            #[cfg(any(windows, target_os = "macos"))]
            ui_pid: None,
            instance: None,
            blocked: false,
            profile: Profile::default(),
            list_draft: Vec::new(),
            qr_preview: Default::default(),
            editor: None,
            observing: false,
            destinations: Vec::new(),
            requests: Vec::new(),
            found: Vec::new(),
            tray: None,
            meter: None,
            traffic: Default::default(),
            system: None,
            log: std::collections::VecDeque::from([activity::Event::new("MimoTrip 已啟動", false)]),
            matches: vec![],
            core: None,
            pending: None,
            latency: None,
            status: String::new(),
            error: false,
            unlocked: false,
            exists: vault::exists(),
            available: installed(),
            active_engine: None,
            revision: 0,
            changed: false,
        }
    }
    fn notice(&mut self, text: &str, error: bool) {
        if !text.is_empty() && !text.ends_with('…') {
            if self.log.len() >= activity::LIMIT {
                self.log.pop_back();
            }
            self.log.push_front(activity::Event::new(text, error));
        }
        self.status = text.to_string();
        self.error = error;
    }
    fn work(&mut self, label: &str, f: impl FnOnce() -> Result<Done, String> + Send + 'static) {
        let (tx, rx) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("mimo-worker".into())
            .spawn(move || {
                let _ = tx.send(f());
            }) {
            Ok(_) => {
                self.pending = Some(rx);
                self.notice(label, false);
            }
            Err(_) => self.notice("背景工作無法啟動", true),
        }
    }
    fn complete(&mut self, result: Result<Done, String>) {
        self.pending = None;
        match result {
            Err(msg) => self.notice(&msg, true),
            Ok(Done::Installed(name)) => {
                self.available = installed();
                self.notice(&format!("{name} 已安裝並通過 SHA-256 校驗"), false);
            }
            Ok(Done::Saved) => {
                self.unlocked = true;
                self.exists = true;
                self.changed = false;
                self.notice("已加密儲存到這台裝置", false);
            }
            Ok(Done::Restored(p)) => {
                self.editor = None;
                self.clear_list_draft();
                self.profile = p;
                self.filter("");
                self.unlocked = true;
                self.changed = false;
                self.latency = None;
                self.revision += 1;
                self.notice("已解鎖本機節點", false);
            }
            Ok(Done::Imported(nodes, url, usage)) => {
                if let Err(e) = self.profile.install(nodes, url, usage) {
                    self.notice(&e, true);
                    return;
                }
                self.editor = None;
                self.filter("");
                self.latency = None;
                self.changed = true;
                self.revision += 1;
                self.notice(
                    &format!("已匯入 {} 個節點", self.profile.nodes.len()),
                    false,
                );
            }
            Ok(Done::Started(c, metrics, engine, selection, reason)) => {
                self.active_engine = Some(engine);
                self.changed |= self.profile.engine != selection;
                self.profile.engine = selection;
                self.meter = metrics.and_then(traffic::Meter::start);
                if self.profile.metered && engine == Engine::Xray && self.meter.is_none() {
                    self.notice("無法啟動流量統計，代理仍可使用", true);
                }
                self.core = Some((c, Instant::now()));
                let (status, error) = match reason {
                    StartReason::Normal => ("本機代理已啟動".to_owned(), false),
                    StartReason::Groups(change) => {
                        let message = change.commit(self);
                        (format!("本機代理已重新啟動。{message}"), false)
                    }
                    StartReason::Rollback(message) => (message.to_owned(), true),
                };
                self.notice(&format!("{status} · {}", engine.label()), error);
            }
            Ok(Done::Health(ms)) => {
                self.notice(&format!("HTTPS 測試成功，經本機代理往返 {ms} ms"), false)
            }
            Ok(Done::Latency(ms)) => {
                self.latency = Some(ms);
                self.notice(&format!("TCP 連線耗時 {ms} ms"), false);
            }
        }
    }
    fn filter(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            // A full unfiltered index is always in source order. Reuse
            // it across navigation, including edits that keep the size.
            if self.matches.len() != self.profile.nodes.len() {
                self.matches = (0..self.profile.nodes.len()).collect();
            }
            return;
        }
        self.matches = self
            .profile
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.name.to_lowercase().contains(&query)
                    || n.host.to_lowercase().contains(&query)
                    || n.protocol.contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
    }
    fn search_requests(&mut self, filter: &str) {
        let query = filter.trim().to_ascii_lowercase();
        self.found = self
            .requests
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                query.is_empty()
                    || e.host.contains(&query)
                    || e.status.to_string().contains(&query)
                    || e.method.to_ascii_lowercase().contains(&query)
            })
            .map(|(i, _)| i)
            .collect();
    }
    fn restore(&mut self) -> Result<(), String> {
        if let Some(s) = &mut self.system {
            s.restore()?;
        }
        self.system = None;
        Ok(())
    }
    fn poll(&mut self) {
        self.dashboard.poll();
        self.update.poll();
        self.transfer.poll();
        self.debug.poll();
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(v) => self.complete(v),
                Err(TryRecvError::Disconnected) => self.complete(Err("工作已中斷".into())),
                Err(TryRecvError::Empty) => {}
            }
        }
        self.traffic = self
            .meter
            .as_ref()
            .map(traffic::Meter::snapshot)
            .unwrap_or_default();
        if self.observing {
            self.destinations = self
                .core
                .as_ref()
                .map(|(c, _)| c.destinations())
                .unwrap_or_default();
        }
        let lost_lease = self.system.as_mut().is_some_and(lease::Lease::exited);
        if lost_lease {
            self.system = None;
        }
        if self.core.as_mut().is_some_and(|(c, _)| !c.running()) {
            self.dashboard.reset();
            self.core = None;
            self.destinations.clear();
            self.meter = None;
            self.traffic = Default::default();
            if let Err(e) = self.restore() {
                self.notice(&e, true);
            } else {
                self.notice("核心已停止，請檢查節點設定後重試", true);
            }
        }
        if lost_lease {
            self.notice(
                "系統代理輔助程式已中止，請手動檢查並還原系統代理設定。",
                true,
            );
        }
    }

    fn desktop_plan(
        &self,
        selection: Selection,
        pending_rules: Option<&str>,
    ) -> Result<mimo_engine::Plan, String> {
        // Only explicit destination observation requires Xray. Passive
        // metering follows the resolved core without changing its priority.
        self.profile.plan(
            selection,
            self.available,
            self.observing,
            self.tun,
            pending_rules,
        )
    }
    fn launch(&self, selection: Selection, pending_rules: Option<&str>) -> Result<Launch, String> {
        let plan = self.desktop_plan(selection, pending_rules)?;
        let path = runtime::find_engine(plan.engine).ok_or("找不到指定核心，請重新檢查")?;
        Ok(Launch {
            path,
            plan,
            port: self.profile.port,
            selection,
            metered: self.profile.metered,
            observing: self.observing,
        })
    }
    fn restart(&mut self, new: Launch, change: Option<quick_rules::Change>) -> Result<(), String> {
        if self.system.is_some() {
            return Err("請先還原系統代理，再重新啟動本機代理。".into());
        }
        if self.core.as_mut().is_none_or(|(core, _)| !core.running()) {
            self.poll();
            return Err("本機代理已停止，請重新套用設定。".into());
        }
        // Resolve the rollback plan against the actual running engine, even
        // if applying the new routing mode changes the automatic choice.
        let active = self
            .active_engine
            .ok_or("無法確認目前核心，請先停止本機代理。")?;
        let mut old = self.launch(Selection(Some(active)), None)?;
        old.selection = self.profile.engine;
        let (label, reason, restored, failed) = if let Some(change) = change {
            (
                "正在套用群組並重新啟動本機代理…",
                StartReason::Groups(change),
                "群組未套用，已還原先前的代理設定",
                "群組未套用，還原失敗，請重新啟動本機代理。",
            )
        } else {
            (
                "正在切換核心，現有連線會中斷…",
                StartReason::Normal,
                "切換失敗，已還原",
                "切換及還原失敗，代理已停止",
            )
        };
        // Hand off the live core only after the worker has been created. Its
        // Drop reaps the process before the replacement binds the same port.
        let (handoff, live) = mpsc::sync_channel(1);
        self.work(label, move || {
            drop(live.recv().map_err(|_| "工作已中斷")?);
            new.start(reason).or_else(|_| {
                old.start(StartReason::Rollback(restored))
                    .map_err(|_| failed.to_owned())
            })
        });
        if self.pending.is_some() {
            self.destinations.clear();
            self.meter = None;
            self.traffic = Default::default();
            self.dashboard.reset();
            let _ = handoff.send(self.core.take());
        }
        Ok(())
    }
    fn choose(&mut self, next: Selection) -> Result<(), String> {
        if self.tun && matches!(next.0, Some(Engine::Xray | Engine::RustLite)) {
            return Err("TUN 支援 sing-box 和 mihomo。請先關閉 TUN 再使用此核心".into());
        }
        self.available = installed();
        if let Some(e) = next.0
            && self.available & e.mask() == 0
        {
            return Err(format!("請在「下載元件」安裝 {}", e.label()));
        }
        let changed = self.profile.engine != next;
        if self.profile.nodes.is_empty() && self.profile.mode != 2 {
            if next.0.is_some_and(|e| e != Engine::Xray) && self.observing {
                return Err("請先關閉目的地觀察".into());
            }
        } else {
            let new = self.launch(next, None)?;
            if self.core.is_some() && Some(new.plan.engine) != self.active_engine {
                return self.restart(new, None);
            }
        }
        self.profile.engine = next;
        self.changed |= changed;
        self.notice(&format!("核心偏好 · {}", next.label()), false);
        Ok(())
    }
    fn act(&mut self, op: u64, idx: usize, input: &str) -> Result<(), String> {
        if (75000..=75009).contains(&op) {
            return self.dashboard_action(op, idx, input);
        }
        if op == update_task::UPDATE {
            self.update.act(idx);
            return Ok(());
        }
        if (70000..=70011).contains(&op) {
            let result = self.transfer_action(op, idx, input);
            // The transfer sheet owns its errors. Never add a password or
            // information about imported items to persistent activity.
            self.transfer.set_error(result.err());
            return Ok(());
        }
        if matches!(op, 96 | 99) {
            self.transfer = Default::default();
        }
        if op == language::LANGUAGE {
            if let Some(lang) = language::Language::from_index(idx) {
                self.language = lang;
                // Tests and headless rendering never own the user instance lock.
                if self.instance.is_some() {
                    lang.save()?;
                }
            }
            return Ok(());
        }
        if op == 90 {
            if !std::env::args_os().any(|arg| arg == "--headless-render") {
                match vault::instance() {
                    Ok(f) => self.instance = Some(f),
                    Err(e) => {
                        self.blocked = true;
                        return Err(e);
                    }
                }
                self.tray = tray::create();
            }
            return Ok(());
        }
        if op == 0 {
            self.poll();
            return Ok(());
        }
        if op == 99 {
            // Closing the receiver also drops any late-arriving Core.
            self.clear_list_draft();
            self.tray = None;
            self.debug = Default::default();
            self.tun = false;
            self.pending = None;
            self.editor = None;
            self.system = None;
            self.dashboard.reset();
            self.core = None;
            self.destinations.clear();
            self.meter = None;
            self.traffic = Default::default();
            self.instance = None;
            return Ok(());
        }
        if op == 96 {
            self.clear_list_draft();
            self.editor = None;
            if idx == 9 {
                self.search_requests("");
            }
            self.filter("");
            if self.pending.is_none() {
                self.notice("", false);
            }
            return Ok(());
        }
        if op == 21 {
            self.log.clear();
            if self.pending.is_none() {
                self.notice("", false);
            }
            return Ok(());
        }
        if op == 25 {
            self.search_requests(input);
            return Ok(());
        }
        if (31..=36).contains(&op) {
            if op == 31 && self.tun {
                return Err("請先關閉 TUN，再啟動獨立的 HTTPS 偵錯服務".into());
            }
            let status = self.debug.action(op, idx, input)?;
            self.notice(status, false);
            return Ok(());
        }
        if op == 20 {
            self.filter(input);
            return Ok(());
        }
        if op == 40 {
            self.editor = None;
            if self.pending.is_none() {
                self.notice("", false);
            }
            return Ok(());
        }
        if matches!(op, 37..=39 | 41 | 42 | 44..=49 | 57..=61) && self.pending.is_some() {
            return Err("請等待目前的工作完成再試".into());
        }
        if self.pending.is_some() && !(op == 4 && self.core.is_some()) {
            return Ok(());
        }
        if self.core.is_some()
            && matches!(op, 1..=3 | 7..=10 | 13..=15 | 17 | 18 | 22 | 23 | 27 | 28 | 30 | 37..=39 | 41 | 42 | 44..=49 | 57)
        {
            return Err("請先停止本機代理再變更設定".into());
        }
        match op {
            43 => {
                if self.core.is_some() || self.debug.running() {
                    return Err("請先停止代理和 HTTPS 偵錯再安裝元件。".into());
                }
                if idx >= 6 {
                    return Err("未知元件".into());
                }
                self.work("正在下載並核對元件…", move || {
                    components::install(idx).map(Done::Installed)
                });
            }
            37..=39 | 42 => self.edit_node(op, idx, input)?,
            44 | 45 => self.create_node(op, idx, input)?,
            46..=49 | 57..=61 => self.list_action(op, idx, input)?,
            30 => {
                if !self.tun {
                    if self.system.is_some() || self.debug.running() {
                        return Err("請先停止系統代理及 HTTPS 偵錯".into());
                    }
                    if self.observing
                        || matches!(self.profile.engine.0, Some(Engine::Xray | Engine::RustLite))
                    {
                        return Err("請選自動、sing-box 或 mihomo，並關閉目的地觀察".into());
                    }
                    desktop_tun::preflight()?;
                }
                self.tun = !self.tun;
                self.notice(
                    if self.tun {
                        "已選擇 TUN，啟動代理時生效"
                    } else {
                        "已選擇本機代理"
                    },
                    false,
                );
            }
            27 if self.tun => return Err("目的地觀察不適用於 TUN".into()),
            1 | 2 => {
                let raw = if op == 2 {
                    self.profile.url.clone().ok_or("尚無可更新的訂閱")?
                } else {
                    input.to_string()
                };
                self.work("正在讀取訂閱…", move || {
                    let (nodes, url, usage) = import::read_source(&raw)?;
                    Ok(Done::Imported(nodes, url, usage))
                });
            }
            3 => {
                if idx >= self.profile.nodes.len() {
                    return Err("找不到這個節點".into());
                }
                if self.profile.selected != idx {
                    self.latency = None;
                    self.changed = true;
                }
                self.profile.selected = idx;
                self.notice("已選取節點", false);
            }
            4 => {
                if self.core.is_some() {
                    self.restore()?;
                    self.dashboard.reset();
                    self.core = None;
                    self.destinations.clear();
                    self.meter = None;
                    self.traffic = Default::default();
                    self.pending = None;
                    self.notice("已停止本機代理", false);
                } else {
                    self.available = installed();
                    if self.available == 0 {
                        return Err("請先到「偏好設定 → 下載元件」安裝一個核心。".into());
                    }
                    let launch = self.launch(self.profile.engine, None)?;
                    self.work(
                        &format!("正在啟動 {}…", launch.plan.engine.label()),
                        move || launch.start(StartReason::Normal),
                    );
                }
            }
            5 => {
                let node = self
                    .profile
                    .nodes
                    .get(self.profile.selected)
                    .ok_or("請先選擇節點")?;
                if node.protocol == "hysteria" {
                    return Err("Hysteria2 使用 UDP，無法以 TCP 測量延遲".into());
                }
                let host = node.host.clone();
                let port = node.port;
                self.latency = None;
                self.work("正在測試 TCP 延遲…", move || {
                    import::probe(&host, port).map(Done::Latency)
                });
            }
            6 => {
                if self.profile.nodes.is_empty()
                    && self.profile.url.is_none()
                    && self.profile.history.is_empty()
                    && self.profile.rules.is_empty()
                    && self.profile.lists.is_empty()
                {
                    return Err("請先匯入節點或建立分流規則".into());
                }
                if !self.unlocked && vault::exists() {
                    return Err("請先解鎖已有的本機資料".into());
                }
                let data =
                    Zeroizing::new(serde_json::to_vec(&self.profile).map_err(|_| "無法儲存節點")?);
                let password = Zeroizing::new(input.to_string());
                self.work("正在加密…", move || {
                    vault::save(&password, &data)?;
                    Ok(Done::Saved)
                });
            }
            7 => {
                let password = Zeroizing::new(input.to_string());
                self.work("正在解鎖…", move || {
                    let bytes = Zeroizing::new(vault::load(&password)?);
                    let p: Profile = serde_json::from_slice(&bytes).map_err(|_| "無法讀取節點")?;
                    if p.selected >= p.nodes.len().max(1) || p.port < 1024 {
                        return Err("本機設定不完整".into());
                    }
                    policy::validate(&p.effective_rules()?)?;
                    Ok(Done::Restored(p))
                });
            }
            8 => {
                if !self.unlocked {
                    return Err("請先解鎖".into());
                }
                vault::forget()?;
                self.exists = false;
                self.unlocked = false;
                self.changed = true;
                self.notice("已刪除磁碟上的加密副本", false);
            }
            9 => {
                self.profile.port = input
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p >= 1024)
                    .ok_or("請輸入 1024 至 65535 之間的整數")?;
                self.changed = true;
                self.notice("已套用本機連接埠", false);
            }
            10 => {
                self.clear_list_draft();
                self.editor = None;
                self.profile = Profile::default();
                self.filter("");
                self.latency = None;
                self.changed = false;
                self.unlocked = false;
                self.revision += 1;
                self.notice("已清除本次使用的節點", false);
            }
            11 => {
                self.available = installed();
                self.notice(
                    &format!("已找到 {} 個核心", self.available.count_ones()),
                    self.available == 0,
                );
            }
            29 => self.choose(Selection::at(idx)?)?,
            12 => self.notice("", false),
            13 => {
                if idx > 2 {
                    return Err("未知分流模式".into());
                }
                self.profile.mode = idx as u64;
                self.changed = true;
                self.notice("已切換分流模式", false);
            }
            14 | 41 => {
                let next = if op == 41 {
                    self.profile.merge_manual(input)?
                } else if idx == 1 {
                    quick_rules::insert(&self.profile.rules, input.trim())
                } else {
                    input.trim().to_owned()
                };
                if next.len() > 256 * 1024 {
                    return Err("規則超過 256 KiB".into());
                }
                if idx == 1 && input.trim().is_empty() {
                    return Err("請輸入規則".into());
                }
                policy::validate(&quick_rules::combined(&next, &self.profile.lists)?)?;
                let cleaned = next
                    .trim_start_matches('\u{feff}')
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.starts_with('#'))
                    .collect::<Vec<_>>()
                    .join("\n");
                if op == 41 && cleaned == self.profile.rules {
                    self.notice("沒有新的共用規則，已保留原設定", false);
                    return Ok(());
                }
                let added = cleaned
                    .lines()
                    .count()
                    .saturating_sub(self.profile.rules.lines().count());
                self.profile.rules = cleaned;
                self.profile.mode = 1;
                self.changed = true;
                if op == 41 {
                    self.notice(
                        &format!("已合併 {added} 條共用規則，優先使用原有規則"),
                        false,
                    );
                } else {
                    self.notice("已套用規則分流", false);
                }
            }
            15 => {
                self.profile.rules = quick_rules::split_final(&self.profile.rules).1.to_owned();
                self.changed = true;
                self.notice("已清除手動規則，保留群組和其餘連線設定", false);
            }
            16 => {
                if self.tun {
                    return Err("TUN 與系統代理不能同時開啟".into());
                }
                if self.system.is_some() {
                    self.restore()?;
                    self.notice("已還原系統代理", false);
                } else {
                    if self.core.is_none() {
                        return Err("請先啟動本機代理".into());
                    }
                    self.system = Some(lease::enable(self.profile.port)?);
                    self.notice("已啟用系統代理", false);
                }
            }
            17 | 18 => {
                if op == 17 && idx >= self.profile.history.len() {
                    return Err("找不到來源".into());
                }
                let other = if op == 17 {
                    self.profile.history.remove(idx)
                } else if self.profile.history.is_empty() {
                    Group {
                        usage: import::Usage::default(),
                        nodes: vec![],
                        selected: 0,
                        url: None,
                    }
                } else {
                    self.profile.history.remove(0)
                };
                let previous = self.profile.activate(other);
                self.editor = None;
                if op == 17 {
                    self.profile.history.insert(0, previous);
                }
                self.latency = None;
                self.changed = true;
                self.revision += 1;
                self.filter("");
                self.notice(
                    if op == 17 {
                        "已切換訂閱來源"
                    } else {
                        "已移除目前來源"
                    },
                    false,
                );
            }
            19 => {
                if self.core.is_none() {
                    return Err("請先啟動本機代理".into());
                }
                let port = self.profile.port;
                self.work("正在測試 HTTPS 連線…", move || {
                    check_proxy(port).map(Done::Health)
                })
            }
            27 if !self.observing && self.profile.engine.0.is_some_and(|e| e != Engine::Xray) => {
                return Err("目的地觀察需要選擇自動或 Xray-core".into());
            }
            22 => {
                self.profile.metered = !self.profile.metered;
                self.changed = true;
                self.notice(
                    if self.profile.metered {
                        "使用 Xray-core 時將統計流量"
                    } else {
                        "流量統計已關閉"
                    },
                    false,
                );
            }
            23 | 28 => {
                let mut rules: Vec<_> = self.profile.rules.lines().collect();
                if idx >= rules.len() {
                    return Err("找不到這條規則".into());
                }
                if op == 23 {
                    rules.remove(idx);
                } else if idx > 0 {
                    rules.swap(idx - 1, idx);
                }
                let next = rules.join("\n");
                policy::validate(&quick_rules::combined(&next, &self.profile.lists)?)?;
                self.profile.rules = next;
                self.changed = true;
                self.notice(
                    if op == 23 {
                        "已移除這條規則"
                    } else {
                        "已調整比對順序"
                    },
                    false,
                );
            }
            24 => {
                self.requests = har::parse(input)?;
                self.search_requests("");
                self.notice(&format!("已載入 {} 筆請求摘要", self.requests.len()), false);
            }
            26 => {
                self.requests = Vec::new();
                self.found = Vec::new();
                self.notice("已清除請求摘要", false);
            }
            27 => {
                self.observing = !self.observing;
                self.notice(
                    if self.observing {
                        "下次啟動時將統計目的地主機"
                    } else {
                        "已關閉目的地統計"
                    },
                    false,
                );
            }
            _ => return Err("未知操作".into()),
        }
        Ok(())
    }
    fn value(&self, key: u64) -> u64 {
        if (70000..=70006).contains(&key) {
            return self.transfer.number(key);
        }
        match key {
            75000..=75049 => self.dashboard_number(key),
            update_task::UPDATE => self.update.phase(),
            update_task::PERCENT => self.update.percent(),
            language::LANGUAGE => self.language as u64,
            80 => self.profile.lists.len() as u64,
            81 => quick_rules::fallback(&self.profile.rules) as u64,
            82 => self.list_draft.len() as u64,
            96 => self.qr_preview.kind,
            97 => self.qr_preview.action,
            98 => self.qr_preview.fallback,
            100..=115 => self
                .profile
                .lists
                .get((key - 100) as usize)
                .map_or(0, quick_rules::List::code),
            70..=75 => components::cached((key - 70) as usize).is_some() as u64,
            34 => self.tun as u64,
            35 => {
                (policy::needs_process(&self.profile.rules)
                    || self.profile.lists.iter().any(quick_rules::List::process))
                    as u64
            }
            36 => policy::needs_geo(&self.profile.rules) as u64,
            40..=49 | 6000..=6999 => self.debug.number(key),
            92 => self.blocked as u64,
            91 => clock_ms(),
            0 => self.profile.nodes.len() as u64,
            1 => self.profile.selected as u64,
            2 => self.profile.port.into(),
            3 => self.core.is_some() as u64,
            4 => self.pending.is_some() as u64,
            5 => self.error as u64,
            6 => self.exists as u64,
            7 => self.unlocked as u64,
            8 => self.profile.url.is_some() as u64,
            9 => (self.available != 0) as u64,
            29 => self.profile.engine.index(),
            30..=33 => ((self.available & (1 << (key - 30))) != 0) as u64,
            10 => self.revision,
            11 => self.changed as u64,
            12 => self.profile.mode,
            13 => quick_rules::split_final(&self.profile.rules)
                .0
                .lines()
                .count() as u64,
            14 => self.system.is_some() as u64,
            15 => self.profile.history.len() as u64,
            16 => self.matches.len() as u64,
            17 => self.log.len() as u64,
            18 if std::env::args_os().any(|v| v == "--headless-render") => {
                std::env::var("MIMOTRIP_PREVIEW_PAGE")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .filter(|p| *p <= 11)
                    .unwrap_or(0)
            }
            19 => {
                #[cfg(target_os = "linux")]
                {
                    self.tray.as_ref().is_some_and(|t| t.available()) as u64
                }
                #[cfg(not(target_os = "linux"))]
                {
                    self.tray.is_some() as u64
                }
            }
            20 => self.profile.metered as u64,
            71001 => self.meter.is_some() as u64,
            21 => {
                let sample = self.memory_sample();
                sample
                    .total
                    .map_or(0, |total| sample.app.unwrap_or(0) * 1000 / total.max(1))
            }
            22 => self.observing as u64,
            23 => self.destinations.len() as u64,
            24 => self.requests.len() as u64,
            25 => self.found.len() as u64,
            26 => self
                .found
                .iter()
                .map(|&i| self.requests[i].ms)
                .max()
                .unwrap_or(0),
            27 => self
                .found
                .iter()
                .filter(|&&i| self.requests[i].status >= 400)
                .count() as u64,
            28 => self
                .found
                .iter()
                .fold(0u64, |n, &i| n.saturating_add(self.requests[i].bytes)),
            2200..=2327 => self
                .destinations
                .get(key as usize - 2200)
                .map_or(0, |p| p.1),
            3000..=4023 => self
                .found
                .get(key as usize - 3000)
                .map_or(0, |&i| self.requests[i].ms),
            4100..=5123 => self
                .found
                .get(key as usize - 4100)
                .map_or(0, |&i| self.requests[i].status as u64),
            5200..=5359 => self.traffic.intensity.as_flattened()[key as usize - 5200],
            2000..=2031 => self.traffic.up_history[key as usize - 2000],
            2100..=2131 => self.traffic.down_history[key as usize - 2100],
            1000..=1511 => self
                .matches
                .get((key - 1000) as usize)
                .copied()
                .unwrap_or_default() as u64,
            _ => 0,
        }
    }
    fn memory_sample(&self) -> MemorySample {
        #[cfg(any(windows, target_os = "macos"))]
        let worker = self.ui_pid;
        #[cfg(not(any(windows, target_os = "macos")))]
        let worker = None;
        #[cfg(target_os = "macos")]
        let guard = self.core.as_ref().and_then(|(c, _)| c.guard_pid());
        #[cfg(not(target_os = "macos"))]
        let guard = None;
        let lease = self.system.as_ref().map(|s| s.id());
        let core = self.core.as_ref().map(|(c, _)| c.id());
        let pids = [worker, lease, guard, core];
        if let Some(last) = self.memory_sample.get()
            && last.pids == pids
            && last.at.elapsed() < std::time::Duration::from_millis(250)
        {
            return last;
        }
        let read = |pid: Option<u32>| pid.map_or(Some(0), memory::display_kib);
        let owner = memory::display_kib(std::process::id());
        let ui = read(worker);
        let extras = read(lease).zip(read(guard)).map(|(a, b)| a + b);
        let app = owner.zip(ui).zip(extras).map(|((a, b), c)| a + b + c);
        let engine = read(core);
        let sample = MemorySample {
            at: Instant::now(),
            pids,
            app,
            worker: worker.and(ui),
            owner,
            core: core.and(engine),
            helper: lease.or(guard).and(extras),
            total: app.zip(engine).map(|(a, b)| a + b),
        };
        self.memory_sample.set(Some(sample));
        sample
    }
    fn display(&self, key: u64, idx: usize) -> String {
        let text = self.raw_display(key, idx);
        // Localize only application messages. Node names, hosts, paths, rules,
        // QR links, credentials and imported text pass through unchanged.
        match key {
            0 | 4 | 8 | 9 | 37 | 38 | 40 | 47 | 70 | 82
                if self.language != language::Language::Hant =>
            {
                messages::translate(self.language, &text)
            }
            94 if !text.starts_with("mimotrip://") => messages::translate(self.language, &text),
            _ => text,
        }
    }

    fn raw_display(&self, key: u64, idx: usize) -> String {
        if key == update_task::UPDATE {
            return self.update.label(idx, self.language);
        }
        if (70000..=70012).contains(&key) {
            return self.transfer.display(key, idx, self.language);
        }
        let ram = |reading: Option<u64>| {
            let unit = if cfg!(windows) { "MB" } else { "MiB" };
            reading.map_or_else(
                || "—".into(),
                |v| format!("{:.1} {unit}", v as f64 / 1024.0),
            )
        };
        match key {
            80..=82 | 84 => self
                .profile
                .lists
                .get(idx)
                .map(|g| match key {
                    80 => g.name.clone(),
                    81 => g.content(),
                    84 => abbreviate(&g.name, 16),
                    _ => g.summary(),
                })
                .unwrap_or_default(),
            83 => self.list_draft.join(", "),
            85 => self
                .list_draft
                .get(idx)
                .map(|v| abbreviate(v, 34))
                .unwrap_or_default(),
            86 => self.list_draft.get(idx).cloned().unwrap_or_default(),
            94 | 95 => self.display_group_qr(idx, key == 95),
            96 => self.qr_preview.name.clone(),
            70 => components::description(idx),
            40..=59 => self.debug.display(key, idx),
            60..=64 | 66 => self.editor_field(key, idx),
            65 => self
                .profile
                .effective_rules()
                .and_then(|rules| routing::shared(&rules))
                .ok()
                .filter(|text| text.len() <= 128 * 1024)
                .unwrap_or_default(),
            0 => self.status.clone(),
            37 => {
                if self.core.is_some() {
                    self.active_engine.map_or("啟動中", Engine::label).into()
                } else {
                    self.profile.engine.label().into()
                }
            }
            38 => format!(
                "可用核心 {}/4  ·  {}",
                self.available.count_ones(),
                if self.tun {
                    "TUN  ·  sing-box 或 mihomo"
                } else if self.system.is_some() {
                    "切換前請還原系統代理"
                } else if self.core.is_some() {
                    "切換會中斷現有連線"
                } else if self.observing {
                    "目的地觀察需使用 Xray-core"
                } else {
                    "依節點協定、分流模式和可用核心選擇"
                }
            ),
            1 => ram(self.memory_sample().app),
            2 => ram(self.memory_sample().core),
            88 => ram(self.memory_sample().total),
            89 => ram(self.memory_sample().worker),
            90 => ram(self.memory_sample().owner),
            91 => ram(self.memory_sample().helper),
            3 => self.core.as_ref().map_or_else(
                || "00:00:00".into(),
                |(_, start)| {
                    let n = start.elapsed().as_secs();
                    format!("{:02}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
                },
            ),
            4 => self
                .latency
                .map_or_else(|| "待測試".into(), |s| format!("{s} ms")),
            5 => self.card_source(),
            75000..=75049 => self.dashboard_text(key, idx),
            6 => self
                .profile
                .rules
                .lines()
                .nth(idx)
                .map(|r| abbreviate(r, 68))
                .unwrap_or_default(),
            7 => self
                .profile
                .history
                .get(idx)
                .map(|g| {
                    let title = g
                        .url
                        .as_deref()
                        .and_then(|u| url::Url::parse(u).ok())
                        .and_then(|u| u.host_str().map(str::to_owned))
                        .or_else(|| g.nodes.first().map(|n| n.name.clone()))
                        .unwrap_or_default();
                    let count = g.nodes.len();
                    let unit = self.language.pick(
                        "個節點",
                        "个节点",
                        if count == 1 { "node" } else { "nodes" },
                    );
                    format!("{}   ·   {count} {unit}", abbreviate(&title, 38))
                })
                .unwrap_or_default(),
            8 => self
                .log
                .get(idx)
                .map(|e| e.message.clone())
                .unwrap_or_default(),
            activity::BATCH => self.activity_rows(),
            9 => self.profile.usage.summary(),
            30..=33 => self
                .found
                .get(idx)
                .map(|&i| {
                    let entry = &self.requests[i];
                    match key {
                        30 => abbreviate(&entry.host, 40),
                        31 => entry.method.clone(),
                        32 => size(entry.bytes),
                        _ => draft(&entry.host),
                    }
                })
                .unwrap_or_default(),
            34 | 35 => self
                .destinations
                .get(idx)
                .map(|p| {
                    if key == 34 {
                        abbreviate(&p.0, 44)
                    } else {
                        draft(&p.0)
                    }
                })
                .unwrap_or_default(),
            36 => size(self.value(28)),
            20..=25 => {
                let t = self.traffic;
                let bytes = [t.up_rate, t.down_rate, t.up, t.down, t.peak_up, t.peak_down]
                    [key as usize - 20];
                size(bytes)
            }
            _ => {
                let Some(n) = self.profile.nodes.get(idx) else {
                    return String::new();
                };
                match key {
                    10 => abbreviate(&n.name, if idx == self.profile.selected { 22 } else { 26 }),
                    11 => format!("{}  ·  {}  ·  {}", n.protocol, n.transport, n.security)
                        .to_ascii_uppercase(),
                    12 => n.protocol.to_ascii_uppercase(),
                    13 => abbreviate(&n.host, 30),
                    14 => abbreviate(&n.name, 13),
                    _ => String::new(),
                }
            }
        }
    }
}
fn draft(host: &str) -> String {
    let addr = host.trim_start_matches('[').trim_end_matches(']');
    match addr.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => format!("IP-CIDR,{ip}/32,REJECT"),
        Ok(std::net::IpAddr::V6(ip)) => format!("IP-CIDR6,{ip}/128,REJECT"),
        Err(_) => format!("DOMAIN,{host},REJECT"),
    }
}
fn size(bytes: u64) -> String {
    let unit = ((bytes.max(1).ilog2() / 10) as usize).min(4);
    let n = bytes as f64 / (1u64 << (10 * unit)) as f64;
    let suffix = ["B", "KB", "MB", "GB", "TB"][unit];
    if unit == 0 {
        format!("{bytes} {suffix}")
    } else {
        format!("{n:.1} {suffix}")
    }
}
fn abbreviate(s: &str, limit: usize) -> String {
    let mut it = s.chars().filter(|c| {
        !c.is_control() && !matches!(*c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    });
    let mut out = String::new();
    let mut width = 0;
    for c in &mut it {
        width += if c.is_ascii() { 1 } else { 2 };
        if width > limit {
            out.push('…');
            break;
        }
        out.push(c);
    }
    out
}
fn clock_ms() -> u64 {
    static CLOCK: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    CLOCK.get_or_init(Instant::now).elapsed().as_millis() as u64
}

thread_local!(static APP:RefCell<Session>=RefCell::new(Session::new()));

#[unsafe(no_mangle)]
pub extern "C" fn mimo_number(key: u64) -> u64 {
    #[cfg(windows)]
    if key == 95 {
        return windows_tray::redirect_ui() as u64;
    }
    #[cfg(target_os = "macos")]
    if key == 95 {
        return macos_tray::redirect_ui() as u64;
    }
    #[cfg(any(windows, target_os = "macos"))]
    if ui_pipe::worker() {
        return ui_pipe::number(key);
    }
    if key == 90 {
        return APP.with_borrow_mut(|s| {
            s.tray
                .as_mut()
                .and_then(tray::Tray::next)
                .map_or(0, |(op, idx)| op * 1024 + idx)
        });
    }
    APP.with_borrow(|s| s.value(key))
}

/// # Safety
/// Blood supplies a writable byte slice for this call only. No pointer is retained.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimo_display(key: u64, idx: u64, dst: *mut u8, len: usize) -> u64 {
    if dst.is_null() || len == 0 {
        return 0;
    }
    #[cfg(any(windows, target_os = "macos"))]
    if ui_pipe::worker() {
        let text = ui_pipe::display(key, idx);
        let n = text.floor_char_boundary(len.min(text.len()));
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), dst, n);
        }
        return n as u64;
    }
    let text = APP.with_borrow(|s| s.display(key, idx as usize));
    let n = text.floor_char_boundary(len.min(text.len()));
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), dst, n);
    }
    n as u64
}

/// # Safety
/// Blood supplies a readable UTF-8 slice for this call only. Workers take owned copies.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn mimo_action(op: u64, idx: u64, ptr: *const u8, len: usize) {
    let bytes = if len == 0 || ptr.is_null() || len > MAX_INPUT {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    };
    let op = if len > MAX_INPUT { u64::MAX } else { op };
    #[cfg(any(windows, target_os = "macos"))]
    if ui_pipe::worker() {
        ui_pipe::action(op, idx, bytes);
        return;
    }
    APP.with_borrow_mut(|s| s.apply(op, idx, bytes));
}

const MAX_INPUT: usize = 2 * 1024 * 1024;

impl Session {
    fn apply(&mut self, op: u64, idx: u64, bytes: &[u8]) {
        let s = self;
        if op == u64::MAX {
            s.notice("輸入內容超過 2 MiB", true);
            return;
        }
        let Ok(input) = std::str::from_utf8(bytes) else {
            s.notice("請使用 UTF-8 文字", true);
            return;
        };
        if let Err(e) = s.act(op, idx as usize, input) {
            s.notice(&e, true);
        }
        #[cfg(not(target_os = "linux"))]
        if s.tray.is_some() {
            let model = tray::Model::capture(s);
            if let Some(tray) = &mut s.tray {
                tray.publish(model);
            }
        }
        #[cfg(target_os = "linux")]
        let p = &s.profile;
        #[cfg(target_os = "linux")]
        if let Some(tray) = &mut s.tray {
            tray.engines(
                p.engine,
                s.available,
                s.pending.is_some() || s.system.is_some(),
            );
            tray.sync(s.language, s.core.is_some(), s.system.is_some(), p);
        }
    }
}

fn check_proxy(port: u16) -> Result<u64, String> {
    let start = Instant::now();
    let proxy =
        reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).map_err(|_| "本機代理位址有誤")?;
    let resp = reqwest::blocking::Client::builder()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .and_then(|client| client.get("https://www.gstatic.com/generate_204").send())
        .map_err(|_| "HTTPS 測試失敗，請檢查節點、分流規則與網路")?;
    if resp.status() != 204 {
        return Err("連線測試未收到預期的 HTTP 204".into());
    }
    Ok(start.elapsed().as_millis() as u64)
}

#[cfg(test)]
mod quick_route_test;
