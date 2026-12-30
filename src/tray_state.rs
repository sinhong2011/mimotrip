//! Bounded state shared by AppKit, Win32 and StatusNotifierItem. A command
//! queued by an open menu is only valid for the snapshot in which it appeared.
use crate::{Session, language::Language};
use mimo_engine::{Engine, Selection};
use std::hash::{DefaultHasher, Hash, Hasher};

pub(super) const CANCEL_SWITCH: u64 = 76900;
pub(super) const TOGGLE_GROUP: u64 = 76901;
const GROUP_LIMIT: usize = u16::BITS as usize;

// Fixed-size snapshot for queued clicks. An index must still identify the
// same group, in the same position and with the same enabled state.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
pub(super) struct Groups {
    pub(super) revision: u64,
    pub(super) enabled: u16,
}

impl Groups {
    fn capture(p: &crate::Profile) -> Self {
        if p.mode != 1 || p.lists.is_empty() {
            return Self::default();
        }
        let mut hash = DefaultHasher::new();
        let mut enabled = 0;
        for (i, group) in p.lists.iter().take(GROUP_LIMIT).enumerate() {
            group.name.hash(&mut hash);
            group.kind.hash(&mut hash);
            group.action.hash(&mut hash);
            group.binding.hash(&mut hash);
            group.before_manual.hash(&mut hash);
            group.entries.hash(&mut hash);
            enabled |= u16::from(group.enabled) << i;
        }
        Self {
            revision: hash.finish(),
            enabled,
        }
    }

    pub(super) fn checked(self, index: usize) -> bool {
        index < GROUP_LIMIT && self.enabled & (1 << index) != 0
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
pub(super) enum Phase {
    #[default]
    Idle,
    Busy,
    Checking,
    Switching,
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(target_os = "macos", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct State {
    pub(super) lang: Language,
    pub(super) live: bool,
    pub(super) system: bool,
    pub(super) tun: bool,
    pub(super) mode: u64,
    pub(super) selected: usize,
    pub(super) port: u16,
    pub(super) revision: u64,
    pub(super) groups: Groups,
    pub(super) has_node: bool,
    pub(super) can_probe: bool,
    pub(super) phase: Phase,
    pub(super) engine: Selection,
    pub(super) available: u8,
}

impl State {
    pub(crate) fn capture(s: &Session) -> Self {
        let p = &s.profile;
        let node = p.nodes.get(p.selected);
        let phase = if s.checking_switch() {
            Phase::Checking
        } else if s.switching() {
            Phase::Switching
        } else if s.pending.is_some() {
            Phase::Busy
        } else {
            Phase::Idle
        };
        let mut available = s.available;
        if s.tun {
            available &= Engine::Mihomo.mask() | Engine::SingBox.mask();
        }
        if s.observing {
            available &= Engine::Xray.mask();
        }
        if !p.apps.empty() {
            available &= !Engine::RustLite.mask();
        }
        State {
            lang: s.language,
            live: s.core.is_some(),
            system: s.system.is_some(),
            tun: s.tun,
            mode: p.mode,
            selected: p.selected,
            port: p.port,
            revision: s.revision,
            groups: Groups::capture(p),
            has_node: node.is_some(),
            can_probe: phase == Phase::Idle
                && node.is_some_and(|n| !matches!(n.protocol.as_str(), "hysteria" | "hysteria2")),
            phase,
            engine: p.engine,
            available,
        }
    }

    pub(super) fn idle(self) -> bool {
        self.phase == Phase::Idle
    }

    pub(super) fn modes_enabled(self) -> bool {
        // A live direct-only session cannot route via an absent outbound.
        self.idle() && (!self.live || self.has_node)
    }

    pub(super) fn group_heading(self) -> &'static str {
        self.lang.pick("分流群組", "分流群组", "Rule groups")
    }

    pub(super) fn group_labels(self, p: &crate::Profile) -> Vec<String> {
        if self.mode != 1 {
            return vec![];
        }
        p.lists
            .iter()
            .take(GROUP_LIMIT)
            .enumerate()
            .map(|(i, group)| {
                let name = group.name.trim();
                // Never use an imported link, credential, or multi-line name
                // as a menu title. Escape the platform's mnemonic markers.
                if name.is_empty()
                    || name.contains(['/', '\\', '@', '?', '='])
                    || name.chars().any(|c| {
                        c.is_control()
                            || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    })
                {
                    return format!("{} {}", self.lang.pick("群組", "群组", "Group"), i + 1);
                }
                let name = crate::abbreviate(name, 32);
                if cfg!(target_os = "linux") {
                    name.replace('_', "__")
                } else {
                    name.replace('&', "&&")
                }
            })
            .collect()
    }

    pub(super) fn system_enabled(self) -> bool {
        self.idle() && (self.system || (self.live && !self.tun))
    }

    pub(super) fn status(self) -> &'static str {
        match self.phase {
            Phase::Checking => self.lang.pick("檢查中", "检查中", "Testing"),
            Phase::Switching => self.lang.pick("切換中", "切换中", "Switching"),
            _ if self.live => self.lang.menu().running,
            _ => self.lang.menu().stopped,
        }
    }

    pub(super) fn run(self) -> (&'static str, bool, u64) {
        let l = self.lang;
        match self.phase {
            Phase::Checking => (
                l.pick("取消切換", "取消切换", "Cancel switch"),
                true,
                CANCEL_SWITCH,
            ),
            Phase::Switching => (
                l.pick("正在重新連線…", "正在重新连接…", "Reconnecting…"),
                false,
                4,
            ),
            _ if self.live => (l.menu().stop, true, 4),
            _ => (
                l.menu().start,
                self.idle() && (self.mode == 2 || self.has_node),
                4,
            ),
        }
    }

    pub(super) fn accepts(self, displayed: Self, op: u64) -> bool {
        // Navigation and quit do not depend on which node the menu displayed.
        !matches!(op, 3..=5 | 13 | 16 | 29 | CANCEL_SWITCH | TOGGLE_GROUP) || self == displayed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_and_mode_switching_survive_system_capture_but_not_pending_work() {
        for (system, tun) in [(false, false), (true, false), (false, true)] {
            let mut s = State {
                live: true,
                has_node: true,
                system,
                tun,
                ..State::default()
            };
            assert!(s.modes_enabled() && s.idle());
            assert_eq!(s.system_enabled(), !tun);
            let displayed = s;
            s.phase = Phase::Checking;
            assert!(!s.modes_enabled() && !s.idle() && !s.system_enabled());
            assert_eq!(s.run(), ("取消切換", true, CANCEL_SWITCH));
            assert!(!s.accepts(displayed, 3) && !s.accepts(displayed, 13));
            let checking = s;
            s.live = false;
            s.phase = Phase::Switching;
            assert!(!s.run().1 && !s.idle() && !s.modes_enabled());
            assert!(!s.accepts(checking, CANCEL_SWITCH));
            assert!(s.accepts(displayed, 50) && s.accepts(displayed, 52));
        }
    }

    #[test]
    fn reimport_invalidates_the_slot_even_when_labels_are_unchanged() {
        let mut s = Session::new();
        let old = State::capture(&s);
        s.revision += 1;
        let new = State::capture(&s);
        assert!(!new.accepts(old, 3));
        assert!(new.accepts(new, 3));
        let busy = State {
            phase: Phase::Busy,
            ..new
        };
        assert!(!busy.idle() && !busy.modes_enabled());
        let direct = State {
            mode: 2,
            live: true,
            ..new
        };
        assert!(!direct.modes_enabled() && direct.run().1);
    }

    #[test]
    fn rule_group_commands_follow_membership_and_checks_without_publishing_entries() {
        let mut s = Session::new();
        s.language = Language::En;
        s.profile.lists = (0..17)
            .map(|i| crate::quick_rules::List {
                name: format!("Rules {i}"),
                enabled: i == 15,
                kind: 1,
                action: 2,
                entries: vec!["private.example".into()],
                binding: None,
                before_manual: None,
            })
            .collect();
        s.profile.lists[0].name = "https://example.org/route".into();
        s.profile.lists[1].name = "\u{202e}reversed".into();
        for mode in [0, 2] {
            s.profile.mode = mode;
            let hidden = State::capture(&s);
            assert!(hidden.group_labels(&s.profile).is_empty());
            assert_eq!(hidden.groups.enabled, 0);
        }
        s.profile.mode = 1;
        let shown = State::capture(&s);
        let titles = shown.group_labels(&s.profile);
        assert_eq!(titles.len(), GROUP_LIMIT);
        assert_eq!((&titles[0][..], &titles[1][..]), ("Group 1", "Group 2"));
        assert_eq!(titles[15], "Rules 15");
        assert!(shown.groups.checked(15) && !shown.groups.checked(16));
        assert!(shown.accepts(shown, TOGGLE_GROUP));
        s.profile.lists[2].enabled = true;
        let toggled = State::capture(&s);
        assert!(toggled.groups.checked(2));
        assert!(!toggled.accepts(shown, TOGGLE_GROUP));
        s.profile.lists.swap(4, 5);
        let reordered = State::capture(&s);
        assert!(!reordered.accepts(toggled, TOGGLE_GROUP));
        s.profile.lists[5].entries[0] = "replacement.example".into();
        assert!(!State::capture(&s).accepts(reordered, TOGGLE_GROUP));
    }
}
