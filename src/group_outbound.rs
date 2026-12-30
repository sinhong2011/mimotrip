//! Per-list node selection. The desktop vault stores a stable opaque reference,
//! never a positional index. Shareable rules remain independent of credentials.
use crate::{
    Node, Profile, Session, abbreviate, policy,
    quick_rules::{self, List},
};
use mimo_engine::{Engine, Plan, Request, Selection};
use ring::digest::{SHA256, digest};
use serde_json::Value;
use std::collections::BTreeMap;
use zeroize::Zeroizing;

// The dashboard refreshes frequently. Resolve all pinned labels in a single
// scan on source change, not 16 full subscriptions on every paint.
#[derive(Default)]
pub(super) struct Labels {
    revision: u64,
    indices: BTreeMap<String, Option<usize>>,
}
impl Labels {
    fn lookup<'a>(&mut self, p: &'a Profile, revision: u64, id: &str) -> Option<&'a Node> {
        self.index(p, revision, id).and_then(|i| p.nodes.get(i))
    }

    pub(super) fn index(&mut self, p: &Profile, revision: u64, id: &str) -> Option<usize> {
        if self.revision != revision || !self.indices.contains_key(id) {
            self.revision = revision;
            self.indices = p
                .lists
                .iter()
                .filter_map(|g| Some((g.binding.clone()?, None)))
                .chain(
                    p.apps
                        .entries()
                        .filter_map(|(_, d)| Some((d.binding.clone()?, None))),
                )
                .collect();
            let mut todo = self.indices.len();
            for (i, node) in p.nodes.iter().enumerate() {
                if let Some(entry) = self.indices.get_mut(&key(node))
                    && entry.is_none()
                {
                    *entry = Some(i);
                    todo -= 1;
                    if todo == 0 {
                        break;
                    }
                }
            }
        }
        self.indices.get(id).copied().flatten()
    }
}

fn key(n: &Node) -> String {
    let raw = Zeroizing::new(serde_json::to_vec(&n.outbound).expect("JSON value"));
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    URL_SAFE_NO_PAD.encode(digest(&SHA256, &raw))
}

fn missing(name: &str) -> String {
    format!("群組「{name}」的指定節點已不存在，請編輯群組並重新選擇出口。")
}
impl Profile {
    pub(super) fn node_for(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| key(n) == id)
    }
    pub(crate) fn validate_group_nodes(&self, groups: &[List]) -> Result<(), String> {
        for g in groups.iter().filter(|g| g.enabled && g.action == 2) {
            if let Some(id) = &g.binding
                && self.node_for(id).is_none()
            {
                return Err(missing(&g.name));
            }
        }
        Ok(())
    }
    pub(crate) fn validate_bindings(&self) -> Result<(), String> {
        self.validate_group_nodes(&self.lists)
    }
    pub(crate) fn resolve_binding(&self, id: &str) -> Option<String> {
        self.node_for(id).map(|_| id.to_owned())
    }
}

impl Session {
    pub(super) fn group_text(&self, k: u64, i: usize) -> String {
        let p = &self.profile;
        match k {
            // One bounded reply for the visible picker page, excluding credentials.
            76300 | 76303 => (0..if k == 76303 {
                self.matches.len()
            } else {
                p.nodes.len()
            })
                .skip(i)
                .take(8)
                .filter_map(|j| {
                    let index = if k == 76303 { self.matches[j] } else { j };
                    Some((index, p.nodes.get(index)?))
                })
                .map(|(index, n)| {
                    let clean = |s: &str| abbreviate(s, 52).replace(['\t', '\r', '\n'], " ");
                    format!(
                        "{}\t{} · {}\t{} · {}:{}\n",
                        key(n),
                        index + 1,
                        clean(&n.name),
                        clean(&n.protocol),
                        clean(&n.host),
                        n.port
                    )
                })
                .collect(),
            76301 => p
                .lists
                .get(i)
                .and_then(|l| l.binding.clone())
                .unwrap_or_default(),
            76302 => p
                .lists
                .get(i)
                .and_then(|l| l.binding.as_deref())
                .map(|id| {
                    self.binding_labels
                        .borrow_mut()
                        .lookup(p, self.revision, id)
                        .map(|n| abbreviate(&n.name, 22))
                        .unwrap_or_else(|| {
                            self.language
                                .pick("節點已移除", "节点已移除", "Missing node")
                                .into()
                        })
                })
                .unwrap_or_default(),
            _ => String::new(),
        }
    }
}

// Reproduce the merge order from quick_rules::combined. A slot is one match
// condition, not one backend rule (Xray coalesces adjacent OR conditions).
// Zero is manual, otherwise the value is one plus the original group index.
// Keep ownership even when the group follows the default node, for previews.
pub(super) fn slots(manual: &str, groups: &[List]) -> Vec<usize> {
    let before = quick_rules::split_final(manual)
        .0
        .trim_start_matches('\u{feff}');
    let count = before
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
        .count();
    let mut slots = Vec::new();
    let mut cursor = 0;
    for (i, g) in groups.iter().enumerate().filter(|(_, g)| g.enabled) {
        let end = g.before_manual.unwrap_or(count).clamp(cursor, count);
        slots.extend(std::iter::repeat_n(0, end - cursor));
        cursor = end;
        slots.extend(std::iter::repeat_n(i + 1, g.entries.len()));
    }
    slots.extend(std::iter::repeat_n(0, count - cursor));
    slots
}

pub(super) fn plan(
    p: &Profile,
    req: &Request<'_>,
    tun: bool,
    manual: &str,
    groups: &[List],
) -> Result<Plan, String> {
    if req.mode != 1
        || !p.apps.entries().any(|(_, d)| d.binding.is_some())
            && !groups
                .iter()
                .any(|g| g.enabled && g.action == 2 && g.binding.is_some())
    {
        return policy::plan(req, tun);
    }
    let mut targets = BTreeMap::new();
    for (i, g) in groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.enabled && g.action == 2)
    {
        if let Some(id) = &g.binding {
            targets.insert(i + 1, p.node_for(id).ok_or_else(|| missing(&g.name))?);
        }
    }
    policy::validate(req.rules)?;
    // Keep the pre-existing 1..=16 group namespace stable for telemetry.
    let mut order = Vec::new();
    for (i, (name, d)) in p.apps.entries().enumerate() {
        let slot = 17 + i;
        if let Some(id) = &d.binding {
            targets.insert(slot, p.node_for(id).ok_or_else(|| missing(name))?);
        }
        order.push(slot);
    }
    order.extend(slots(manual, groups));
    for slot in &mut order {
        if !targets.contains_key(slot) {
            *slot = 0;
        }
    }
    let mut last = None;
    // Auto must choose a single engine capable of serving every assigned node.
    for engine in req.order() {
        if req.available & engine.mask() == 0 || req.selection.0.is_some_and(|e| e != engine) {
            continue;
        }
        let build = || -> Result<Plan, String> {
            let selected = Selection(Some(engine));
            let mut plan = policy::plan(
                &Request {
                    selection: selected,
                    ..*req
                },
                tun,
            )?;
            let cfg = &mut plan.config;
            let (out, tag) = if engine == Engine::Mihomo {
                ("proxies", "name")
            } else {
                ("outbounds", "tag")
            };
            for (&slot, &node) in &targets {
                let mut extra = Request {
                    selection: selected,
                    node: Some(node),
                    rules: "",
                    ..*req
                }
                .plan()?;
                let mut outbound = extra.config[out][0].take();
                if !matches!(outbound[tag].as_str(), Some("proxy" | "relay")) {
                    return Err(BAD.into());
                }
                outbound[tag] = outlet(slot).into();
                cfg[out].as_array_mut().ok_or(BAD)?.push(outbound);
            }
            retag(engine, cfg, &order)?;
            Ok(plan)
        };
        match build() {
            Ok(p) => return Ok(p),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| "沒有可同時使用所有指定節點的核心。".into()))
}

const BAD: &str = "核心規則與群組不相符，已取消套用。";
fn outlet(slot: usize) -> String {
    if slot > 16 {
        format!("mimo-app-{}", slot - 16)
    } else {
        format!("mimo-group-{slot}")
    }
}
fn retag(engine: Engine, cfg: &mut Value, order: &[usize]) -> Result<(), String> {
    match engine {
        Engine::Mihomo => {
            let rows = cfg["rules"].as_array_mut().ok_or(BAD)?;
            for (i, &slot) in order.iter().enumerate().filter(|(_, s)| **s != 0) {
                let raw = rows.get(i).and_then(Value::as_str).ok_or(BAD)?;
                let (prefix, suffix) = raw
                    .strip_suffix(",no-resolve")
                    .map_or((raw, ""), |s| (s, ",no-resolve"));
                let condition = prefix.strip_suffix(",relay").ok_or(BAD)?;
                rows[i] = format!("{condition},{}{suffix}", outlet(slot)).into();
            }
        }
        Engine::SingBox => {
            let rows = cfg["route"]["rules"].as_array_mut().ok_or(BAD)?;
            for (i, &slot) in order.iter().enumerate().filter(|(_, s)| **s != 0) {
                let row = rows.get_mut(i).ok_or(BAD)?;
                if row["outbound"] != "proxy" {
                    return Err(BAD.into());
                }
                row["outbound"] = outlet(slot).into();
            }
        }
        Engine::Xray | Engine::RustLite => {
            let rows = cfg["routing"]["rules"].as_array_mut().ok_or(BAD)?;
            let mut index = 0;
            for mut row in std::mem::take(rows) {
                if index == order.len() {
                    rows.push(row);
                    continue;
                }
                let field = ["domain", "ip", "process"]
                    .into_iter()
                    .find(|f| row[*f].is_array())
                    .ok_or(BAD)?;
                let values = row[field].take();
                let values = values.as_array().ok_or(BAD)?;
                let slots = order.get(index..index + values.len()).ok_or(BAD)?;
                let mut start = 0;
                while start < slots.len() {
                    let slot = slots[start];
                    let mut end = start + 1;
                    while end < slots.len() && slots[end] == slot {
                        end += 1;
                    }
                    let mut next = row.clone();
                    next[field] = Value::Array(values[start..end].to_vec());
                    if slot != 0 {
                        if next["outboundTag"] != "proxy" {
                            return Err(BAD.into());
                        }
                        next["outboundTag"] = outlet(slot).into();
                    }
                    rows.push(next);
                    start = end;
                }
                index += values.len();
            }
            if index != order.len() {
                return Err(BAD.into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grouped() -> Session {
        let mut s = Session::new();
        s.profile.nodes = crate::session_tests::paired_nodes();
        s.profile.rules = "DOMAIN,before.test,PROXY\nMATCH,DIRECT".into();
        for (i, host) in ["one.test", "two.test"].into_iter().enumerate() {
            let id = key(&s.profile.nodes[i]);
            s.act(46, i, &format!("1,1;{id}\n2\nGroup {i}\n{host}"))
                .unwrap();
        }
        s
    }
    #[test]
    fn binding_is_independent_of_selection_and_credential_order() {
        let mut s = grouped();
        let raw = serde_json::to_vec(&s.profile).unwrap();
        s.profile = serde_json::from_slice(&raw).unwrap();
        s.profile.nodes.reverse();
        assert_eq!(s.group_text(76302, 0), "One");
        assert_eq!(s.group_text(76302, 1), "Two");
        assert_eq!(s.profile.selected, 0);
        assert!(!s.group_text(76300, 0).contains("sample"));
        s.profile.nodes.remove(0);
        assert!(s.profile.validate_bindings().is_err());
        assert!(
            s.profile
                .plan(Selection(None), 15, false, false, None)
                .is_err()
        );
        s.act(47, 1, "").unwrap();
        assert!(s.profile.validate_bindings().is_ok());
    }
    #[test]
    fn interleaved_merged_rules_have_their_own_tag_on_every_backend() {
        let mut s = grouped();
        s.profile.lists[0].before_manual = Some(0);
        for e in mimo_engine::ALL {
            let cfg = s
                .profile
                .plan(Selection(Some(e)), 15, false, false, None)
                .unwrap()
                .config;
            match e {
                Engine::Xray | Engine::RustLite => {
                    let r = &cfg["routing"]["rules"];
                    assert_eq!(r[0]["outboundTag"], "mimo-group-1");
                    assert_eq!(r[1]["outboundTag"], "proxy");
                    assert_eq!(r[2]["outboundTag"], "mimo-group-2");
                    assert_eq!(r[3]["outboundTag"], "direct");
                }
                Engine::SingBox => {
                    let r = &cfg["route"]["rules"];
                    assert_eq!(r[0]["outbound"], "mimo-group-1");
                    assert_eq!(r[1]["outbound"], "proxy");
                    assert_eq!(r[2]["outbound"], "mimo-group-2");
                    assert_eq!(cfg["route"]["final"], "direct");
                }
                Engine::Mihomo => {
                    let r = &cfg["rules"];
                    assert_eq!(r[0], "DOMAIN-SUFFIX,one.test,mimo-group-1");
                    assert_eq!(r[1], "DOMAIN,before.test,relay");
                    assert_eq!(r[2], "DOMAIN-SUFFIX,two.test,mimo-group-2");
                    assert_eq!(r[3], "MATCH,DIRECT");
                }
            }
        }
    }
}
