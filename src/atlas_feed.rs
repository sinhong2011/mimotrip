//! Map data comes from opt-in observations, never inferred from preview rules.
//! Xray provides recent accepted requests. Other engines provide active snapshots.
//! Replace the previous frame rather than adding counters across refreshes.
use crate::{Session, runtime};
use mimo_engine::Engine;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

pub(super) struct Recent {
    pub(super) host: String,
    pub(super) exit: String,
    pub(super) source: Option<SocketAddr>,
    pub(super) received: Instant,
}

// The Xray access log contains a local peer, not a process. Associate only
// requests that are fresh when we start a socket snapshot. Retain an exact
// event match, never carry ownership forward to another use of the port.
#[derive(Default)]
pub(super) struct Owners {
    pid: u32,
    feed: crate::dashboard_feed::Feed,
    started: Option<Instant>,
    entries: HashMap<(Instant, SocketAddr), String>,
}
impl Owners {
    fn update(&mut self, pid: u32, port: u16, rows: &[Recent]) {
        if self.pid != pid {
            *self = Self {
                pid,
                ..Self::default()
            };
        }
        self.feed.poll();
        self.entries.retain(|&(at, peer), _| {
            rows.iter()
                .any(|r| r.received == at && r.source == Some(peer))
        });
        let last = self.started;
        if self.feed.status() >= 2 {
            if let Some(t) = last.filter(|t| t.elapsed() <= Duration::from_secs(4)) {
                for row in rows {
                    if let Some(peer) = row.source
                        && row.received <= t
                        && t.duration_since(row.received) <= Duration::from_secs(2)
                        && let Some(app) = self.feed.app_for(peer)
                    {
                        self.entries.entry((row.received, peer)).or_insert(app);
                    }
                }
            }
            self.feed.reset();
        }
        if self.feed.status() == 0
            && last.is_none_or(|t| t.elapsed() >= Duration::from_secs(1))
            && rows.iter().any(|r| {
                r.source.is_some()
                    && r.received.elapsed() <= Duration::from_secs(2)
                    && last.is_none_or(|t| r.received > t)
            })
        {
            self.started = Some(Instant::now());
            self.feed.request(port);
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Flow {
    pub(super) host: String,
    pub(super) app: String,
    pub(super) rule: String,
    pub(super) ip: Option<IpAddr>,
    pub(super) action: u64,
    pub(super) node: Option<usize>,
    pub(super) count: u64,
    pub(super) up: u64,
    pub(super) down: u64,
}

#[derive(Clone)]
pub(super) struct Sample {
    pub(super) host: String,
    pub(super) app: String,
    pub(super) rule: String,
    pub(super) ip: Option<IpAddr>,
    pub(super) exit: String,
    pub(super) up: u64,
    pub(super) down: u64,
}

fn outbound(s: &Session, tag: &str) -> (u64, Option<usize>) {
    let p = &s.profile;
    if let Some(i) = crate::firewall::app_slot(tag) {
        let node = p
            .apps
            .entries()
            .nth(i)
            .and_then(|(_, d)| d.binding.as_deref())
            .and_then(|id| s.binding_labels.borrow_mut().index(p, s.revision, id));
        return (1, node);
    }
    match tag {
        "direct" | "DIRECT" => (2, None),
        "block" | "reject" | "REJECT" => (3, None),
        "proxy" | "relay" => (1, (p.selected < p.nodes.len()).then_some(p.selected)),
        _ => {
            let Some(slot) = tag
                .strip_prefix("mimo-group-")
                .filter(|n| n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|n| n.parse::<usize>().ok())
                .filter(|n| (1..=16).contains(n))
            else {
                return (0, None);
            };
            // Only explicitly bound proxy groups get their own outbound tag.
            // A missing binding must never fall back to the selected node.
            let node = p
                .lists
                .get(slot - 1)
                .filter(|g| g.enabled && g.action == 2)
                .and_then(|g| g.binding.as_deref())
                .and_then(|id| s.binding_labels.borrow_mut().index(p, s.revision, id));
            (1, node)
        }
    }
}

fn flow(s: &Session, sample: Sample) -> Option<Flow> {
    let raw = sample.host.strip_suffix('.').unwrap_or(&sample.host);
    let literal = raw.parse::<IpAddr>().ok().map(|ip| ip.to_canonical());
    let ip = sample.ip.map(|ip| ip.to_canonical()).or(literal);
    let host = match literal {
        Some(addr) => addr.to_string(),
        None => runtime::domain_name(raw).or_else(|| ip.map(|addr| addr.to_string()))?,
    };
    let (action, node) = outbound(s, &sample.exit);
    // Only a group with its own observed outbound tag can be identified.
    let rule = sample
        .exit
        .strip_prefix("mimo-group-")
        .and_then(|t| t.parse::<usize>().ok()?.checked_sub(1))
        .and_then(|i| s.profile.lists.get(i))
        .filter(|_| node.is_some() && action == 1)
        .map_or_else(
            || {
                if crate::firewall::app_slot(&sample.exit).is_some() && node.is_some() {
                    s.language.pick("程式規則", "程序规则", "App rule").into()
                } else {
                    sample.rule
                }
            },
            |g| g.name.clone(),
        );
    Some(Flow {
        host,
        app: sample.app,
        rule,
        ip,
        action,
        node,
        count: 1,
        up: sample.up,
        down: sample.down,
    })
}

pub(super) fn collect(s: &mut Session) -> (u64, Vec<Flow>) {
    let (Some((core, _)), Some(engine)) = (&mut s.core, s.active_engine) else {
        s.atlas.owners = Owners::default();
        return (0, Vec::new());
    };
    match engine {
        Engine::Xray => {
            let pid = core.id();
            let Some(rows) = core.atlas_requests() else {
                return (3, Vec::new());
            };
            s.atlas.owners.update(pid, s.profile.port, &rows);
            let flows = rows
                .into_iter()
                .take(64)
                .filter_map(|r| {
                    let app = r
                        .source
                        .and_then(|peer| s.atlas.owners.entries.get(&(r.received, peer)).cloned())
                        .unwrap_or_default();
                    flow(
                        s,
                        Sample {
                            host: r.host,
                            exit: r.exit,
                            app,
                            rule: String::new(),
                            ip: None,
                            up: 0,
                            down: 0,
                        },
                    )
                })
                .collect();
            (1, flows)
        }
        Engine::Mihomo | Engine::SingBox | Engine::RustLite => {
            s.atlas.owners = Owners::default();
            let Some(tracker) = core.tracker.as_mut() else {
                return (4, Vec::new());
            };
            let Ok(rows) = tracker.map_samples() else {
                return (6, Vec::new());
            };
            (2, rows.into_iter().filter_map(|row| flow(s, row)).collect())
        }
    }
}

pub(super) fn leave(s: &mut Session) {
    s.atlas.owners = Owners::default();
    if let Some(tracker) = s.core.as_mut().and_then(|(c, _)| c.tracker.as_mut()) {
        tracker.leave_map();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_observed_hosts_and_addresses_are_map_targets() {
        let mut s = Session::new();
        assert_eq!(collect(&mut s).0, 0);
        assert!(!s.observing);
        leave(&mut s);
        let row = |host: &str, ip: &str, exit: &str| {
            flow(
                &s,
                Sample {
                    host: host.into(),
                    app: String::new(),
                    rule: String::new(),
                    ip: ip.parse().ok(),
                    exit: exit.into(),
                    up: 17123,
                    down: 8199,
                },
            )
        };
        let a = row("ONE.TEST.", "203.0.113.2", "DIRECT").unwrap();
        assert_eq!(a.host, "one.test");
        assert_eq!(a.ip, "203.0.113.2".parse().ok());
        assert_eq!((a.action, a.node), (2, None));
        assert_eq!((a.up, a.down, a.count), (17123, 8199, 1));
        let b = row("two.test", "", "unrecognized").unwrap();
        assert_eq!((b.ip, b.action, b.node), (None, 0, None));
        let c = row("::ffff:192.0.2.4", "", "block").unwrap();
        assert_eq!(c.host, "192.0.2.4");
        assert_eq!(c.ip, "192.0.2.4".parse().ok());
        assert_eq!((c.action, c.node), (3, None));
        for bad in ["foo.test:443", "user@foo.test", "foo.test/private", ""] {
            assert!(row(bad, "", "relay").is_none());
            assert_eq!(
                row(bad, "2001:db8::1", "relay").unwrap().host,
                "2001:db8::1"
            );
        }
    }

    #[test]
    fn route_tags_resolve_pinned_nodes_without_guessing_unknown_exits() {
        let mut s = Session::new();
        s.profile.nodes = crate::session_tests::paired_nodes();
        let id = s
            .group_text(76300, 1)
            .split('\t')
            .next()
            .unwrap()
            .to_owned();
        s.act(46, 0, &format!("1,1;{id}\n2\nAI\nai.test")).unwrap();
        for proxy in ["proxy", "relay"] {
            assert_eq!(outbound(&s, proxy), (1, Some(0)));
        }
        assert_eq!(outbound(&s, "mimo-group-1"), (1, Some(1)));
        assert_eq!(outbound(&s, "mimo-group-2"), (1, None));
        s.act(76700, 2, &format!("Browser\t{id}")).unwrap();
        assert_eq!(outbound(&s, "mimo-app-1"), (1, Some(1)));
        assert_eq!(outbound(&s, "mimo-app-2"), (1, None));
        assert_eq!(outbound(&s, "mimo-app-01"), (0, None));
        assert_eq!(outbound(&s, "mimo-app-65"), (0, None));
        for tag in ["mimo-group-0", "mimo-group-17", "mimo-group-+1", "secret"] {
            assert_eq!(outbound(&s, tag), (0, None));
        }
        s.profile.nodes.reverse();
        s.revision += 1;
        assert_eq!(outbound(&s, "mimo-group-1"), (1, Some(0)));
        assert_eq!(outbound(&s, "mimo-app-1"), (1, Some(0)));
        s.profile.nodes.remove(0);
        s.revision += 1;
        assert_eq!(outbound(&s, "mimo-group-1"), (1, None));
        assert_eq!(outbound(&s, "mimo-app-1"), (1, None));
    }
}
