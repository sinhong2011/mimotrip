//! StatusNotifierItem over the user session bus. Only display data reaches ksni.
use crate::subscription::Node;
use ksni::{
    MenuItem,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, StandardItem, Submenu},
};
use std::sync::mpsc::{self, Receiver, SyncSender};

#[path = "tray_state.rs"]
mod state;
pub(super) use state::State;
type Event = (u64, u64);
use crate::language::Language;

pub struct Tray {
    handle: Handle<Indicator>,
    events: Receiver<(Event, State)>,
    latest: Option<State>,
    restored: bool,
}

struct Indicator {
    send: SyncSender<(Event, State)>,
    state: State,
    names: Vec<(usize, String)>,
    groups: Vec<String>,
}

pub fn create() -> Option<Tray> {
    let (send, events) = mpsc::sync_channel(16);
    let item = Indicator {
        send,
        state: State {
            lang: Language::load(),
            ..State::default()
        },
        names: vec![],
        groups: vec![],
    };
    // spawn() fails if either the session bus, watcher or actual host is absent.
    let handle = item.spawn().ok()?;
    Some(Tray {
        handle,
        events,
        latest: None,
        restored: false,
    })
}

fn visible_nodes(nodes: &[Node], selected: usize) -> impl Iterator<Item = (usize, &Node)> {
    nodes.iter().enumerate().take(8).chain(
        nodes
            .get(selected)
            .filter(|_| selected >= 8)
            .map(|node| (selected, node)),
    )
}

fn label(lang: Language, i: usize, node: &Node) -> String {
    let name = node.name.trim();
    if name.is_empty() || name == node.host || name.contains("://") || name.contains(['@', '?']) {
        return format!("{} {}", lang.menu().node, i + 1);
    }
    crate::abbreviate(name, 28).replace('_', "__")
}

impl Tray {
    pub fn available(&self) -> bool {
        !self.handle.is_stopped()
    }

    pub(super) fn sync(&mut self, state: State, profile: &crate::Profile) {
        if self.latest == Some(state) || !self.available() {
            return;
        }
        let names = visible_nodes(&profile.nodes, state.selected)
            .map(|(i, n)| (i, label(state.lang, i, n)))
            .collect();
        let groups = state.group_labels(profile);
        self.handle.update(|item| {
            item.state = state;
            item.names = names;
            item.groups = groups;
        });
        self.latest = Some(state);
    }

    pub fn next(&mut self) -> Option<Event> {
        if !self.available() {
            // A shell restart must not strand an invisible window.
            return (!std::mem::replace(&mut self.restored, true)).then_some((50, 0));
        }
        let (event, shown) = self.events.try_recv().ok()?;
        self.latest?.accepts(shown, event.0).then_some(event)
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.handle.shutdown();
    }
}

impl ksni::Tray for Indicator {
    fn id(&self) -> String {
        "mimotrip".into()
    }
    fn title(&self) -> String {
        format!("MimoTrip · {}", self.state.status())
    }
    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        let _ = self.send.try_send(((50, 0), self.state));
    }
    fn tray_unavailable(&self, _: ksni::Error) -> bool {
        false
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        // Same four paper-plane folds as the desktop header, in SNI network-order ARGB.
        let mut data = vec![0; 32 * 32 * 4];
        for (a, b, c, color) in [
            ((0, 12), (32, 0), (11, 16), 0xffe1e0ff_u32),
            ((11, 16), (32, 0), (12, 26), 0xff7871eb),
            ((12, 26), (15, 18), (20, 19), 0xff524bc9),
            (
                (15, 18),
                (32, 0),
                (24, 28),
                if self.state.live {
                    0xff60dbc2
                } else {
                    0xffada8ff
                },
            ),
        ] {
            for y in 0..28 {
                for x in 0..32 {
                    if [(a, b), (b, c), (c, a)]
                        .iter()
                        .all(|&((u, v), (w, h))| (w - u) * (y - v) >= (h - v) * (x - u))
                    {
                        let offset = ((y + 2) * 32 + x) as usize * 4;
                        data[offset..offset + 4].copy_from_slice(&color.to_be_bytes());
                    }
                }
            }
        }
        vec![ksni::Icon {
            width: 32,
            height: 32,
            data,
        }]
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let state = self.state;
        let t = state.lang.menu();
        let action = |label: &str, enabled, op| {
            StandardItem {
                label: label.into(),
                enabled,
                activate: Box::new(move |s: &mut Self, _| {
                    if enabled {
                        let _ = s.send.try_send(((op, 0), state));
                    }
                }),
                ..Default::default()
            }
            .into()
        };
        let check = |label: &str, checked, enabled, event| {
            CheckmarkItem {
                label: label.into(),
                checked,
                enabled,
                activate: Box::new(move |s: &mut Self, _| {
                    if enabled {
                        let _ = s.send.try_send((event, state));
                    }
                }),
                ..Default::default()
            }
            .into()
        };
        let mut nodes: Vec<_> = self
            .names
            .iter()
            .map(|(i, name)| {
                check(
                    name,
                    *i == state.selected,
                    state.idle() && *i != state.selected,
                    (3, *i as u64),
                )
            })
            .collect();
        if !nodes.is_empty() {
            nodes.push(MenuItem::Separator);
        }
        nodes.push(action(t.all, true, 54));
        let current = self
            .names
            .iter()
            .find(|(i, _)| *i == state.selected)
            .map(|(_, name)| name.as_str());
        let mode = t.modes.get(state.mode as usize).copied().unwrap_or(t.none);
        let mut modes: Vec<MenuItem<Self>> = t
            .modes
            .iter()
            .zip(0..)
            .map(|(name, i)| {
                check(
                    name,
                    i == state.mode,
                    state.modes_enabled() && i != state.mode,
                    (13, i),
                )
            })
            .collect();
        if !self.groups.is_empty() {
            modes.push(MenuItem::Separator);
            modes.push(action(state.group_heading(), false, 0));
            for (i, group) in self.groups.iter().enumerate() {
                modes.push(check(
                    group,
                    state.groups.checked(i),
                    state.modes_enabled(),
                    (state::TOGGLE_GROUP, i as u64),
                ));
            }
        }
        let (run, enabled, op) = state.run();
        vec![
            action(t.open, true, 50),
            MenuItem::Separator,
            action(run, enabled, op),
            check(t.system, state.system, state.system_enabled(), (16, 0)),
            Submenu {
                label: format!("{}　{}", t.core, state.lang.core(state.engine)),
                submenu: (0..=4)
                    .map(|i| {
                        check(
                            state.lang.core(mimo_engine::Selection::at(i).unwrap()),
                            i as u64 == state.engine.index(),
                            state.idle()
                                && !state.system
                                && (i == 0 || state.available & (1 << (i - 1)) != 0),
                            (29, i as u64),
                        )
                    })
                    .collect(),
                enabled: state.idle() && !state.system,
                ..Default::default()
            }
            .into(),
            Submenu {
                label: format!("{}　{mode}", t.mode),
                submenu: modes,
                enabled: state.modes_enabled(),
                ..Default::default()
            }
            .into(),
            Submenu {
                label: format!("{}　{}", t.nodes, current.unwrap_or(t.none)),
                submenu: nodes,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            action(t.latency, state.can_probe, 5),
            action(
                &format!("{}　127.0.0.1:{}", t.copy, state.port),
                state.port != 0,
                53,
            ),
            action(t.subs, true, 55),
            action(t.traffic, true, 56),
            MenuItem::Separator,
            action(t.hide, true, 51),
            action(t.quit, true, 52),
        ]
    }
}

#[cfg(test)]
#[test]
fn limits_tray_names_and_omits_credentials() {
    let node = crate::subscription::parse(
        "vless://test@127.0.0.1:443?encryption=none#https%3A%2F%2Fexample.org%2Fprivate",
    )
    .unwrap()
    .remove(0);
    let nodes = vec![node; 12];
    assert_eq!(visible_nodes(&nodes, 5).count(), 8);
    assert_eq!(visible_nodes(&nodes, 11).last().unwrap().0, 11);
    assert_eq!(label(Language::Hant, 0, &nodes[0]), "節點 1");
}
