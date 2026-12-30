//! The same deterministic control plane is used by Blood, SwiftUI and Packet Tunnel.
//! Only host code manages processes, sockets, operating system permissions and secrets.
mod adapters;
pub mod bench;
mod bridge;
pub mod clash;
pub mod edit;
pub mod routing;
pub mod subscription;
pub mod transfer;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subscription::Node;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[repr(u8)]
pub enum Engine {
    Xray = 1,
    SingBox,
    Mihomo,
    RustLite,
}
pub const ALL: [Engine; 4] = [
    Engine::Xray,
    Engine::SingBox,
    Engine::Mihomo,
    Engine::RustLite,
];
impl Engine {
    pub fn label(self) -> &'static str {
        match self {
            Self::Xray => "Xray-core",
            Self::SingBox => "sing-box",
            Self::Mihomo => "mihomo",
            Self::RustLite => "Rust Lite",
        }
    }
    pub fn mask(self) -> u8 {
        1 << (self as u8 - 1)
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Selection(pub Option<Engine>);
impl Selection {
    pub fn at(n: usize) -> Result<Self, String> {
        if n == 0 {
            return Ok(Self(None));
        }
        ALL.get(n - 1)
            .map(|e| Self(Some(*e)))
            .ok_or_else(|| "未知核心".into())
    }
    pub fn index(self) -> u64 {
        self.0.map_or(0, |e| e as u64)
    }
    pub fn label(self) -> &'static str {
        self.0.map_or("自動選擇", Engine::label)
    }
}

pub fn import(text: &str) -> Result<Vec<Node>, String> {
    if text.len() > subscription::BYTE_LIMIT {
        return Err("訂閱內容超過 2 MiB。".into());
    }
    let text = text.trim();
    if text.lines().any(|l| l.trim_start().starts_with("proxies:")) {
        return clash::parse(text);
    }
    if !text.contains("://")
        && text.contains("%3A")
        && let Ok(decoded) = percent_encoding::percent_decode_str(text).decode_utf8()
    {
        return subscription::parse(&decoded);
    }
    if text.contains(r"\://") || text.contains(r":\/\/") {
        return subscription::parse(&text.replace(r"\://", "://").replace(r":\/\/", "://"));
    }
    subscription::parse(text)
}

#[derive(Clone, Copy)]
pub enum Inbound {
    Mixed(u16),
    Tunnel,
}
pub struct Request<'a> {
    pub node: Option<&'a Node>,
    pub mode: u64,
    pub rules: &'a str,
    pub inbound: Inbound,
    pub selection: Selection,
    pub available: u8,
    /// Xray-specific destination observation. Aggregate desktop counters
    /// follow the selected engine and do not participate in engine choice.
    pub xray_stats: bool,
}
#[derive(Serialize)]
pub struct Plan {
    pub engine: Engine,
    pub config: Value,
}
impl Request<'_> {
    pub fn order(&self) -> [Engine; 4] {
        use Engine::*;
        match self.node.map(|n| n.protocol.as_str()) {
            Some("hysteria") => [SingBox, Xray, Mihomo, RustLite],
            Some("shadowsocks") if !self.xray_stats && self.mode == 0 => {
                [RustLite, Xray, SingBox, Mihomo]
            }
            _ if self.mode == 1 => [Mihomo, Xray, SingBox, RustLite],
            _ => ALL,
        }
    }
    pub fn plan(&self) -> Result<Plan, String> {
        if self.mode > 2 || self.rules.len() > 256 * 1024 {
            return Err("分流模式或規則大小不符".into());
        }
        if let Inbound::Mixed(port) = self.inbound
            && port < 1024
        {
            return Err("本機連接埠應介於 1024 與 65535".into());
        }
        if self.mode != 2 && self.node.is_none() {
            return Err("請先匯入節點".into());
        }
        let mut source = if self.mode == 2 {
            json!({})
        } else {
            subscription::config(
                self.node.unwrap(),
                match self.inbound {
                    Inbound::Mixed(p) => p,
                    Inbound::Tunnel => 10818,
                },
            )
        };
        if self.mode == 2
            && let Inbound::Mixed(port) = self.inbound
        {
            source["inbounds"] = json!([{"listen":"127.0.0.1","port":port,"tag":"local","protocol":"socks","settings":{"auth":"noauth","udp":true,"ip":"127.0.0.1"}}]);
            source["log"] = json!({"loglevel":"none"});
        }
        routing::apply(&mut source, self.mode, self.rules)?;
        let mut last = None;
        for e in self.order() {
            if self.selection.0.is_some_and(|selected| e != selected) {
                continue;
            }
            if self.available & e.mask() == 0 {
                if self.selection.0.is_some() {
                    return Err(format!("此裝置未安裝 {}，請選擇其他核心", e.label()));
                }
                continue;
            }
            if self.xray_stats && e != Engine::Xray {
                last =
                    Some("目的地觀察需要 Xray-core，請關閉目的地觀察或選擇 Xray-core".to_owned());
                continue;
            }
            match adapters::compile(e, self, &source) {
                Ok(config) => return Ok(Plan { engine: e, config }),
                Err(err) => last = Some(format!("{} 無法套用此設定，{err}", e.label())),
            }
        }
        Err(last.unwrap_or_else(|| "未找到可用核心，請檢查應用程式的 cores 目錄".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(n: &Node) -> Request<'_> {
        Request {
            node: Some(n),
            mode: 0,
            rules: "",
            inbound: Inbound::Mixed(10818),
            selection: Selection(None),
            available: 15,
            xray_stats: false,
        }
    }
    #[test]
    fn manual_never_falls_back() {
        let n = &import("vless://sample@example.test:443?type=xhttp").unwrap()[0];
        let mut r = sample(n);
        r.selection = Selection(Some(Engine::SingBox));
        assert!(r.plan().is_err());
        r.available = 1;
        assert!(r.plan().is_err());
        r.selection = Selection(None);
        assert_eq!(r.plan().unwrap().engine, Engine::Xray);
    }
    #[test]
    fn choices_preserve_rules_and_capabilities() {
        let n = &import("vless://sample@example.test:443").unwrap()[0];
        let mut r = sample(n);
        r.rules = "DOMAIN,ad.example,REJECT\nDOMAIN-SUFFIX,example,DIRECT";
        r.mode = 1;
        let p = r.plan().unwrap();
        assert_eq!(p.engine, Engine::Mihomo);
        assert_eq!(p.config["rules"][0], "DOMAIN,ad.example,REJECT");
        assert_eq!(p.config["rules"][1], "DOMAIN-SUFFIX,example,DIRECT");
        r.available = 2;
        let q = r.plan().unwrap();
        assert_eq!(q.engine, Engine::SingBox);
        assert_eq!(q.config["route"]["rules"][0]["action"], "reject");
        r.xray_stats = true;
        assert!(r.plan().is_err());
        r.available = 15;
        assert_eq!(r.plan().unwrap().engine, Engine::Xray);
        r.rules = "broken";
        assert!(r.plan().is_err())
    }
    #[test]
    fn explicit_final_action_is_preserved_for_all_cores() {
        let n = &import("trojan://sample@example.test:443").unwrap()[0];
        for action in ["DIRECT", "REJECT", "PROXY"] {
            let text = format!("DOMAIN,ai.test,PROXY\nMATCH,{action}\n# end");
            for engine in ALL {
                for inbound in [Inbound::Mixed(10818), Inbound::Tunnel] {
                    let mut r = sample(n);
                    r.mode = 1;
                    r.inbound = inbound;
                    r.rules = &text;
                    r.selection = Selection(Some(engine));
                    let cfg = r.plan().unwrap().config;
                    match engine {
                        Engine::Mihomo => {
                            assert_eq!(cfg["rules"][0], "DOMAIN,ai.test,relay");
                            assert_eq!(
                                cfg["rules"][1],
                                format!(
                                    "MATCH,{}",
                                    if action == "PROXY" { "relay" } else { action }
                                )
                            );
                        }
                        Engine::SingBox => {
                            let rules = cfg["route"]["rules"].as_array().unwrap();
                            assert!(
                                rules.iter().any(
                                    |r| r["domain"][0] == "ai.test" && r["outbound"] == "proxy"
                                )
                            );
                            if action == "REJECT" {
                                assert_eq!(rules.last().unwrap()["action"], "reject");
                            } else {
                                assert_eq!(cfg["route"]["final"], action.to_ascii_lowercase());
                            }
                        }
                        _ => {
                            assert_eq!(cfg["routing"]["rules"][0]["domain"][0], "full:ai.test");
                            assert_eq!(
                                cfg["routing"]["rules"][1]["outboundTag"],
                                action.to_ascii_lowercase()
                            );
                            assert_eq!(cfg["routing"]["rules"].as_array().unwrap().len(), 2);
                        }
                    }
                }
            }
        }
        for bad in [
            "MATCH,FOO",
            "MATCH,PROXY\nMATCH,DIRECT",
            "MATCH,PROXY\nDOMAIN,site.test,DIRECT",
            "MATCH,REJECT,PROXY",
        ] {
            assert!(routing::validate(bad).is_err());
        }
    }

    #[test]
    fn explicit_direct_never_receives_credentials() {
        let n = &import("trojan://must-not-escape@example.test:443").unwrap()[0];
        for e in ALL {
            let mut r = sample(n);
            r.mode = 2;
            r.selection = Selection(Some(e));
            for input in [Inbound::Tunnel, Inbound::Mixed(10818)] {
                r.inbound = input;
                let p = r.plan().unwrap();
                assert_eq!(p.engine, e);
                assert!(!p.config.to_string().contains("must-not-escape"));
            }
        }
    }
    #[test]
    fn pin_and_reality_are_not_silently_weakened() {
        for link in [
            "trojan://sample@example.test:443?pcs=abc",
            "vless://sample@example.test:443?security=reality&pbk=BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc&spx=%2Fspecial",
        ] {
            let n = &import(link).unwrap()[0];
            let mut r = sample(n);
            r.mode = 1;
            assert_eq!(r.plan().unwrap().engine, Engine::Xray);
            for e in [Engine::SingBox, Engine::Mihomo] {
                r.selection = Selection(Some(e));
                assert!(r.plan().is_err())
            }
        }
    }

    const REALITY_LINK: &str = "vless://test@example.test:443?security=reality&pbk=BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
    const REALITY_YAML: &str = "proxies:
  - type: vless
    server: example.test
    port: 443
    uuid: test
    reality-opts:
      public-key: BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";

    #[test]
    fn reality_client_option_roundtrips_to_mihomo_only() {
        let key = "support-x25519mlkem768";
        let base = import(REALITY_LINK).unwrap().remove(0);
        assert_eq!(import(REALITY_YAML).unwrap()[0].outbound, base.outbound);
        assert!(
            base.outbound["streamSettings"]["realitySettings"]
                .get(key)
                .is_none()
        );
        for enabled in [true, false] {
            let uri = format!("{REALITY_LINK}&{key}={enabled}");
            let yaml = format!("{REALITY_YAML}\n      {key}: {enabled}");
            let numeric = format!("{REALITY_LINK}&{key}={}", u8::from(enabled));
            let node = import(&uri).unwrap().remove(0);
            assert_eq!(
                node.outbound["streamSettings"]["realitySettings"][key],
                enabled
            );
            assert_eq!(import(&yaml).unwrap()[0].outbound, node.outbound);
            assert_eq!(import(&numeric).unwrap()[0].outbound, node.outbound);
            let restored = import(&node.outbound.to_string()).unwrap().remove(0);
            assert_eq!(restored.outbound, node.outbound);
            for engine in ALL {
                for inbound in [Inbound::Mixed(10818), Inbound::Tunnel] {
                    let config = |n: &Node| {
                        Request {
                            selection: Selection(Some(engine)),
                            inbound,
                            ..sample(n)
                        }
                        .plan()
                        .unwrap()
                        .config
                    };
                    let mut expected = config(&base);
                    assert!(!expected.to_string().contains(key));
                    if engine == Engine::Mihomo {
                        expected["proxies"][0]["reality-opts"][key] = enabled.into();
                    }
                    assert_eq!(config(&restored), expected);
                }
            }
        }
    }

    #[test]
    fn reality_client_option_rejects_invalid_values() {
        let key = "support-x25519mlkem768";
        for bad in [
            "",
            "2",
            "yes",
            "true%20",
            "true&support-x25519mlkem768=false",
        ] {
            assert!(import(&format!("{REALITY_LINK}&{key}={bad}")).is_err());
        }
        assert!(
            import(&format!(
                "vless://sample@example.test:443?security=tls&{key}=true"
            ))
            .is_err()
        );
        for bad in ["1", "null", "\"true\"", "[]"] {
            assert!(import(&format!("{REALITY_YAML}\n      {key}: {bad}")).is_err());
            let mut normalized = import(REALITY_LINK).unwrap().remove(0).outbound;
            normalized["streamSettings"]["realitySettings"][key] =
                serde_json::from_str(bad).unwrap();
            assert!(import(&normalized.to_string()).is_err());
        }
    }
}
