//! StatusNotifierItem over the user session bus. Only display data reaches ksni.
use crate::subscription::Node;
use ksni::{
    MenuItem,
    blocking::{Handle, TrayMethods},
    menu::{CheckmarkItem, StandardItem, Submenu},
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::mpsc::{self, Receiver, SyncSender},
};

type Event = (u64, u64);
const MODES: [&str; 3] = ["全域", "規則", "直連"];

pub struct Tray {
    handle: Handle<Indicator>,
    events: Receiver<Event>,
    revision: Option<u64>,
    restored: bool,
    engine_state: Option<(mimo_engine::Selection, u8, bool)>,
}

struct Indicator {
    send: SyncSender<Event>,
    live: bool,
    system: bool,
    mode: u64,
    engines: (mimo_engine::Selection, u8, bool),
    selected: usize,
    names: Vec<(usize, String)>,
    tcp: bool,
    port: u16,
}

pub fn create() -> Option<Tray> {
    let (send, events) = mpsc::sync_channel(16);
    let item = Indicator {
        send,
        live: false,
        system: false,
        mode: 0,
        engines: Default::default(),
        selected: 0,
        names: vec![],
        tcp: false,
        port: 0,
    };
    // spawn() fails if either the session bus, watcher or actual host is absent.
    let handle = item.spawn().ok()?;
    Some(Tray {
        handle,
        events,
        revision: None,
        restored: false,
        engine_state: None,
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

fn label(i: usize, node: &Node) -> String {
    let name = node.name.trim();
    if name.is_empty() || name == node.host || name.contains("://") || name.contains(['@', '?']) {
        return format!("節點 {}", i + 1);
    }
    crate::abbreviate(name, 28).replace('_', "__")
}

impl Tray {
    pub fn engines(&mut self, selected: mimo_engine::Selection, available: u8, locked: bool) {
        let state = (selected, available, locked);
        if self.engine_state != Some(state) && self.available() {
            self.engine_state = Some(state);
            self.handle.update(|item| item.engines = state);
        }
    }
    pub fn available(&self) -> bool {
        !self.handle.is_stopped()
    }

    pub fn sync(
        &mut self,
        live: bool,
        system: bool,
        mode: u64,
        selected: usize,
        nodes: &[Node],
        port: u16,
    ) {
        let tcp = nodes
            .get(selected)
            .is_some_and(|n| !matches!(n.protocol.as_str(), "hysteria" | "hysteria2"));
        let mut hash = DefaultHasher::new();
        (live, system, mode, selected, port, tcp).hash(&mut hash);
        for (i, n) in visible_nodes(nodes, selected) {
            (i, &n.name, n.name == n.host).hash(&mut hash);
        }
        let revision = hash.finish();
        if self.revision == Some(revision) || !self.available() {
            return;
        }
        let names = visible_nodes(nodes, selected)
            .map(|(i, n)| (i, label(i, n)))
            .collect();
        self.handle.update(|item| {
            item.live = live;
            item.system = system;
            item.mode = mode;
            item.selected = selected;
            item.names = names;
            item.tcp = tcp;
            item.port = port;
        });
        self.revision = Some(revision);
    }

    pub fn next(&mut self) -> Option<Event> {
        if !self.available() {
            // A shell restart must not strand an invisible window.
            return (!std::mem::replace(&mut self.restored, true)).then_some((50, 0));
        }
        self.events.try_recv().ok()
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
        "MimoTrip".into()
    }
    fn activate(&mut self, _: i32, _: i32, _: Option<String>) {
        let _ = self.send.try_send((50, 0));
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
                if self.live { 0xff60dbc2 } else { 0xffada8ff },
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
        let action = |label: &str, enabled, op| {
            StandardItem {
                label: label.into(),
                enabled,
                activate: Box::new(move |s: &mut Self, _| {
                    let _ = s.send.try_send((op, 0));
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
                    let _ = s.send.try_send(event);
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
                    *i == self.selected,
                    !self.live && *i != self.selected,
                    (3, *i as u64),
                )
            })
            .collect();
        if !nodes.is_empty() {
            nodes.push(MenuItem::Separator);
        }
        nodes.push(action("開啟節點列表…", true, 54));
        let current = self
            .names
            .iter()
            .find(|(i, _)| *i == self.selected)
            .map(|(_, name)| name.as_str());
        let mode = MODES.get(self.mode as usize).copied().unwrap_or("未設定");
        let modes = MODES
            .iter()
            .zip(0..)
            .map(|(name, i)| check(name, i == self.mode, !self.live && i != self.mode, (13, i)))
            .collect();
        vec![
            action("顯示 MimoTrip", true, 50),
            MenuItem::Separator,
            action(
                if self.live {
                    "停止本機代理"
                } else {
                    "啟動本機代理"
                },
                self.live || self.mode == 2 || current.is_some(),
                4,
            ),
            check("系統代理", self.system, self.live, (16, 0)),
            Submenu {
                label: format!("代理核心　{}", self.engines.0.label()),
                submenu: (0..=4)
                    .map(|i| {
                        check(
                            mimo_engine::Selection::at(i).unwrap().label(),
                            i as u64 == self.engines.0.index(),
                            i == 0 || self.engines.1 & (1 << (i - 1)) != 0,
                            (29, i as u64),
                        )
                    })
                    .collect(),
                enabled: !self.engines.2,
                ..Default::default()
            }
            .into(),
            Submenu {
                label: format!("分流模式　{mode}"),
                submenu: modes,
                enabled: !self.live,
                ..Default::default()
            }
            .into(),
            Submenu {
                label: format!("代理節點　{}", current.unwrap_or("未選取")),
                submenu: nodes,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            action("測試節點延遲", self.tcp, 5),
            action(
                &format!("複製本機位址　127.0.0.1:{}", self.port),
                self.port != 0,
                53,
            ),
            action("訂閱管理…", true, 55),
            MenuItem::Separator,
            action("隱藏主視窗", true, 51),
            action("結束 MimoTrip", true, 52),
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
    assert_eq!(label(0, &nodes[0]), "節點 1");
}
