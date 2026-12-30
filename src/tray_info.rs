//! Bounded Windows popup details. No credentials, source URLs or raw outbounds
//! cross into the painter. The existing supervisor remains the only sampler.
use crate::{Session, language::Language, subscription::Node};
use mimo_engine::Engine;
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

#[derive(PartialEq, Eq, Default)]
pub(super) struct Info {
    pub lang: Language,
    pub started: Option<Instant>,
    pub active: Option<Engine>,
    pub switching: bool,
    pub tun: bool,
    pub ui_open: bool,
    pub system: bool,
    pub nodes: usize,
    pub protocol: String,
    pub subscriptions: usize,
    pub remaining: Option<u64>,
    pub metered: bool,
    pub traffic: Option<Box<Traffic>>,
}

#[derive(Clone, PartialEq, Eq, Default)]
pub(super) struct Traffic {
    pub sampled: Option<Instant>,
    pub up: u64,
    pub down: u64,
    pub uploads: [u64; 32],
    pub downloads: [u64; 32],
}

thread_local! {
    pub(super) static CURRENT: RefCell<Info> = RefCell::default();
}

fn protocol(node: &Node) -> String {
    let proto = match node.protocol.as_str() {
        "vless" => "VLESS",
        "vmess" => "VMess",
        "trojan" => "Trojan",
        "shadowsocks" | "ss" => "Shadowsocks",
        "tuic" => "TUIC",
        "hysteria" => "Hysteria",
        "hysteria2" => "Hysteria 2",
        "socks" => "SOCKS",
        "http" => "HTTP",
        "wireguard" => "WireGuard",
        _ => return String::new(),
    };
    let transport = match node.transport.as_str() {
        "tcp" | "raw" => "TCP",
        "ws" => "WS",
        "grpc" => "gRPC",
        "xhttp" => "XHTTP",
        "httpupgrade" => "HTTPUpgrade",
        "quic" => "QUIC",
        "kcp" => "KCP",
        _ => "",
    };
    let security = match node.security.as_str() {
        "reality" => "REALITY",
        "tls" => "TLS",
        _ => "",
    };
    [proto, transport, security]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ·  ")
}

impl Info {
    pub fn capture(s: &Session) -> Self {
        let p = &s.profile;
        let started = s.core.as_ref().map(|(_, start)| *start);
        let active = s.active_engine.filter(|_| started.is_some());
        Self {
            lang: s.language,
            started,
            active,
            switching: s.switching(),
            tun: s.tun,
            ui_open: s.ui_pid.is_some(),
            system: s.system.is_some(),
            nodes: p.nodes.len(),
            protocol: p.nodes.get(p.selected).map(protocol).unwrap_or_default(),
            subscriptions: usize::from(p.url.is_some())
                + p.history.iter().filter(|g| g.url.is_some()).count(),
            remaining: p.usage.remaining.filter(|_| p.url.is_some()),
            metered: p.metered,
            traffic: (active.is_some() && s.meter.is_some() && s.traffic.status() != 2).then(
                || {
                    Box::new(Traffic {
                        sampled: s.traffic.sampled,
                        up: s.traffic.up,
                        down: s.traffic.down,
                        uploads: s.traffic.up_history,
                        downloads: s.traffic.down_history,
                    })
                },
            ),
        }
    }

    pub fn summary(&self) -> String {
        let l = self.lang;
        if self.switching && self.started.is_none() {
            return l
                .pick("正在重新連線…", "正在重新连接…", "Reconnecting…")
                .into();
        }
        if self.started.is_none() {
            return if self.system {
                l.pick(
                    "系統代理待還原",
                    "系统代理待还原",
                    "System proxy restore pending",
                )
                .into()
            } else if self.tun {
                l.pick("下次啟動使用 TUN", "下次启动使用 TUN", "TUN on next start")
                    .into()
            } else if self.nodes == 0 {
                l.pick("尚未加入節點", "尚未添加节点", "No nodes added")
                    .into()
            } else {
                l.pick("本機代理待啟動", "本机代理待启动", "Local proxy ready")
                    .into()
            };
        }
        let scope = if self.tun {
            "TUN"
        } else if self.system {
            l.menu().system
        } else {
            l.pick("僅限本機", "仅限本机", "Local only")
        };
        match self.active {
            Some(engine) => format!("{scope}  ·  {}", engine.label()),
            None => scope.into(),
        }
    }

    pub fn node_count(&self) -> String {
        let noun = self.lang.pick(
            "個節點",
            "个节点",
            if self.nodes == 1 { "node" } else { "nodes" },
        );
        format!("{} {noun}", self.nodes)
    }

    pub fn quota(&self) -> String {
        if let Some(bytes) = self.remaining {
            let value = crate::size(bytes);
            return match self.lang {
                Language::Hant => format!("剩餘 {value}"),
                Language::Hans => format!("剩余 {value}"),
                Language::En => format!("{value} left"),
            };
        }
        let noun = self.lang.pick(
            "個訂閱",
            "个订阅",
            if self.subscriptions == 1 {
                "feed"
            } else {
                "feeds"
            },
        );
        format!("{} {noun}", self.subscriptions)
    }

    pub fn no_traffic(&self) -> &'static str {
        let l = self.lang;
        if self.switching && self.started.is_none() {
            l.pick("等待重新連線", "等待重新连接", "Reconnecting")
        } else if self.started.is_none() {
            l.pick("代理已停止", "代理已停止", "Proxy stopped")
        } else if !self.metered {
            l.pick("統計已關閉", "统计已关闭", "Meter off")
        } else if self.traffic.is_none() {
            l.pick("統計無法使用", "统计不可用", "Meter unavailable")
        } else {
            l.pick("等待統計資料", "等待统计数据", "Waiting for data")
        }
    }
}

impl Traffic {
    pub fn fresh(&self) -> bool {
        self.sampled
            .is_some_and(|at| at.elapsed() < Duration::from_secs(4))
    }
}

pub(super) fn uptime(seconds: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scope_follows_session_instead_of_previous_engine() {
        let mut s = Session::new();
        s.language = Language::En;
        s.active_engine = Some(Engine::RustLite);
        s.tun = true;
        let mut i = Info::capture(&s);
        assert!(i.active.is_none());
        assert_eq!(i.summary(), "TUN on next start");
        i.started = Some(Instant::now());
        i.active = Some(Engine::Mihomo);
        assert_eq!(i.summary(), format!("TUN  ·  {}", Engine::Mihomo.label()));
        assert_eq!(i.no_traffic(), "Meter unavailable");
        i.metered = false;
        assert_eq!(i.no_traffic(), "Meter off");
        i.tun = false;
        i.system = true;
        assert!(i.summary().starts_with("System proxy"));
        i.started = None;
        assert_eq!(i.summary(), "System proxy restore pending");
        i.switching = true;
        assert_eq!(i.summary(), "Reconnecting…");
        assert_eq!(i.no_traffic(), "Reconnecting");
        assert_eq!(uptime(3600 * 26 + 63), "26:01:03");
    }

    #[test]
    fn safe_node_details_and_real_quota() {
        let mut s = Session::new();
        s.language = Language::En;
        s.profile.nodes.push(Node {
            name: "node.example.org".into(),
            host: "node.example.org".into(),
            port: 443,
            protocol: "vless".into(),
            transport: "tcp".into(),
            security: "reality".into(),
            outbound: serde_json::Value::Null,
        });
        let projected = super::super::Model::capture(&s);
        assert_eq!(projected.labels[0].1, "Node 1");
        let info = Info::capture(&s);
        assert_eq!(info.protocol, "VLESS  ·  TCP  ·  REALITY");
        assert_eq!(info.node_count(), "1 node");
        s.profile.nodes[0].transport = "private-data".into();
        s.profile.usage.remaining = Some(1024);
        assert_eq!(Info::capture(&s).quota(), "0 feeds");
        s.profile.url = Some("https://example.org/secret".into());
        let info = Info::capture(&s);
        assert_eq!(info.protocol, "VLESS  ·  REALITY");
        assert_eq!(info.quota(), "1.0 KB left");
    }
}
