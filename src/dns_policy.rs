//! TUN DNS deliberately separates node bootstrap, proxy DNS and opt-in
//! direct exceptions. Literal DoH IPv4 endpoints never need system DNS.
use crate::{Session, language::Language};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::Ipv4Addr;

const DEFAULT: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
pub(super) struct Settings {
    pub bootstrap: Ipv4Addr,
    pub proxy: Ipv4Addr,
    pub direct: Ipv4Addr,
    pub suffixes: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            bootstrap: DEFAULT,
            proxy: DEFAULT,
            direct: DEFAULT,
            suffixes: Vec::new(),
        }
    }
}

fn valid_resolver(ip: Ipv4Addr) -> bool {
    // Exclude local networks, TUN/fake IPv4 pools, carrier NAT and special-use ranges.
    let [a, b, c, _] = ip.octets();
    a > 0
        && a < 224
        && !ip.is_private()
        && !ip.is_link_local()
        && !ip.is_loopback()
        && !ip.is_documentation()
        && !matches!(
            (a, b, c),
            (100, 64..=127, _) | (198, 18 | 19, _) | (192, 0, 0) | (192, 88, 99)
        )
}

fn parse_resolver(input: &str) -> Option<Ipv4Addr> {
    let input = input.trim();
    let ip = if let Some(rest) = input.strip_prefix("https://") {
        rest.strip_suffix("/dns-query")?
    } else {
        input
    };
    ip.parse().ok().filter(|v| valid_resolver(*v))
}

fn valid_suffix(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.bytes().any(|b| b.is_ascii_alphabetic())
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b == b'-' || b.is_ascii_alphanumeric())
        })
}

impl Settings {
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }

    pub fn validate(&self) -> Result<(), String> {
        if [self.bootstrap, self.direct, self.proxy]
            .into_iter()
            .all(valid_resolver)
            && self.suffixes.len() <= 64
            && self.suffixes.iter().all(|s| valid_suffix(s))
            && self.suffixes.join(", ").len() <= 4096
        {
            Ok(())
        } else {
            Err("TUN DNS 設定無效，請重新設定。".into())
        }
    }

    fn parse(input: &str, lang: Language) -> Result<Self, String> {
        let invalid = lang.pick(
            "請輸入支援 DoH 的公用 IPv4 位址。",
            "请输入支持 DoH 的公网 IPv4 地址。",
            "Enter a public IPv4 address that supports DoH.",
        );
        let mut fields = input.splitn(4, '\n');
        let mut endpoint = || fields.next().and_then(parse_resolver).ok_or(invalid);
        let mut settings = Self {
            bootstrap: endpoint()?,
            proxy: endpoint()?,
            direct: endpoint()?,
            suffixes: vec![],
        };
        let suffixes = fields.next().ok_or(invalid)?;
        let bad_list = lang.pick(
            "請輸入最多 64 個網域，以逗號分隔，合計不超過 4096 個字元。",
            "请输入最多 64 个域名，用逗号分隔，合计不超过 4096 个字符。",
            "Enter up to 64 comma-separated domains, at most 4,096 characters.",
        );
        if suffixes.len() > 8192 {
            return Err(bad_list.into());
        }
        for host in suffixes.split([',', '，', '\n']) {
            let name = host.trim();
            if name.is_empty() {
                continue;
            }
            let name = name.strip_suffix('.').unwrap_or(name).to_ascii_lowercase();
            if !valid_suffix(&name) {
                return Err(bad_list.into());
            }
            if !settings.suffixes.contains(&name) {
                settings.suffixes.push(name);
            }
        }
        settings.validate().map_err(|_| bad_list)?;
        Ok(settings)
    }
}

pub fn doh(ip: Ipv4Addr) -> String {
    format!("https://{ip}/dns-query")
}

pub fn sing_doh(ip: Ipv4Addr, tag: &str) -> Value {
    let mut server = json!({"type":"https","tag":tag,"server":ip,"path":"/dns-query","tls":{"enabled":true,"server_name":ip}});
    if ip == DEFAULT {
        server["tls"]["server_name"] = "one.one.one.one".into();
    }
    server
}

impl Session {
    pub(super) fn dns_action(&mut self, op: u64, idx: usize, input: &str) -> Result<(), String> {
        if op >= 76120 {
            return self.connection_action(op, input);
        }
        let lang = self.language;
        if self.core.is_some() || self.pending.is_some() {
            return Err(lang
                .pick(
                    "請先停止代理及等待工作完成。",
                    "请先停止代理并等待任务完成。",
                    "Stop the proxy and wait for pending tasks.",
                )
                .into());
        }
        match op {
            76100 => {
                let new = if idx == 1 {
                    Settings::default()
                } else {
                    Settings::parse(input, lang)?
                };
                self.changed |= self.profile.dns != new;
                self.profile.dns = new;
                self.notice(
                    lang.pick(
                        "DNS 設定將於下次啟動 TUN 時生效。",
                        "DNS 设置将在下次启动 TUN 时生效。",
                        "DNS settings take effect the next time TUN starts.",
                    ),
                    false,
                );
            }
            76101 if idx <= 1 => {
                self.track_connections = idx == 1;
                self.notice("", false);
            }
            _ => return Err("未知操作".into()),
        }
        Ok(())
    }

    pub(super) fn dns_display(&self, key: u64) -> String {
        let dns = &self.profile.dns;
        match key {
            76100 => dns.bootstrap.to_string(),
            76101 => dns.proxy.to_string(),
            76102 => dns.direct.to_string(),
            76103 => dns.suffixes.join(", "),
            76120 => self.connection_rows(),
            _ => String::new(),
        }
    }

    pub(super) fn dns_number(&self, key: u64) -> u64 {
        match key {
            76100 => self.profile.dns.suffixes.len() as u64,
            76101 => self.track_connections as u64,
            76102 => !self.profile.dns.is_default() as u64,
            76120 => self.connection_state(),
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bad_inputs_are_atomic_and_never_set_system_dns() {
        let mut app = Session::new();
        for input in [
            "127.0.0.1",
            "192.168.1.1",
            "0.0.0.0",
            "198.18.203.1",
            "100.68.7.9",
            "https://resolver.test/dns-query",
            "http://1.1.1.1/dns-query",
            "1.1.1.1#relay",
            "1.1.1.1:53",
            "https://1.1.1.1/dns-query?secret",
        ] {
            assert!(
                app.act(76100, 0, &format!("{input}\n1.1.1.1\n8.8.8.8\n"))
                    .is_err()
            );
        }
        for s in [
            "local",
            "*.example.org",
            "com",
            "9.9.9.9",
            "https://host.example",
            "a.test#site",
            "evil..test",
        ] {
            assert!(
                app.act(76100, 0, &format!("1.1.1.1\n8.8.8.8\n9.9.9.9\n{s}"))
                    .is_err()
            );
        }
        assert!(app.profile.dns.is_default() && !app.changed && !app.tun && app.system.is_none());
        app.act(
            76100,
            0,
            "https://1.0.0.1/dns-query\n8.8.8.8\n9.9.9.9\nA.test, b.test, A.test.",
        )
        .unwrap();
        assert_eq!(app.display(76103, 0), "a.test, b.test");
        assert!(app.changed && !app.tun);
        app.act(76101, 1, "").unwrap();
        let bytes = serde_json::to_vec(&app.profile).unwrap();
        let saved: crate::Profile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(app.profile.dns, saved.dns);
        assert!(
            !std::str::from_utf8(&bytes)
                .unwrap()
                .contains("track_connections")
        );
        app.act(76100, 1, "").unwrap();
        assert!(app.profile.dns.is_default());
    }
}
