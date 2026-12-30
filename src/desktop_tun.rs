//! Desktop-only overlay on a generated mixed-port plan. Never applied to iOS.
use crate::dns_policy::{Settings, doh, sing_doh};
use crate::runtime::Core;
use mimo_engine::{Engine, Plan};
use serde_json::{Value, json};
use std::{
    env,
    io::{self, Read},
    net::{Ipv4Addr, UdpSocket},
    path::Path,
    thread,
    time::{Duration, Instant},
};

const ADDRESS: Ipv4Addr = Ipv4Addr::new(198, 18, 203, 1);
const V6: &str = "fd7a:6d69:6d6f:203::1/126";
#[cfg(test)]
const DOH: &str = "https://1.1.1.1/dns-query";
const INVALID: &str = "TUN 需要由本機產生的回環代理設定。";

pub fn requested(cfg: &Value) -> bool {
    cfg["tun"]["enable"] == true
        || cfg["inbounds"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["type"] == "tun"))
}

#[cfg(test)]
pub fn configure(plan: &mut Plan) -> Result<(), String> {
    configure_with_dns(plan, &Settings::default(), true)
}

pub fn configure_with_dns(
    plan: &mut Plan,
    settings: &Settings,
    rule_mode: bool,
) -> Result<(), String> {
    settings.validate()?;
    let cfg = &mut plan.config;
    if requested(cfg) {
        return Err("TUN 已加入此設定。".into());
    }
    let v4 = format!("{ADDRESS}/30");
    match plan.engine {
        Engine::SingBox => {
            let mixed = &cfg["inbounds"][0];
            if mixed["type"] != "mixed"
                || mixed["listen"] != "127.0.0.1"
                || !matches!(cfg["route"]["final"].as_str(), Some("direct" | "proxy"))
                || !cfg["route"]["rules"].is_array()
                || !cfg["outbounds"].is_array()
            {
                return Err(INVALID.into());
            }
            // MATCH,DIRECT does not imply a direct-only session. Keep queries
            // on the primary proxy unless the user explicitly opts a suffix out.
            let proxy = cfg["outbounds"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["tag"] == "proxy");
            if !proxy && cfg["route"]["final"] != "direct" {
                return Err(INVALID.into());
            }
            let mut dns = sing_doh(
                if proxy {
                    settings.proxy
                } else {
                    settings.direct
                },
                "inside",
            );
            let mut servers = Vec::new();
            let mut dns_rules = Vec::new();
            if proxy {
                for node in cfg["outbounds"].as_array_mut().unwrap() {
                    if node["type"] == "direct" {
                        continue;
                    }
                    if node["server"]
                        .as_str()
                        .ok_or(INVALID)?
                        .parse::<std::net::IpAddr>()
                        .is_err()
                    {
                        if servers.is_empty() {
                            servers.push(sing_doh(settings.bootstrap, "bootstrap"));
                        }
                        node["domain_resolver"] = "bootstrap".into();
                    }
                }
                if rule_mode && !settings.suffixes.is_empty() {
                    servers.push(sing_doh(settings.direct, "bypass"));
                    dns_rules.push(json!({"domain_suffix":settings.suffixes,"action":"route","server":"bypass"}));
                }
                dns["detour"] = "proxy".into();
            }
            servers.push(dns);
            cfg["dns"] = json!({"servers":servers,"rules":dns_rules,"final":"inside","reverse_mapping":true});
            cfg["route"]["auto_detect_interface"] = true.into();
            cfg["route"]["default_domain_resolver"] = "inside".into();
            cfg["route"]["rules"].as_array_mut().unwrap().splice(
                0..0,
                [
                    json!({"inbound":"mimo-tun","port":53,"action":"hijack-dns"}),
                    json!({"inbound":"mimo-tun","action":"sniff","sniffer":["http","tls","quic"]}),
                ],
            );
            cfg["inbounds"].as_array_mut().unwrap().push(json!({
                "type":"tun","tag":"mimo-tun","address":[v4,V6],"mtu":1400,
                "auto_route":true,"strict_route":true,"dns_mode":"hijack","stack":"gvisor"
            }));
        }
        Engine::Mihomo => {
            if cfg["bind-address"] != "127.0.0.1"
                || cfg["allow-lan"] != false
                || !cfg["mixed-port"].is_u64()
                || !cfg["rules"].is_array()
            {
                return Err(INVALID.into());
            }
            // In redir-host mode mihomo still derives the TUN IPv4 address
            // from fake-ip-range. Do not replace IPs used in user CIDR rules.
            // A custom MATCH,DIRECT or MATCH,REJECT does not imply direct
            // mode. Keep the resolver on the selected proxy in rule mode.
            let proxies = cfg["proxies"].as_array().ok_or(INVALID)?;
            let proxy = proxies.iter().any(|p| p["name"] == "relay");
            let nameserver = if proxy {
                format!("{}#relay", doh(settings.proxy))
            } else if proxies.is_empty() && cfg["rules"] == json!(["MATCH,DIRECT"]) {
                doh(settings.direct)
            } else {
                return Err(INVALID.into());
            };
            let mut policy = serde_json::Map::new();
            if proxy && rule_mode {
                for name in &settings.suffixes {
                    policy.insert(format!("+.{name}"), json!([doh(settings.direct)]));
                }
            }
            cfg["dns"] = json!({"enable":true,"ipv6":true,"enhanced-mode":"redir-host",
                "fake-ip-range":v4,"default-nameserver":[doh(settings.bootstrap)],"proxy-server-nameserver":[doh(settings.bootstrap)],
                "nameserver-policy":policy,
                "nameserver":[nameserver],"use-system-hosts":false});
            cfg["sniffer"] = json!({"enable":true,"override-destination":false,"parse-pure-ip":true,
                "sniff":{"HTTP":{"ports":["1-65535"]},"TLS":{"ports":["1-65535"]},"QUIC":{"ports":["1-65535"]}}});
            cfg["tun"] = json!({"enable":true,"stack":"gvisor","mtu":1400,
                "inet6-address":[V6],"auto-route":true,"strict-route":true,
                "auto-detect-interface":true,"dns-mode":"hijack","dns-hijack":["any:53","tcp://any:53"]});
        }
        _ => return Err("桌面 TUN 僅支援 sing-box 或 mihomo。".into()),
    }
    Ok(())
}

#[cfg(windows)]
fn privileged() -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut token = std::ptr::null_mut();
    let mut info = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: token is owned here, the output buffer has the documented type
    // and length, and no handle is retained after this read-only query.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut info).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        CloseHandle(token);
        ok != 0 && info.TokenIsElevated != 0
    }
}

// The probe never sends a packet or creates/configures an interface.
fn assigned() -> Result<bool, String> {
    match UdpSocket::bind((ADDRESS, 0)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AddrNotAvailable => Ok(false),
        Err(_) => Err("無法確認 TUN 位址是否可用。".into()),
    }
}

// Some operating systems remove the interface after the core has exited.
// Keep the authoritative check in preflight, including on rollback.
pub fn wait_released() {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline && matches!(assigned(), Ok(true)) {
        thread::sleep(Duration::from_millis(40));
    }
}

pub fn preflight() -> Result<(), String> {
    #[cfg(windows)]
    if !privileged() {
        return Err("TUN 需要系統管理員權限，程式不會自動提升權限。".into());
    }
    #[cfg(unix)]
    // SAFETY: geteuid has no parameters or side effects.
    if unsafe { libc::geteuid() } != 0 {
        return Err("桌面 TUN 需要 root 權限，程式不會自動提升權限。".into());
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::FileTypeExt;
        let net_admin = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("CapEff:")
                        .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok())
                })
            })
            .is_some_and(|mask| mask & (1 << 12) != 0);
        if !net_admin
            || !std::fs::metadata("/dev/net/tun").is_ok_and(|m| m.file_type().is_char_device())
        {
            return Err("Linux TUN 需要 CAP_NET_ADMIN 和 /dev/net/tun 裝置。".into());
        }
    }
    if assigned()? {
        return Err(format!("TUN 位址 {ADDRESS} 已被使用，請檢查其他 VPN。"));
    }
    Ok(())
}

pub fn verify_started(core: &mut Core) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(4);
    while core.running() && Instant::now() < deadline {
        if assigned()? {
            thread::sleep(Duration::from_millis(200));
            if core.running() && assigned()? {
                return Ok(());
            }
            break;
        }
        thread::sleep(Duration::from_millis(60));
    }
    Err("TUN 介面未就緒，已中止啟動。請檢查權限、虛擬網卡驅動及其他 VPN。".into())
}

pub fn trusted(engine: Engine, path: &Path) -> Result<(), String> {
    use ring::digest::{Context, SHA256};
    let (name, key) = match engine {
        Engine::SingBox => ("sing-box", "MIMOTRIP_SING_BOX"),
        Engine::Mihomo => ("mihomo", "MIMOTRIP_MIHOMO"),
        _ => return Err(INVALID.into()),
    };
    let name = format!("{name}{}", env::consts::EXE_SUFFIX);
    let bundled = env::current_exe()
        .ok()
        .as_deref()
        .and_then(Path::parent)
        .is_some_and(|dir| path == dir.join("cores").join(&name) || path == dir.join(&name));
    let explicit = env::var_os(key).is_some_and(|p| Path::new(&p) == path);
    let managed = crate::components::is_managed(engine, path);
    if !path.is_absolute()
        || (!bundled && !explicit && !managed)
        || path.is_symlink()
        || !path.is_file()
    {
        return Err("TUN 僅接受隨附核心或指定絕對路徑，禁止從 PATH 啟動。".into());
    }
    let expected = match (env::consts::OS, env::consts::ARCH, engine) {
        ("windows", "x86_64", Engine::SingBox) => {
            "a6537f3611a5b3859569d4669cc25668d6989d90b2345782e8b94754a7fd168c"
        }
        ("windows", "x86_64", Engine::Mihomo) => {
            "b52a72e207ada0074425e75e7bdf8c0cfdf30d5db507a6d9bc52acd7efa1a74b"
        }
        ("linux", "x86_64", Engine::SingBox) => {
            "e65b2468a3da341e2e12f0497014d3ce8456d512483f512f4e629721e61ebe0c"
        }
        ("linux", "x86_64", Engine::Mihomo) => {
            "9c927c23d633c486dd22badbc093a7f4d1bf95460925e37a0c85cb7fb6efc169"
        }
        ("macos", "aarch64", Engine::SingBox) => {
            "031dab3f8884f668a74c3117e94f5dc1af01130ee6034b1a3a358fbc39e06345"
        }
        ("macos", "aarch64", Engine::Mihomo) => {
            "ab7097e9c93227b6f60db8640b3a5057d87e6120ccaaced8f3a4f2381569618d"
        }
        _ => return Err("目前未提供這個平台的已驗證 TUN 核心。".into()),
    };
    let error = "無法驗證 TUN 核心。";
    let mut file = std::fs::File::open(path).map_err(|_| error)?;
    let mut digest = Context::new(&SHA256);
    let mut buf = [0u8; 32768];
    loop {
        let n = file.read(&mut buf).map_err(|_| error)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    let digest = digest
        .finish()
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    if digest != expected {
        return Err("TUN 核心 SHA-256 不符，請使用隨附的原版核心。".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mimo_engine::{Inbound, Request, Selection};
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    fn mixed(engine: Engine, mode: u64) -> Plan {
        with_rules(engine, mode, "DOMAIN,example.invalid,REJECT")
    }
    fn with_rules(engine: Engine, mode: u64, rules: &str) -> Plan {
        let host = if mode == 0 { "localhost" } else { "127.0.0.1" };
        let nodes = mimo_engine::import(&format!(
            "vless://00000000-0000-4000-a000-000000000001@{host}:59124?type=tcp&security=none&encryption=none"
        )).unwrap();
        crate::policy::plan(
            &Request {
                node: (mode != 2).then_some(&nodes[0]),
                mode,
                rules,
                inbound: Inbound::Mixed(59123),
                selection: Selection(Some(engine)),
                available: engine.mask(),
                xray_stats: false,
            },
            true,
        )
        .unwrap()
    }

    // Darwin 27 and Linux reject process matching for mihomo before the overlay.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    const ADVANCED: &str = "GEOIP,CN,DIRECT\nGEOSITE,CN,PROXY\nMATCH,REJECT";
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    const ADVANCED: &str =
        "PROCESS-NAME,browser.exe,PROXY\nGEOIP,CN,DIRECT\nGEOSITE,CN,PROXY\nMATCH,REJECT";

    #[test]
    fn advanced_policy_preserves_process_geo_and_reject_final() {
        let mut plan = with_rules(Engine::Mihomo, 1, ADVANCED);
        let rules = plan.config["rules"].clone();
        configure(&mut plan).unwrap();
        assert_eq!(plan.config["rules"], rules);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        assert_eq!(plan.config["find-process-mode"], "strict");
        assert_eq!(plan.config["geo-auto-update"], false);
        assert_eq!(plan.config["dns"]["nameserver"][0], format!("{DOH}#relay"));
    }

    #[test]
    fn mixed_listener_and_ordered_rules_survive_overlay() {
        for engine in [Engine::Mihomo, Engine::SingBox] {
            for mode in 0..=2 {
                let mut plan = mixed(engine, mode);
                let before = plan.config.clone();
                assert!(!requested(&before));
                configure(&mut plan).unwrap();
                let cfg = &plan.config;
                assert!(requested(cfg));
                if engine == Engine::Mihomo {
                    assert_eq!(cfg["mixed-port"], 59123);
                    assert_eq!(cfg["rules"], before["rules"]);
                    assert_eq!(cfg["tun"]["strict-route"], true);
                    assert_eq!(cfg["tun"]["auto-detect-interface"], true);
                    assert_eq!(
                        cfg["dns"]["nameserver"][0]
                            .as_str()
                            .unwrap()
                            .ends_with("#relay"),
                        mode != 2
                    );
                } else {
                    assert_eq!(cfg["inbounds"][0], before["inbounds"][0]);
                    assert_eq!(
                        &cfg["route"]["rules"].as_array().unwrap()[2..],
                        before["route"]["rules"].as_array().unwrap()
                    );
                    assert_eq!(cfg["route"]["auto_detect_interface"], true);
                    assert_eq!(cfg["inbounds"][1]["strict_route"], true);
                    assert_eq!(cfg["route"]["rules"][0]["action"], "hijack-dns");
                    assert_eq!(
                        cfg["dns"]["servers"].as_array().unwrap().last().unwrap()["detour"]
                            == "proxy",
                        mode != 2
                    );
                }
                assert!(configure(&mut plan).is_err());
            }
        }
    }

    #[test]
    fn split_dns_is_explicit_and_never_follows_match_direct_for_default_dns() {
        let settings = Settings {
            bootstrap: "9.9.9.9".parse().unwrap(),
            proxy: "8.8.8.8".parse().unwrap(),
            direct: "1.0.0.1".parse().unwrap(),
            suffixes: vec!["sample.test".into()],
        };
        for engine in [Engine::Mihomo, Engine::SingBox] {
            for mode in [0, 1, 2] {
                let mut plan = with_rules(engine, mode, "DOMAIN,proxy.test,PROXY\nMATCH,DIRECT");
                if mode == 1 && engine == Engine::SingBox {
                    let mut group = plan.config["outbounds"][0].clone();
                    group["tag"] = "mimo-group-1".into();
                    group["server"] = "extra.test".into();
                    plan.config["outbounds"].as_array_mut().unwrap().push(group);
                }
                configure_with_dns(&mut plan, &settings, mode == 1).unwrap();
                let dns = &plan.config["dns"];
                assert_eq!(dns.to_string().contains("sample.test"), mode == 1);
                if engine == Engine::Mihomo {
                    assert_eq!(
                        dns["proxy-server-nameserver"][0],
                        "https://9.9.9.9/dns-query"
                    );
                    assert_eq!(
                        dns["nameserver"][0],
                        if mode == 2 {
                            "https://1.0.0.1/dns-query"
                        } else {
                            "https://8.8.8.8/dns-query#relay"
                        }
                    );
                    if mode == 1 {
                        assert_eq!(
                            dns["nameserver-policy"]["+.sample.test"][0],
                            "https://1.0.0.1/dns-query"
                        );
                    }
                } else {
                    let inside = dns["servers"].as_array().unwrap().last().unwrap();
                    assert_eq!(inside["detour"] == "proxy", mode != 2);
                    assert_eq!(
                        inside["server"],
                        if mode == 2 { "1.0.0.1" } else { "8.8.8.8" }
                    );
                    if mode == 1 {
                        assert_eq!(
                            plan.config["outbounds"].as_array().unwrap().last().unwrap()["domain_resolver"],
                            "bootstrap"
                        );
                        assert_eq!(dns["rules"][0]["server"], "bypass");
                    }
                }
            }
        }
    }

    #[test]
    fn unsupported_engines_and_untrusted_binaries_fail_closed() {
        for engine in [Engine::Xray, Engine::RustLite] {
            let mut plan = mixed(engine, 2);
            assert!(configure(&mut plan).is_err());
            assert!(!requested(&plan.config));
        }
        assert!(trusted(Engine::Mihomo, Path::new("mihomo")).is_err());
        assert!(trusted(Engine::SingBox, &env::current_exe().unwrap()).is_err());
    }

    // These are parser checks ONLY. Never run the generated TUN plans.
    #[test]
    #[ignore = "set MIMOTRIP_SING_BOX and MIMOTRIP_MIHOMO to the verified release binaries"]
    fn real_core_configuration_check_only() {
        for (engine, key) in [
            (Engine::SingBox, "MIMOTRIP_SING_BOX"),
            (Engine::Mihomo, "MIMOTRIP_MIHOMO"),
        ] {
            let Some(exe) = env::var_os(key) else {
                eprintln!("Skipping {engine:?}: set {key}");
                continue;
            };
            trusted(engine, Path::new(&exe)).unwrap();
            for mode in 0..=3 {
                let mut plan = if mode == 3 {
                    if engine != Engine::Mihomo || env::var_os("MIMOTRIP_GEO_DIR").is_none() {
                        continue;
                    }
                    with_rules(engine, 1, ADVANCED)
                } else {
                    mixed(engine, mode)
                };
                if mode == 1 {
                    let settings = Settings {
                        proxy: "8.8.8.8".parse().unwrap(),
                        direct: "9.9.9.9".parse().unwrap(),
                        suffixes: vec!["safe.test".into()],
                        ..Default::default()
                    };
                    configure_with_dns(&mut plan, &settings, true).unwrap();
                } else {
                    configure(&mut plan).unwrap();
                }
                let mut workspace = Some(tempfile::tempdir().unwrap());
                let dir = workspace.as_ref().unwrap();
                let mut cmd = Command::new(&exe);
                cmd.env_clear()
                    .current_dir(dir.path())
                    .env("HOME", dir.path())
                    .env("TMPDIR", dir.path());
                #[cfg(windows)]
                {
                    cmd.env("SystemRoot", env::var_os("SystemRoot").unwrap())
                        .env("USERPROFILE", dir.path())
                        .env("LOCALAPPDATA", dir.path())
                        .env("TEMP", dir.path())
                        .env("TMP", dir.path());
                }
                if engine == Engine::SingBox {
                    cmd.args(["check", "-c", "stdin"]);
                } else {
                    cmd.arg("-t").arg("-d").arg(dir.path()).args(["-f", "-"]);
                }
                crate::policy::stage(
                    engine,
                    &plan.config,
                    Path::new(&exe),
                    &mut cmd,
                    &mut workspace,
                )
                .unwrap();
                let mut child = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                child
                    .stdin
                    .take()
                    .unwrap()
                    .write_all(&serde_json::to_vec(&plan.config).unwrap())
                    .unwrap();
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "{engine:?} mode={mode} check failed: {} {}",
                    String::from_utf8_lossy(&output.stderr),
                    String::from_utf8_lossy(&output.stdout)
                );
                println!("{engine:?} mode={mode} check passed");
            }
        }
    }
}
