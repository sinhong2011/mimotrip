//! Read-only snapshots for the home screen. Only explicit actions probe services
//! or open a temporary, authenticated listener. Never persist a client address.
use super::{Session, dashboard_feed::Feed, lan_share, service_status::Services, size};
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Dashboard {
    services: Services,
    clients: Feed,
    dns: Vec<(String, String)>,
    recent: Vec<(String, String, String, String)>,
    local: Option<Ipv4Addr>,
    sampled: Option<Instant>,
    share: Option<lan_share::Share>,
}
impl Dashboard {
    pub(super) fn reset_services(&mut self) {
        self.services.reset();
    }
    pub(super) fn reset(&mut self) {
        self.share = None;
        self.dns.clear();
        self.recent.clear();
        self.clients.reset();
        self.services.reset();
    }

    pub(super) fn poll(&mut self) {
        self.services.poll();
        self.clients.poll();
        if self.share.as_ref().is_some_and(|share| !share.active()) {
            self.share = None;
        }
    }

    fn refresh_ip(&mut self) {
        if self
            .sampled
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(10))
        {
            let ip = lan_share::local_ip();
            if ip != self.local {
                self.share = None;
            }
            self.local = ip;
            self.sampled = Some(Instant::now());
        }
    }
}
impl Session {
    pub(super) fn dashboard_action(
        &mut self,
        op: u64,
        idx: usize,
        input: &str,
    ) -> Result<(), String> {
        let home = &mut self.dashboard;
        match op {
            75000 => {
                home.refresh_ip();
                if idx == 3 && self.observing {
                    home.recent = self
                        .core
                        .as_ref()
                        .map(|(c, _)| c.recent_requests())
                        .unwrap_or_default();
                } else {
                    home.recent.clear();
                }
                if idx == 2 && self.observing {
                    home.dns = self
                        .core
                        .as_ref()
                        .map(|(c, _)| c.dns_rows())
                        .unwrap_or_default();
                } else {
                    home.dns.clear();
                }
                if idx == 1 && self.core.is_some() {
                    home.clients.request(self.profile.port);
                } else if home.clients.status() != 0 {
                    home.clients.reset();
                }
            }
            75001 => {
                if self.core.is_none() {
                    return Err("請先啟動本機代理".into());
                }
                if !home.services.busy() {
                    home.services
                        .start(self.profile.port, self.usage.service_checks());
                }
            }
            75002 => {
                if self.core.is_none() || self.tun || self.pending.is_some() || home.share.is_some()
                {
                    return Err(self
                        .language
                        .pick(
                            "請先啟動本機代理並關閉 TUN",
                            "请先启动本机代理并关闭 TUN",
                            "Start the local proxy with TUN off first",
                        )
                        .into());
                }
                let Some(ip) = home.local else {
                    return Err(self
                        .language
                        .pick(
                            "找不到私人網絡",
                            "找不到私有网络",
                            "No private network found",
                        )
                        .into());
                };
                let peer: Ipv4Addr = input.trim().parse().map_err(|_| {
                    self.language.pick(
                        "請輸入裝置的內網 IPv4",
                        "请输入设备的内网 IPv4",
                        "Enter the device’s private IPv4 address",
                    )
                })?;
                home.share = Some(
                    lan_share::Share::start(ip, peer, self.profile.port).map_err(|_| {
                        self.language.pick(
                            "無法分享，請檢查裝置 IP 和網絡",
                            "无法共享，请检查设备 IP 和网络",
                            "Cannot share. Check the device IP and network.",
                        )
                    })?,
                );
                self.notice("", false);
            }
            75003 => {
                home.share = None;
            }
            75004 => {
                home.clients.reset();
                home.dns.clear();
                home.recent.clear();
            }
            _ => return Err("未知操作".into()),
        }
        Ok(())
    }

    pub(super) fn dashboard_number(&self, key: u64) -> u64 {
        let home = &self.dashboard;
        match key {
            75001 => home.services.busy() as u64,
            75002 => home.share.as_ref().map_or(0, |s| s.minutes()),
            75003..=75005 => home.services.state((key - 75003) as usize),
            75006 => home.clients.status(),
            75007 => home.clients.len() as u64,
            75010 => self.card_percent(),
            75011..=75013 => self.usage.service_slot((key - 75011) as usize),
            75034 => home.recent.len() as u64,
            _ => 0,
        }
    }

    pub(super) fn dashboard_text(&self, key: u64, idx: usize) -> String {
        let home = &self.dashboard;
        match key {
            75000 => home.local.map(|ip| ip.to_string()).unwrap_or_default(),
            75001 => match home.services.label(idx).as_str() {
                "Timeout" => self.language.pick("逾時", "超时", "Timeout").into(),
                "Failed" => self.language.pick("失敗", "失败", "Failed").into(),
                value => value.into(),
            },
            75002 => home.share.as_ref().map(|s| s.address()).unwrap_or_default(),
            // Only read by the explicit sharing detail sheet, never by the overview cache.
            75003 => home
                .share
                .as_ref()
                .map(|s| s.password().to_owned())
                .unwrap_or_default(),
            75010 => self.card_quota(),
            75011 => self.card_expiry(),
            75040 | 75041 => self.dashboard_rows(idx, key == 75041),
            _ => String::new(),
        }
    }
    // Transfer the selected table in one IPC reply. Don't combine data from
    // different core polls or send a credential, request path or raw capture.
    fn dashboard_rows(&self, source: usize, expanded: bool) -> String {
        let home = &self.dashboard;
        let mut text = String::new();
        // Attach a rule draft to the exact snapshot shown. Looking up a row by
        // index after a network event could target a different host entirely.
        let mut append = |name: &str, detail: &str, value: &str, draft_host: Option<&str>| {
            let start = text.len();
            for (sep, field) in [("", name), ("\t", detail), ("\t", value)] {
                text.push_str(sep);
                text.extend(
                    field[..field.floor_char_boundary(field.len().min(320))]
                        .chars()
                        .filter(|c| !c.is_control()),
                );
            }
            if expanded {
                text.push('\t');
                if let Some(host) = draft_host.filter(|host| {
                    !host.is_empty()
                        && host.len() <= 253
                        && host
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b".-_:".contains(&b))
                }) {
                    text.push_str(host);
                } else {
                    text.push('-');
                }
            }
            text.push('\n');
            if expanded && text.len() > 64 * 1024 {
                text.truncate(start);
            }
        };
        match source {
            0 => {
                for i in 0..home.clients.len().min(if expanded { 100 } else { 24 }) {
                    append(&home.clients.app(i), &home.clients.endpoint(i), "TCP", None);
                }
            }
            1 => {
                for (target, protocol, tag, source) in
                    home.recent.iter().take(if expanded { 64 } else { 24 })
                {
                    let detail = if let Some((_, port)) = source.rsplit_once(':') {
                        format!("{protocol} · {port}")
                    } else {
                        protocol.clone()
                    };
                    let host = match target.rsplit_once(':') {
                        Some((host, _)) if target.starts_with('[') || !host.contains(':') => {
                            host.trim_matches(['[', ']'])
                        }
                        _ => target.as_str(),
                    };
                    append(target, &detail, tag, Some(host));
                }
            }
            2 if !expanded => {
                for i in 0..self.debug.number(41).min(24) {
                    let field = |n| self.debug.display(n, i as usize);
                    append(
                        &field(50),
                        &format!("{}  {}", field(43), self.debug.number(6000 + i)),
                        &format!("{}  ·  {}", field(45), field(46)),
                        None,
                    );
                }
            }
            3 if !expanded => {
                for r in self.requests.iter().rev().take(24) {
                    let code = if r.status == 0 {
                        "—".to_string()
                    } else {
                        r.status.to_string()
                    };
                    append(
                        &r.host,
                        &format!("{}  {code}", r.method),
                        &format!("{}  ·  {} ms", size(r.bytes), r.ms),
                        None,
                    );
                }
            }
            4 => {
                let count = home.dns.len().min(if expanded { 64 } else { 16 });
                for (host, note) in home.dns.iter().take(count) {
                    append(host, "Xray", note, Some(host));
                }
                for (host, ms) in self
                    .requests
                    .iter()
                    .rev()
                    .filter_map(|r| Some((&r.host, r.dns_ms?)))
                    .take(if expanded { 32 } else { 24 - count })
                {
                    append(
                        host,
                        "HAR",
                        &format!("{ms} ms"),
                        Some(host.trim_matches(['[', ']'])),
                    );
                }
            }
            _ => {}
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_home_cannot_open_network_services() {
        let mut s = Session::new();
        assert!(s.act(75001, 0, "").is_err());
        assert!(s.act(75002, 0, "10.0.0.2").is_err());
        assert_eq!(s.value(75002), 0);
        assert_eq!(s.display(75003, 0), "");
        assert_eq!(s.value(75006), 0);
        assert_eq!(s.value(75007), 0);
        assert_eq!(s.display(75001, 0), "—");
    }

    #[test]
    fn requests_and_dns_are_independent_and_redacted() {
        let mut s = Session::new();
        s.requests=crate::har::parse(r#"{"log":{"entries":[
          {"request":{"url":"https://example.com/?secret"},"timings":{"dns":-1}},
          {"request":{"url":"https://example.org/secret","method":"post"},"response":{"status":201},"timings":{"dns":2.8}},
          {"request":{"url":"https://example.net/"},"timings":{"dns":0}},
          {"request":{"url":"https://example.com/"}}
        ]}}"#).unwrap();
        assert_eq!(
            s.display(75040, 4),
            "example.net\tHAR\t0 ms\nexample.org\tHAR\t3 ms\n"
        );
        let text = s.display(75040, 3);
        assert!(text.contains("example.org\tPOST  201\t") && !text.contains("secret"));
        s.requests.clear();
        assert!(s.display(75040, 4).is_empty());
    }

    #[test]
    fn expanded_tables_keep_drafts_bound_to_the_observed_host() {
        let mut s = Session::new();
        s.dashboard.recent = vec![
            (
                "api.example.org:443".into(),
                "TCP".into(),
                "proxy".into(),
                "127.0.0.1:111".into()
            );
            64
        ];
        s.dashboard.recent[0].0 = "[2001:db8::1]:80".into();
        s.dashboard.recent[1].0 = "192.0.2.15:8443".into();
        s.dashboard.recent[2].0 = "injected,PROXY\nBAD".into();
        let snapshot = s.display(75041, 1);
        s.dashboard.recent.clear();
        assert_eq!(snapshot.lines().count(), 64);
        assert!(snapshot.lines().all(|r| r.matches('\t').count() == 3));
        assert!(snapshot.lines().next().unwrap().ends_with("\t2001:db8::1"));
        assert!(snapshot.lines().nth(1).unwrap().ends_with("\t192.0.2.15"));
        assert!(snapshot.lines().nth(2).unwrap().ends_with("\t-"));
        assert!(snapshot.ends_with("\tapi.example.org\n"));
        assert!(s.display(75041, 1).is_empty());
        s.dashboard.dns = vec![("a".repeat(253), "A · Cache".into()); 64];
        let url = concat!("https://", "user:password@foo.example.org/sensitive");
        let entry = serde_json::json!({"request":{"url":url},"timings":{"dns":7}});
        let har = serde_json::json!({"log":{"entries":[entry]}});
        s.requests = crate::har::parse(&har.to_string()).unwrap();
        let dns = s.display(75041, 4);
        assert_eq!(dns.lines().count(), 65);
        assert!(dns.len() < 65536 && !dns.contains("password") && !dns.contains("sensitive"));
        assert!(dns.ends_with("foo.example.org\tHAR\t7 ms\tfoo.example.org\n"));
    }

    #[test]
    fn table_is_bounded_and_cannot_inject_rows() {
        let mut s = Session::new();
        s.dashboard.recent = vec![
            (
                "例".repeat(600),
                "TCP\n\r".into(),
                "proxy\t".into(),
                "127.0.0.1:2345".into()
            );
            64
        ];
        let text = s.display(75040, 1);
        assert!(text.len() < 24576);
        assert_eq!(text.lines().count(), 24);
        assert!(
            text.lines()
                .all(|r| r.matches('\t').count() == 2 && r.ends_with("\tTCP · 2345\tproxy"))
        );
        s.dashboard.reset();
        assert!(s.display(75040, 1).is_empty());
    }
}
