use super::*;
use crate::{Profile, session_tests::paired_nodes};
fn test_engine() -> Engine {
    if cfg!(target_os = "linux") {
        Engine::SingBox
    } else {
        Engine::Xray
    }
}

fn session() -> Session {
    let mut s = Session::new();
    s.profile.nodes = paired_nodes();
    s.profile.rules = "DOMAIN,keep.example,DIRECT\nMATCH,PROXY".into();
    s.profile.mode = 1;
    s
}

#[test]
fn temporary_rules_never_replace_saved_state_and_cannot_leak_into_the_vault() {
    let mut s = session();
    let original = serde_json::to_value(&s.profile).unwrap();
    s.act(76700, 13, "temp.exe\t").unwrap();
    assert_eq!(serde_json::to_value(&s.profile).unwrap(), original);
    assert!(!s.changed);
    s.act(76700, 1, "mail.exe\t").unwrap();
    let saved = serde_json::to_value(&s.profile).unwrap();
    s.changed = false;
    s.act(76700, 23, "mail.exe\t").unwrap();
    assert!(!s.changed);
    assert_eq!(serde_json::to_value(&s.profile).unwrap(), saved);
    let restored: Profile = serde_json::from_value(saved).unwrap();
    assert_eq!(
        restored.apps.prefix().unwrap(),
        "PROCESS-NAME,mail.exe,DIRECT\n"
    );
    assert!(s.profile.apps.prefix().unwrap().contains("mail.exe,REJECT"));
    s.expire_app_rules(Instant::now() + Duration::from_secs(301));
    assert_eq!(
        s.profile.apps.prefix().unwrap(),
        "PROCESS-NAME,mail.exe,REJECT\n"
    );
    s.act(76700, 10, "mail.exe\t").unwrap();
    assert_eq!(
        s.profile.apps.prefix().unwrap(),
        restored.apps.prefix().unwrap()
    );
    assert_eq!(s.profile.mode, 1);
    assert!(!s.changed);
    s.act(76700, 0, "mail.exe\t").unwrap();
    assert!(s.changed);
    assert_eq!(serde_json::to_value(&s.profile).unwrap(), original);
}

#[test]
fn timer_checks_real_deadlines_and_poll_clears_expired_rules() {
    let mut s = session();
    s.act(76700, 33, "mail.exe\t").unwrap();
    let rule = s.profile.apps.timed.get_mut("mail.exe").unwrap();
    assert!(rule.remaining(Instant::now()).as_secs() > 3500);
    rule.wall = SystemTime::UNIX_EPOCH;
    s.poll();
    assert!(s.profile.apps.empty());
    assert!(s.display(76700, 0).is_empty());
    assert!(!s.changed);
}

#[test]
fn incomplete_or_unsafe_labels_and_missing_node_do_not_change_any_rule() {
    let mut s = session();
    for name in [
        "—",
        "PID 99",
        "label…",
        "bad,name",
        "bad，name",
        "a\nMATCH",
        "../Bad",
        "app\t",
        "*",
        "  foo",
        "#a",
        "a\u{200b}b",
        "a;b",
        "user@name",
    ] {
        assert!(s.act(76700, 1, &format!("{name}\t")).is_err(), "{name}");
    }
    assert!(s.act(76700, 2, "mail.exe\tmissing").is_err());
    assert!(s.act(76700, 43, "mail.exe\t").is_err());
    assert!(s.profile.apps.empty() && !s.changed);
    for i in 0..64 {
        s.act(76700, 3, &format!("Program{i}\t")).unwrap();
    }
    assert!(s.act(76700, 1, "Another\t").is_err());
    assert_eq!(s.profile.apps.entries().count(), 64);
    s.act(76700, 13, "Program1\t").unwrap();
    assert_eq!(s.display(76700, 0).lines().count(), 64);
}

#[test]
fn app_exception_and_regular_groups_keep_stable_independent_tags() {
    let mut s = session();
    let key = s
        .group_text(76300, 1)
        .split('\t')
        .next()
        .unwrap()
        .to_owned();
    s.act(46, 0, &format!("1,2;{key}\n2\nSites\none.test"))
        .unwrap();
    s.act(76700, 2, &format!("Browser\t{key}")).unwrap();
    let plan = s
        .profile
        .plan(Selection(Some(test_engine())), 15, false, false, None)
        .unwrap();
    if plan.engine == Engine::SingBox {
        let route = &plan.config["route"];
        assert_eq!(route["rules"][0]["outbound"], "mimo-app-1");
        assert_eq!(route["rules"][0]["process_name"][0], "Browser");
        assert_eq!(route["rules"][1]["outbound"], "direct");
        assert_eq!(route["rules"][2]["outbound"], "mimo-group-1");
        assert_eq!(route["final"], "proxy");
    } else {
        let routes = &plan.config["routing"]["rules"];
        assert_eq!(routes[0]["outboundTag"], "mimo-app-1");
        assert_eq!(routes[0]["process"][0], "Browser");
        assert_eq!(routes[1]["outboundTag"], "direct");
        assert_eq!(routes[2]["outboundTag"], "mimo-group-1");
        assert_eq!(routes[3]["outboundTag"], "proxy");
    }
    assert_eq!(s.profile.lists.len(), 1);
    assert!(s.app_rules_wire().contains("Two"));
    s.profile.nodes.remove(1);
    assert!(
        s.profile
            .plan(Selection(None), 15, false, false, None)
            .is_err()
    );
}

#[test]
fn override_preserves_mode_preference_and_fallback_for_unrelated_clients() {
    let mut s = session();
    for (mode, expected) in [(0, "proxy"), (2, "direct")] {
        s.profile.mode = mode;
        s.profile.engine = Selection(Some(Engine::RustLite));
        s.act(76700, 13, "camera.exe\t").unwrap();
        let before = &s.profile;
        assert!(
            before
                .plan(before.engine, Engine::RustLite.mask(), false, false, None)
                .is_err()
        );
        let p = before
            .plan(
                before.engine,
                test_engine().mask() | Engine::RustLite.mask(),
                false,
                false,
                None,
            )
            .unwrap();
        assert_eq!(p.engine, test_engine());
        if p.engine == Engine::SingBox {
            assert_eq!(p.config["route"]["rules"][0]["action"], "reject");
            assert_eq!(p.config["route"]["final"], expected);
        } else {
            let rules = &p.config["routing"]["rules"];
            assert_eq!(rules[0]["outboundTag"], "reject");
            assert_eq!(rules[1]["outboundTag"], expected);
        }
        s.expire_app_rules(Instant::now() + Duration::from_secs(301));
        assert_eq!(s.profile.mode, mode);
        assert_eq!(s.profile.engine, Selection(Some(Engine::RustLite)));
        assert_eq!(
            s.profile
                .plan(s.profile.engine, 15, false, false, None)
                .unwrap()
                .engine,
            Engine::RustLite
        );
    }
}
