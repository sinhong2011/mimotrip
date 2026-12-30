//! The Blood UI owns interaction and layout. Rust owns the secrets, workers and Xray process.
//! The UI requests a single credential URI only on explicit plain sharing.
use mimo_engine::{Engine, Selection, routing, subscription};
mod access_view;
mod activity;
mod app_update;
mod atlas;
mod atlas_feed;
mod atlas_geo;
mod atlas_places;
mod components;
mod config_share;
mod dashboard;
mod dashboard_feed;
mod desktop_tun;
mod diagnosis;
mod dns_connections;
mod dns_policy;
mod firewall;
mod group_outbound;
mod har;
mod import;
mod inspect;
mod lan_share;
mod language;
mod lease;
pub mod lite;
#[cfg(windows)]
mod login_start;
#[cfg(test)]
mod loopback;
#[cfg(target_os = "macos")]
pub mod macos_tray;
mod memory;
mod messages;
mod node_editor;
mod node_health;
mod pac;
mod pac_rules;
#[cfg(any(windows, test))]
mod pac_server;
mod policy;
mod preferences;
mod profile_card;
mod project_links;
mod quick_rules;
mod route_explain;
mod runtime;
mod service_status;
#[cfg(test)]
mod session_tests;
#[cfg(test)]
mod stability;
mod switch;
mod sync_desktop;
#[cfg(windows)]
mod system_proxy;
#[cfg(unix)]
#[path = "desktop_proxy.rs"]
mod system_proxy;
mod traffic;
#[cfg(test)]
mod traffic_engine_tests;
mod transfer_scan;
#[cfg_attr(target_os = "linux", path = "tray_linux.rs")]
mod tray;
#[cfg(windows)]
mod tray_windows;
#[cfg(any(windows, target_os = "macos"))]
mod ui_pipe;
mod update_task;
mod usage;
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
    #[serde(default, skip_serializing_if = "String::is_empty")]
    source_alias: String,
    #[serde(default)]
    usage: import::Usage,
    nodes: Vec<Node>,
    selected: usize,
    url: Option<String>,
}
#[derive(Serialize, Deserialize, Clone)]
struct Profile {
    #[serde(default, skip_serializing_if = "pac::Settings::is_default")]
    system_policy: pac::Settings,
    #[serde(default, skip_serializing_if = "dns_policy::Settings::is_default")]
    dns: dns_policy::Settings,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    source_alias: String,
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
    #[serde(default, skip_serializing_if = "firewall::Rules::no_saved_rules")]
    apps: firewall::Rules,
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
            system_policy: Default::default(),
            dns: Default::default(),
            source_alias: String::new(),
            engine: Selection::default(),
            usage: import::Usage::default(),
            nodes: vec![],
            history: vec![],
            mode: 0,
            rules: String::new(),
            lists: Vec::new(),
            apps: Default::default(),
            metered: default_metered(),
            selected: 0,
            url: None,
            port: 10818,
        }
    }
}

impl Profile {
    fn activate(&mut self, mut group: Group) -> Group {
        std::mem::swap(&mut self.source_alias, &mut group.source_alias);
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
        mut usage: import::Usage,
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
        let previous = if same {
            Some(&self.usage)
        } else {
            old.as_ref().map(|g| &g.usage)
        };
        usage.refresh = previous
            .and_then(|u| u.refresh)
            .and_then(sync_desktop::Schedule::reschedule);
        let preferred = match &old {
            Some(group) => group.nodes.get(group.selected),
            None => self.nodes.get(self.selected),
        };
        let selected = preferred
            .and_then(|prev| nodes.iter().position(|n| n.outbound == prev.outbound))
            .unwrap_or(0);
        // Refreshes preserve local labels, even when reimporting an inactive feed.
        let source_alias = if same {
            std::mem::take(&mut self.source_alias)
        } else {
            old.map(|g| g.source_alias).unwrap_or_default()
        };
        let last = self.activate(Group {
            source_alias,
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
        self.plan_for(
            selection,
            available,
            stats,
            tun,
            pending_rules.map(|text| (text, &[][..])),
        )
    }
    fn plan_for(
        &self,
        selection: Selection,
        available: u8,
        stats: bool,
        tun: bool,
        pending: Option<(&str, &[quick_rules::List])>,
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
        let mode = if pending.is_some() { 1 } else { self.mode };
        let (manual, groups) = pending.unwrap_or((&self.rules, &self.lists));
        // An app override does not change the base mode. Only the catch-all
        // for unrelated applications changes between Global, Direct and Rules.
        let (manual, groups) = match (self.apps.empty(), mode) {
            (false, 0) => ("MATCH,PROXY", &[][..]),
            (false, 2) => ("MATCH,DIRECT", &[][..]),
            _ => (manual, groups),
        };
        let mut effective = quick_rules::combined(manual, groups)?;
        let (selection, mode) = if self.apps.empty() {
            (selection, mode)
        } else {
            if self.nodes.get(self.selected).is_none() {
                return Err("使用程式規則前，請先選擇節點。".into());
            }
            effective = self.apps.prefix()? + effective.trim_start_matches('\u{feff}');
            (firewall::compatible(selection, available)?, 1)
        };
        let request = mimo_engine::Request {
            node: self.nodes.get(self.selected),
            mode,
            rules: &effective,
            inbound: mimo_engine::Inbound::Mixed(self.port),
            selection,
            available,
            xray_stats: stats,
        };
        let mut plan = group_outbound::plan(self, &request, tun, manual, groups)?;
        if tun {
            desktop_tun::configure_with_dns(&mut plan, &self.dns, mode == 1)?;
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
    #[cfg(windows)]
    pac_script: Option<String>,
    verify_tun_exit: bool,
    track_connections: bool,
    plan: mimo_engine::Plan,
    path: std::path::PathBuf,
    port: u16,
    metered: bool,
    observing: bool,
    selection: Selection,
}
enum StartReason {
    Normal,
    Switch(switch::Change),
    Groups(quick_rules::Change),
    Apps(firewall::Change),
    Failover(usize),
    Rollback(String),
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
        } else if self.plan.engine == Engine::Xray {
            runtime::prepare_access_log(config)
        }
        let mut core = if self.track_connections || self.verify_tun_exit {
            runtime::start_tracked(self.plan.engine, &self.path, config, self.port)?
        } else if self.plan.engine != Engine::Xray {
            // Optional controllers must not prevent an otherwise usable core
            // (e.g. sing-box compiled without Clash API) from starting.
            runtime::start_tracked(self.plan.engine, &self.path, &mut config.clone(), self.port)
                .or_else(|_| {
                    runtime::start_engine(self.plan.engine, &self.path, config, self.port)
                })?
        } else {
            runtime::start_engine(self.plan.engine, &self.path, config, self.port)?
        };
        if self.verify_tun_exit {
            let verified = core
                .tracker
                .as_ref()
                .is_some_and(|api| api.check_outbound(self.plan.engine));
            if !verified || !core.running() {
                return Err("TUN 節點測試失敗".into());
            }
        }
        let meter = if !self.metered {
            None
        } else if self.plan.engine == Engine::Xray {
            metrics.and_then(traffic::Meter::start)
        } else {
            core.tracker
                .as_ref()
                .and_then(dns_connections::Tracker::totals_source)
                .and_then(traffic::Meter::from_source)
        };
        // Sampling totals alone must never enable the connection inspector.
        if !self.track_connections {
            core.tracker = None;
        }
        Ok(Done::Started(
            core,
            meter,
            self.plan.engine,
            self.selection,
            reason,
        ))
    }
}
enum Done {
    Verified(Box<Launch>, switch::Change),
    Prepared(Box<(Launch, StartReason, Option<Launch>)>),
    #[cfg(windows)]
    RefreshPac(Box<pac::Replacement>),
    Installed(&'static str),
    Health(u64),
    Imported(Vec<Node>, Option<String>, import::Usage),
    Restored(Profile),
    Saved,
    Started(
        runtime::Core,
        Option<traffic::Meter>,
        Engine,
        Selection,
        StartReason,
    ),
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

// Dropping the worker also clears its component indicator on every exit path.
struct PendingWork {
    rx: Receiver<Result<Done, String>>,
    installing: Option<usize>,
}

impl PendingWork {
    fn channel(installing: Option<usize>) -> (mpsc::SyncSender<Result<Done, String>>, Self) {
        let (tx, rx) = mpsc::sync_channel(1);
        (tx, Self { rx, installing })
    }
}

struct Session {
    atlas: atlas::Panel,
    diagnosis: diagnosis::Panel,
    sync: sync_desktop::Sync,
    health: node_health::Health,
    track_connections: bool,
    dashboard: dashboard::Dashboard,
    update: update_task::Update,
    transfer: config_share::Transfer,
    language: language::Language,
    sidebar_width: usize,
    compact_nodes: bool,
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
    usage: usage::Usage,
    binding_labels: std::cell::RefCell<group_outbound::Labels>,
    traffic: traffic::Snapshot,
    system: Option<lease::Lease>,
    pac: pac::Panel,
    log: std::collections::VecDeque<activity::Event>,
    access: access_view::AccessView,
    matches: Vec<usize>,
    profile: Profile,
    list_draft: Vec<String>,
    qr_preview: quick_rules::QrPreview,
    editor: Option<node_editor::Editor>,
    core: Option<(runtime::Core, Instant)>,
    pending: Option<PendingWork>,
    switch_phase: switch::Phase,
    #[cfg(test)]
    switch_probe: Option<(String, reqwest::Certificate)>,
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
            atlas: Default::default(),
            diagnosis: Default::default(),
            sync: Default::default(),
            track_connections: false,
            dashboard: Default::default(),
            health: Default::default(),
            update: Default::default(),
            transfer: Default::default(),
            language: language::Language::load(),
            sidebar_width: preferences::load_sidebar_width(),
            compact_nodes: preferences::load_compact_nodes(),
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
            usage: Default::default(),
            binding_labels: Default::default(),
            traffic: Default::default(),
            system: None,
            pac: Default::default(),
            log: std::collections::VecDeque::from([activity::Event::new("MimoTrip 已啟動", false)]),
            access: Default::default(),
            matches: vec![],
            core: None,
            pending: None,
            switch_phase: switch::Phase::Idle,
            #[cfg(test)]
            switch_probe: None,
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
        self.start_work(label, None, f);
    }
    fn start_work(
        &mut self,
        label: &str,
        installing: Option<usize>,
        f: impl FnOnce() -> Result<Done, String> + Send + 'static,
    ) {
        let (tx, pending) = PendingWork::channel(installing);
        match thread::Builder::new()
            .name("mimo-worker".into())
            .spawn(move || {
                let _ = tx.send(f());
            }) {
            Ok(_) => {
                self.pending = Some(pending);
                self.notice(label, false);
            }
            Err(_) => self.notice("背景工作無法啟動", true),
        }
    }
    fn complete(&mut self, result: Result<Done, String>) {
        self.pending = None;
        self.switch_phase = switch::Phase::Idle;
        match result {
            #[cfg(windows)]
            Ok(Done::RefreshPac(replacement)) => self.finish_pac(*replacement),
            Ok(Done::Prepared(plans)) => {
                let (new, reason, old) = *plans;
                if self.core.as_mut().is_some_and(|(c, _)| c.running()) {
                    self.handoff(new, reason, old);
                } else {
                    self.notice("原本的核心已停止，請重新啟動代理。", true);
                }
            }
            Ok(Done::Verified(launch, change)) => {
                if let Err(msg) = self.restart_reason(*launch, StartReason::Switch(change)) {
                    self.notice(&msg, true);
                }
            }
            Err(msg) => {
                if self.core.is_none()
                    && let Err(e) = self.restore()
                {
                    self.notice(&e, true);
                } else {
                    self.notice(&msg, true)
                }
            }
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
                self.sync = Default::default();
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
            Ok(Done::Started(c, meter, engine, selection, reason)) => {
                self.close_access();
                self.active_engine = Some(engine);
                self.diagnosis.clear();
                self.close_atlas();
                self.changed |= self.profile.engine != selection;
                self.profile.engine = selection;
                self.meter = meter;
                self.core = Some((c, Instant::now()));
                let (status, error) = match reason {
                    StartReason::Normal => ("本機代理已啟動".to_owned(), false),
                    StartReason::Switch(change) => (change.commit(self), false),
                    StartReason::Failover(index) => {
                        self.profile.selected = index;
                        self.latency = None;
                        self.changed = true;
                        let label = self.language.pick(
                            "已切換到備用節點",
                            "已切换到备用节点",
                            "Switched to the backup node",
                        );
                        (label.to_owned(), false)
                    }
                    StartReason::Apps(change) => (self.commit_apps(change), false),
                    StartReason::Groups(change) => {
                        let message = change.commit(self);
                        (
                            format!(
                                "{}{message}",
                                self.language.pick(
                                    "本機代理已重新啟動。",
                                    "本机代理已重新启动。",
                                    "Proxy restarted. "
                                )
                            ),
                            false,
                        )
                    }
                    StartReason::Rollback(message) => (message, true),
                };
                self.notice(&format!("{status} · {}", engine.label()), error);
                if !error && self.profile.metered && self.meter.is_none() {
                    self.notice("無法啟動流量統計，代理仍可使用", true);
                }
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
        self.order_nodes(query, 0);
    }
    fn order_nodes(&mut self, query: &str, order: usize) {
        let query = query.trim().to_lowercase();
        let nodes = &self.profile.nodes;
        // Only reorder the view index. Editors, sharing and the tray use the
        // original source IDs. Navigation must also reset a full sorted index.
        self.matches.clear();
        self.matches.extend(0..nodes.len());
        if !query.is_empty() {
            self.matches.retain(|&i| {
                let n = &nodes[i];
                n.name.to_lowercase().contains(&query)
                    || n.host.to_lowercase().contains(&query)
                    || n.protocol.contains(&query)
                    || n.transport.contains(&query)
                    || n.security.contains(&query)
            });
        }
        self.health.sort(&mut self.matches, order, self.revision);
        match order % 4 {
            1 => self
                .matches
                .sort_by_cached_key(|&i| nodes[i].name.to_lowercase()),
            2 => self.matches.sort_by_key(|&i| nodes[i].protocol.as_str()),
            _ => (),
        }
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
        if let Some((core, _)) = self.core.as_mut() {
            core.poll_tracker();
        }
        self.dashboard.poll();
        self.diagnosis.poll();
        self.update.poll();
        self.transfer.poll();
        self.debug.poll();
        self.poll_sync();
        let lost_lease = self.system.as_mut().is_some_and(lease::Lease::exited);
        if lost_lease {
            self.system = None;
            self.cancel_switch();
        }
        if let Some(pending) = &self.pending {
            match pending.rx.try_recv() {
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
        self.tick_usage();
        if self.observing {
            self.destinations = self
                .core
                .as_ref()
                .map(|(c, _)| c.destinations())
                .unwrap_or_default();
        }
        if self.core.as_mut().is_some_and(|(c, _)| !c.running()) {
            self.close_access();
            self.cancel_switch();
            self.dashboard.reset();
            self.core = None;
            self.destinations.clear();
            self.end_meter();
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
        self.expire_app_rules(Instant::now());
        self.poll_health();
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
        let launch = self.make_launch(selection, plan)?;
        #[cfg(windows)]
        if self.system.is_some() {
            let mut launch = launch;
            launch.pac_script = self.profile.system_policy.active_script(&self.profile)?;
            return Ok(launch);
        }
        Ok(launch)
    }
    fn make_launch(&self, selection: Selection, plan: mimo_engine::Plan) -> Result<Launch, String> {
        let path = runtime::find_engine(plan.engine).ok_or("找不到指定核心，請重新檢查")?;
        Ok(Launch {
            #[cfg(windows)]
            pac_script: None,
            verify_tun_exit: false,
            track_connections: self.track_connections,
            path,
            plan,
            port: self.profile.port,
            selection,
            metered: self.profile.metered,
            observing: self.observing,
        })
    }
    fn restart(&mut self, new: Launch, change: Option<quick_rules::Change>) -> Result<(), String> {
        self.restart_reason(new, change.map_or(StartReason::Normal, StartReason::Groups))
    }
    fn restart_reason(&mut self, new: Launch, reason: StartReason) -> Result<(), String> {
        if self.system.is_some() && matches!(reason, StartReason::Normal | StartReason::Failover(_))
        {
            return Err("請先還原系統代理，再重新啟動本機代理。".into());
        }
        if self.core.as_mut().is_none_or(|(core, _)| !core.running()) {
            if !matches!(reason, StartReason::Apps(_)) {
                self.poll();
            }
            return Err("本機代理已停止，請重新套用設定。".into());
        }
        // Resolve the rollback plan against the actual running engine, even
        // if applying the new routing mode changes the automatic choice.
        let active = self
            .active_engine
            .ok_or("無法確認目前核心，請先停止本機代理。")?;
        let expiring = matches!(&reason,StartReason::Apps(change) if change.expiry);
        let old = if expiring {
            None
        } else {
            let mut old = self.launch(Selection(Some(active)), None)?;
            old.selection = self.profile.engine;
            Some(old)
        };
        if self.tun && !expiring {
            let lang = self.language;
            // Hash the installed binaries off the UI thread, with the original
            // adapter intact. Never start a second privileged tunnel.
            self.work(
                lang.pick(
                    "正在核對 TUN 核心…",
                    "正在核对 TUN 核心…",
                    "Verifying TUN binaries…",
                ),
                move || {
                    switch::validate_tun(&new)?;
                    if let Some(backup) = &old
                        && (backup.path != new.path || backup.plan.engine != new.plan.engine)
                    {
                        switch::validate_tun(backup)?;
                    }
                    Ok(Done::Prepared(Box::new((new, reason, old))))
                },
            );
            if self.pending.is_some() {
                self.switch_phase = switch::Phase::Checking(Default::default());
            }
        } else {
            self.handoff(new, reason, old);
        }
        Ok(())
    }
    fn handoff(&mut self, new: Launch, reason: StartReason, old: Option<Launch>) {
        let tun = self.tun;
        let (label, restored, failed) = if matches!(reason, StartReason::Switch(_)) {
            let l = self.language;
            (
                l.pick(
                    "正在切換，現有連線會短暫中斷…",
                    "正在切换，现有连接会短暂中断…",
                    "Switching. Connections will briefly pause…",
                ),
                l.pick(
                    "切換失敗，已還原原有設定",
                    "切换失败，已还原原有设置",
                    "Switch failed. Previous settings restored.",
                ),
                l.pick(
                    "切換及還原失敗，代理已停止。請檢查網絡設定。",
                    "切换及还原失败，代理已停止。请检查网络设置。",
                    "Switch and recovery failed. Proxy stopped. Check network settings.",
                ),
            )
        } else if matches!(reason, StartReason::Groups(_)) {
            (
                self.language.pick(
                    "正在套用群組並重新啟動本機代理…",
                    "正在应用分组并重新启动本机代理…",
                    "Applying rules and restarting the proxy…",
                ),
                self.language.pick(
                    "群組未套用，已還原先前的代理設定",
                    "分组未应用，已恢复之前的代理设置",
                    "Rules not applied. Previous settings restored.",
                ),
                self.language.pick(
                    "群組未套用，還原失敗，請重新啟動本機代理。",
                    "分组未应用，恢复失败，请重新启动本机代理。",
                    "Rules not applied. Recovery failed. Restart the proxy.",
                ),
            )
        } else if matches!(reason, StartReason::Apps(_)) {
            let l = self.language;
            (
                l.pick(
                    "正在重新連線以更新程式規則…",
                    "正在重新连接以更新程序规则…",
                    "Reconnecting to update app rules…",
                ),
                l.pick(
                    "未能套用程式規則，已還原",
                    "未能应用程序规则，已还原",
                    "Could not apply app rules. Previous routing restored.",
                ),
                l.pick(
                    "未能還原分流，代理已停止",
                    "未能还原分流，代理已停止",
                    "Routing restore failed. Proxy stopped.",
                ),
            )
        } else if matches!(reason, StartReason::Failover(_)) {
            (
                self.language.pick(
                    "正在切換備用節點…",
                    "正在切换备用节点…",
                    "Switching to backup…",
                ),
                self.language.pick(
                    "切換失敗，已還原原有節點",
                    "切换失败，已还原原有节点",
                    "Switch failed. Previous node restored.",
                ),
                self.language.pick(
                    "切換及還原失敗，代理已停止",
                    "切换及还原失败，代理已停止",
                    "Switch and restore failed. Proxy stopped.",
                ),
            )
        } else {
            (
                "正在切換核心，現有連線會中斷…",
                "切換失敗，已還原",
                "切換及還原失敗，代理已停止",
            )
        };
        // Hand off the live core only after the worker has been created. Its
        // Drop reaps the process before the replacement binds the same port.
        if !matches!(reason, StartReason::Failover(_)) {
            self.health.disarm();
        }
        let (handoff, live) = mpsc::sync_channel(1);
        self.work(label, move || {
            let previous = live.recv().map_err(|_| "工作已中斷")?;
            drop(previous);
            if tun {
                desktop_tun::wait_released();
            }
            #[cfg(windows)]
            let (new, script) = {
                let mut new = new;
                let script = new.pac_script.take();
                (new, script)
            };
            match new.start(reason) {
                #[cfg(windows)]
                Ok(started) if script.is_some() => {
                    Ok(Done::RefreshPac(Box::new(pac::Replacement {
                        started,
                        script: script.unwrap(),
                        old,
                        restored,
                        failed,
                    })))
                }
                Ok(started) => Ok(started),
                Err(cause) => {
                    if tun {
                        desktop_tun::wait_released();
                    }
                    old.ok_or_else(|| failed.to_owned())?
                        .start(StartReason::Rollback(format!("{restored} · {cause}")))
                        .map_err(|recovery| format!("{failed} · {recovery}"))
                }
            }
        });
        if self.pending.is_some() {
            self.switch_phase = switch::Phase::Applying;
            self.destinations.clear();
            self.end_meter();
            self.dashboard.reset();
            self.close_access();
            let _ = handoff.send(self.core.take());
        }
    }
    fn choose(&mut self, next: Selection) -> Result<(), String> {
        if next.0 == Some(Engine::RustLite) && !self.profile.apps.empty() {
            return Err("請先移除程式規則，才能使用 Rust Lite。".into());
        }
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
        if op == 77110 {
            return project_links::open(idx).map_err(|_| {
                self.language
                    .pick(
                        "無法開啟瀏覽器，請複製專案網址。",
                        "无法打开浏览器，请复制项目网址。",
                        "Could not open the browser. Copy the project URL instead.",
                    )
                    .to_owned()
            });
        }
        if (77100..=77103).contains(&op) {
            self.access_action(op, idx, input);
            return Ok(());
        }
        if matches!(op, 10 | 96 | 99) {
            self.close_access();
        }
        #[cfg(windows)]
        if op == 76800 {
            if idx > 1 {
                return Err("無效的啟動設定".into());
            }
            login_start::set(idx == 1)?;
            self.notice(
                if idx == 1 {
                    self.language.pick(
                        "登入後將啟動至系統匣。",
                        "登录后将启动至系统托盘。",
                        "MimoTrip will start in the tray at sign-in.",
                    )
                } else {
                    self.language.pick(
                        "已關閉登入啟動。",
                        "已关闭登录启动。",
                        "Launch at sign-in is off.",
                    )
                },
                false,
            );
            return Ok(());
        }
        if (77000..=77004).contains(&op) {
            return self.pac_action(op, idx, input);
        }
        if matches!(op, 10 | 96 | 99) {
            self.pac = Default::default();
        }
        if op == 76900 {
            self.cancel_switch();
            return Ok(());
        }
        if op == 76700 {
            return self.app_action(idx, input);
        }
        if op == 76600 {
            self.refresh_atlas(idx, input);
            return Ok(());
        }
        if op == 76601 || matches!(op, 96 | 99 | 10) {
            self.close_atlas();
            if op == 76601 {
                return Ok(());
            }
        }
        if op == 76500 {
            self.diagnose(idx, input);
            return Ok(());
        }
        if matches!(op, 96 | 99 | 10 | 3 | 13 | 90 | 94 | 60 | 76901..=76904)
            || op == language::LANGUAGE
        {
            self.diagnosis.clear();
        }
        if op == 76400 {
            return self.usage_action(idx);
        }
        if (76200..=76299).contains(&op) {
            self.sync_action(op, idx, input);
            return Ok(());
        }
        if op == 96 || op == 99 {
            self.sync.leave(idx);
        }
        if (76000..=76009).contains(&op) {
            return self.health_action(op, idx as u64, input);
        }
        if (76100..=76199).contains(&op) {
            return self.dns_action(op, idx, input);
        }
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
        if op == preferences::COMPACT_NODES {
            let compact = idx == 1;
            if idx <= 1 && compact != self.compact_nodes {
                if self.instance.is_some() {
                    preferences::save_compact_nodes(compact, self.language)?;
                }
                self.compact_nodes = compact;
            }
            return Ok(());
        }
        if op == preferences::SIDEBAR_WIDTH {
            // Only the supervisor persists completed resizes. Rendering and
            // headless tests can adjust the layout without changing user data.
            if preferences::WIDTHS.contains(&idx) && idx != self.sidebar_width {
                if self.instance.is_some() {
                    preferences::save_sidebar_width(idx, self.language)?;
                }
                self.sidebar_width = idx;
            }
            return Ok(());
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
                    Ok(f) => {
                        self.instance = Some(f);
                        self.load_usage();
                    }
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
            self.health.clear();
            // Closing the receiver also drops any late-arriving Core.
            self.clear_list_draft();
            self.tray = None;
            self.debug = Default::default();
            self.tun = false;
            self.pending = None;
            self.switch_phase = switch::Phase::Idle;
            self.editor = None;
            self.system = None;
            self.dashboard.reset();
            self.core = None;
            self.destinations.clear();
            self.end_meter();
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
            self.order_nodes(input, idx);
            return Ok(());
        }
        if op == 40 {
            self.editor = None;
            if self.pending.is_none() {
                self.notice("", false);
            }
            return Ok(());
        }
        if matches!(op, 37..=39 | 41 | 42 | 44..=49 | 57..=61 | 76 | 76901..=76904)
            && self.pending.is_some()
        {
            return Err("請等待目前的工作完成再試".into());
        }
        if self.pending.is_some() && !(op == 4 && self.core.is_some()) {
            return Ok(());
        }
        if self.core.is_some()
            && matches!(op, 1 | 2 | 7..=10 | 14 | 15 | 17 | 18 | 22 | 23 | 27 | 28 | 30 | 37..=39 | 41 | 42 | 44..=49 | 57)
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
                self.start_work("正在下載並核對元件…", Some(idx), move || {
                    components::install(idx).map(Done::Installed)
                });
            }
            37..=39 | 42 => self.edit_node(op, idx, input)?,
            44 | 45 => self.create_node(op, idx, input)?,
            46..=49 | 57..=61 | 76901..=76904 => self.list_action(op, idx, input)?,
            76 => self.rename_source(idx, input)?,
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
                if self.core.is_some() {
                    return self.live_change(switch::Change::Node(idx));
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
                    self.health.disarm();
                    self.dashboard.reset();
                    self.close_access();
                    self.core = None;
                    self.destinations.clear();
                    self.end_meter();
                    self.pending = None;
                    self.switch_phase = switch::Phase::Idle;
                    self.notice("已停止本機代理", false);
                } else {
                    self.available = installed();
                    if self.available == 0 {
                        return Err("請先到「偏好設定 → 下載元件」安裝一個核心。".into());
                    }
                    self.expire_app_rules(Instant::now());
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
                    && self.profile.apps.empty()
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
                    p.apps.prefix()?;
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
                self.sync = Default::default();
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
                if self.core.is_some() {
                    return self.live_change(switch::Change::Mode(idx as u64));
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
                // The settings editor requests disable-only, even if the tray raced it.
                if idx == 1 && self.system.is_none() {
                    return Ok(());
                }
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
                    self.enable_system_proxy()?;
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
                        source_alias: String::new(),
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
                        "已啟用流量統計"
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
        if (77100..=77103).contains(&key) {
            return self.access_value(key);
        }
        if (77000..=77001).contains(&key) {
            return self.pac_number(key);
        }
        #[cfg(windows)]
        if key == 76800 {
            return login_start::enabled() as u64;
        }
        if (76500..=76509).contains(&key) {
            return self.diagnosis.number(key);
        }
        if (76400..=76405).contains(&key) {
            return self.usage_number(key);
        }
        if (76200..=76299).contains(&key) {
            return self.sync_number(key);
        }
        if (76100..=76199).contains(&key) {
            return self.dns_number(key);
        }
        if (70000..=70006).contains(&key) {
            return self.transfer.number(key);
        }
        match key {
            76801 => self.switching() as u64,
            76802 => self.checking_switch() as u64,
            76803 => (!self.profile.apps.empty()) as u64,
            76701 => {
                if cfg!(target_os = "linux") {
                    2
                } else {
                    (!policy::full_process_support()) as u64
                }
            }
            75000..=75049 => self.dashboard_number(key),
            76000..=76009 => self.health_value(key),
            update_task::UPDATE => self.update.phase(),
            update_task::PERCENT => self.update.percent(),
            language::LANGUAGE => self.language as u64,
            preferences::SIDEBAR_WIDTH => self.sidebar_width as u64,
            preferences::COMPACT_NODES => self.compact_nodes as u64,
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
            // Same IPC snapshot as busy (4). Zero means no component is installing.
            39 => self
                .pending
                .as_ref()
                .and_then(|work| work.installing)
                .map_or(0, |index| index as u64 + 1),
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
            // Zero is reserved for older hosts without sampling status.
            71002 => 1 + self.traffic.status(),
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
        if key == 77100 {
            return self.access.batch();
        }
        if key == 77110 {
            return project_links::url(idx).unwrap_or_default().to_owned();
        }
        if key == 77111 {
            return project_links::build();
        }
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
        if (77000..=77003).contains(&key) {
            return self.pac_display(key);
        }
        if key == 76700 {
            return self.app_rules_wire();
        }
        if key == 76600 {
            return self.atlas.wire.clone();
        }
        if key == 76602 {
            return self.atlas_engine().into();
        }
        if key == 76500 {
            return self.diagnosis.text(idx, self.language);
        }
        if (76100..=76199).contains(&key) {
            return self.dns_display(key);
        }
        if key == update_task::UPDATE {
            return self.update.label(idx, self.language);
        }
        if (70000..=70013).contains(&key) {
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
            76300..=76303 => self.group_text(key, idx),
            76400 => self.usage_text(idx),
            76401 => self.usage_days(idx),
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
            76 => self.profile.source_alias_at(idx).to_owned(),
            76000 => self.health.label(idx, self.revision, self.language),
            76001 => self.health.rate_label(idx, self.revision, self.language),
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
                    let title = if g.source_alias.is_empty() {
                        g.url
                            .as_deref()
                            .and_then(|u| url::Url::parse(u).ok())
                            .and_then(|u| u.host_str().map(str::to_owned))
                            .or_else(|| g.nodes.first().map(|n| n.name.clone()))
                            .unwrap_or_default()
                    } else {
                        g.source_alias.clone()
                    };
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
                    10 | 14 => node_display_name(n)
                        .unwrap_or_else(|| format!("{} {}", self.language.menu().node, idx + 1)),
                    11 => format!("{}  ·  {}  ·  {}", n.protocol, n.transport, n.security)
                        .to_ascii_uppercase(),
                    12 => n.protocol.to_ascii_uppercase(),
                    13 => abbreviate(&n.host, 30),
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
// Transfer imports accept up to 256 Unicode scalar values. The UI measures
// and wraps the label in its actual font, so do not abbreviate it here.
const NODE_NAME_BYTES: usize = 256 * 4;

fn node_display_name(n: &Node) -> Option<String> {
    if n.name.len() > NODE_NAME_BYTES {
        return None;
    }
    let mut name = n.name.trim().to_owned();
    name.retain(|c| {
        !c.is_control()
            && !matches!(c, '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    });
    if name.trim().is_empty() || name.contains("://") || name.contains(['@', '?']) {
        return None;
    }
    // A subscription can supply an arbitrary remark, including the node's
    // own login. Never use that remark as a fallback for a hidden secret.
    let settings = &n.outbound["settings"];
    for value in [
        &settings["id"],
        &settings["password"],
        &n.outbound["streamSettings"]["hysteriaSettings"]["auth"],
    ] {
        if let Some(secret) = value.as_str()
            && (name.trim() == secret || (secret.len() >= 8 && name.contains(secret)))
        {
            return None;
        }
    }
    Some(name)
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
        s.sync_health();
        #[cfg(not(target_os = "linux"))]
        if s.tray.is_some() {
            let model = tray::Model::capture(s);
            if let Some(tray) = &mut s.tray {
                tray.publish(model);
            }
        }
        #[cfg(target_os = "linux")]
        {
            let state = tray::State::capture(s);
            if let Some(tray) = &mut s.tray {
                tray.sync(state, &s.profile);
            }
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
