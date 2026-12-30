//! System proxy policy is local to a vault. It is never part of a subscription,
//! share link, or portable/WebDAV export. Rendering a preview never starts a server.
use crate::{Session, pac_rules};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::HashSet, net::IpAddr};
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "pac_tests.rs"]
mod tests;
const LOCAL: &str = "<local>;localhost;*.localhost;127.*;[::1]";
const LAN: &str = "10.*;192.168.*;169.254.*;172.16.*;172.17.*;172.18.*;172.19.*;172.20.*;172.21.*;172.22.*;172.23.*;172.24.*;172.25.*;172.26.*;172.27.*;172.28.*;172.29.*;172.30.*;172.31.*;local;*.local;lan;*.lan;home.arpa;*.home.arpa";
const INVALID: &str = "請輸入網域、*.子網域或 IP，例外清單最多 8192 字節。";
const HOST: &str = "請輸入有效的網域、IP 或 HTTP(S) 網址。";
const MAX: usize = 8192;
const PAC: usize = 2;
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Settings {
    code: usize,
    custom: String,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            code: 12,
            custom: String::new(),
        }
    }
}
impl Settings {
    pub(super) fn is_default(&self) -> bool {
        self == &Self::default()
    }
    fn from_input(code: usize, input: &str) -> Result<Self, String> {
        if code > 14 || code & 3 == 3 || input.len() > MAX * 4 {
            return Err(INVALID.into());
        }
        let mut seen = HashSet::new();
        let mut custom = Vec::new();
        for value in
            input.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '，' | '；'))
        {
            if value.is_empty() {
                continue;
            }
            let item = pattern(value).ok_or(INVALID)?;
            if seen.insert(item.clone()) {
                custom.push(item);
            }
        }
        let result = Self {
            code,
            custom: custom.join(";"),
        };
        if result.bypass().len() > MAX {
            return Err(INVALID.into());
        }
        Ok(result)
    }

    fn bypass(&self) -> String {
        [
            if self.code & 4 != 0 { LOCAL } else { "" },
            if self.code & 8 != 0 { LAN } else { "" },
            &self.custom,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(";")
    }

    fn method(&self) -> usize {
        self.code & 3
    }

    #[cfg(windows)]
    pub(super) fn group_script(
        &self,
        profile: &crate::Profile,
        rules: &str,
    ) -> Result<Option<String>, String> {
        if self.method() != PAC {
            return Ok(None);
        }
        let settings = Self::from_input(self.code, &self.custom)?;
        Ok(Some(
            pac_rules::compile_for(
                rules,
                1,
                profile.port,
                !profile.apps.empty(),
                &settings.bypass(),
            )?
            .script(),
        ))
    }

    #[cfg(windows)]
    pub(super) fn active_script(&self, profile: &crate::Profile) -> Result<Option<String>, String> {
        if self.method() != PAC {
            return Ok(None);
        }
        let settings = Self::from_input(self.code, &self.custom)?;
        Ok(Some(
            pac_rules::compile(profile, &settings.bypass())?.script(),
        ))
    }
}

fn plain_host(input: &str) -> Option<String> {
    if input.is_empty()
        || input.contains(['%', '*', '/', '@', '#', '?', '\\'])
        || input.chars().any(char::is_control)
    {
        return None;
    }
    if let Ok(ip) = input.parse::<IpAddr>() {
        return Some(ip.to_string());
    }
    if let Some(ip) = input.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Some(ip.parse::<std::net::Ipv6Addr>().ok()?.to_string());
    }
    let url::Host::Domain(name) = url::Host::parse(input).ok()? else {
        return None;
    };
    let name = name.strip_suffix('.').unwrap_or(&name);
    if name.len() > 253
        || name.split('.').any(|p| {
            p.is_empty()
                || p.len() > 63
                || p.starts_with('-')
                || p.ends_with('-')
                || !p
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        })
    {
        return None;
    }
    Some(name.to_owned())
}

fn host(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return Err(HOST.into());
    }
    if raw.contains("://") {
        let url = url::Url::parse(raw).map_err(|_| HOST)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(HOST.into());
        }
        return plain_host(url.host_str().ok_or(HOST)?).ok_or_else(|| HOST.into());
    }
    plain_host(raw).ok_or_else(|| HOST.into())
}

fn pattern(value: &str) -> Option<String> {
    if value.eq_ignore_ascii_case("<local>") {
        return Some("<local>".into());
    }
    if let Some(prefix) = value.strip_suffix(".*") {
        let segments = prefix.split('.').collect::<Vec<_>>();
        if segments.len() > 3
            || !segments
                .iter()
                .all(|s| s.parse::<u8>().is_ok_and(|n| n.to_string() == *s))
        {
            return None;
        }
        return Some(value.to_owned());
    }
    if let Some(base) = value.strip_prefix("*.") {
        let name = plain_host(base)?;
        if name.parse::<IpAddr>().is_ok() {
            return None;
        }
        return Some(format!("*.{name}"));
    }
    let name = plain_host(value)?;
    Some(if name.contains(':') {
        format!("[{name}]")
    } else {
        name
    })
}

pub(super) fn bypassed(bypass: &str, host: &str) -> Option<String> {
    match_bypass(bypass, host, true)
}

fn match_bypass(bypass: &str, host: &str, pac: bool) -> Option<String> {
    bypass
        .split(';')
        .filter(|p| !p.is_empty())
        .find(|p| {
            if *p == "<local>" {
                return !host.contains(['.', ':']);
            }
            if let Some(suffix) = p.strip_prefix("*.") {
                return host
                    .strip_suffix(suffix)
                    .is_some_and(|prefix| prefix.ends_with('.'));
            }
            if let Some(prefix) = p.strip_suffix('*') {
                return host.starts_with(prefix)
                    && (!pac || host.parse::<std::net::Ipv4Addr>().is_ok());
            }
            let address = p.trim_matches(['[', ']']);
            host == address
                || (pac
                    && address.contains(':')
                    && host
                        .parse::<std::net::Ipv6Addr>()
                        .is_ok_and(|ip| address.parse() == Ok(ip)))
        })
        .map(str::to_owned)
}

// The only data interpolated into this static program is JSON-encoded text.
// The PAC evaluator does not resolve the host or contact an external service.
pub(super) fn bypass_js(bypass: &str) -> String {
    let patterns = bypass
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_matches(['[', ']']))
        .collect::<Vec<_>>();
    let json = serde_json::to_string(&patterns).expect("serializable patterns");
    format!(
        r#"function bypass(host){{
var patterns={json},i,p,a,b;
for(i=0;i<patterns.length;i++){{
 p=patterns[i];
 if(p==="<local>" && host.indexOf(".")<0 && host.indexOf(":")<0) return true;
 if(p.slice(0,2)==="*." && host.slice(1-p.length)===p.slice(1))return true;
 if(p.slice(-1)==="*" && host.indexOf(p.slice(0,-1))===0 && mimoV4(host))return true;
 if(p===host)return true;
 if(p.indexOf(":")>=0 && host.indexOf(":")>=0){{
  a=mimoAddress(host);b=mimoAddress(p);
  if(a && b && a.join(".")===b.join("."))return true;
 }}
}}
return false;
}}
"#
    )
}

#[derive(Default)]
pub(super) struct Panel {
    preview: (u64, String),
    script: RefCell<Zeroizing<String>>,
    system: String,
}

#[cfg(windows)]
fn current() -> Result<String, String> {
    crate::system_proxy::current_bypass()
}
#[cfg(not(windows))]
fn current() -> Result<String, String> {
    Err("此功能只適用於 Windows。".into())
}

fn windows_patterns(value: &str) -> Option<String> {
    // Unsupported WinINet syntax (per-protocol, port-qualified, complex globs)
    // is deliberately reported as unknown instead of guessing Direct or Proxy.
    value
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(pattern)
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(";"))
}

#[cfg(windows)]
pub(super) struct Replacement {
    pub started: crate::Done,
    pub script: String,
    pub old: Option<crate::Launch>,
    pub restored: &'static str,
    pub failed: &'static str,
}

impl Session {
    // The core has started on the original port but is not committed yet. A
    // changed PAC must be published successfully before reporting new rules.
    #[cfg(windows)]
    pub(super) fn finish_pac(&mut self, replace: Replacement) {
        let Replacement {
            started,
            script,
            old,
            restored,
            failed,
        } = replace;
        let updated = self
            .system
            .as_mut()
            .ok_or_else(|| "系統代理輔助程式已中止。".to_string())
            .and_then(|lease| lease.refresh_pac(script));
        if let Err(cause) = updated {
            drop(started);
            if let Some(previous) = old {
                self.work(
                    self.language.pick(
                        "PAC 更新失敗，正在還原…",
                        "PAC 更新失败，正在恢复…",
                        "PAC refresh failed. Restoring…",
                    ),
                    move || {
                        previous
                            .start(crate::StartReason::Rollback(format!(
                                "{restored} · {cause}"
                            )))
                            .map_err(|e| format!("{failed} · {e}"))
                    },
                );
                if self.pending.is_some() {
                    self.switch_phase = crate::switch::Phase::Applying;
                    return;
                }
            }
            self.complete(Err(failed.to_owned()));
        } else {
            self.complete(Ok(started));
        }
    }

    pub(super) fn pac_number(&self, key: u64) -> u64 {
        if key == 77000 {
            self.profile.system_policy.code as u64
        } else {
            self.pac.preview.0
        }
    }
    pub(super) fn pac_display(&self, key: u64) -> String {
        match key {
            77000 => self.profile.system_policy.custom.clone(),
            77001 => self.pac.preview.1.clone(),
            77002 => std::mem::take(&mut **self.pac.script.borrow_mut()),
            77003 => self.pac.system.clone(),
            _ => String::new(),
        }
    }

    pub(super) fn pac_action(&mut self, op: u64, idx: usize, input: &str) -> Result<(), String> {
        let l = self.language;
        *self.pac.script.get_mut() = Default::default();
        if op == 77004 {
            self.pac = Panel::default();
            return Ok(());
        }
        if op == 77003 {
            self.pac.system.clear();
            self.pac.system = current()?;
            self.notice(
                l.pick(
                    "已讀取 Windows 例外清單。",
                    "已读取 Windows 例外列表。",
                    "Read Windows exceptions.",
                ),
                false,
            );
            return Ok(());
        }
        self.pac.preview = Default::default();
        let (target, raw) = if op == 77001 {
            input.split_once('\n').ok_or(HOST)?
        } else {
            ("", input)
        };
        let settings = Settings::from_input(idx, raw)?;
        match op {
            77000 => {
                if !cfg!(windows) {
                    return Err("此功能只適用於 Windows。".into());
                }
                if self.system.is_some() || self.pending.is_some() {
                    return Err(l
                        .pick(
                            "請先關閉系統代理並等待操作完成。",
                            "请先关闭系统代理并等待操作完成。",
                            "Turn off the system proxy and wait for pending actions.",
                        )
                        .into());
                }
                if settings.method() == PAC {
                    pac_rules::compile(&self.profile, &settings.bypass())?;
                }
                if self.profile.system_policy != settings {
                    self.profile.system_policy = settings;
                    self.changed = true;
                }
                self.notice(
                    l.pick(
                        "已更新偏好。開啟系統代理時才會生效。",
                        "已更新偏好。开启系统代理时才会生效。",
                        "Preference updated. Takes effect when you enable the system proxy.",
                    ),
                    false,
                );
            }
            77001 => {
                let name = host(target)?;
                let bypass = if settings.method() == 0 {
                    let value = current()?;
                    let Some(list) = windows_patterns(&value) else {
                        self.pac.preview = (
                            6,
                            l.pick(
                                "Windows 有進階例外，無法準確預覽。",
                                "Windows 有高级例外，无法准确预览。",
                                "Windows has advanced exceptions that cannot be previewed.",
                            )
                            .into(),
                        );
                        self.notice("", false);
                        return Ok(());
                    };
                    list
                } else {
                    settings.bypass()
                };
                let (tag, reason) = if settings.method() == PAC {
                    pac_rules::compile(&self.profile, &bypass)?.decision(&name)
                } else if let Some(why) = match_bypass(&bypass, &name, false) {
                    ("bypass", why)
                } else {
                    ("core", format!("127.0.0.1:{}", self.profile.port))
                };
                self.pac.preview = (
                    match tag {
                        "bypass" => 1,
                        "direct" => 2,
                        "proxy" => 3,
                        "reject" => 4,
                        "core" => 5,
                        _ => 6,
                    },
                    crate::abbreviate(&reason, 180),
                );
                self.notice("", false);
            }
            77002 => {
                if self.profile.port < 1024 {
                    return Err("無效的本機代理埠。".into());
                }
                let script = pac_rules::compile(&self.profile, &settings.bypass())?.script();
                self.pac.script = RefCell::new(Zeroizing::new(script));
                self.notice("", false);
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }

    pub(super) fn enable_system_proxy(&mut self) -> Result<(), String> {
        #[cfg(windows)]
        let guard = {
            let prefs = &self.profile.system_policy;
            let settings = Settings::from_input(prefs.code, &prefs.custom)?;
            match settings.method() {
                1 => crate::lease::enable_bypass(self.profile.port, &settings.bypass())?,
                PAC => {
                    crate::system_proxy::ensure_direct()?;
                    let script = pac_rules::compile(&self.profile, &settings.bypass())?.script();
                    crate::lease::enable_pac(script)?
                }
                _ => crate::lease::enable(self.profile.port)?,
            }
        };
        #[cfg(not(windows))]
        let guard = crate::lease::enable(self.profile.port)?;
        self.system = Some(guard);
        Ok(())
    }
}
