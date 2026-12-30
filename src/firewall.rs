//! Local, executable-name overrides. Never put a temporary decision in a vault,
//! shared link, or sync document. Apply at compile time before ordinary routing.
use crate::{Session, StartReason, policy};
use mimo_engine::{Engine, Selection};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fmt::Write,
    time::{Duration, Instant, SystemTime},
};

const LIMIT: usize = 64;
const INVALID: &str = "無法識別完整的程式名稱。請使用本機執行檔名稱。";

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub(super) struct Decision {
    action: usize,
    pub(super) binding: Option<String>,
}

#[derive(Clone)]
struct Timed {
    rule: Decision,
    deadline: Instant,
    wall: SystemTime,
}

impl Timed {
    fn remaining(&self, now: Instant) -> Duration {
        self.deadline.saturating_duration_since(now).min(
            self.wall
                .duration_since(SystemTime::now())
                .unwrap_or_default(),
        )
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(super) struct Rules {
    saved: BTreeMap<String, Decision>,
    #[serde(skip)]
    timed: BTreeMap<String, Timed>,
}

pub(super) struct Change {
    rules: Rules,
    pub(super) expiry: bool,
}

fn validate(name: &str) -> Result<(), String> {
    if name.is_empty()
        || crate::dashboard_feed::app_name(name) != name
        || name != name.trim()
        || name == "—"
        || name.starts_with('#')
        || name.starts_with("PID ")
        || name.starts_with("pid ")
        || name.chars().count() > 60
        || name.contains([',', '，', ';', '；', '…', '@', '\u{feff}'])
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return Err(INVALID.into());
    }
    policy::validate(&format!("PROCESS-NAME,{name},DIRECT")).map_err(|_| INVALID.to_string())
}

impl Rules {
    pub(super) fn no_saved_rules(&self) -> bool {
        self.saved.is_empty()
    }

    pub(super) fn empty(&self) -> bool {
        self.saved.is_empty() && self.timed.is_empty()
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (&str, &Decision)> {
        self.saved
            .iter()
            .filter(|(name, _)| !self.timed.contains_key(*name))
            .map(|(name, d)| (name.as_str(), d))
            .chain(self.timed.iter().map(|(name, t)| (name.as_str(), &t.rule)))
    }

    pub(super) fn prefix(&self) -> Result<String, String> {
        let mut out = String::new();
        for (i, (name, d)) in self.entries().enumerate() {
            if i >= LIMIT {
                return Err("最多可設定 64 個程式。".into());
            }
            validate(name)?;
            if !(1..=3).contains(&d.action) || (d.binding.is_some() && d.action != 2) {
                return Err("程式規則無效。".into());
            }
            let _ = writeln!(
                out,
                "PROCESS-NAME,{name},{}",
                crate::quick_rules::TARGETS[d.action]
            );
        }
        Ok(out)
    }

    fn edit(&mut self, code: usize, input: &str) -> Result<(), String> {
        let (name, key) = input.split_once('\t').ok_or(INVALID)?;
        validate(name)?;
        let action = code % 10;
        let duration = code / 10;
        if action > 3
            || duration > 3
            || (action != 2 && !key.is_empty())
            || (action == 0 && duration > 1)
        {
            return Err("程式規則無效。".into());
        }
        let name = if cfg!(windows) {
            self.entries()
                .find(|(old, _)| old.eq_ignore_ascii_case(name))
                .map_or(name, |(s, _)| s)
        } else {
            name
        }
        .to_owned();
        let rule = Decision {
            action,
            binding: (!key.is_empty()).then(|| key.to_owned()),
        };
        self.timed.remove(&name);
        if action == 0 {
            if duration == 0 {
                self.saved.remove(&name);
            }
        } else if duration == 0 {
            self.saved.insert(name, rule);
        } else {
            let interval = Duration::from_secs([0, 300, 900, 3600][duration]);
            self.timed.insert(
                name,
                Timed {
                    rule,
                    deadline: Instant::now() + interval,
                    wall: SystemTime::now() + interval,
                },
            );
        }
        if self.entries().count() > LIMIT {
            return Err("最多可設定 64 個程式。".into());
        }
        Ok(())
    }
}

// Dedicated tags keep normal rule group identifiers stable when timers expire.
pub(super) fn app_slot(tag: &str) -> Option<usize> {
    let n = tag.strip_prefix("mimo-app-")?;
    if n.len() > 2 || n.starts_with('0') || !n.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    n.parse::<usize>()
        .ok()?
        .checked_sub(1)
        .filter(|&i| i < LIMIT)
}

impl Session {
    pub(super) fn app_rules_wire(&self) -> String {
        let mut out = String::new();
        let now = Instant::now();
        let rules = &self.profile.apps;
        for (name, rule) in rules.entries() {
            let t = rules.timed.get(name);
            let secs = t.map_or(0, |t| t.remaining(now).as_secs().max(1));
            let id = rule.binding.as_deref().unwrap_or("");
            let label = rule.binding.as_ref().map_or(String::new(), |id| {
                self.binding_labels
                    .borrow_mut()
                    .index(&self.profile, self.revision, id)
                    .and_then(|i| self.profile.nodes.get(i))
                    .map_or_else(
                        || {
                            self.language
                                .pick("節點已移除", "节点已移除", "Missing node")
                                .into()
                        },
                        |n| crate::abbreviate(&n.name, 32).replace(['\t', '\r', '\n'], " "),
                    )
            });
            let base = rules.saved.contains_key(name) as u8;
            let _ = writeln!(
                out,
                "{name}\t{}\t{secs}\t{base}\t{id}\t{label}\t.",
                rule.action
            );
        }
        out
    }

    pub(super) fn commit_apps(&mut self, change: Change) -> String {
        self.changed |= self.profile.apps.saved != change.rules.saved;
        self.profile.apps = change.rules;
        self.binding_labels = Default::default();
        self.close_atlas();
        self.diagnosis.clear();
        self.language
            .pick(
                if change.expiry {
                    "限時規則已到期，已恢復原有分流"
                } else {
                    "程式規則已更新"
                },
                if change.expiry {
                    "限时规则已到期，已恢复原有分流"
                } else {
                    "程序规则已更新"
                },
                if change.expiry {
                    "Timed rule expired. Previous routing restored."
                } else {
                    "App rules updated."
                },
            )
            .to_owned()
    }

    pub(super) fn app_action(&mut self, code: usize, input: &str) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("請等待目前的工作完成再試".into());
        }
        let mut rules = self.profile.apps.clone();
        rules.edit(code, input)?;
        let change = Change {
            rules,
            expiry: false,
        };
        if let Some((_, id)) = input.split_once('\t')
            && !id.is_empty()
            && self.profile.node_for(id).is_none()
        {
            return Err(self
                .language
                .pick(
                    "指定節點已移除，請重新選擇。",
                    "指定节点已移除，请重新选择。",
                    "That node was removed. Choose another.",
                )
                .into());
        }
        if self.core.is_none() {
            let msg = self.commit_apps(change);
            self.notice(&msg, false);
            return Ok(());
        }
        self.apply_apps(change)
    }

    fn apply_apps(&mut self, mut change: Change) -> Result<(), String> {
        self.available = crate::installed();
        // Only exchange the small rule set, never duplicate the node vault.
        std::mem::swap(&mut self.profile.apps, &mut change.rules);
        let result = self.launch(self.profile.engine, None);
        std::mem::swap(&mut self.profile.apps, &mut change.rules);
        let new = result?;
        self.restart_reason(new, StartReason::Apps(change))?;
        if self.pending.is_none() {
            return Err("背景工作無法啟動".into());
        }
        Ok(())
    }

    pub(super) fn expire_app_rules(&mut self, now: Instant) {
        if self.pending.is_some()
            || !self
                .profile
                .apps
                .timed
                .values()
                .any(|t| t.remaining(now).is_zero())
        {
            return;
        }
        let mut rules = self.profile.apps.clone();
        rules.timed.retain(|_, t| !t.remaining(now).is_zero());
        let change = Change {
            rules,
            expiry: true,
        };
        if self.core.is_none() {
            let _ = self.commit_apps(change);
        } else if self.apply_apps(change).is_err() {
            // Never keep forwarding under an expired allow/direct override.
            self.profile
                .apps
                .timed
                .retain(|_, t| !t.remaining(now).is_zero());
            self.binding_labels = Default::default();
            self.core = None;
            self.end_meter();
            self.dashboard.reset();
            self.close_atlas();
            self.health.disarm();
            if let Err(e) = self.restore() {
                self.notice(&e, true)
            } else {
                self.notice(
                    self.language.pick(
                        "限時規則已到期，還原分流失敗，代理已停止。",
                        "限时规则已到期，还原分流失败，代理已停止。",
                        "Rule expired. Restore failed, proxy stopped.",
                    ),
                    true,
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "firewall_tests.rs"]
mod tests;

pub(super) fn compatible(selection: Selection, available: u8) -> Result<Selection, String> {
    if cfg!(target_os = "linux") && available & Engine::SingBox.mask() == 0 {
        return Err("Linux 程式規則只支援 sing-box，請安裝後選擇自動或 sing-box。".into());
    }
    if available & !Engine::RustLite.mask() == 0 {
        return Err("程式規則需要 sing-box、mihomo 或 Xray-core，請先下載相容核心。".into());
    }
    Ok(if selection.0 == Some(Engine::RustLite) {
        Selection(None)
    } else {
        selection
    })
}
