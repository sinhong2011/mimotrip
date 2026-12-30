use super::*;

pub(super) fn loopback_nodes(listener: &std::net::TcpListener) -> Vec<subscription::Node> {
    let address = listener.local_addr().unwrap();
    assert!(address.ip().is_loopback());
    mimo_engine::import(&format!(
        "vless://00000000-0000-4000-a000-000000000001@{address}?encryption=none&type=tcp&security=none"
    )).unwrap()
}

pub(super) fn paired_nodes() -> Vec<subscription::Node> {
    mimo_engine::import("vless://sample@one.test:443#One\nvless://sample@two.test:443#Two").unwrap()
}

#[test]
fn node_labels_keep_full_unicode_names_without_exposing_secrets_or_bidi_controls() {
    let mut s = Session::new();
    s.language = language::Language::En;
    s.profile.nodes = paired_nodes();
    let name = "香港測試 🪁 · Hong Kong - Cluster #3 - Premium 02";
    s.profile.nodes[0].name = format!("\u{202e}{name}\u{2069}\n");
    s.profile.nodes[1].name = "🪁".repeat(256);
    for key in [10, 14] {
        assert_eq!(s.display(key, 0), name);
        assert_eq!(s.display(key, 1), "🪁".repeat(256));
        assert!(s.display(key, 2).is_empty());
    }
    // An unnamed node uses its host as its display name.
    s.profile.nodes[0].name = "one.test".into();
    assert_eq!(s.display(14, 0), "one.test");
    for hidden in ["sample", "\u{202a}", "https://one.test/", "id@one.test"] {
        s.profile.nodes[0].name = hidden.into();
        for key in [10, 14] {
            assert_eq!(s.display(key, 0), "Node 1");
        }
    }
}

pub(super) fn editable_session() -> Session {
    let mut s = Session::new();
    s.profile.nodes = mimo_engine::import(
        "trojan://old-key@edge.test:443?sni=tls.test#first\nvless://test-id@two.test:777#second",
    )
    .unwrap();
    s.profile.selected = 1;
    s.filter("");
    s.latency = Some(17);
    s
}

#[test]
fn node_editor_preserves_secrets_and_updates_only_the_intended_row() {
    let mut s = editable_session();
    s.act(20, 0, "edge").unwrap();
    assert_eq!(s.matches, [0]);
    s.act(37, 0, "0").unwrap();
    assert_eq!(s.display(60, 0), "first");
    assert_eq!(s.display(61, 0), "edge.test");
    assert_eq!(s.display(62, 0), "443");
    assert_eq!(s.display(63, 0), "tls.test");
    assert!(s.display(60, 1).is_empty());
    let form = "Edited 🪁\nnew.test\n8443\nexample.test\n";
    for bad in ["bad\nfoo.test\n65536\n\n", "bad\nfoo.test\n10\n\n\nextra"] {
        assert!(s.act(39, 0, bad).is_err());
    }
    assert!(s.act(39, 1, form).is_err());
    assert!(!s.changed && s.revision == 0);
    assert_eq!(s.profile.nodes[0].name, "first");
    s.act(39, 0, form).unwrap();
    assert!(s.changed && s.revision == 1);
    assert_eq!(s.profile.selected, 1);
    assert_eq!(s.latency, Some(17));
    let n = &s.profile.nodes[0];
    assert_eq!(n.name, "Edited 🪁");
    assert_eq!(n.outbound["settings"]["address"], "new.test");
    assert_eq!(n.outbound["settings"]["password"], "old-key");
    assert_eq!(mimo_engine::edit::sni(n), Some("example.test"));
    assert!(s.act(37, 0, "0").is_err());
    assert!(s.act(39, 0, form).is_err());
    assert!(s.display(60, 0).is_empty());
    s.act(20, 0, "edited").unwrap();
    assert_eq!(s.matches, [0]);
    s.act(37, 0, "1").unwrap();
    s.act(42, 0, "Copy\nedge.test\n443\ntls.test\nnew-key")
        .unwrap();
    assert_eq!(s.profile.nodes.len(), 3);
    assert_eq!(
        s.profile.nodes[2].outbound["settings"]["password"],
        "new-key"
    );
    assert_eq!(
        s.profile.nodes[0].outbound["settings"]["password"],
        "old-key"
    );
    assert_eq!(s.profile.selected, 1);
    assert!(s.log.iter().all(|v| !v.message.contains("-key")));
}

#[test]
fn pasted_node_preview_is_reversible_and_cannot_commit_a_stale_or_busy_edit() {
    let mut s = editable_session();
    s.act(37, 1, "0").unwrap();
    let link = "trojan://paste-key@new.test:443?sni=cdn.test#demo";
    s.act(38, 1, link).unwrap();
    assert_eq!(s.display(60, 1), "demo");
    assert_eq!(s.display(63, 1), "cdn.test");
    assert_eq!(s.profile.nodes[1].name, "second");
    assert!((60..=66).all(|key| !s.display(key, 1).contains("paste-key")));
    assert!(s.act(38, 1, &format!("{link}\n{link}")).is_err());
    let (_tx, pending) = crate::PendingWork::channel(None);
    s.pending = Some(pending);
    let form = "edited\nnew.test\n443\ncdn.test\n";
    assert!(s.act(39, 1, form).is_err());
    s.act(40, 0, "").unwrap();
    assert!(s.editor.is_none() && !s.changed);
    s.pending = None;
    s.act(37, 1, "0").unwrap();
    assert_eq!(s.display(60, 1), "second");
    s.revision += 1;
    assert!(s.act(39, 1, form).is_err());
    s.act(37, 1, "1").unwrap();
    s.act(38, 1, link).unwrap();
    s.act(39, 1, form).unwrap();
    assert_eq!(s.profile.nodes[1].protocol, "trojan");
    assert_eq!(
        s.profile.nodes[1].outbound["settings"]["password"],
        "paste-key"
    );
    assert!(s.latency.is_none());
}

#[test]
fn editing_subscription_creates_an_independent_local_source_and_honors_source_limit() {
    let mut s = editable_session();
    let url = "https://subscription.test/token";
    s.profile.url = Some(url.to_owned());
    s.act(37, 0, "0").unwrap();
    let form = "new\nnew.test\n443\ntls.test\n";
    s.act(39, 0, form).unwrap();
    assert!(s.profile.url.is_none() && s.profile.selected == 0 && s.latency.is_none());
    assert_eq!(s.profile.nodes.len(), 1);
    assert_eq!(s.profile.nodes[0].name, "new");
    assert_eq!(s.profile.history[0].selected, 1);
    assert_eq!(s.profile.history[0].url.as_deref(), Some(url));
    assert_eq!(s.profile.history[0].nodes[0].name, "first");
    s.act(17, 0, "").unwrap();
    assert_eq!(s.profile.selected, 1);
    while s.profile.history.len() < 15 {
        s.profile.history.push(Group {
            source_alias: String::new(),
            usage: import::Usage::default(),
            nodes: s.profile.nodes.clone(),
            selected: 0,
            url: None,
        });
    }
    s.act(37, 0, &s.revision.to_string()).unwrap();
    assert!(s.act(39, 0, form).is_err());
    assert_eq!(s.profile.url.as_deref(), Some(url));
    assert_eq!(s.profile.nodes[0].name, "first");
    assert_eq!(s.profile.history.len(), 15);
}

#[test]
fn shared_rules_copy_in_full_and_merge_without_overwriting_local_policy() {
    let mut s = Session::new();
    let common = (0..120)
        .map(|n| format!("DOMAIN,app{n}.example,PROXY"))
        .collect::<Vec<_>>()
        .join("\n");
    s.act(14, 0, "PROCESS-NAME,foo,DIRECT\nMATCH,DIRECT")
        .unwrap();
    assert!(s.display(65, 0).is_empty());
    s.act(41, 0, &common).unwrap();
    assert_eq!(s.display(65, 0), common);
    let before = format!("PROCESS-NAME,foo,DIRECT\n{common}\nMATCH,DIRECT");
    assert_eq!(s.profile.rules, before);
    s.changed = false;
    s.act(41, 0, &common).unwrap();
    assert!(
        s.act(41, 0, "DOMAIN,foo.test,REJECT\nDOMAIN,APP0.EXAMPLE,DIRECT")
            .is_err()
    );
    assert!(s.act(41, 0, "PROCESS-NAME,bar,REJECT").is_err());
    assert_eq!(s.profile.rules, before);
    assert!(!s.changed);
}

#[test]
fn component_busy_row_tracks_the_worker_across_navigation_and_completion() {
    let mut s = Session::new();
    assert_eq!((s.value(4), s.value(39)), (0, 0));
    assert!(s.act(43, 6, "").is_err());

    // Inject the worker replies so this never downloads files or starts a service.
    let (tx, pending) = PendingWork::channel(Some(components::GEOIP));
    s.pending = Some(pending);
    assert_eq!((s.value(4), s.value(39)), (1, 5));
    s.act(96, 3, "").unwrap();
    s.act(43, 0, "").unwrap();
    assert_eq!(s.value(39), 5);
    assert!(tx.send(Ok(Done::Installed("GeoIP"))).is_ok());
    s.act(0, 0, "").unwrap();
    assert_eq!((s.value(4), s.value(39)), (0, 0));
    assert!(!s.error);

    for index in [0, 5] {
        let (tx, pending) = PendingWork::channel(Some(index));
        s.pending = Some(pending);
        assert_eq!(s.value(39), index as u64 + 1);
        if index == 0 {
            assert!(tx.send(Err("failed".into())).is_ok());
        }
        drop(tx);
        s.act(0, 0, "").unwrap();
        assert_eq!((s.value(4), s.value(39)), (0, 0));
        assert!(s.error);
    }

    let (_tx, pending) = PendingWork::channel(None);
    s.pending = Some(pending);
    assert_eq!((s.value(4), s.value(39)), (1, 0));
}

#[test]
fn navigation_resets_only_relevant_filters_and_keeps_pending_status() {
    let mut s = Session::new();
    s.act(24, 0, r#"{"log":{"entries":[{"request":{"method":"GET","url":"https://alpha.test"},"response":{"status":200,"bodySize":1},"time":1}]}}"#).unwrap();
    s.act(25, 0, "not-found").unwrap();
    s.notice("before", true);
    s.act(96, 1, "").unwrap();
    assert_eq!(s.value(25), 0);
    assert!(s.status.is_empty() && !s.error);
    let (_tx, pending) = crate::PendingWork::channel(None);
    s.pending = Some(pending);
    s.notice("working", false);
    s.act(96, 9, "").unwrap();
    assert_eq!(s.value(25), 1);
    assert_eq!(s.status, "working");
}

#[test]
fn requests_filter_to_a_draft_without_applying_it() {
    let mut s = Session::new();
    let payload = r#"{"log":{"entries":[{"request":{"method":"POST","url":"https://alpha.test/page"},"response":{"status":201,"bodySize":768},"time":93},{"request":{"method":"GET","url":"https://[::1]:123/page?private=1"},"response":{"status":404,"bodySize":256},"time":40}]}}"#;
    s.act(24, 0, payload).unwrap();
    assert_eq!(s.value(24), 2);
    assert_eq!(s.display(36, 0), "1.0 KB");
    assert_eq!(s.value(26), 93);
    assert_eq!(s.value(27), 1);
    s.act(25, 0, "404").unwrap();
    assert_eq!(s.value(25), 1);
    assert_eq!(s.value(3000), 40);
    let draft = s.display(33, 0);
    assert_eq!(draft, "IP-CIDR6,::1/128,REJECT");
    assert_eq!(s.value(13), 0);
    s.act(14, 1, &draft).unwrap();
    s.act(25, 0, "PoST").unwrap();
    assert_eq!(s.display(30, 0), "alpha.test");
    s.act(14, 1, &s.display(33, 0)).unwrap();
    assert_eq!(s.value(13), 2);
    assert_eq!(s.profile.mode, 1);
    s.act(28, 1, "").unwrap();
    assert_eq!(s.display(6, 0), "DOMAIN,alpha.test,REJECT");
    s.act(23, 0, "").unwrap();
    assert_eq!(s.profile.rules, draft);
    s.act(26, 0, "").unwrap();
    assert_eq!((s.value(24), s.value(25)), (0, 0));
}

#[test]
fn only_traffic_stats_default_on_and_hosts_are_ephemeral() {
    let mut s = Session::new();
    assert_eq!((s.value(14), s.value(20), s.value(22)), (0, 1, 0));
    assert_eq!(s.value(71001), 0);
    s.act(22, 0, "").unwrap();
    let mut data = serde_json::to_value(&s.profile).unwrap();
    assert!(
        !serde_json::from_value::<Profile>(data.clone())
            .unwrap()
            .metered
    );
    data.as_object_mut().unwrap().remove("metered");
    assert!(serde_json::from_value::<Profile>(data).unwrap().metered);
    s.act(27, 0, "").unwrap();
    assert!(s.observing);
    s.destinations.push(("192.0.2.1".to_owned(), 1));
    assert_eq!(s.display(35, 0), "IP-CIDR,192.0.2.1/32,REJECT");
    s.act(99, 0, "").unwrap();
    assert!(s.destinations.is_empty());
}

#[test]
fn traffic_preference_does_not_force_an_engine_or_block_tun() {
    let mut s = editable_session();
    assert!(s.profile.metered);
    s.available = Engine::RustLite.mask();
    let auto = Selection::default();
    assert_eq!(s.desktop_plan(auto, None).unwrap().engine, Engine::RustLite);
    s.available = 15;
    let manual = Selection(Some(Engine::SingBox));
    assert_eq!(
        s.desktop_plan(manual, None).unwrap().engine,
        Engine::SingBox
    );
    let rules = Some("MATCH,DIRECT");
    assert_eq!(s.desktop_plan(auto, rules).unwrap().engine, Engine::Mihomo);
    s.tun = true;
    assert_eq!(
        s.desktop_plan(manual, None).unwrap().engine,
        Engine::SingBox
    );
    s.observing = true;
    assert!(s.desktop_plan(manual, None).is_err());
    s.tun = false;
    assert!(s.desktop_plan(manual, None).is_err());
    assert_eq!(s.desktop_plan(auto, rules).unwrap().engine, Engine::Xray);
}

#[test]
#[ignore = "set MIMOTRIP_{XRAY,SING_BOX,MIHOMO,XRAY_RUST} to trusted desktop cores"]
fn live_switch_keeps_the_same_loopback_port() {
    use ring::rand::{SecureRandom, SystemRandom};
    use std::net::{Ipv4Addr, TcpListener, UdpSocket};
    use std::time::Duration;

    const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
    fn vacant_port() -> u16 {
        let tcp = TcpListener::bind((LOCAL, 0)).unwrap();
        let port = tcp.local_addr().unwrap().port();
        UdpSocket::bind((LOCAL, port)).unwrap();
        port
    }
    fn wait(s: &mut Session) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while s.value(4) != 0 {
            assert!(Instant::now() < deadline, "worker timeout: {}", s.status);
            thread::sleep(Duration::from_millis(10));
            s.act(0, 0, "").unwrap();
        }
        assert_eq!(s.value(5), 0, "{}", s.status);
    }
    fn check(s: &mut Session, port: u16, idx: usize, engine: Engine) -> u32 {
        wait(s);
        assert_eq!(s.value(29), idx as u64);
        assert_eq!(s.display(37, 0), engine.label());
        assert_eq!((s.value(2), s.value(3), s.value(14)), (port.into(), 1, 0));
        // Exercise the same requests as the node details view with a live
        // core. Never write a test credential to the operating system clipboard.
        let before = s.core.as_ref().unwrap().0.id();
        let revision = s.revision.to_string();
        s.act(70009, 0, &revision).unwrap();
        assert_eq!(s.value(70000), 6);
        s.act(70010, 0, "").unwrap();
        assert!(s.display(70008, 0).starts_with("vless://"));
        assert!(s.display(70009, 0).lines().count() >= 21);
        s.act(70011, 0, "").unwrap();
        s.act(70004, 0, "loopback fixture").unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        while s.value(70005) == 1 {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(10));
            s.act(0, 0, "").unwrap();
        }
        assert_eq!(s.value(70000), 2);
        assert!(s.display(70005, 0).starts_with("mimotrip://config/v1/"));
        s.act(70001, 0, "").unwrap();
        assert_eq!(s.core.as_ref().unwrap().0.id(), before);
        assert_eq!(s.revision.to_string(), revision);
        let result = mimo_engine::bench::transfer(port).unwrap();
        assert_eq!(result["bytes"], 32 * 1024 * 1024);
        s.core.as_ref().unwrap().0.id()
    }

    // Avoid accidentally picking up an unrelated installed core from PATH.
    for name in [
        "MIMOTRIP_XRAY",
        "MIMOTRIP_SING_BOX",
        "MIMOTRIP_MIHOMO",
        "MIMOTRIP_XRAY_RUST",
    ] {
        if std::env::var_os(name).is_none() {
            eprintln!("skipping live switch: set {name}");
            return;
        }
    }
    let mut s = Session::new();
    if !(30..=33).all(|key| s.value(key) == 1) {
        eprintln!("skipping live switch: a trusted core is missing");
        return;
    }

    // Each transfer creates a fresh ephemeral echo port. Only allow TCP
    // to unprivileged loopback ports, with a deny-by-default fallback.
    let server_port = vacant_port();
    let mut nonce = [0u8; 16];
    SystemRandom::new().fill(&mut nonce).unwrap();
    let hex = format!("{:032x}", u128::from_be_bytes(nonce));
    let id = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    let config = serde_json::json!({
        "log":{"loglevel":"none"},
        "inbounds":[{"protocol":"vless","listen":LOCAL,"port":server_port,
            "settings":{"decryption":"none","clients":[{"id":id}]}}],
        "outbounds":[{"protocol":"blackhole"},{"protocol":"freedom","tag":"echo","settings":{"firewall":[
            {"action":"allow","network":"tcp","ip":["127.0.0.1/32"],"port":"1024-65535"},
            {"action":"block"}]}}],
        "routing":{"rules":[{"type":"field","network":"tcp","ip":["127.0.0.1/32"],
            "port":"1024-65535","outboundTag":"echo"}]}
    });
    let _server = runtime::start(&runtime::find_core().unwrap(), &config, server_port).unwrap();
    let link = format!("vless://{id}@{LOCAL}:{server_port}?type=tcp&security=none&encryption=none");
    s.act(1, 0, &link).unwrap();
    wait(&mut s);
    let port = vacant_port();
    s.act(9, 0, &port.to_string()).unwrap();
    s.act(4, 0, "").unwrap();
    let mut pid = check(&mut s, port, 0, Engine::Xray);
    for (idx, engine) in [
        (2, Engine::SingBox),
        (3, Engine::Mihomo),
        (4, Engine::RustLite),
        (1, Engine::Xray),
    ] {
        s.act(29, idx, "").unwrap();
        let next = check(&mut s, port, idx, engine);
        assert_ne!(pid, next);
        pid = next;
    }
    s.act(29, 0, "").unwrap();
    assert_eq!(check(&mut s, port, 0, Engine::Xray), pid);
    s.act(4, 0, "").unwrap();
    TcpListener::bind((LOCAL, port)).unwrap();

    // Observation requires Xray. Reject an incompatible choice before
    // stopping the old process or changing the user's saved preference.
    s.act(27, 0, "").unwrap();
    s.act(4, 0, "").unwrap();
    wait(&mut s);
    let pid = s.core.as_ref().unwrap().0.id();
    for idx in [2, 3, 4] {
        assert!(s.act(29, idx, "").is_err());
        assert_eq!(s.value(4), 0);
    }
    assert_eq!(check(&mut s, port, 0, Engine::Xray), pid);
    s.act(99, 0, "").unwrap();
    TcpListener::bind((LOCAL, port)).unwrap();
    UdpSocket::bind((LOCAL, port)).unwrap();
}
