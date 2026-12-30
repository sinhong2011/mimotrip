//! Verify the release Blood renderer using the native supervisor's live
//! snapshot protocol. Never use the interactive instance, tray or vault.
use super::*;
use mimo_engine::bench;
use std::path::Path;

fn render(s: &Session, ui: &Path, file: &Path, page: u64) {
    assert!(!file.exists());
    let mut child = Command::new(ui)
        .args([FLAG, "--headless-render"])
        .arg(file)
        .args(["--frames", "2"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdout.take().unwrap();
    let mut output = child.stdin.take().unwrap();
    let mut saw_snapshot = false;
    let mut saw_status = false;
    while let Ok(r) = Request::read(&mut input) {
        let reply = match r.kind {
            SNAPSHOT => {
                saw_snapshot = true;
                snapshot(s)
            }
            NUMBER => {
                saw_status |= r.key == 71002;
                let value = if r.key == 18 { page } else { s.value(r.key) };
                value.to_le_bytes().to_vec()
            }
            DISPLAY => s.display(r.key, r.idx as usize).into_bytes(),
            ACTION => Vec::new(),
            _ => unreachable!(),
        };
        output
            .write_all(&(reply.len() as u32).to_le_bytes())
            .unwrap();
        output.write_all(&reply).unwrap();
    }
    assert!(child.wait().unwrap().success());
    assert!(saw_snapshot && saw_status && file.metadata().unwrap().len() > 1000);
}

#[test]
#[ignore = "run the test executable with an encrypted session on stdin, MIMOTRIP_TEST_UI and an empty MIMOTRIP_TEST_OUTPUT"]
fn render_local_traffic() {
    let ui = std::path::PathBuf::from(env::var_os("MIMOTRIP_TEST_UI").unwrap());
    let dir = std::path::PathBuf::from(env::var_os("MIMOTRIP_TEST_OUTPUT").unwrap());
    assert!(ui.is_absolute() && dir.is_absolute());
    let mut s = Session::new();
    s.profile = session_pipe::receive().unwrap();
    let selection = s.profile.engine;
    let engine = selection.0.unwrap();
    let rules = s.profile.effective_rules().unwrap();
    let mut rows = rules.lines().rev();
    assert_eq!(rows.next(), Some("MATCH,DIRECT"));
    let mut count = 0;
    for row in rows {
        assert!(row.starts_with("DOMAIN-SUFFIX,") && row.ends_with(",PROXY"));
        let domain = row.split(',').nth(1).unwrap();
        for host in [domain.to_owned(), format!("probe.{domain}")] {
            let result = crate::route_explain::explain(
                &s.profile,
                Some(engine),
                &host,
                crate::language::Language::En,
            );
            assert_eq!(result[0], "Proxy");
        }
        count += 1;
    }
    assert_eq!(
        crate::route_explain::explain(
            &s.profile,
            Some(engine),
            "outside.invalid",
            crate::language::Language::En,
        )[0],
        "Direct"
    );
    println!(
        "{} nodes, {count} suffixes, fallback direct, mode {}, {engine:?}",
        s.profile.nodes.len(),
        s.profile.mode
    );
    assert_eq!(s.desktop_plan(selection, None).unwrap().engine, engine);
    // Only the renderer sees the profile. No external traffic is possible
    // through this isolated bench plan, even from another local process.
    let (port, plan) = bench::prepare(engine).unwrap();
    s.profile.port = port;
    s.filter("");
    let launch = s.make_launch(selection, plan).unwrap();
    s.complete(launch.start(crate::StartReason::Normal));
    assert!(s.core.is_some() && s.system.is_none() && !s.tun);
    let wait = |s: &mut Session, minimum: u64| {
        let start = Instant::now();
        loop {
            s.poll();
            if s.traffic.status() == 1 && s.traffic.down >= minimum {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(6));
            thread::sleep(Duration::from_millis(75));
        }
    };
    wait(&mut s, 0);
    assert_eq!(s.traffic.down, 0);
    render(&s, &ui, &dir.join("idle.png"), 0);
    let bytes = bench::transfer(port).unwrap()["bytes"].as_u64().unwrap();
    wait(&mut s, bytes);
    assert!(s.traffic.up > 0 && s.traffic.down_rate > 0);
    render(&s, &ui, &dir.join("active.png"), 0);
    render(&s, &ui, &dir.join("trends.png"), 7);
    s.act(99, 0, "").unwrap();
}
