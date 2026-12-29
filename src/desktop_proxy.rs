//! Temporary HTTP(S) proxy settings on macOS and GNOME. Each edit is read back,
//! and we only undo values that still match our own writes.
use std::process::{Command, Stdio};

const GS: &str = "/usr/bin/gsettings";
const NET: &str = "/usr/sbin/networksetup";
const ROUTE: &str = "/sbin/route";
const SCUTIL: &str = "/usr/sbin/scutil";
const ROOT: &str = "org.gnome.system.proxy";
const HTTP: &str = "org.gnome.system.proxy.http";
const HTTPS: &str = "org.gnome.system.proxy.https";
const CONFLICT: &str = "已有代理或自動設定，請先在系統設定中確認。";
const FAILED: &str = "無法存取系統代理設定，請檢查權限。";
const RESTORE: &str = "系統代理未完全還原，請檢查網路設定。";
type Run = fn(&str, &[&str]) -> Result<String, String>;

fn execute(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|_| FAILED)?;
    let text = std::str::from_utf8(&out.stdout).map_err(|_| FAILED)?.trim();
    if !out.status.success() || text.contains("** Error:") {
        return Err(FAILED.into());
    }
    Ok(text.to_owned())
}

pub fn enable(port: u16) -> Result<Guard, String> {
    if port == 0 {
        return Err("無效的代理埠。".into());
    }
    let edits = if cfg!(target_os = "macos") {
        mac_plan(execute, port)?
    } else if cfg!(target_os = "linux")
        && std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|v| v.split(':').any(|d| d.eq_ignore_ascii_case("gnome")))
    {
        gnome_plan(execute, port)?
    } else {
        return Err("此桌面環境不支援自動設定，請手動指定本機代理。".into());
    };
    Guard::apply(execute, edits)
}

enum Setting {
    Gnome(&'static str, &'static str),
    Mac(String, &'static str),
}
struct Edit {
    key: Setting,
    before: String,
    after: String,
}

impl Edit {
    fn read(&self, run: Run) -> Result<String, String> {
        match &self.key {
            Setting::Gnome(schema, key) => run(GS, &["get", schema, key]),
            Setting::Mac(service, kind) => mac_status(run, service, kind),
        }
    }

    fn write(&self, run: Run, undo: bool) -> Result<(), String> {
        let desired = if undo { &self.before } else { &self.after };
        match &self.key {
            Setting::Gnome(schema, key) => {
                run(GS, &["set", schema, key, desired])?;
            }
            Setting::Mac(service, kind) => {
                let set = format!("-set{kind}");
                if !undo {
                    run(NET, &[&set, service, "127.0.0.1", desired, "off"])?;
                } else {
                    // Some networksetup versions enable the proxy on every -set.
                    // Even if clearing the address fails, turn off our listener.
                    let _ = run(NET, &[&set, service, "", "0", "off"]);
                    let now = self.read(run)?;
                    if now == self.after || now == "empty-enabled" {
                        run(NET, &[&format!("{set}state"), service, "off"])?;
                    }
                }
            }
        }
        if self.read(run)? != *desired {
            return Err(FAILED.into());
        }
        Ok(())
    }
}

pub struct Guard {
    run: Run,
    pending: Vec<Edit>,
}

impl Guard {
    fn apply(run: Run, edits: Vec<Edit>) -> Result<Self, String> {
        let mut guard = Self {
            run,
            pending: vec![],
        };
        for edit in edits {
            match edit.read(run) {
                Ok(current) if current == edit.before => {}
                result => {
                    guard.restore()?;
                    return Err(result.err().unwrap_or_else(|| CONFLICT.into()));
                }
            }
            // A tool can report an error even after it changed the setting.
            guard.pending.push(edit);
            if let Err(e) = guard.pending.last().unwrap().write(run, false) {
                guard.restore()?;
                return Err(e);
            }
        }
        Ok(guard)
    }

    pub fn restore(&mut self) -> Result<(), String> {
        let mut failed = vec![];
        let mut changed = false;
        while let Some(edit) = self.pending.pop() {
            match edit.read(self.run) {
                Ok(now) if now == edit.before => {}
                Ok(now) if now != edit.after => changed = true,
                Ok(_) if edit.write(self.run, true).is_ok() => {}
                _ => failed.push(edit),
            }
        }
        failed.reverse();
        self.pending = failed;
        if !self.pending.is_empty() {
            Err(RESTORE.into())
        } else if changed {
            Err("偵測到外部修改，已保留變更過的設定。".into())
        } else {
            Ok(())
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn gnome_plan(run: Run, port: u16) -> Result<Vec<Edit>, String> {
    for (schema, key, value) in [
        (ROOT, "mode", "'none'"),
        (ROOT, "autoconfig-url", "''"),
        (HTTP, "use-authentication", "false"),
        ("org.gnome.system.proxy.ftp", "host", "''"),
        ("org.gnome.system.proxy.socks", "host", "''"),
    ] {
        if run(GS, &["get", schema, key])? != value {
            return Err(CONFLICT.into());
        }
    }
    let mut edits = vec![];
    for schema in [HTTP, HTTPS] {
        let old = run(GS, &["get", schema, "port"])?;
        if old.parse::<u16>().is_err() || run(GS, &["get", schema, "host"])? != "''" {
            return Err(CONFLICT.into());
        }
        edits.push(Edit {
            key: Setting::Gnome(schema, "port"),
            before: old,
            after: port.to_string(),
        });
        edits.push(Edit {
            key: Setting::Gnome(schema, "host"),
            before: "''".into(),
            after: "'127.0.0.1'".into(),
        });
    }
    // Switch to manual last, so restoration disables it before touching either host.
    edits.push(Edit {
        key: Setting::Gnome(ROOT, "mode"),
        before: "'none'".into(),
        after: "'manual'".into(),
    });
    Ok(edits)
}

fn field<'a>(text: &'a str, name: &str) -> Result<&'a str, String> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix(name).map(str::trim))
        .ok_or_else(|| FAILED.into())
}

fn mac_status(run: Run, service: &str, kind: &str) -> Result<String, String> {
    let text = run(NET, &[&format!("-get{kind}"), service])?;
    if field(&text, "Authenticated Proxy Enabled:")? != "0" {
        return Ok("other".into());
    }
    Ok(match (
        field(&text, "Enabled:")?,
        field(&text, "Server:")?,
        field(&text, "Port:")?,
    ) {
        ("No", "", "0") => "unset",
        ("Yes", "", "0") => "empty-enabled",
        ("Yes", "127.0.0.1", p) if p.parse::<u16>().is_ok_and(|p| p > 0) => p,
        _ => "other",
    }
    .into())
}

fn mac_plan(run: Run, port: u16) -> Result<Vec<Edit>, String> {
    // A VPN or managed profile can override the active service's own settings.
    let effective = run(SCUTIL, &["--proxy"])?;
    if !effective.starts_with("<dictionary>")
        || effective.lines().any(|line| {
            line.split_once(':').is_some_and(|(key, value)| {
                let key = key.trim();
                (key.ends_with("Enable") && value.trim() != "0")
                    || key.starts_with("ProxyAutoConfigURL")
            })
        })
    {
        return Err(CONFLICT.into());
    }
    let route = run(ROUTE, &["-n", "get", "default"])?;
    let device = field(&route, "interface:")?;
    let order = run(NET, &["-listnetworkserviceorder"])?;
    let suffix = format!(", Device: {device})");
    let mut services = order
        .lines()
        .zip(order.lines().skip(1))
        .filter_map(|(head, detail)| {
            let (index, name) = head.strip_prefix('(')?.split_once(") ")?;
            index.parse::<u32>().ok()?;
            (detail.ends_with(&suffix) && !name.is_empty() && !name.starts_with('-'))
                .then_some(name)
        });
    let service = services.next().ok_or("找不到使用中的網路服務。")?;
    if device.is_empty() || services.next().is_some() {
        return Err("無法確認使用中的網路服務。".into());
    }
    let pac = run(NET, &["-getautoproxyurl", service])?;
    if field(&pac, "Enabled:")? != "No"
        || !matches!(field(&pac, "URL:")?, "" | "(null)")
        || field(
            &run(NET, &["-getproxyautodiscovery", service])?,
            "Auto Proxy Discovery:",
        )? != "Off"
        || mac_status(run, service, "socksfirewallproxy")? != "unset"
    {
        return Err(CONFLICT.into());
    }
    ["webproxy", "securewebproxy"]
        .into_iter()
        .map(|kind| {
            if mac_status(run, service, kind)? != "unset" {
                return Err(CONFLICT.into());
            }
            Ok(Edit {
                key: Setting::Mac(service.into(), kind),
                before: "unset".into(),
                after: port.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    thread_local! {
        static MOCK: RefCell<HashMap<String, String>> = RefCell::default();
    }

    fn mock(tool: &str, args: &[&str]) -> Result<String, String> {
        MOCK.with_borrow_mut(|db| {
            let value = match (tool, args) {
                (GS, ["get", s, key]) => {
                    let default = match *key {
                        "mode" => "'none'",
                        "port" if *s == HTTP => "8080",
                        "port" => "0",
                        "use-authentication" => "false",
                        _ => "''",
                    };
                    return Ok(db.get(&format!("{s}.{key}")).cloned().unwrap_or_else(|| default.into()));
                }
                (GS, ["set", s, key, value]) => {
                    db.insert(format!("{s}.{key}"), value.to_string());
                    ""
                }
                (SCUTIL, ["--proxy"]) => "<dictionary> {\nHTTPEnable : 0\n}",
                (ROUTE, ["-n", "get", "default"]) => "    interface: en1",
                (NET, ["-listnetworkserviceorder"]) => "(1) Wired\n(Hardware Port: Ethernet, Device: en0)\n(2) Home Wi-Fi\n(Hardware Port: Wi-Fi, Device: en1)",
                (NET, ["-getautoproxyurl", "Home Wi-Fi"]) => "URL: (null)\nEnabled: No",
                (NET, ["-getproxyautodiscovery", "Home Wi-Fi"]) => "Auto Proxy Discovery: Off",
                (NET, [get, "Home Wi-Fi"]) => {
                    let p = db.get(&get[4..]).map(String::as_str).unwrap_or("off");
                    let (enabled, server, port) = match p {
                        "off" => ("No", "", "0"),
                        "0" => ("Yes", "", "0"),
                        _ => ("Yes", "127.0.0.1", p),
                    };
                    return Ok(format!("Enabled: {enabled}\nServer: {server}\nPort: {port}\nAuthenticated Proxy Enabled: 0"));
                }
                (NET, [set, "Home Wi-Fi", _, port, "off"]) => {
                    db.insert(set[4..].into(), port.to_string());
                    ""
                }
                (NET, [set, "Home Wi-Fi", "off"]) => {
                    db.insert(set[4..].strip_suffix("state").unwrap().into(), "off".into());
                    ""
                }
                _ => panic!("Unexpected simulated command"),
            };
            Ok(value.to_owned())
        })
    }

    #[test]
    fn mac_rejects_managed_proxy_before_writing() {
        fn managed(tool: &str, args: &[&str]) -> Result<String, String> {
            assert_eq!(tool, SCUTIL);
            assert_eq!(args, ["--proxy"]);
            Ok("<dictionary> {\nProxyAutoConfigEnable : 1\n}".into())
        }
        assert!(mac_plan(managed, 10818).is_err());
    }

    #[test]
    fn mac_restores_active_service_and_preserves_external_changes() {
        let mut g = Guard::apply(mock, mac_plan(mock, 10818).unwrap()).unwrap();
        mock(
            NET,
            &["-setwebproxy", "Home Wi-Fi", "127.0.0.1", "9999", "off"],
        )
        .unwrap();
        assert!(g.restore().is_err());
        assert_eq!(mac_status(mock, "Home Wi-Fi", "webproxy").unwrap(), "9999");
        assert_eq!(
            mac_status(mock, "Home Wi-Fi", "securewebproxy").unwrap(),
            "unset"
        );
        assert!(mac_plan(mock, 10818).is_err());
    }

    #[test]
    fn gnome_drop_restores_distinct_ports_and_rejects_pac() {
        let g = Guard::apply(mock, gnome_plan(mock, 10818).unwrap()).unwrap();
        assert_eq!(mock(GS, &["get", ROOT, "mode"]).unwrap(), "'manual'");
        drop(g);
        assert_eq!(mock(GS, &["get", ROOT, "mode"]).unwrap(), "'none'");
        assert_eq!(mock(GS, &["get", HTTP, "port"]).unwrap(), "8080");
        assert_eq!(mock(GS, &["get", HTTPS, "port"]).unwrap(), "0");
        mock(GS, &["set", ROOT, "autoconfig-url", "'local.pac'"]).unwrap();
        assert!(gnome_plan(mock, 10818).is_err());
    }

    #[test]
    fn partial_failure_after_write_is_rolled_back() {
        fn faulty(tool: &str, args: &[&str]) -> Result<String, String> {
            let value = mock(tool, args)?;
            if args == ["set", HTTPS, "host", "'127.0.0.1'"] {
                return Err(FAILED.into());
            }
            Ok(value)
        }
        let edits = gnome_plan(mock, 10818).unwrap();
        assert!(Guard::apply(faulty, edits).is_err());
        for edit in gnome_plan(mock, 10818).unwrap() {
            assert_eq!(edit.read(mock).unwrap(), edit.before);
        }
        assert_eq!(mock(GS, &["get", HTTP, "port"]).unwrap(), "8080");
        assert_eq!(mock(GS, &["get", HTTPS, "port"]).unwrap(), "0");
    }
}
