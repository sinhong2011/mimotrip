use super::*;
use crate::language::Language;

// Exercise the exact tab-delimited payload consumed by Blood. Wrong field counts
// catch both incompatible render changes and accidental tab/newline injection.
struct Frame<'a> {
    header: [&'a str; 12],
    pins: Vec<[&'a str; 8]>,
    rows: Vec<[&'a str; 9]>,
}

fn frame(wire: &str) -> Frame<'_> {
    assert!(wire.ends_with('\n'));
    let mut lines = wire.lines().map(|l| l.split('\t').collect::<Vec<_>>());
    let mut out = Frame {
        header: lines.next().unwrap().try_into().unwrap(),
        pins: Vec::new(),
        rows: Vec::new(),
    };
    assert_eq!(out.header[0], "H");
    for line in lines {
        match line[0] {
            "P" if out.rows.is_empty() => {
                assert!(line[3].parse::<u32>().unwrap() <= 36000);
                assert!(line[4].parse::<u32>().unwrap() <= 18000);
                out.pins.push(line.try_into().unwrap());
            }
            "R" => out.rows.push(line.try_into().unwrap()),
            "S" | "A" => assert_eq!(line.len(), 5),
            "V" => assert_eq!(line.len(), 4),
            "B" | "D" => assert_eq!(line.len(), 3),
            _ => panic!("unexpected map record"),
        }
    }
    assert!(out.pins.len() <= 12 && out.rows.len() <= PAGE);
    out
}

fn fixture() -> Session {
    let mut s = Session::new();
    s.language = Language::En;
    let scheme = "vless";
    s.profile.nodes = mimo_engine::import(&format!(
        "{scheme}://test-credential@first.test:443#JP-1\n\
         {scheme}://test-credential@second.test:443#HK-2\n\
         {scheme}://test-credential@server.jp:443#Mystery",
    ))
    .unwrap();
    s
}

#[test]
fn automatic_tab_uses_the_selected_node_when_stopped_and_refreshes_on_change() {
    let mut s = fixture();
    s.profile.selected = 1;
    s.act(76600, 0, "").unwrap();
    let wire = s.display(76600, 0);
    let first = frame(&wire);
    assert_eq!(
        first.header,
        ["H", "1", "0", "0", "3", "1", "0", "0", "2", "1", "3", "0"]
    );
    assert_eq!(first.pins[0][1], "HK");
    assert_eq!(&first.rows[0][1..4], ["1", "1", "HK"]);
    assert_eq!(&first.rows[0][5..8], ["Name hint", "HK-2", "VLESS"]);
    assert_eq!(&first.rows[2][3..6], ["-", "Unmapped", "—"]);
    assert!(!wire.contains("test-credential") && !wire.contains("server.jp"));
    s.profile.selected = 0;
    s.act(76600, 1, "").unwrap();
    assert_eq!(frame(&s.atlas.wire).pins[0][1], "JP");
    s.profile.nodes[0].name = "SG-3".into();
    s.revision += 1;
    s.act(76600, 1, "").unwrap();
    assert_eq!(frame(&s.atlas.wire).pins[0][1], "SG");
    s.act(76600, 2, "").unwrap();
    let stopped = frame(&s.atlas.wire);
    assert_eq!(&stopped.header[1..3], ["2", "0"]);
    assert!(stopped.pins.is_empty() && stopped.rows.is_empty());
    assert!(s.core.is_none() && s.pending.is_none() && !s.observing);
}

#[test]
fn stopped_preview_matches_auto_selection_without_starting_or_monitoring() {
    use mimo_engine::Engine;
    let mut s = fixture();
    s.available = 15;
    s.act(76600, 2, "").unwrap();
    assert_eq!(s.display(76602, 0), "Xray-core");
    s.profile.mode = 1;
    s.act(76600, 2, "").unwrap();
    assert_eq!(s.display(76602, 0), "mihomo");
    s.available = Engine::RustLite.mask();
    s.profile.mode = 0;
    s.act(76600, 2, "").unwrap();
    assert_eq!(s.display(76602, 0), "Rust Lite");
    assert!(!s.observing && !s.track_connections && s.core.is_none() && s.pending.is_none());
    s.close_atlas();
    assert!(s.display(76602, 0).is_empty());
}

#[test]
fn groups_follow_pins_and_never_project_direct_blocked_or_disabled_groups() {
    let mut s = fixture();
    let binding = s
        .group_text(76300, 1)
        .split('\t')
        .next()
        .unwrap()
        .to_owned();
    s.act(46, 0, &format!("1,1;{binding}\n2\nAI\na.test,b.test"))
        .unwrap();
    s.act(46, 1, "1\n1\nLocal\nlocal.test").unwrap();
    s.act(46, 2, "1\n3\nAds\nads.test").unwrap();
    s.act(46, 3, "1\n2\nOther\nother.test").unwrap();
    s.profile.lists[3].enabled = false;
    s.act(76600, 3, "").unwrap();
    let groups = frame(&s.atlas.wire);
    assert_eq!(
        groups.header,
        ["H", "3", "0", "0", "4", "1", "1", "1", "1", "3", "4", "0"]
    );
    assert_eq!(&groups.rows[0][6..], ["AI", "HK-2", "2 items"]);
    assert!(!s.atlas.wire.contains(&binding));
    assert_eq!(groups.pins[0][1], "HK");
    for (row, expected) in groups.rows[1..].iter().zip(["2", "3", "5"]) {
        assert_eq!(row[2], expected);
        assert_eq!(row[3], "-");
        assert_eq!(row[7], "—");
    }
    s.act(76600, 3, "0\t0\t\thk-2").unwrap();
    assert_eq!(frame(&s.atlas.wire).rows.len(), 1);
}

#[test]
fn proxy_groups_by_observed_node_and_direct_by_destination_ip() {
    let s = fixture();
    let sample = |action, node, last, up, down| Flow {
        host: "api.example.test".into(),
        app: String::new(),
        rule: String::new(),
        ip: Some(IpAddr::from([192, 0, 2, last])),
        action,
        node,
        count: 1,
        up,
        down,
    };
    let rows = observations(
        &s,
        vec![
            sample(1, Some(0), 1, 100, 1000),
            sample(1, Some(0), 2, 14, 24),
            sample(1, Some(1), 2, 10, 5),
            sample(2, None, 1, 9, 0),
            sample(2, None, 2, 7, 0),
            sample(3, None, 1, 0, 0),
        ],
        2,
    );
    assert_eq!(rows.len(), 5);
    assert_eq!((rows[0].count, rows[0].up, rows[0].down), (2, 114, 1024));
    assert_eq!(rows[0].info, "×2  ↓ 1.0 KB  ↑ 114 B");
    assert_eq!(rows[0].exit, "JP-1");
    assert_eq!(rows[1].exit, "HK-2");
    assert!(rows[0].ip.is_none() && rows[4].ip.is_none());
    let a = IpAddr::from([192, 0, 2, 1]);
    let b = IpAddr::from([192, 0, 2, 2]);
    assert_eq!((rows[2].ip, rows[3].ip), (Some(a), Some(b)));
    // Inject an offline answer for one documentation address. No GeoIP file,
    // DNS or real device address is needed for this test.
    let mut panel = Panel {
        last_ips: vec![a, b],
        countries: HashMap::from([(a, "SG".into())]),
        ..Panel::default()
    };
    panel.paint(&s, 2, 2, &rows, "");
    let result = frame(&panel.wire);
    assert_eq!(
        &result.header[4..],
        ["6", "3", "2", "1", "3", "2", "5", "0"]
    );
    assert_eq!(result.rows[2][5], "GeoIP");
    assert_eq!(result.rows[3][3], "-");
    assert!(!panel.wire.contains("192.0.2."));
    panel.paint(&s, 2, 2, &rows, "2\t0\t-\t API.EXAMPLE ");
    let unmapped = frame(&panel.wire);
    assert_eq!(
        &unmapped.header[4..],
        ["6", "3", "2", "1", "1", "1", "1", "0"]
    );
    assert_eq!(&unmapped.rows[0][2..4], ["2", "-"]);
    panel.paint(&s, 2, 2, &rows, "1\t0\tJP\t");
    assert_eq!(frame(&panel.wire).rows[0][7], "JP-1");
    panel.paint(&s, 2, 2, &rows, "0\t0\t\tmissing");
    assert_eq!(&frame(&panel.wire).header[4..], ["0"; 8]);
    assert!(panel.busy.is_none());
}

#[test]
fn xray_reports_hits_without_inventing_bytes_or_a_location_for_missing_bindings() {
    let s = fixture();
    let flow = Flow {
        host: "a.test".into(),
        app: String::new(),
        rule: String::new(),
        ip: None,
        action: 1,
        node: None,
        count: 1,
        up: 0,
        down: 0,
    };
    let rows = observations(&s, vec![flow.clone(), flow], 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].info, "×2");
    assert!(rows[0].exit.is_empty() && rows[0].hint.is_none());
}

#[test]
fn pagination_clamps_after_filtering_and_keeps_the_picked_region_on_the_map() {
    let s = fixture();
    let codes = [
        "AU", "CA", "CN", "DE", "FR", "GB", "HK", "JP", "KR", "NL", "SG", "TW", "US", "ZA",
    ];
    let rows = codes
        .iter()
        .enumerate()
        .map(|(id, code)| Row {
            id,
            name: format!("host-{id}.test"),
            action: 1,
            hint: Some((*code).into()),
            count: 1,
            ..Row::default()
        })
        .collect::<Vec<_>>();
    let mut panel = Panel::default();
    panel.paint(&s, 2, 1, &rows, "0\t7\t\t");
    let page = frame(&panel.wire);
    assert_eq!(page.pins.len(), 12);
    assert_eq!(page.rows.len(), PAGE);
    assert_eq!(&page.header[8..], ["14", "0", "14", "6"]);
    assert_eq!(page.rows[0][1], "6");
    panel.paint(&s, 2, 1, &rows, "0\t9999\t\t");
    let last = frame(&panel.wire);
    assert_eq!(&last.header[10..], ["14", "12"]);
    assert_eq!(last.rows.len(), 2);
    panel.paint(&s, 2, 1, &rows, "0\t9999\tZA\t");
    let single = frame(&panel.wire);
    assert_eq!(single.pins[0][1], "ZA");
    assert_eq!(&single.header[10..], ["1", "0"]);
    assert_eq!(single.rows[0][1], "13");
}

#[test]
fn region_combines_direct_and_proxied_traffic_without_losing_either() {
    let s = fixture();
    let rows = [
        Row {
            action: 1,
            hint: Some("HK".into()),
            count: 2,
            up: 100,
            down: 2048,
            ..Row::default()
        },
        Row {
            action: 2,
            hint: Some("HK".into()),
            count: 3,
            up: 40,
            down: 1024,
            ..Row::default()
        },
    ];
    let mut panel = Panel::default();
    panel.paint(&s, 2, 2, &rows, "");
    let f = frame(&panel.wire);
    assert_eq!(
        &f.pins[0][5..],
        &["5", "6", "Proxy 2  ·  Direct 3  ·  ↓ 3.0 KB  ↑ 140 B"]
    );
}

#[test]
fn offline_lookup_supersedes_a_name_hint_without_blocking_or_disclosing_the_address() {
    let s = fixture();
    let addr = IpAddr::from([192, 0, 2, 10]);
    let mut rows = inventory(&s);
    rows[0].ip = Some(addr);
    let (tx, rx) = mpsc::channel();
    let mut panel = Panel {
        last_ips: vec![addr],
        busy: Some(rx),
        ..Panel::default()
    };
    panel.paint(&s, 1, 0, &rows, "");
    let waiting = frame(&panel.wire);
    assert_eq!(waiting.header[3], "1");
    assert_eq!(waiting.rows[0][3], "JP");
    assert_eq!(waiting.rows[0][5], "Name hint");
    assert!(
        tx.send((Geo::default(), HashMap::from([(addr, "TW".into())])))
            .is_ok()
    );
    panel.paint(&s, 1, 0, &rows, "");
    let resolved = frame(&panel.wire);
    assert_eq!(resolved.rows[0][3], "TW");
    assert_eq!(resolved.rows[0][5], "GeoIP");
    assert_eq!(resolved.pins[0][1], "TW");
    assert!(!panel.wire.contains("192.0.2.10"));
    assert!(panel.busy.is_none());
}

#[test]
fn disconnected_or_hidden_map_never_resurrects_a_frozen_observation() {
    let mut s = fixture();
    s.atlas.frozen = Some((
        2,
        vec![Row {
            name: "stale.test".into(),
            action: 1,
            count: 1,
            ..Row::default()
        }],
    ));
    s.act(76600, 4, "").unwrap();
    let stopped = frame(&s.atlas.wire);
    assert_eq!(&stopped.header[1..3], ["2", "0"]);
    assert!(stopped.rows.is_empty() && stopped.pins.is_empty());
    s.act(76601, 0, "").unwrap();
    assert!(s.atlas.frozen.is_none());
}

#[test]
fn imported_labels_cannot_forge_rows_and_leaving_discards_pending_work() {
    let mut s = fixture();
    s.profile.nodes[0].name = concat!("vless://", "do-not-show@node.test").into();
    s.profile.nodes[1].name = "do-not-show@example.test".into();
    s.profile.nodes[2].name = "Private\tentry\r\nP\tUS\u{202e}tag".into();
    s.act(76600, 1, "").unwrap();
    assert_eq!(frame(&s.atlas.wire).rows.len(), 3);
    assert!(!s.atlas.wire.contains("do-not-show"));
    assert!(!s.atlas.wire.contains('\u{202e}'));
    let (tx, rx) = mpsc::channel();
    s.atlas.busy = Some(rx);
    s.atlas
        .countries
        .insert(IpAddr::from([192, 0, 2, 1]), "HK".into());
    s.act(76601, 0, "").unwrap();
    assert!(tx.send((Geo::default(), HashMap::new())).is_err());
    assert!(s.atlas.inventory.is_none() && s.atlas.countries.is_empty());
    assert!(s.display(76600, 0).is_empty());
    s.act(76600, 1, "").unwrap();
    s.act(96, 6, "").unwrap();
    assert!(s.atlas.wire.is_empty());
}

#[test]
fn per_app_snapshot_keeps_routes_distinct_and_counts_the_visible_subset() {
    let s = fixture();
    let row = |app: &str, node: usize, rule: &str, n: u64| Flow {
        app: app.into(),
        rule: rule.into(),
        host: "shared.example".into(),
        ip: None,
        action: 1,
        node: Some(node),
        count: 1,
        up: n,
        down: 2 * n,
    };
    let rows = observations(
        &s,
        vec![
            row("Desk", 0, "Domain", 1),
            row("Desk", 0, "Domain", 3),
            row("Desk", 1, "AI", 5),
            row("Desk Helper", 0, "Domain", 9),
            row("", 0, "", 6),
        ],
        2,
    );
    assert_eq!(rows.len(), 4);
    let mut panel = Panel::default();
    panel.paint(&s, 2, 2, &rows, "0\t0\t\t\tDesk");
    assert!(panel.wire.contains("A\tDesk\t3\t18\t9\n"));
    assert!(panel.wire.contains("A\t—\t1\t12\t6\n"));
    assert!(panel.wire.contains("S\t3\t0\t18\t9\n"));
    assert_eq!(frame(&panel.wire).rows.len(), 2);
    assert!(!panel.wire.contains("D\tDesk Helper"));
    panel.paint(&s, 2, 2, &rows, "1\t0\tJP\t\tDesk");
    assert_eq!(frame(&panel.wire).rows.len(), 1);
    assert!(panel.wire.contains("S\t3\t0\t8\t4\n"));
    panel.paint(&s, 2, 2, &rows, "0\t0\t\tai\tDesk");
    assert_eq!(frame(&panel.wire).rows[0][7], "HK-2");
    panel.paint(&s, 2, 2, &rows, "0\t0\t\thelper");
    assert!(panel.wire.contains("D\tDesk Helper\tDomain"));
    assert_eq!(frame(&panel.wire).header[4], "1");
    panel.paint(&s, 2, 2, &rows, "0\t0\t\t\tstopped");
    assert!(frame(&panel.wire).rows.is_empty());
    assert!(panel.wire.contains("S\t3\t0\t0\t0\n"));
}

#[test]
fn app_pages_discard_paths_and_keep_same_host_rules_separate() {
    let s = fixture();
    let make = |app: String, rule: &str| Flow {
        app,
        rule: rule.into(),
        host: "shared.example".into(),
        ip: None,
        action: 2,
        node: None,
        count: 1,
        up: 1,
        down: 2,
    };
    let mut input: Vec<_> = (0..9)
        .map(|i| make(format!("C:\\private\\Program{i}"), "Rule"))
        .collect();
    input.push(make("/opt/secret/Program0".into(), "Relay\n\t"));
    let rows = observations(&s, input, 2);
    assert_eq!(rows.len(), 10);
    let mut panel = Panel::default();
    panel.paint(&s, 2, 2, &rows, "0\t0\t\t\tProgram0\t99");
    assert_eq!(frame(&panel.wire).rows.len(), 2);
    assert!(panel.wire.contains("S\t9\t8\t4\t2\n"));
    assert_eq!(
        panel.wire.lines().filter(|l| l.starts_with("A\t")).count(),
        1
    );
    assert!(panel.wire.contains("D\tProgram0\tRelay\n"));
    assert!(!panel.wire.contains("private") && !panel.wire.contains("secret"));
}
