use super::*;
#[cfg(windows)]
use crate::Profile;

#[test]
fn normalize_and_validate_exceptions_without_regexp_or_script_syntax() {
    let s = Settings::from_input(
        14,
        "*.example.test;OFFICE.test, office.test.\n 例子.test；[::1] 192.0.2.5",
    )
    .unwrap();
    assert_eq!(
        s.custom,
        "*.example.test;office.test;xn--fsqu00a.test;[::1];192.0.2.5"
    );
    let list = s.bypass();
    for name in [
        "localhost",
        "laptop",
        "work.local",
        "127.1.2.3",
        "192.168.0.5",
        "10.4.5.6",
        "172.16.0.1",
        "172.31.255.255",
        "::1",
        "0:0:0:0:0:0:0:1",
        "printer.lan",
        "docs.example.test",
        "office.test",
        "192.0.2.5",
    ] {
        assert!(bypassed(&list, name).is_some(), "{name}");
    }
    for name in [
        "10.example.org",
        "172.15.2.1",
        "172.32.0.1",
        "192.169.0.1",
        "notexample.test",
        "example.test",
        "not-office.test",
        "fe80::1",
    ] {
        assert!(bypassed(&list, name).is_none(), "{name}");
    }
    for raw in [
        "*",
        "://",
        "*.invalid..test",
        "proxy=other.test",
        "//missing",
        "omg:90",
        "172.256.*",
        "*.*",
        "a%23b",
        "x');alert(1)//",
        "a\u{0}b",
        "[bad::z]",
        "10.0.0.0/8",
        "http://office.test",
        &"a".repeat(9000),
    ] {
        assert!(Settings::from_input(14, raw).is_err(), "{raw:?}");
    }
    assert!(Settings::from_input(15, "").is_err());
    assert_eq!(Settings::from_input(2, "").unwrap().bypass(), "");
    assert_eq!(Settings::from_input(6, "").unwrap().bypass(), LOCAL);
    assert_eq!(Settings::from_input(10, "").unwrap().bypass(), LAN);
    assert!(windows_patterns("*.test;server:8443").is_none());
    assert!(windows_patterns("http=*.test").is_none());
    assert!(windows_patterns("127.*;*.test;<local>").is_some());
}

#[test]
fn offline_preview_and_one_time_copy_do_not_touch_network_or_vault() {
    let mut s = Session::new();
    s.profile.mode = 1;
    s.profile.rules =
        "DOMAIN-SUFFIX,chatgpt.com,PROXY\nDOMAIN,blocked.test,REJECT\nMATCH,DIRECT".into();
    s.profile.nodes = crate::session_tests::paired_nodes();
    let saved = serde_json::to_vec(&s.profile).unwrap();
    assert_eq!(s.value(77000), 12);
    for (code, target, expected) in [
        (14, "localhost", 1),
        (14, "192.168.10.2", 1),
        (14, "10.example.test", 2),
        (14, "https://api.CHATGPT.com/path?query=private", 3),
        (14, "notchatgpt.com", 2),
        (14, "chatgpt.com.", 3),
        (14, "new.office.test", 1),
        (14, "blocked.test", 4),
        (13, "blocked.test", 5),
        (13, "office.test", 5),
        (13, "192.168.5.8", 1),
        (1, "localhost", 5),
    ] {
        s.act(77001, code, &format!("{target}\n*.office.test"))
            .unwrap();
        assert_eq!(s.value(77001), expected, "{target}");
        assert!(!s.display(77001, 0).contains("private"));
    }
    let mut url = url::Url::parse("https://example.test/").unwrap();
    url.set_username("user").unwrap();
    assert!(s.act(77001, 14, &format!("{url}\n")).is_err());
    assert_eq!(s.value(77001), 0);
    s.act(77002, 14, "*.office.test").unwrap();
    let text = s.display(77002, 0);
    assert!(
        text.contains("FindProxyForURL")
            && text.contains("chatgpt.com")
            && text.contains("*.office.test")
    );
    assert!(!text.contains("one.test") && !text.contains("two.test"));
    assert!(s.display(77002, 0).is_empty());
    s.act(77002, 14, "").unwrap();
    assert!(s.act(77002, 14, "*").is_err());
    assert!(s.display(77002, 0).is_empty());
    assert_eq!(serde_json::to_vec(&s.profile).unwrap(), saved);
    assert!(!s.changed && s.system.is_none() && s.core.is_none() && s.pending.is_none());
}

#[cfg(windows)]
#[test]
fn settings_survive_a_vault_round_trip_and_cannot_apply_while_captured() {
    let mut s = Session::new();
    let old = serde_json::to_string(&s.profile).unwrap();
    assert!(!old.contains("system_policy"));
    s.profile = serde_json::from_str(&old).unwrap();
    assert_eq!(s.value(77000), 12);
    s.act(77000, 14, "TEST.example, test.example, *.lab.test")
        .unwrap();
    assert!(s.changed && s.system.is_none());
    assert_eq!(s.display(77000, 0), "test.example;*.lab.test");
    let saved = serde_json::to_vec(&s.profile).unwrap();
    let p: Profile = serde_json::from_slice(&saved).unwrap();
    assert_eq!(p.system_policy.code, 14);
    let mut lease = crate::lease::test_lease();
    assert!(!lease.exited());
    s.system = Some(lease);
    assert!(s.act(77000, 1, "changed.example").is_err());
    assert_eq!(serde_json::to_vec(&s.profile).unwrap(), saved);
    s.act(16, 1, "").unwrap();
    s.act(16, 1, "").unwrap();
    assert!(s.system.is_none());
    assert!(s.act(77000, 2, "https://invalid.test").is_err());
    assert_eq!(s.value(77000), 14);
}
