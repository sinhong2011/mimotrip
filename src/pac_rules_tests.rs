use super::*;
use crate::quick_rules::List;
use serde_json::json;

fn fixture() -> Profile {
    Profile {
        mode: 1,
        port: 11980,
        rules: "DOMAIN,except.ai.test,DIRECT\nDOMAIN,denied.ai.test,BLOCK\nMATCH,DIRECT".into(),
        lists: vec![List {
            name: "Private AI".into(),
            enabled: true,
            kind: 1,
            action: 2,
            entries: std::iter::once("ai.test".into())
                .chain((1..32).map(|i| format!("endpoint{i}.example.test")))
                .collect(),
            binding: Some("opaque-binding".into()),
            before_manual: None,
        }],
        url: Some("ignored-source".into()),
        ..Profile::default()
    }
}

#[test]
fn ai_group_respects_precedence_suffixes_and_direct_fallback() {
    let mut profile = fixture();
    let plan = compile(&profile, "").unwrap();
    for name in &profile.lists[0].entries {
        assert_eq!(plan.decision(name).0, "proxy");
        assert_eq!(plan.decision(&format!("docs.{name}")).0, "proxy");
        assert_eq!(plan.decision(&format!("other-{name}")).0, "direct");
    }
    assert_eq!(plan.decision("EXCEPT.AI.TEST.").0, "direct");
    assert_eq!(plan.decision("denied.ai.test").0, "reject");
    assert_eq!(plan.decision("news.test"), ("direct", "MATCH".into()));
    let js = plan.script();
    assert!(js.contains("PROXY 127.0.0.1:11980"));
    for hidden in [
        "opaque-binding",
        "Private AI",
        "ignored-source",
        "dnsResolve",
        "isInNet",
        "; DIRECT",
    ] {
        assert!(!js.contains(hidden));
    }
    profile.lists[0].before_manual = Some(0);
    assert_eq!(
        compile(&profile, "").unwrap().decision("denied.ai.test").0,
        "proxy"
    );
    profile.lists[0].enabled = false;
    assert_eq!(
        compile(&profile, "").unwrap().decision("docs.ai.test").0,
        "direct"
    );
}

#[test]
fn explicit_bypass_precedes_modes_and_unsupported_conditions_stay_private() {
    for (mode, target) in [(0, "proxy"), (1, "direct"), (2, "direct")] {
        let plan = compile_for(
            "MATCH,DIRECT",
            mode,
            1234,
            false,
            "<local>;[::1];localhost;*.internal.test;10.*",
        )
        .unwrap();
        for host in ["localhost", "dev.internal.test", "10.9.0.3"] {
            assert_eq!(plan.decision(host).0, "bypass");
        }
        assert_eq!(plan.decision("web.test").0, target);
        let apps = compile_for("MATCH,DIRECT", mode, 1234, true, "").unwrap();
        assert_eq!(apps.decision("web.test").0, "core");
    }
    for condition in [
        "PROCESS-NAME,secret.exe",
        "GEOIP,private",
        "GEOSITE,private",
    ] {
        let text =
            format!("DOMAIN,a.test,DIRECT\n{condition},REJECT\nDOMAIN,b.test,DIRECT\nMATCH,DIRECT");
        let plan = compile_for(&text, 1, 1234, false, "").unwrap();
        assert_eq!(plan.decision("a.test").0, "direct");
        let (tag, kind) = plan.decision("b.test");
        assert_eq!(tag, "core");
        assert_eq!(kind, condition.split(',').next().unwrap());
        assert!(!plan.script().contains("secret.exe"));
        assert!(!plan.script().contains("b.test"));
    }
}

#[test]
fn idna_numeric_literals_and_implicit_lan_match_the_engine() {
    let mut cfg = json!({"outbounds":[{"tag":"proxy"}]});
    mimo_engine::routing::apply(&mut cfg, 1, "").unwrap();
    let lan = compile_for("", 1, 1234, false, "").unwrap();
    for rule in cfg["routing"]["rules"].as_array().unwrap() {
        for field in ["domain", "ip"] {
            if let Some(entries) = rule[field].as_array() {
                for entry in entries {
                    let value = entry.as_str().unwrap().trim_start_matches("domain:");
                    let host = value.split('/').next().unwrap();
                    assert_eq!(lan.decision(host).0, "direct", "{host}");
                }
            }
        }
    }
    for host in [
        "172.31.255.255",
        "10.5.6.7",
        "printer.lan",
        "[::1]",
        "fdff::1",
        "febf::1",
    ] {
        assert_eq!(lan.decision(host).0, "direct", "{host}");
    }
    for host in [
        "172.32.0.0",
        "printer.lan.test",
        "notlocal",
        "fe00::1",
        "fec0::1",
    ] {
        assert_eq!(lan.decision(host).0, "proxy", "{host}");
    }
    let rules = "DOMAIN,例子.test,PROXY\nIP-CIDR,192.0.2.128/25,BLOCK\nIP-CIDR6,2001:db8::/33,PROXY\nMATCH,DIRECT";
    let plan = compile_for(rules, 1, 1234, false, "").unwrap();
    assert_eq!(plan.decision("xn--fsqu00a.test").0, "proxy");
    assert_eq!(plan.decision("192.0.2.127").0, "direct");
    assert_eq!(plan.decision("192.0.2.128").0, "reject");
    assert_eq!(plan.decision("[2001:db8:7fff::1]").0, "proxy");
    assert_eq!(plan.decision("2001:db8:8000::1").0, "direct");
}

#[test]
fn invalid_data_cannot_become_javascript() {
    for rule in [
        r#"DOMAIN,x");throw 1;//,DIRECT"#,
        r#"DOMAIN-KEYWORD,x\bad,REJECT"#,
        "IP-CIDR,192.0.2.1/24,PROXY",
        "MATCH,DIRECT\nMATCH,PROXY",
        "DOMAIN,x.test,OTHER",
    ] {
        assert!(compile_for(rule, 1, 1234, false, "").is_err());
    }
    assert!(compile_for("", 3, 1234, false, "").is_err());
    assert!(compile_for("", 0, 0, false, "").is_err());
    let many = "DOMAIN-SUFFIX,example.test,PROXY\n".repeat(4096);
    assert!(
        compile_for(&many, 1, 1234, false, "")
            .unwrap()
            .script()
            .len()
            <= MAX_SCRIPT
    );
    assert!(compile_for(&(many + "MATCH,PROXY"), 1, 1234, false, "").is_err());
}

#[test]
#[ignore = "runs generated JavaScript with a local Node executable, no network"]
fn generated_pac_matches_preview_in_node() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let hosts = [
        "ai.test",
        "Chat.AI.Test.",
        "except.ai.test",
        "denied.ai.test",
        "wrongai.test",
        "endpoint31.example.test",
        "endpoint32.example.test",
        "api.internal.test",
        "localhost",
        "10.1.2.3",
        "10.example.test",
        "0:0:0:0:0:0:0:1",
        "",
        "bad::1::2",
        "172.31.255.255",
        "172.32.0.0",
        "127.0.0.1",
        "api.lan",
        "auth.example.test",
        "xn--fsqu00a.test",
        "192.0.2.128",
        "192.0.2.127",
        "192.0.2.255",
        "192.0.3.1",
        "[::1]",
        "fc00::2",
        "fe80::1",
        "2001:db8:7fff::1",
        "2001:db8:8000::1",
        "[2001:DB8:0:0:0:0:0:0]",
        "2001:db8::192.0.2.1",
    ];
    let fixture = fixture();
    let mut names: Vec<String> = hosts.iter().map(|s| s.to_string()).collect();
    for name in &fixture.lists[0].entries {
        names.extend([
            name.to_string(),
            format!("docs.{name}"),
            format!("other-{name}"),
        ]);
    }
    let effective = fixture.effective_rules().unwrap();
    for (rules, mode, apps, bypass) in [
        (effective.as_str(), 1, false, ""),
        ("", 1, false, ""),
        ("", 0, false, "<local>;[::1];localhost;*.internal.test;10.*"),
        ("", 2, false, ""),
        ("", 2, true, ""),
        (
            "DOMAIN-KEYWORD,auth,PROXY\nDOMAIN,例子.test,BLOCK\nIP-CIDR,192.0.2.128/25,PROXY\nIP-CIDR6,2001:db8::/33,PROXY\nMATCH,DIRECT",
            1,
            false,
            "",
        ),
        ("PROCESS-NAME,local.exe,DIRECT\nMATCH,DIRECT", 1, false, ""),
    ] {
        let plan = compile_for(rules, mode, 11980, apps, bypass).unwrap();
        let mut code = plan.script();
        for host in &names {
            let expected = match plan.decision(host).0 {
                "direct" | "bypass" => "DIRECT",
                _ => "PROXY 127.0.0.1:11980",
            };
            code.push_str(&format!(
                "\nif (FindProxyForURL('', {}) !== '{}') throw Error({});",
                json!(host),
                expected,
                json!(host)
            ));
        }
        let mut child = Command::new("node")
            .arg("-")
            .env_remove("NODE_OPTIONS")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(code.as_bytes())
            .unwrap();
        assert!(child.wait().unwrap().success(), "mode {mode}, apps {apps}");
    }
}

// Opt in because the OS PAC interpreter may be disabled by local policy.
// Only our loopback PAC is fetched. There is no WPAD, proxy change or request
// to any of the target URLs.
#[cfg(windows)]
#[test]
#[ignore = "requires the Windows WinHTTP AutoProxy service and loopback"]
fn native_winhttp_evaluates_local_pac() {
    use std::ptr::null;
    use windows_sys::{
        Win32::{Foundation::GlobalFree, Networking::WinHttp::*},
        w,
    };
    let profile = fixture();
    let plan = compile(&profile, "*.internal.test").unwrap();
    let server = crate::pac_server::Server::start(plan.script()).unwrap();
    let pac_url: Vec<_> = server.url().encode_utf16().chain([0]).collect();
    let mut options = WINHTTP_AUTOPROXY_OPTIONS {
        dwFlags: WINHTTP_AUTOPROXY_CONFIG_URL,
        lpszAutoConfigUrl: pac_url.as_ptr(),
        ..Default::default()
    };
    let mut cases = vec![
        ("except.ai.test".to_owned(), false),
        ("denied.ai.test".to_owned(), true),
        ("other.test".to_owned(), false),
        ("foo.internal.test".to_owned(), false),
    ];
    for domain in &profile.lists[0].entries {
        cases.extend([
            (domain.to_string(), true),
            (format!("docs.{domain}"), true),
            (format!("other-{domain}"), false),
        ]);
    }
    // SAFETY: All inputs are NUL-terminated and live for the synchronous calls.
    // WinHTTP owns the handle and returns GlobalAlloc strings which we release.
    unsafe {
        let handle = WinHttpOpen(
            w!("MimoTrip PAC test"),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        );
        assert!(!handle.is_null());
        let results: Result<(), String> = cases.iter().try_for_each(|(host, proxied)| {
            let target: Vec<_> = format!("https://{host}/")
                .encode_utf16()
                .chain([0])
                .collect();
            let mut info = WINHTTP_PROXY_INFO::default();
            if WinHttpGetProxyForUrl(handle, target.as_ptr(), &mut options, &mut info) == 0 {
                return Err(format!("{host}: {}", std::io::Error::last_os_error()));
            }
            let expected = "127.0.0.1:11980".encode_utf16().chain([0]);
            let right_proxy = !info.lpszProxy.is_null()
                && expected
                    .enumerate()
                    .all(|(i, c)| *info.lpszProxy.add(i) == c);
            GlobalFree(info.lpszProxy.cast());
            GlobalFree(info.lpszProxyBypass.cast());
            if (*proxied && info.dwAccessType == WINHTTP_ACCESS_TYPE_NAMED_PROXY && right_proxy)
                || (!proxied && info.dwAccessType == WINHTTP_ACCESS_TYPE_NO_PROXY)
            {
                Ok(())
            } else {
                Err(format!(
                    "unexpected decision for {host}, access type {}",
                    info.dwAccessType
                ))
            }
        });
        WinHttpCloseHandle(handle);
        results.unwrap();
    }
}
