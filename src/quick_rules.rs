//! Named desktop lists are stored separately from manual rows. Compile them
//! just before MATCH, keeping exceptions and desktop-only rules intact.
use crate::{Profile, Session, policy};
use mimo_engine::routing;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, net::IpAddr};

#[path = "rule_qr.rs"]
mod rule_qr;
pub(super) use rule_qr::QrPreview;
pub(super) use rule_qr::bitmap;

pub(super) const MAX_QR_LINK: usize = 1800;
const MAX_GROUPS: usize = 16;
const MAX_BYTES: usize = 128 * 1024;
pub(super) const TARGETS: [&str; 4] = ["AUTO", "DIRECT", "PROXY", "REJECT"];
const LABELS: [&str; 4] = ["自動", "直連", "代理", "封鎖"];

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct List {
    pub name: String,
    pub enabled: bool,
    pub(super) kind: usize,
    pub(super) action: usize,
    pub(super) entries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) binding: Option<String>,
    // iOS can place individual exceptions after a group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) before_manual: Option<usize>,
}

pub(super) struct Change {
    groups: Vec<List>,
    manual: String,
    message: String,
    keep_draft: bool,
}

impl Change {
    pub(super) fn commit(self, session: &mut Session) -> String {
        session.profile.lists = self.groups;
        session.profile.rules = self.manual;
        session.profile.mode = 1;
        session.changed = true;
        if !self.keep_draft {
            session.clear_list_draft();
        }
        self.message
    }
}

pub(crate) fn split_final(text: &str) -> (&str, &str) {
    let (before, last) = text.rsplit_once('\n').unwrap_or(("", text));
    if last
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .eq_ignore_ascii_case("MATCH")
    {
        (before, last)
    } else {
        (text, "")
    }
}

pub(crate) fn insert(text: &str, additions: &str) -> String {
    let (before, last) = split_final(text);
    [before, additions, last]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn fallback(text: &str) -> usize {
    let last = split_final(text).1;
    let tag = last.split(',').nth(1).unwrap_or_default().trim();
    if tag.eq_ignore_ascii_case("BLOCK") {
        return 3;
    }
    TARGETS
        .iter()
        .position(|v| tag.eq_ignore_ascii_case(v))
        .unwrap_or(0)
}

pub(super) fn with_fallback(text: &str, index: usize) -> Result<String, String> {
    let action = TARGETS.get(index).ok_or("請選擇其餘連線的處理方式。")?;
    let before = split_final(text).0;
    if index == 0 {
        Ok(before.to_owned())
    } else {
        Ok(insert(before, &format!("MATCH,{action}")))
    }
}

impl List {
    fn entries(kind: usize, input: &str) -> Result<Vec<String>, String> {
        if kind > 2 || input.len() > MAX_BYTES {
            return Err("單一清單最多 128 KiB。".into());
        }
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        for line in input.trim_start_matches('\u{feff}').lines() {
            let line = line.trim().trim_end_matches('\\').trim();
            if line.starts_with('#') {
                continue;
            }
            for raw in line.split([',', '，', ';', '；']) {
                let value = raw.trim();
                if value.is_empty() {
                    continue;
                }
                let invalid = || {
                    format!(
                        "清單第 {} 項無效，請輸入網域、IP 或 CIDR。",
                        values.len() + 1
                    )
                };
                let item = if kind == 2 {
                    value.to_owned()
                } else if let Ok(ip) = value.parse::<IpAddr>() {
                    ip.to_string()
                } else if let Some((prefix, bits)) = value.split_once('/') {
                    let network = prefix.parse::<IpAddr>().map_err(|_| invalid())?;
                    let bits = bits.parse::<u8>().map_err(|_| invalid())?;
                    format!("{network}/{bits}")
                } else {
                    if value.contains('%') || value.chars().any(char::is_control) {
                        return Err(invalid());
                    }
                    let url::Host::Domain(host) = url::Host::parse(value).map_err(|_| invalid())?
                    else {
                        return Err(invalid());
                    };
                    host.strip_suffix('.').unwrap_or(&host).to_owned()
                };
                if seen.insert(item.clone()) {
                    values.push(item);
                    if values.len() > 4096 {
                        return Err("每組最多 4096 個項目。".into());
                    }
                }
            }
        }
        if values.is_empty() {
            return Err("請先輸入清單內容。".into());
        }
        if values.join(", ").len() > MAX_BYTES {
            return Err("整理後的清單超過 128 KiB。".into());
        }
        Ok(values)
    }

    fn lines(&self) -> Result<String, String> {
        if self.kind > 2
            || !(1..=3).contains(&self.action)
            || self.name.is_empty()
            || self.name.chars().count() > 32
            || self.name.chars().any(char::is_control)
        {
            return Err("請輸入 1 至 32 個字元的群組名稱及有效動作。".into());
        }
        let mut rows = Vec::new();
        for value in &self.entries {
            if value.contains([',', '\r', '\n']) {
                return Err("清單格式有誤。".into());
            }
            let action = TARGETS[self.action];
            let kind = if self.kind == 2 {
                "PROCESS-NAME"
            } else if let Ok(ip) = value.parse::<IpAddr>() {
                rows.push(if ip.is_ipv4() {
                    format!("IP-CIDR,{ip}/32,{action}")
                } else {
                    format!("IP-CIDR6,{ip}/128,{action}")
                });
                continue;
            } else if value.contains('/') {
                if value.contains(':') {
                    "IP-CIDR6"
                } else {
                    "IP-CIDR"
                }
            } else if self.kind == 1 {
                "DOMAIN-SUFFIX"
            } else {
                "DOMAIN"
            };
            rows.push(format!("{kind},{value},{action}"));
        }
        Ok(rows.join("\n"))
    }

    pub fn process(&self) -> bool {
        self.enabled && self.kind == 2
    }
    pub fn code(&self) -> u64 {
        100 * self.enabled as u64 + (10 * self.kind + self.action) as u64
    }
    pub fn content(&self) -> String {
        self.entries.join(", ")
    }
    pub fn summary(&self) -> String {
        let label = ["完整網域 / IP", "含子網域 / IP", "程式名稱"]
            .get(self.kind)
            .unwrap_or(&"未知");
        let action = LABELS.get(self.action).unwrap_or(&"未知");
        format!("{action}   ·   {label}   ·   {} 項", self.entries.len())
    }
}

pub(crate) fn combined(manual: &str, lists: &[List]) -> Result<String, String> {
    let mut additions = Vec::new();
    let mut bytes = manual.len();
    if lists.len() > MAX_GROUPS {
        return Err("最多保留 16 組清單。".into());
    }
    for list in lists.iter().filter(|g| g.enabled) {
        let group = list.lines()?;
        bytes += group.len() + usize::from(bytes > 0);
        if bytes > 256 * 1024 {
            return Err("啟用的規則合計超過 256 KiB。".into());
        }
        additions.push(group);
    }
    if lists.iter().all(|l| l.before_manual.is_none()) {
        return Ok(insert(manual, &additions.join("\n")));
    }
    let (before, last) = split_final(manual);
    let mut rows = before.lines().peekable();
    let mut used = 0;
    let mut full = Vec::new();
    for (group, lines) in lists.iter().filter(|l| l.enabled).zip(additions) {
        let end = group.before_manual.unwrap_or(usize::MAX);
        while used < end
            && let Some(row) = rows.next()
        {
            if !row.trim().is_empty() && !row.trim_start().starts_with('#') {
                used += 1
            }
            full.push(row.to_owned());
        }
        full.push(lines);
    }
    full.extend(rows.map(str::to_owned));
    if !last.is_empty() {
        full.push(last.to_owned());
    }
    Ok(full.join("\n"))
}

impl Profile {
    pub fn effective_rules(&self) -> Result<String, String> {
        combined(&self.rules, &self.lists)
    }

    pub fn merge_manual(&self, incoming: &str) -> Result<String, String> {
        let current = self.effective_rules()?;
        let merged = routing::merge(&current, incoming)?;
        let offset = split_final(&current).0.lines().count();
        let additions = split_final(&merged)
            .0
            .lines()
            .skip(offset)
            .collect::<Vec<_>>()
            .join("\n");
        Ok(insert(&self.rules, &additions))
    }
}

impl Session {
    pub(super) fn clear_list_draft(&mut self) {
        self.list_draft.clear();
        self.qr_preview = QrPreview::default();
    }

    pub fn list_action(&mut self, op: u64, index: usize, input: &str) -> Result<(), String> {
        // Preview and per-row edits never write to the profile or switch modes.
        if op == 61 {
            return self.preview_group_qr(input);
        }
        if matches!(op, 58 | 59) {
            if op == 59 {
                if index >= self.list_draft.len() {
                    return Err("請重新預覽清單。".into());
                }
                if input.is_empty() {
                    self.list_draft.remove(index);
                    self.qr_preview = QrPreview::default();
                    self.notice("已從預覽移除項目。", false);
                    return Ok(());
                }
            }
            let (kind, entries) = if op == 58 {
                (index, List::entries(index, input)?)
            } else {
                let (kind, item) = input.split_once('\n').ok_or("缺少項目。")?;
                let kind = kind.parse().map_err(|_| "請選擇比對方式。")?;
                let mut update = self.list_draft.clone();
                update[index] = item.to_owned();
                if List::entries(kind, item)?.len() != 1 {
                    return Err("一次只能修改一項。".into());
                }
                (kind, List::entries(kind, &update.join("\n"))?)
            };
            let preview = List {
                binding: None,
                before_manual: None,
                name: "預覽".into(),
                enabled: true,
                kind,
                action: 2,
                entries,
            };
            policy::validate(&preview.lines()?)?;
            self.list_draft = preview.entries;
            self.qr_preview = QrPreview::default();
            self.notice(
                &format!(
                    "清單共 {} 項，已略過重複內容。按「套用群組」才生效。",
                    self.list_draft.len()
                ),
                false,
            );
            return Ok(());
        }
        // Live toggles/reorder/fallback require an explicit action from the
        // confirmed UI or a current tray snapshot. Legacy edit IDs stay inert.
        let quick = matches!(op, 76901..=76904);
        if quick && self.profile.mode != 1 {
            return Err(self
                .language
                .pick(
                    "請先切換至規則模式。",
                    "请先切换至规则模式。",
                    "Switch to Rules mode first.",
                )
                .into());
        }
        if (op == 60 || matches!(op, 76902..=76904)) && self.core.is_none() {
            return Err("本機代理已停止，請重新按「套用群組」。".into());
        }
        let reconnect = op == 60 || (quick && self.core.is_some());
        let op = match op {
            76901 => 47,
            76902 => 48,
            76903 => 49,
            76904 => 57,
            other => other,
        };
        let mut groups = self.profile.lists.clone();
        let mut manual = self.profile.rules.clone();
        let missing = "找不到此群組。請重新開啟清單。";
        let message = match op {
            46 | 60 => {
                let mut fields = input.splitn(4, '\n');
                // Legacy clients send just the kind. Newer clients may commit
                // the group and its global fallback together after confirmation.
                let header = fields.next().unwrap_or_default();
                let (header, choice) = header
                    .split_once(';')
                    .map_or((header, None), |(h, c)| (h, Some(c)));
                let kind = if let Some((kind, other)) = header.split_once(',') {
                    let index = other.parse().map_err(|_| "請選擇其餘連線的處理方式。")?;
                    manual = with_fallback(&manual, index)?;
                    kind
                } else {
                    header
                };
                let kind = kind.parse().map_err(|_| "請選擇比對方式。")?;
                let action = fields
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or("請選擇動作。")?;
                let name = fields.next().unwrap_or_default().trim().to_owned();
                let entries = List::entries(kind, fields.next().unwrap_or_default())?;
                let new = List {
                    binding: if action != 2 {
                        None
                    } else {
                        match choice {
                            Some("") => None,
                            Some(token) => Some(
                                self.profile
                                    .resolve_binding(token)
                                    .ok_or("指定的節點已變更，請重新選擇。")?,
                            ),
                            None => groups.get(index).and_then(|g| g.binding.clone()),
                        }
                    },
                    before_manual: groups.get(index).and_then(|g| g.before_manual),
                    name,
                    kind,
                    action,
                    entries,
                    enabled: groups.get(index).is_none_or(|g| g.enabled),
                };
                if groups
                    .iter()
                    .enumerate()
                    .any(|(i, g)| i != index && g.name.eq_ignore_ascii_case(&new.name))
                {
                    return Err("群組名稱已使用，請換一個名稱。".into());
                }
                policy::validate(&new.lines()?)?;
                let count = new.entries.len();
                let enabled = new.enabled;
                if index == groups.len() {
                    groups.push(new);
                } else {
                    *groups.get_mut(index).ok_or(missing)? = new;
                }
                format!(
                    "已更新 {count} 項{}，請到本機保險庫儲存。",
                    if enabled { "" } else { "（群組已停用）" }
                )
            }
            47 => {
                let group = groups.get_mut(index).ok_or(missing)?;
                group.enabled = !group.enabled;
                if group.enabled {
                    self.language
                        .pick("已啟用群組。", "已启用分组。", "Group enabled.")
                } else {
                    self.language
                        .pick("已停用群組。", "已停用分组。", "Group disabled.")
                }
                .to_owned()
            }
            48 => {
                if index >= groups.len() {
                    return Err(missing.into());
                }
                groups.remove(index);
                self.language
                    .pick("已移除群組。", "已移除分组。", "Group removed.")
                    .to_owned()
            }
            49 => {
                manual = with_fallback(&manual, index)?;
                self.language
                    .pick(
                        &format!("其餘連線已設為{}。", LABELS[index]),
                        &format!(
                            "其余连接已设为{}。",
                            ["自动", "直连", "代理", "封锁"][index]
                        ),
                        &format!(
                            "Fallback set to {}.",
                            ["Auto", "Direct", "Proxy", "Block"][index]
                        ),
                    )
                    .to_owned()
            }
            57 => {
                if index == 0 || index >= groups.len() {
                    return Err(missing.into());
                }
                let positions = (groups[index - 1].before_manual, groups[index].before_manual);
                groups.swap(index, index - 1);
                groups[index - 1].before_manual = positions.0;
                groups[index].before_manual = positions.1;
                self.language
                    .pick(
                        "已調整群組優先順序。",
                        "已调整分组优先顺序。",
                        "Group priority updated.",
                    )
                    .to_owned()
            }
            _ => return Err("未知群組操作。".into()),
        };
        let effective = combined(&manual, &groups)?;
        policy::validate(&effective)?;
        if matches!(op, 46 | 60) || op == 47 && groups[index].enabled {
            self.profile.validate_group_nodes(&groups[index..=index])?;
        }
        let change = Change {
            groups,
            manual,
            message,
            keep_draft: quick,
        };
        if reconnect {
            self.available = crate::installed();
            let plan = self.profile.plan_for(
                self.profile.engine,
                self.available,
                self.observing,
                self.tun,
                Some((&change.manual, &change.groups)),
            )?;
            let launch = self.make_launch(self.profile.engine, plan)?;
            #[cfg(windows)]
            let launch = {
                let mut launch = launch;
                if self.system.is_some() {
                    launch.pac_script = self
                        .profile
                        .system_policy
                        .group_script(&self.profile, &effective)?;
                }
                launch
            };
            return self.restart(launch, Some(change));
        }
        let message = change.commit(self);
        self.notice(&message, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_requires_a_live_idle_local_proxy_and_preserves_the_draft() {
        let mut s = Session::new();
        let edit = "1,1\n2\nWork\nexample.test";
        s.act(58, 1, "example.test").unwrap();
        s.apply(60, 0, edit.as_bytes());
        assert!(s.error && s.status.contains("已停止"));
        s.tun = true;
        assert!(s.act(60, 0, edit).unwrap_err().contains("已停止"));
        s.tun = false;
        let (_tx, pending) = crate::PendingWork::channel(None);
        s.pending = Some(pending);
        for op in [46, 58, 59, 60, 61] {
            assert!(s.act(op, 0, edit).unwrap_err().contains("等待"));
        }
        assert_eq!(s.display(83, 0), "example.test");
        assert!(!s.changed && s.profile.lists.is_empty() && s.profile.rules.is_empty());
    }

    #[test]
    #[ignore = "set MIMOTRIP_XRAY_RUST to a trusted Rust Lite executable"]
    fn live_group_validation_reconnect_and_rollback_on_one_loopback_port() {
        use mimo_engine::{Engine, Selection};
        use std::{
            net::{Ipv4Addr, TcpListener, UdpSocket},
            time::{Duration, Instant},
        };

        fn wait(s: &mut Session) {
            let deadline = Instant::now() + Duration::from_secs(15);
            while s.pending.is_some() {
                assert!(Instant::now() < deadline, "{}", s.status);
                std::thread::sleep(Duration::from_millis(10));
                s.poll();
            }
        }

        assert!(std::env::var_os("MIMOTRIP_XRAY_RUST").is_some());
        let local = Ipv4Addr::LOCALHOST;
        let upstream = TcpListener::bind((local, 0)).unwrap();
        let port = {
            let tcp = TcpListener::bind((local, 0)).unwrap();
            let port = tcp.local_addr().unwrap().port();
            UdpSocket::bind((local, port)).unwrap();
            port
        };
        let mut s = Session::new();
        s.profile.nodes = crate::session_tests::loopback_nodes(&upstream);
        s.profile.engine = Selection(Some(Engine::RustLite));
        s.profile.port = port;
        let outbound = s.profile.nodes[0].outbound.clone();
        s.act(4, 0, "").unwrap();
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        let original = s.core.as_ref().unwrap().0.id();
        let before = serde_json::to_vec(&s.profile).unwrap();
        s.act(58, 1, "preview.test").unwrap();
        s.act(59, 0, "1\nexample.test").unwrap();
        let edit = "1,1\n2\nWork\nexample.test";
        for op in [46, 47, 48, 49, 57] {
            assert!(s.act(op, 0, edit).is_err());
        }
        assert!(s.act(60, 0, "1,1\n2\nWork\ninvalid/path").is_err());
        // A valid process rule still cannot run on the selected Rust Lite engine.
        assert!(s.act(60, 0, "2,1\n2\nWork\napp.exe").is_err());
        assert_eq!(s.core.as_ref().unwrap().0.id(), original);
        assert!(s.pending.is_none() && !s.changed);
        assert_eq!(s.display(83, 0), "example.test");
        s.act(60, 0, edit).unwrap();
        assert!(s.pending.is_some() && !s.changed);
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), before);
        wait(&mut s);
        assert!(!s.error && s.changed, "{}", s.status);
        assert_ne!(s.core.as_ref().unwrap().0.id(), original);
        assert_eq!((s.value(2), s.value(3), s.value(12)), (port.into(), 1, 1));
        assert!(s.list_draft.is_empty());
        assert_eq!(
            s.profile.effective_rules().unwrap(),
            "DOMAIN-SUFFIX,example.test,PROXY\nMATCH,DIRECT"
        );
        let live = s.core.as_ref().unwrap().0.id();
        s.act(61, 0, &s.display(94, 0)).unwrap();
        assert_eq!(s.display(83, 0), "example.test");
        assert_eq!(s.core.as_ref().unwrap().0.id(), live);
        assert!(s.pending.is_none());
        s.act(60, 0, "0,3\n1\nEdited\n127.0.0.1").unwrap();
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        assert_eq!(s.display(80, 0), "Edited");
        assert_eq!(s.value(81), 3);
        assert_eq!(s.profile.nodes[0].outbound, outbound);
        // The mock upstream never replies. Only the new DIRECT exception
        // for 127.0.0.1 can deliver the loopback transfer.
        mimo_engine::bench::transfer(port).unwrap();

        // Simulate a binary disappearing after planning, before spawning.
        let before = serde_json::to_vec(&s.profile).unwrap();
        s.changed = false;
        s.act(58, 0, "retry.test").unwrap();
        let mut launch = s.launch(s.profile.engine, Some("MATCH,DIRECT")).unwrap();
        let dir = tempfile::tempdir().unwrap();
        launch.path = dir.path().join("missing");
        let change = Change {
            groups: vec![],
            manual: "MATCH,DIRECT".into(),
            message: String::new(),
            keep_draft: false,
        };
        s.restart(launch, Some(change)).unwrap();
        wait(&mut s);
        assert!(s.error && !s.changed && s.status.contains("已還原"));
        assert_eq!(s.display(83, 0), "retry.test");
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), before);
        assert_eq!((s.value(2), s.value(3)), (port.into(), 1));
        mimo_engine::bench::transfer(port).unwrap();
        s.act(99, 0, "").unwrap();
        TcpListener::bind((local, port)).unwrap();
    }

    #[test]
    fn group_and_fallback_commit_together_or_not_at_all() {
        let mut session = Session::new();
        session
            .act(14, 0, "DOMAIN,local.test,REJECT\nMATCH,PROXY")
            .unwrap();
        session.act(46, 0, "1,1\n2\nAI\nexample.test").unwrap();
        assert_eq!(
            session.profile.effective_rules().unwrap(),
            "DOMAIN,local.test,REJECT\nDOMAIN-SUFFIX,example.test,PROXY\nMATCH,DIRECT"
        );
        let before = serde_json::to_vec(&session.profile).unwrap();
        session.changed = false;
        for invalid in [
            "0,4\n2\nNew\nb.test",
            "1,3\n2\nAI\nbad/path",
            "0,0\n2\n\nexample.test",
            "0,1,2\n2\nAI\nb.test",
        ] {
            assert!(session.act(46, 0, invalid).is_err());
            assert!(!session.changed);
            assert_eq!(serde_json::to_vec(&session.profile).unwrap(), before);
        }
        session.act(46, 0, "0\n2\nAI\nb.test").unwrap();
        assert_eq!(session.value(81), 1);
        session.act(46, 0, "0,0\n2\nAI\nb.test").unwrap();
        assert_eq!(session.value(81), 0);
        assert_eq!(session.profile.rules, "DOMAIN,local.test,REJECT");
    }

    #[test]
    fn lists_keep_manual_exceptions_first_and_fallback_last() {
        let mut session = Session::new();
        session
            .act(14, 0, "DOMAIN,admin.test,DIRECT\nMATCH,REJECT")
            .unwrap();
        session
            .act(
                46,
                0,
                "1\n2\nAI\nExample.TEST.,\\\nexample.test，192.0.2.8;::1\n10.0.0.0/8",
            )
            .unwrap();
        assert_eq!(session.value(81), 3);
        assert_eq!(session.value(100), 112);
        assert_eq!(session.value(13), 1);
        session.act(49, 1, "").unwrap();
        assert_eq!(
            session.profile.effective_rules().unwrap(),
            "DOMAIN,admin.test,DIRECT\nDOMAIN-SUFFIX,example.test,PROXY\nIP-CIDR,192.0.2.8/32,PROXY\nIP-CIDR6,::1/128,PROXY\nIP-CIDR,10.0.0.0/8,PROXY\nMATCH,DIRECT"
        );
        let text = session.display(65, 0);
        session.act(41, 0, &text).unwrap();
        assert_eq!(
            session.profile.rules,
            "DOMAIN,admin.test,DIRECT\nMATCH,DIRECT"
        );
        session.act(14, 1, "DOMAIN,b.test,REJECT").unwrap();
        assert!(
            session
                .profile
                .rules
                .ends_with("DOMAIN,b.test,REJECT\nMATCH,DIRECT")
        );
        session.act(15, 0, "").unwrap();
        assert_eq!(session.profile.rules, "MATCH,DIRECT");
        assert_eq!(session.value(80), 1);
        session.act(49, 0, "").unwrap();
        assert!(session.profile.rules.is_empty());
        assert!(
            session
                .profile
                .effective_rules()
                .unwrap()
                .starts_with("DOMAIN-SUFFIX,")
        );
    }

    #[test]
    fn group_edits_and_order_roundtrip_as_part_of_the_profile() {
        let mut session = Session::new();
        let legacy = serde_json::to_string(&session.profile).unwrap();
        assert!(!legacy.contains("lists"));
        assert!(
            serde_json::from_str::<Profile>(&legacy)
                .unwrap()
                .lists
                .is_empty()
        );
        session.act(46, 0, "0\n2\nAI\napi.example.test").unwrap();
        session
            .act(46, 1, "2\n3\nApps\nExample App.exe, Firefox")
            .unwrap();
        session.act(57, 1, "").unwrap();
        assert_eq!(session.value(35), 1);
        assert!(
            session
                .profile
                .effective_rules()
                .unwrap()
                .starts_with("PROCESS-NAME,Example App.exe,REJECT")
        );
        assert_eq!(session.display(65, 0), "DOMAIN,api.example.test,PROXY");
        session.act(47, 0, "").unwrap();
        session.act(46, 0, "2\n1\nLocal\nNotepad.exe").unwrap();
        assert_eq!(session.value(35), 0);
        let bytes = serde_json::to_vec(&session.profile).unwrap();
        session.profile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(session.display(80, 0), "Local");
        assert_eq!(
            session.profile.effective_rules().unwrap(),
            "DOMAIN,api.example.test,PROXY"
        );
        session.act(47, 0, "").unwrap();
        session.act(48, 1, "").unwrap();
        assert_eq!(
            session.profile.effective_rules().unwrap(),
            "PROCESS-NAME,Notepad.exe,DIRECT"
        );
    }

    #[test]
    fn review_and_invalid_input_never_change_saved_rules() {
        let mut session = Session::new();
        session.act(46, 0, "0\n2\nAI\na.test").unwrap();
        session.changed = false;
        let before = serde_json::to_vec(&session.profile).unwrap();
        let list = (0..600)
            .map(|i| format!("site{i}.test"))
            .collect::<Vec<_>>()
            .join("\n");
        session.act(58, 0, &list).unwrap();
        assert_eq!(session.value(82), 600);
        assert!(session.display(83, 0).ends_with(", site599.test"));
        session.act(59, 599, "0\nexample.test").unwrap();
        assert_eq!(session.display(86, 599), "example.test");
        assert!(session.act(59, 599, "0\n192.0.2.1/45").is_err());
        assert_eq!(session.display(86, 599), "example.test");
        session.act(59, 0, "").unwrap();
        assert_eq!(session.value(82), 599);
        assert_eq!(session.display(85, 0), "site1.test");
        for bad in [
            "0\n1\nAI\nb.test",
            "2\n1\nApp\n/path/name",
            "0\n2\nBad\nfoo/bar",
            "0\n2\nx\n192.0.2.1/33",
            "0\n9\nBad\nsite.test",
        ] {
            assert!(session.act(46, 1, bad).is_err(), "{bad}");
        }
        assert!(session.act(49, 4, "").is_err());
        assert!(session.act(58, 0, &"a".repeat(MAX_BYTES + 1)).is_err());
        assert!(!session.changed);
        assert_eq!(serde_json::to_vec(&session.profile).unwrap(), before);
        session.act(96, 0, "").unwrap();
        assert_eq!(session.value(82), 0);
    }
}
