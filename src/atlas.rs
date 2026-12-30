//! Bounded, page-local projection of nodes, group assignments and observations.
//! No DNS, public IP service, or geolocation API. Rows with no coordinates
//! remain actionable and never receive a fallback country.
use crate::{
    Session,
    atlas_feed::{self, Flow},
    atlas_geo::Geo,
    atlas_places,
};
#[cfg(test)]
#[path = "atlas_tests.rs"]
mod tests;
use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write,
    net::IpAddr,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

const PAGE: usize = 6;
type Countries = HashMap<IpAddr, String>;
type Worker = Receiver<(Geo, Countries)>;

// Cache only the chosen engine, never a launch configuration or credentials.
// The panel is discarded when leaving the map to edit rules or nodes.
#[derive(PartialEq)]
struct Preview {
    revision: u64,
    selected: usize,
    available: u8,
    mode: u64,
    observing: bool,
    tun: bool,
    selection: mimo_engine::Selection,
}

#[derive(Default)]
pub(super) struct Panel {
    next: Option<(Preview, Option<mimo_engine::Engine>)>,
    pub(super) wire: String,
    pub(super) owners: atlas_feed::Owners,
    geo: Option<Geo>,
    busy: Option<Worker>,
    countries: Countries,
    last_ips: Vec<IpAddr>,
    // Keep the expensive part of a large node list out of the polling path.
    inventory: Option<(u64, usize, Vec<Row>)>,
    frozen: Option<(u64, Vec<Row>)>,
}

#[derive(Default)]
struct Row {
    id: usize,
    action: u64,
    name: String,
    app: String,
    rule: String,
    exit: String,
    info: String,
    ip: Option<IpAddr>,
    hint: Option<String>,
    count: u64,
    up: u64,
    down: u64,
}

fn label(text: &str) -> String {
    let t = text.trim();
    if t.contains("://") || t.contains('@') {
        return "—".into();
    }
    t.chars()
        .filter(|c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        .take(80)
        .collect()
}

fn node_location(s: &Session, row: &mut Row, node: Option<usize>) {
    if let Some(n) = node.and_then(|idx| s.profile.nodes.get(idx)) {
        row.ip = n.host.trim_matches(['[', ']']).parse().ok();
        row.exit = label(&n.name);
        if n.name != n.host {
            row.hint = atlas_places::hint(&row.exit);
        }
    }
}

fn inventory(s: &Session) -> Vec<Row> {
    let mut rows: Vec<_> = s
        .profile
        .nodes
        .iter()
        .enumerate()
        .map(|(id, n)| {
            let mut row = Row {
                id,
                action: if id == s.profile.selected { 1 } else { 4 },
                count: 1,
                ..Default::default()
            };
            node_location(s, &mut row, Some(id));
            row.name = std::mem::take(&mut row.exit);
            row.exit = n.protocol.to_ascii_uppercase();
            row
        })
        .collect();
    if s.profile.selected < rows.len() {
        rows[..=s.profile.selected].rotate_right(1);
    }
    rows
}

fn groups(s: &Session) -> Vec<Row> {
    let p = &s.profile;
    p.lists
        .iter()
        .enumerate()
        .map(|(id, g)| {
            let action = if !g.enabled {
                5
            } else {
                match g.action {
                    1 => 2,
                    2 => 1,
                    3 => 3,
                    _ => 0,
                }
            };
            let mut row = Row {
                id,
                name: label(&g.name),
                action,
                count: 1,
                info: format!(
                    "{} {}",
                    g.entries.len(),
                    s.language.pick("項", "项", "items")
                ),
                ..Default::default()
            };
            if action == 1 {
                let node = match &g.binding {
                    Some(key) => s.binding_labels.borrow_mut().index(p, s.revision, key),
                    None => Some(p.selected),
                };
                node_location(s, &mut row, node);
            }
            row
        })
        .collect()
}

fn observations(s: &Session, flows: Vec<Flow>, status: u64) -> Vec<Row> {
    let mut hits = HashMap::new();
    let mut rows: Vec<Row> = vec![];
    for f in flows {
        let app = label(f.app.rsplit(['/', '\\']).next().unwrap_or_default());
        let app = if app.is_empty() {
            "—".to_owned()
        } else {
            app
        };
        let rule = label(&f.rule);
        let key = (
            app.clone(),
            rule.clone(),
            f.host.clone(),
            f.action,
            f.node,
            if f.action == 2 { f.ip } else { None },
        );
        let i = *hits.entry(key).or_insert_with(|| {
            let mut row = Row {
                name: f.host,
                app,
                rule,
                action: f.action,
                ..Default::default()
            };
            if f.action == 1 {
                node_location(s, &mut row, f.node)
            } else if f.action == 2 {
                row.ip = f.ip
            }
            rows.push(row);
            rows.len() - 1
        });
        let row = &mut rows[i];
        row.count += f.count;
        row.up = row.up.saturating_add(f.up);
        row.down = row.down.saturating_add(f.down);
    }
    for r in &mut rows {
        r.info = if status == 2 {
            format!(
                "×{}  ↓ {}  ↑ {}",
                r.count,
                crate::size(r.down),
                crate::size(r.up)
            )
        } else {
            format!("×{}", r.count)
        };
    }
    rows.sort_by_key(|r| std::cmp::Reverse((r.down.saturating_add(r.up), r.count)));
    rows
}

#[derive(Default)]
struct Totals {
    count: u64,
    down: u64,
    up: u64,
}
impl Totals {
    fn add(&mut self, row: &Row) {
        self.count = self.count.saturating_add(row.count);
        self.down = self.down.saturating_add(row.down);
        self.up = self.up.saturating_add(row.up);
    }
    fn bytes(&self) -> u64 {
        self.down.saturating_add(self.up)
    }
}
fn render_apps(out: &mut String, apps: BTreeMap<&str, Totals>, offset: usize, visible: &Totals) {
    const APPS: usize = 4;
    let mut order = apps.into_iter().collect::<Vec<_>>();
    order.sort_by_key(|(_, t)| std::cmp::Reverse((t.bytes(), t.count)));
    let start = offset.min(order.len().saturating_sub(1)) / APPS * APPS;
    let _ = writeln!(
        out,
        "S\t{}\t{start}\t{}\t{}",
        order.len(),
        visible.down,
        visible.up
    );
    let _ = writeln!(
        out,
        "V\t{}\t{}\t{}",
        visible.count,
        crate::size(visible.down),
        crate::size(visible.up)
    );
    for (name, t) in order.into_iter().skip(start).take(APPS) {
        let _ = writeln!(out, "A\t{name}\t{}\t{}\t{}", t.count, t.down, t.up);
        let _ = writeln!(out, "B\t{}\t{}", crate::size(t.down), crate::size(t.up));
    }
}

#[derive(Default)]
struct Region {
    count: u64,
    tint: u64,
    active: bool,
    proxy: u64,
    direct: u64,
    up: u64,
    down: u64,
}

impl Panel {
    fn resolve(&mut self, rows: &[Row]) {
        if let Some(rx) = &self.busy {
            match rx.try_recv() {
                Ok((geo, countries)) => {
                    self.geo = Some(geo);
                    self.countries = countries;
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.geo = None;
                    self.countries.clear();
                }
            }
            self.busy = None;
        }
        let mut ips: Vec<_> = rows.iter().filter_map(|r| r.ip).take(5200).collect();
        ips.sort_unstable();
        ips.dedup();
        if ips == self.last_ips {
            return;
        }
        self.last_ips = ips.clone();
        if ips.is_empty() {
            self.countries.clear();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let mut geo = self.geo.take().unwrap_or_default();
        if thread::Builder::new()
            .name("mimo-map".into())
            .spawn(move || {
                let found = geo.lookup_many(&ips);
                let _ = tx.send((geo, found));
            })
            .is_ok()
        {
            self.busy = Some(rx)
        }
    }

    fn paint(&mut self, s: &Session, tab: usize, status: u64, rows: &[Row], input: &str) {
        self.resolve(rows);
        let mut fields = input.splitn(6, '\t');
        let action = fields
            .next()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or_default();
        let offset = fields
            .next()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        let region = fields.next().unwrap_or_default();
        let query = fields
            .next()
            .unwrap_or_default()
            .trim()
            .chars()
            .take(253)
            .collect::<String>()
            .to_lowercase();
        let selected = if tab == 2 {
            fields.next().unwrap_or_default()
        } else {
            ""
        };
        let app_offset = fields
            .next()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or_default();
        let l = s.language;
        let mut regions: BTreeMap<&str, Region> = BTreeMap::new();
        let mut buckets = [0u64; 4];
        let mut matched = Vec::new();
        let mut unknown = 0;
        let mut apps = BTreeMap::<&str, Totals>::new();
        let mut visible = Totals::default();
        for row in rows {
            if tab == 2 {
                // Keep the app picker independent of downstream filters, so
                // users can switch applications even with an empty result.
                apps.entry(&row.app).or_default().add(row);
                if !selected.is_empty() && row.app != selected {
                    continue;
                }
            }
            if !query.is_empty()
                && !row.name.to_lowercase().contains(&query)
                && !row.exit.to_lowercase().contains(&query)
                && !row.app.to_lowercase().contains(&query)
                && !row.rule.to_lowercase().contains(&query)
            {
                continue;
            }
            buckets[0] += row.count;
            if (1..=3).contains(&row.action) {
                buckets[row.action as usize] += row.count;
            }
            if action != 0 && action != row.action {
                continue;
            }
            let measured = row
                .ip
                .and_then(|ip| self.countries.get(&ip))
                .map(String::as_str);
            let code = measured
                .or(row.hint.as_deref())
                .filter(|c| atlas_places::place(c, l).is_some())
                .unwrap_or("-");
            if code == "-" {
                unknown += row.count;
            } else {
                let item = regions.entry(code).or_default();
                item.count += row.count;
                item.up = item.up.saturating_add(row.up);
                item.down = item.down.saturating_add(row.down);
                match row.action {
                    1 => item.proxy += row.count,
                    2 => item.direct += row.count,
                    _ => {}
                }
                if row.action == 1 || item.tint == 0 {
                    item.tint = row.action;
                }
                if row.action == 1 && tab == 1 {
                    item.active = true;
                }
            }
            if region.is_empty() || code == region {
                visible.add(row);
                matched.push((row, code, measured.is_some()));
            }
        }
        let start = offset.min(matched.len().saturating_sub(1)) / PAGE * PAGE;
        let geo = if self.busy.is_some() {
            1
        } else if self.geo.as_ref().is_some_and(Geo::available) {
            2
        } else if self.last_ips.is_empty() {
            0
        } else {
            3
        };
        let [total, proxy, direct, blocked] = buckets;
        let mut out = format!(
            "H\t{tab}\t{status}\t{geo}\t{total}\t{proxy}\t{direct}\t{blocked}\t{}\t{unknown}\t{}\t{start}\n",
            regions.len(),
            matched.len()
        );
        if tab == 2 && matches!(status, 1 | 2) {
            render_apps(&mut out, apps, app_offset, &visible);
        }
        let mut top = regions.into_iter().collect::<Vec<_>>();
        top.sort_by_key(|(code, item)| {
            std::cmp::Reverse((*code == region, item.active, item.count))
        });
        for (code, item) in top.into_iter().take(12) {
            let Some((name, lon, lat)) = atlas_places::place(code, l) else {
                continue;
            };
            let x = ((lon + 180.0) * 100.0).round() as u64;
            let y = ((lat + 90.0) * 100.0).round() as u64;
            let tint = if item.direct > 0 && item.proxy > 0 {
                6
            } else {
                item.tint
            };
            let summary = if tab == 2 {
                let bytes = if status == 2 {
                    format!(
                        "  ·  ↓ {}  ↑ {}",
                        crate::size(item.down),
                        crate::size(item.up)
                    )
                } else {
                    String::new()
                };
                format!(
                    "{} {}  ·  {} {}{bytes}",
                    l.pick("代理", "代理", "Proxy"),
                    item.proxy,
                    l.pick("直連", "直连", "Direct"),
                    item.direct
                )
            } else {
                format!(
                    "{} {}",
                    item.count,
                    if tab == 1 {
                        l.pick("個節點", "个节点", "nodes")
                    } else {
                        l.pick("個群組", "个分组", "groups")
                    }
                )
            };
            let _ = writeln!(
                out,
                "P\t{code}\t{name}\t{x}\t{y}\t{}\t{tint}\t{summary}",
                item.count
            );
        }
        for (row, code, measured) in matched.into_iter().skip(start).take(PAGE) {
            let name = atlas_places::place(code, l)
                .map(|p| p.0)
                .unwrap_or_else(|| l.pick("未定位", "未定位", "Unmapped"));
            let via = if code == "-" {
                "—"
            } else if measured {
                "GeoIP"
            } else {
                l.pick("節點名稱", "节点名称", "Name hint")
            };
            let info = if tab == 1 {
                s.health.label(row.id, s.revision, l)
            } else {
                row.info.clone()
            };
            let _ = writeln!(
                out,
                "R\t{}\t{}\t{code}\t{name}\t{via}\t{}\t{}\t{info}",
                row.id,
                row.action,
                row.name,
                if row.exit.is_empty() {
                    "—"
                } else {
                    &row.exit
                }
            );
            if tab == 2 {
                let _ = writeln!(out, "D\t{}\t{}", row.app, row.rule);
            }
        }
        self.wire = out;
    }
}

impl Session {
    pub(super) fn atlas_engine(&self) -> &'static str {
        self.atlas
            .next
            .as_ref()
            .and_then(|(_, e)| *e)
            .map_or("", mimo_engine::Engine::label)
    }

    pub(super) fn close_atlas(&mut self) {
        if !self.atlas.wire.is_empty() {
            atlas_feed::leave(self);
        }
        self.atlas = Panel::default();
    }

    pub(super) fn refresh_atlas(&mut self, tab: usize, input: &str) {
        if tab > 4 {
            return;
        }
        if tab == 4 && self.core.is_some() {
            let mut panel = std::mem::take(&mut self.atlas);
            if let Some((status, rows)) = panel.frozen.take() {
                panel.paint(self, 2, status, &rows, input);
                panel.frozen = Some((status, rows));
                self.atlas = panel;
                return;
            }
            self.atlas = panel;
        }
        let tab = if tab == 4 { 2 } else { tab };
        let (status, flows) = if tab == 0 || tab == 2 {
            atlas_feed::collect(self)
        } else {
            atlas_feed::leave(self);
            (0, vec![])
        };
        let tab = if tab == 0 {
            if matches!(status, 1 | 2) { 2 } else { 1 }
        } else {
            tab
        };
        let mut panel = std::mem::take(&mut self.atlas);
        panel.frozen = None;
        if tab == 2 && self.core.is_none() && self.pending.is_none() {
            let key = Preview {
                revision: self.revision,
                selected: self.profile.selected,
                available: self.available,
                mode: self.profile.mode,
                observing: self.observing,
                tun: self.tun,
                selection: self.profile.engine,
            };
            if panel.next.as_ref().is_none_or(|(prev, _)| *prev != key) {
                let engine = key
                    .selection
                    .0
                    .filter(|_| self.profile.apps.empty())
                    .or_else(|| {
                        self.desktop_plan(key.selection, None)
                            .ok()
                            .map(|p| p.engine)
                    });
                panel.next = Some((key, engine));
            }
        } else {
            panel.next = None;
        }
        if tab == 1 {
            let rev = self.revision;
            let selected = self.profile.selected;
            let rows = match panel.inventory.take() {
                Some((r, n, rows)) if r == rev && n == selected => rows,
                _ => inventory(self),
            };
            panel.paint(self, tab, status, &rows, input);
            panel.inventory = Some((rev, selected, rows));
        } else {
            let rows = if tab == 2 {
                observations(self, flows, status)
            } else {
                groups(self)
            };
            panel.paint(self, tab, status, &rows, input);
            if tab == 2 {
                panel.frozen = Some((status, rows));
            }
        }
        self.atlas = panel;
    }
}
