//! Full profiles stay in the host. A separate, opt-in preview may expose
//! one node URI for a plain QR or clipboard, never its subscription token.
use crate::{
    Group, Profile, Session, abbreviate,
    language::Language,
    quick_rules::{self, List, TARGETS},
};
use mimo_engine::{
    Selection,
    transfer::{self, Config, Group as RuleGroup, Node},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, &'static str>;
const BAD: &str = "設定內容無效或不受支援。";
const FAILED: &str = "無法處理設定，請再試一次。";
const BUSY: &str = "請先停止本機代理並等待工作完成。";
const EMPTY: &str = "請先勾選要傳送的項目。";
const LIMIT: &str = "超過本機上限，請減少匯入項目。";
pub(super) const CONFLICT: &str = "已有同名群組或分流衝突，請取消勾選或先重新命名。";

#[derive(Clone, Copy)]
enum Item {
    Node(usize),
    Url(usize),
    Group(usize),
    Rule(usize),
    Fallback,
    Mode,
    Engine,
    Selected,
}
struct Row {
    item: Item,
    title: String,
    detail: String,
    checked: Option<bool>,
}
#[derive(Default)]
struct Preview {
    cfg: Config,
    rows: Vec<Row>,
}
impl Preview {
    fn from_profile(p: &Profile, l: Language) -> Self {
        Self::new(portable_config(p, true), l)
    }
}

// The rules-only path must never serialize a node, credential or subscription URL.
pub(super) fn portable_config(p: &Profile, include_nodes: bool) -> Config {
    let mut c = Config::default();
    c.mode = Some(p.mode as u8);
    c.engine = Some(p.engine.0.map_or("auto".into(), |e| {
        serde_json::to_value(e)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned()
    }));
    if include_nodes {
        c.selected = (!p.nodes.is_empty()).then_some(p.selected);
        for (nodes, url) in
            std::iter::once((&p.nodes, &p.url)).chain(p.history.iter().map(|g| (&g.nodes, &g.url)))
        {
            if let Some(url) = url
                && !c.subscriptions.contains(url)
            {
                c.subscriptions.push(url.clone());
            }
            c.nodes.extend(nodes.iter().map(|n| Node {
                name: n.name.clone(),
                link: n.outbound.to_string(),
                source: url.clone(),
            }));
        }
    }
    c.fallback = Some(TARGETS[quick_rules::fallback(&p.rules)].to_string());
    c.rules = quick_rules::split_final(&p.rules)
        .0
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .map(String::from)
        .collect();
    let mut order = Vec::new();
    let mut cursor = 0;
    for (i, g) in p.lists.iter().enumerate() {
        let end = g
            .before_manual
            .unwrap_or(c.rules.len())
            .min(c.rules.len())
            .max(cursor);
        order.extend((cursor..end).map(|i| i as i32));
        cursor = end;
        order.push(!(i as i32));
        c.groups.push(RuleGroup {
            name: g.name.clone(),
            suffix: g.kind == 1,
            enabled: g.enabled,
            action: if g.kind == 2 {
                String::new()
            } else {
                TARGETS.get(g.action).unwrap_or(&"").to_string()
            },
            entries: g.entries.clone(),
        });
    }
    order.extend((cursor..c.rules.len()).map(|i| i as i32));
    c.order = Some(order);
    c
}
impl Preview {
    fn new(cfg: Config, l: Language) -> Self {
        let mut rows = Vec::new();
        let local = l.pick("只適用於桌面", "仅适用于桌面", "Desktop only");
        let mut add = |item, title: &str, detail: &str, available| {
            rows.push(Row {
                item,
                title: abbreviate(title, 72),
                detail: abbreviate(if available { detail } else { local }, 84),
                checked: available.then_some(true),
            })
        };
        for (i, n) in cfg.nodes.iter().enumerate() {
            let detail = n
                .parse()
                .map(|node| format!("{} · {}:{}", node.protocol, node.host, node.port))
                .unwrap_or_default();
            add(Item::Node(i), &n.name, &detail, true);
        }
        for (i, s) in cfg.subscriptions.iter().enumerate() {
            let host = url::Url::parse(s)
                .ok()
                .and_then(|u| u.host_str().map(String::from))
                .unwrap_or_default();
            add(
                Item::Url(i),
                &host,
                l.pick(
                    "只匯入訂閱網址，不會下載",
                    "只导入订阅网址，不会下载",
                    "URL only · no download",
                ),
                true,
            );
        }
        for pos in cfg.sequence() {
            if pos >= 0 {
                let i = pos as usize;
                let r = &cfg.rules[i];
                let (matcher, target) = r.rsplit_once(',').unwrap_or((r, ""));
                add(
                    Item::Rule(i),
                    matcher,
                    target,
                    mimo_engine::routing::shared(r).is_ok(),
                );
            } else {
                let i = (!pos) as usize;
                let g = &cfg.groups[i];
                let state = if !g.enabled {
                    l.pick("停用", "停用", "Off")
                } else if g.suffix {
                    l.pick("含子網域", "含子域名", "Suffix")
                } else {
                    l.pick("完整網域", "完整域名", "Exact")
                };
                let detail = format!(
                    "{state} · {} · {} · {}",
                    g.action,
                    g.entries.len(),
                    g.entries.first().map_or("", String::as_str)
                );
                add(Item::Group(i), &g.name, &detail, !g.action.is_empty());
            }
        }
        if let Some(f) = &cfg.fallback {
            add(
                Item::Fallback,
                l.pick("其餘連線", "其余连接", "Other connections"),
                f,
                true,
            )
        }
        if let Some(m) = cfg.mode {
            add(
                Item::Mode,
                l.pick("分流模式", "分流模式", "Routing mode"),
                ["PROXY", "RULE", "DIRECT"].get(m as usize).unwrap_or(&""),
                true,
            )
        }
        if let Some(e) = &cfg.engine {
            add(
                Item::Engine,
                l.pick("偏好核心", "偏好核心", "Preferred engine"),
                e,
                true,
            )
        }
        if let Some(i) = cfg.selected
            && let Some(n) = cfg.nodes.get(i)
        {
            add(
                Item::Selected,
                l.pick("目前節點", "当前节点", "Active node"),
                &n.name,
                true,
            )
        }
        Self { cfg, rows }
    }
    fn toggle(&mut self, idx: usize) -> Result<()> {
        let row = self.rows.get_mut(idx).ok_or(BAD)?;
        if let Some(ref mut on) = row.checked {
            *on = !*on;
        }
        match row.item {
            Item::Node(i) if self.cfg.selected == Some(i) && row.checked == Some(false) => {
                if let Some(r) = self
                    .rows
                    .iter_mut()
                    .find(|r| matches!(r.item, Item::Selected))
                {
                    r.checked = Some(false)
                }
            }
            Item::Selected if row.checked == Some(true) => {
                if let Some(r) = self
                    .rows
                    .iter_mut()
                    .find(|r| matches!(r.item,Item::Node(i) if Some(i)==self.cfg.selected))
                {
                    r.checked = Some(true)
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn chosen(&self) -> Result<Config> {
        let mut out = Config::default();
        let mut order = Vec::new();
        let mut selected = None;
        let cfg = &self.cfg;
        let mut count = 0;
        for r in self.rows.iter().filter(|r| r.checked == Some(true)) {
            count += 1;
            match r.item {
                Item::Node(i) => {
                    if cfg.selected == Some(i) {
                        selected = Some(out.nodes.len())
                    }
                    out.nodes.push(cfg.nodes[i].clone())
                }
                Item::Url(i) => out.subscriptions.push(cfg.subscriptions[i].clone()),
                Item::Group(i) => {
                    order.push(!(out.groups.len() as i32));
                    out.groups.push(cfg.groups[i].clone())
                }
                Item::Rule(i) => {
                    order.push(out.rules.len() as i32);
                    out.rules.push(cfg.rules[i].clone())
                }
                Item::Fallback => out.fallback = cfg.fallback.clone(),
                Item::Mode => out.mode = cfg.mode,
                Item::Engine => out.engine = cfg.engine.clone(),
                Item::Selected => out.selected = selected,
            }
        }
        if count == 0 {
            return Err(EMPTY);
        }
        for n in &mut out.nodes {
            if n.source
                .as_ref()
                .is_some_and(|s| !out.subscriptions.contains(s))
            {
                n.source = None
            }
        }
        out.order = Some(order);
        Ok(out)
    }
}
impl Profile {
    // Called on a private copy. Every limit and conflict must pass before commit.
    pub(super) fn merge_config(&mut self, c: &Config) -> Result<()> {
        let mut selected = None;
        for url in c
            .subscriptions
            .iter()
            .map(Some)
            .chain(std::iter::once(None))
        {
            let incoming = c
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, v)| v.source.as_ref() == url);
            if url.is_none() && incoming.clone().next().is_none() {
                continue;
            }
            let empty = self.nodes.is_empty() && self.url.is_none();
            let index = self.history.iter().position(|g| g.url.as_ref() == url);
            let (nodes, pick, slot) = if self.url.as_ref() == url || (empty && index.is_none()) {
                if empty {
                    self.url = url.cloned()
                }
                (&mut self.nodes, &mut self.selected, None)
            } else {
                let i = if let Some(i) = index {
                    i
                } else {
                    if self.history.len() >= 15 {
                        return Err(LIMIT);
                    }
                    self.history.push(Group {
                        source_alias: String::new(),
                        usage: Default::default(),
                        nodes: vec![],
                        selected: 0,
                        url: url.cloned(),
                    });
                    self.history.len() - 1
                };
                let g = &mut self.history[i];
                (&mut g.nodes, &mut g.selected, Some(i))
            };
            for (n, v) in incoming {
                let node = v.parse()?;
                let i = if let Some(i) = nodes.iter().position(|e| e.outbound == node.outbound) {
                    i
                } else {
                    if nodes.len() >= 512 {
                        return Err(LIMIT);
                    }
                    nodes.push(node);
                    nodes.len() - 1
                };
                if c.selected == Some(n) {
                    *pick = i;
                    selected = slot;
                }
            }
        }
        if let Some(i) = selected {
            let g = self.history.remove(i);
            let old = self.activate(g);
            self.history.insert(0, old);
        } else if self.nodes.is_empty()
            && let Some(i) = self.history.iter().position(|g| !g.nodes.is_empty())
            && !c.nodes.is_empty()
        {
            let g = self.history.remove(i);
            let old = self.activate(g);
            self.history.insert(0, old);
        }
        let manual = quick_rules::split_final(&self.rules).0;
        let old_count = manual
            .lines()
            .filter(|s| !s.trim().is_empty() && !s.trim_start().starts_with('#'))
            .count();
        let mut rows = Vec::new();
        let mut names: std::collections::HashMap<_, _> = manual
            .lines()
            .filter_map(|r| r.rsplit_once(','))
            .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_ascii_uppercase()))
            .collect();
        let mut new_groups = Vec::new();
        for pos in c.sequence() {
            if pos >= 0 {
                let row = &c.rules[pos as usize];
                let (key, action) = row.rsplit_once(',').ok_or(BAD)?;
                if let Some(old) = names.insert(
                    key.trim().to_ascii_lowercase(),
                    action.trim().to_ascii_uppercase(),
                ) {
                    if !old.eq_ignore_ascii_case(action.trim()) {
                        return Err(CONFLICT);
                    }
                } else {
                    rows.push(row.as_str())
                }
            } else {
                let g = &c.groups[(!pos) as usize];
                let list = List {
                    binding: None,
                    name: g.name.clone(),
                    enabled: g.enabled,
                    kind: g.suffix as usize,
                    action: target(&g.action)?,
                    entries: g.entries.clone(),
                    before_manual: Some(old_count + rows.len()),
                };
                if let Some(old) = self
                    .lists
                    .iter()
                    .chain(new_groups.iter())
                    .find(|l| l.name.eq_ignore_ascii_case(&g.name))
                {
                    if old.code() != list.code() || old.entries != list.entries {
                        return Err(CONFLICT);
                    }
                } else {
                    new_groups.push(list)
                }
            }
        }
        if !rows.is_empty() {
            for group in &mut self.lists {
                group.before_manual.get_or_insert(old_count);
            }
            self.rules = quick_rules::insert(&self.rules, &rows.join("\n"));
        }
        for mut g in new_groups {
            if g.before_manual == Some(old_count + rows.len()) {
                g.before_manual = None
            }
            self.lists.push(g)
        }
        if let Some(tag) = &c.fallback {
            self.rules = quick_rules::with_fallback(&self.rules, target(tag)?).map_err(|_| BAD)?;
        }
        if let Some(mode) = c.mode {
            self.mode = mode as u64
        }
        if let Some(engine) = &c.engine {
            self.engine = Selection(if engine == "auto" {
                None
            } else {
                Some(
                    serde_json::from_value(serde_json::Value::String(engine.clone()))
                        .map_err(|_| BAD)?,
                )
            });
        }
        let bytes = Zeroizing::new(serde_json::to_vec(&self).map_err(|_| LIMIT)?);
        if self.rules.len() > 128 * 1024 || bytes.len() > crate::vault::MAX_DATA {
            return Err(LIMIT);
        }
        crate::policy::validate(&self.effective_rules().map_err(|_| LIMIT)?).map_err(|_| BAD)?;
        Ok(())
    }
}
fn target(s: &str) -> Result<usize> {
    TARGETS.iter().position(|&v| v == s).ok_or(BAD)
}

enum Output {
    Sealed(Vec<String>),
    Opened(Config),
    Scanned(String),
}
#[derive(Default)]
pub(super) struct Transfer {
    phase: u64,
    preview: Preview,
    frames: Vec<String>,
    count: usize,
    worker: Option<Receiver<Result<Output>>>,
    keep_preferences: bool,
    cancelled: Arc<AtomicBool>,
    error: Option<&'static str>,
    lang: Language,
}
impl Drop for Transfer {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release)
    }
}
impl Transfer {
    fn spawn(&mut self, task: impl FnOnce() -> Result<Output> + Send + 'static) -> Result<()> {
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("config-transfer".into())
            .spawn(move || {
                let _ = tx.send(task());
            })
            .map_err(|_| FAILED)?;
        self.worker = Some(rx);
        Ok(())
    }
    fn append(&mut self, text: &str) -> Result<()> {
        if text.len() > 128 * 1024 {
            return Err(LIMIT);
        }
        let mut all = self.frames.clone();
        all.extend(
            text.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(257)
                .map(String::from),
        );
        let batch = transfer::collect(&all)?;
        self.frames = batch.frames;
        self.count = batch.count;
        self.phase = if batch.complete { 4 } else { 3 };
        Ok(())
    }
    pub(super) fn poll(&mut self) {
        let Some(rx) = &self.worker else { return };
        let output = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(_) => Err(FAILED),
            Ok(v) => v,
        };
        self.worker = None;
        match output {
            Ok(Output::Sealed(list)) => {
                self.count = list.len();
                self.frames = list;
                self.preview = Default::default();
                self.phase = 2;
            }
            Ok(Output::Opened(c)) => {
                self.preview = Preview::new(c, self.lang);
                if self.keep_preferences {
                    for r in &mut self.preview.rows {
                        if matches!(
                            r.item,
                            Item::Mode | Item::Engine | Item::Selected | Item::Fallback
                        ) {
                            r.checked = Some(false);
                        }
                    }
                }
                self.frames.clear();
                self.phase = 5;
            }
            Ok(Output::Scanned(text)) => {
                if !text.is_empty() {
                    self.error = self.append(&text).err();
                }
            }
            Err(e) => self.error = Some(e),
        }
    }
    pub(super) fn set_error(&mut self, err: Option<&'static str>) {
        self.error = err
    }
    pub(super) fn number(&self, k: u64) -> u64 {
        match k {
            70000 => self.phase,
            70001 => self.preview.rows.len() as u64,
            70002 => self
                .preview
                .rows
                .iter()
                .filter(|r| r.checked == Some(true))
                .count() as u64,
            70003 => self.count as u64,
            70004 => self.frames.len() as u64,
            70005 => self.worker.is_some() as u64,
            70006 => self.error.is_some() as u64,
            _ => 0,
        }
    }
    fn node_field(&self, k: u64) -> String {
        let [single] = self.preview.cfg.nodes.as_slice() else {
            return String::new();
        };
        let Ok(n) = single.parse() else {
            return String::new();
        };
        match k {
            // Only a user-requested plain preview can yield credential bytes.
            70008 | 70009 if self.phase == 7 => {
                let Some(url) = n.share_link().map(Zeroizing::new) else {
                    return String::new();
                };
                if k == 70008 {
                    url.to_string()
                } else {
                    quick_rules::bitmap(&url)
                }
            }
            70010 => {
                if n.host.contains(':') {
                    format!("[{}]:{}", n.host, n.port)
                } else {
                    format!("{}:{}", n.host, n.port)
                }
            }
            70011 => format!("{}  ·  {}  ·  {}", n.protocol, n.transport, n.security)
                .to_ascii_uppercase(),
            70012 => mimo_engine::edit::sni(&n)
                .filter(|s| s.len() <= 253 && !s.contains("://"))
                .unwrap_or_default()
                .to_owned(),
            70013 => {
                crate::node_display_name(&n).unwrap_or_else(|| self.lang.menu().node.to_owned())
            }
            _ => String::new(),
        }
    }
    pub(super) fn display(&self, k: u64, i: usize, l: Language) -> String {
        if matches!(self.phase, 6 | 7) && (70008..=70013).contains(&k) {
            return self.node_field(k);
        }
        if k == 70006 {
            return self
                .error
                .map(|e| localized_error(l, e))
                .unwrap_or_default();
        }
        if (70003..=70005).contains(&k) && self.phase == 2 {
            if k == 70005 {
                return self.frames.join("\n");
            }
            let Some(frame) = self.frames.get(i) else {
                return String::new();
            };
            return if k == 70004 {
                quick_rules::bitmap(frame)
            } else {
                frame.clone()
            };
        }
        let Some(r) = self.preview.rows.get(i) else {
            return String::new();
        };
        match k {
            70000 => r.title.clone(),
            70001 => r.detail.clone(),
            70002 => match r.checked {
                Some(true) => "1",
                Some(false) => "0",
                None => "2",
            }
            .into(),
            70007 => match r.item {
                Item::Node(_) => "node",
                Item::Url(_) => "subscription",
                Item::Group(_) => "group",
                Item::Rule(_) => "rule",
                Item::Fallback => "fallback",
                Item::Mode => "mode",
                Item::Engine => "engine",
                Item::Selected => "selected",
            }
            .into(),
            _ => String::new(),
        }
    }
}
impl Session {
    pub(super) fn transfer_action(&mut self, op: u64, idx: usize, text: &str) -> Result<()> {
        if op == 70001 {
            self.transfer = Default::default();
            return Ok(());
        }
        let t = &mut self.transfer;
        if t.worker.is_some() {
            return Err(BUSY);
        }
        t.lang = self.language;
        match (op, t.phase) {
            (70000, _) => {
                *t = Default::default();
                t.lang = self.language;
                t.phase = 1;
                t.preview = Preview::from_profile(&self.profile, t.lang);
            }
            // Capture only the requested node. Exclude the source URL, even
            // when the node belongs to a subscription. Don't touch pending.
            (70009, 0) => {
                if text.parse::<u64>().ok() != Some(self.revision) {
                    return Err(BAD);
                }
                let node = self.profile.nodes.get(idx).ok_or(BAD)?;
                let mut cfg = Config::default();
                cfg.nodes.push(Node {
                    name: node.name.clone(),
                    link: node.outbound.to_string(),
                    source: None,
                });
                // Sharing must never normalize away unknown settings.
                if cfg.nodes[0].parse()?.outbound != node.outbound {
                    return Err(BAD);
                }
                t.preview = Preview::new(cfg, t.lang);
                t.phase = 6;
            }
            (70010, 6) => t.phase = 7,
            (70011, 7) => t.phase = 6,
            (70002, 1 | 5) => t.preview.toggle(idx)?,
            (70003, 1 | 5) => {
                for r in &mut t.preview.rows {
                    if r.checked.is_some() {
                        r.checked = Some(idx == 1)
                    }
                }
            }
            (70004, 1 | 6) => {
                let cfg = t.preview.chosen()?;
                let pw = Zeroizing::new(text.to_owned());
                t.spawn(move || transfer::seal(cfg, &pw).map(Output::Sealed))?;
            }
            (70005, 0 | 3 | 4) => {
                if text.is_empty() || t.phase != 3 {
                    *t = Default::default();
                    t.phase = 3;
                    t.lang = self.language;
                    let p = &self.profile;
                    t.keep_preferences = p.url.is_some()
                        || !p.nodes.is_empty()
                        || !p.lists.is_empty()
                        || !p.rules.is_empty()
                        || p.mode != 0
                        || p.engine.0.is_some();
                }
                if !text.is_empty() {
                    t.append(text)?;
                }
            }
            (70006, 3) => {
                let cancelled = t.cancelled.clone();
                t.spawn(move || crate::transfer_scan::scan(idx, &cancelled).map(Output::Scanned))?;
            }
            (70007, 4) => {
                let frames = t.frames.clone();
                let pw = Zeroizing::new(text.to_owned());
                t.spawn(move || transfer::open(&frames, &pw).map(Output::Opened))?;
            }
            (70008, 5) => {
                if self.pending.is_some()
                    || self.core.is_some()
                    || self.system.is_some()
                    || self.tun
                    || self.debug.running()
                {
                    return Err(BUSY);
                }
                let mut profile = self.profile.clone();
                profile.merge_config(&t.preview.chosen()?)?;
                self.profile = profile;
                self.transfer = Default::default();
                self.revision += 1;
                self.changed = true;
                self.editor = None;
                self.latency = None;
                self.clear_list_draft();
                self.filter("");
                self.notice("已匯入所選設定，請到本機保險庫儲存。", false);
            }
            _ => return Err(BAD),
        }
        Ok(())
    }
}
fn localized_error(l: Language, e: &str) -> String {
    if l == Language::Hant {
        return e.into();
    }
    let (hans, en) = match e {
        BUSY => (
            "请先停止本机代理并等待工作完成。",
            "Stop the local proxy and wait for other operations first.",
        ),
        CONFLICT => (
            "同名分组或规则冲突，请取消勾选或先重命名。",
            "Conflicting rules or group names. Deselect them or rename the existing group.",
        ),
        LIMIT => (
            "已超过本机上限，请减少导入项目。",
            "Local limit reached. Import fewer items.",
        ),
        EMPTY => ("请先勾选项目。", "Select items first."),
        "密碼錯誤或設定碼已損壞。" => (
            "密码错误或二维码已损坏。",
            "Wrong password or damaged code.",
        ),
        "請輸入至少 10 個字元且不超過 128 位元組的密碼。" => (
            "密码至少 10 个字符，最多 128 字节。",
            "Use at least 10 characters, up to 128 UTF-8 bytes.",
        ),
        "設定太大，請分批分享。" => (
            "配置过大，请分批分享。",
            "Too large. Share in smaller batches.",
        ),
        "請勿混合不同批次的設定碼。" => (
            "请勿混合不同批次的二维码。",
            "Do not mix QR codes from different batches.",
        ),
        crate::transfer_scan::CAMERA => (
            "无法使用相机，请检查权限或从图片导入。",
            "Camera unavailable. Check permissions or import an image.",
        ),
        crate::transfer_scan::IMAGE => (
            "请使用有效的 .mimoconfig 文件或清晰的 PNG、JPEG 二维码。",
            "Choose a valid .mimoconfig file or clear PNG or JPEG QR image.",
        ),
        _ => (
            "无法处理配置，请检查内容。",
            "Unable to read this configuration. Check the selected items or code.",
        ),
    };
    l.pick(e, hans, en).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Config {
        let mut c = Config::default();
        c.subscriptions
            .push("https://feed.example.test/path?private=redacted".into());
        c.nodes.push(Node {
            name: "QA".into(),
            link: format!(
                "{}://{}@node.example.test:443?security=tls",
                "vless", "00000000-0000-4000-a000-000000000001"
            ),
            source: Some(c.subscriptions[0].clone()),
        });
        c.selected = Some(0);
        c.engine = Some("rust-lite".into());
        c.mode = Some(1);
        c.rules.push("DOMAIN,one.example.test,REJECT".into());
        c.groups.push(RuleGroup {
            name: "Tools".into(),
            enabled: true,
            suffix: true,
            entries: vec!["example.test".into()],
            action: "PROXY".into(),
        });
        c.fallback = Some("DIRECT".into());
        c.order = Some(vec![-1, 0]);
        c
    }
    #[test]
    fn full_label_is_available_only_in_explicit_single_node_preview() {
        let mut s = Session::new();
        s.profile.merge_config(&fixture()).unwrap();
        let name = "🪁".repeat(256);
        s.profile.nodes[0].name = name.clone();
        assert!(s.display(70013, 0).is_empty());
        s.act(70009, 0, "0").unwrap();
        assert_eq!(s.display(70013, 0), name);
        assert!(s.display(70008, 0).is_empty());
        s.act(70010, 0, "").unwrap();
        assert_eq!(s.display(70013, 0), name);
        s.act(70011, 0, "").unwrap();
        assert_eq!(s.display(70013, 0), name);
        s.act(70000, 0, "").unwrap();
        assert!(s.display(70013, 0).is_empty());
    }
    #[test]
    fn single_node_sharing_during_start_preserves_selection_and_pending_work() {
        let mut s = Session::new();
        s.profile.merge_config(&fixture()).unwrap();
        let other = mimo_engine::edit::update(
            &s.profile.nodes[0],
            "B",
            "edge.test",
            8443,
            Some("example.net"),
            None,
        )
        .unwrap();
        s.profile.nodes.push(other);
        let original = serde_json::to_vec(&s.profile).unwrap();
        let (tx, pending) = crate::PendingWork::channel(None);
        s.pending = Some(pending);
        s.act(70009, 1, "999").unwrap();
        assert_eq!(s.value(70000), 0);
        s.act(70009, 1, "0").unwrap();
        assert_eq!(s.value(70000), 6);
        assert_eq!(s.display(70010, 0), "edge.test:8443");
        assert_eq!(s.display(70012, 0), "example.net");
        assert!(s.display(70008, 0).is_empty() && s.display(70009, 0).is_empty());
        let cfg = s.transfer.preview.chosen().unwrap();
        assert_eq!(cfg.nodes.len(), 1);
        assert!(
            cfg.nodes[0].source.is_none() && cfg.rules.is_empty() && cfg.subscriptions.is_empty()
        );
        assert!(cfg.selected.is_none() && cfg.mode.is_none() && cfg.engine.is_none());
        s.act(70010, 0, "").unwrap();
        let url = s.display(70008, 0);
        assert!(
            url.starts_with("vless://")
                && url.contains("@edge.test:8443")
                && !url.contains("private")
        );
        assert_eq!(s.display(70009, 0), quick_rules::bitmap(&url));
        s.act(70011, 0, "").unwrap();
        assert!(s.display(70008, 0).is_empty());
        s.act(70001, 0, "").unwrap();
        assert_eq!(s.value(70000), 0);
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), original);
        assert!(s.pending.is_some() && !s.changed);
        assert!(tx.send(Ok(crate::Done::Latency(28))).is_ok());
        s.poll();
        assert_eq!(s.latency, Some(28));
    }

    #[test]
    fn preview_is_redacted_atomic_with_selective_sources_and_saved_rule_order() {
        let c = fixture();
        let mut p = Profile::default();
        p.merge_config(&c).unwrap();
        assert_eq!(
            p.effective_rules().unwrap(),
            "DOMAIN-SUFFIX,example.test,PROXY\nDOMAIN,one.example.test,REJECT\nMATCH,DIRECT"
        );
        let mut preview = Preview::from_profile(&p, Language::En);
        assert!(
            preview
                .rows
                .iter()
                .all(|r| !r.title.contains("private") && !r.detail.contains("redacted"))
        );
        assert_eq!(preview.chosen().unwrap().sequence(), vec![-1, 0]);
        preview.toggle(1).unwrap();
        let subset = preview.chosen().unwrap();
        assert!(subset.subscriptions.is_empty() && subset.nodes[0].source.is_none());
        let mut imported = Profile::default();
        imported.merge_config(&subset).unwrap();
        assert!(imported.url.is_none() && imported.nodes.len() == 1);
        let mut s = Session::new();
        s.profile = p;
        let mut conflict = fixture();
        conflict.groups[0].enabled = false;
        s.transfer.phase = 5;
        s.transfer.preview = Preview::new(conflict, s.language);
        let original = serde_json::to_vec(&s.profile).unwrap();
        assert_eq!(s.transfer_action(70008, 0, ""), Err(CONFLICT));
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), original);
        s.transfer_action(70001, 0, "").unwrap();
        assert_eq!(s.value(70000), 0);
        assert!(!s.changed);
    }
    #[test]
    fn offline_subscription_only_survives_a_new_source_and_can_be_activated() {
        let mut c = Config::default();
        c.subscriptions = fixture().subscriptions.clone();
        let mut p = Profile::default();
        p.merge_config(&c).unwrap();
        p.install(
            vec![fixture().nodes[0].parse().unwrap()],
            None,
            Default::default(),
        )
        .unwrap();
        assert_eq!(
            p.history[0].url.as_deref(),
            Some(c.subscriptions[0].as_str())
        );
    }
}
