//! Both VLESS exits terminate the same HTTPS hostname on distinct local
//! listeners. Only these test clients trust the ephemeral certificates.
use super::*;
use crate::{Selection, Session, StartReason, lease, switch::Change};

const HOST: &str = "switch.example.test";

fn exit(exe: &Path) -> LabResult<(Site, subscription::Node)> {
    // Site::launch also creates a pinned rule. Extract only the node so that
    // the desktop's selected default, not a pinned override, decides the exit.
    let mut fixture = Session::new();
    let site = Site::launch(exe, HOST, &mut fixture)?;
    Ok((site, fixture.profile.nodes.remove(0)))
}

fn incoming(site: &Site, path: &str) -> LabResult<TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut peer = loop {
        match site.http.accept() {
            Ok((s, _)) => break s,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(format!("no {path} request at expected exit: {e}").into()),
        }
    };
    peer.set_nonblocking(false)?;
    peer.set_read_timeout(Some(TIMEOUT))?;
    peer.set_write_timeout(Some(TIMEOUT))?;
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") && header.len() < 4096 {
        let mut b = [0];
        peer.read_exact(&mut b)?;
        header.push(b[0]);
    }
    let head = std::str::from_utf8(&header)?.to_ascii_lowercase();
    assert!(head.starts_with(&format!("get {path} http/1.1\r\n")));
    assert!(head.contains(&format!("\r\nhost: {HOST}\r\n")));
    Ok(peer)
}

fn payload(site: &Site, port: u16) -> LabResult<()> {
    let client = service_status::client_builder(port)?
        .add_root_certificate(site.root.clone())
        .build()?;
    thread::scope(|scope| -> LabResult<()> {
        let sent = scope.spawn(|| client.get(format!("https://{HOST}/payload")).send());
        let mut peer = incoming(site, "/payload")?;
        peer.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nlive")?;
        drop(peer);
        let response = sent.join().unwrap()?;
        assert_eq!(response.status(), 200);
        assert_eq!(response.text()?, "live");
        Ok(())
    })
}

fn settle(s: &mut Session) {
    let limit = Instant::now() + Duration::from_secs(25);
    while s.pending.is_some() {
        assert!(Instant::now() < limit, "switch timed out: {}", s.status);
        thread::sleep(Duration::from_millis(10));
        s.poll();
    }
}

fn check(s: &Session, helper: u32, port: u16, selected: u64, mode: u64) {
    assert_eq!(s.system.as_ref().map(lease::Lease::id), Some(helper));
    assert_eq!((s.value(1), s.value(12)), (selected, mode));
    assert_eq!((s.value(2), s.value(3), s.value(14)), (port.into(), 1, 1));
}

#[test]
#[ignore = "requires all four trusted desktop cores and local Xray TLS fixtures"]
fn live_node_and_mode_switch_with_lease() -> LabResult<()> {
    for key in [
        "MIMOTRIP_XRAY",
        "MIMOTRIP_SING_BOX",
        "MIMOTRIP_MIHOMO",
        "MIMOTRIP_XRAY_RUST",
    ] {
        assert!(std::env::var_os(key).is_some(), "missing test core: {key}");
    }
    let xray = runtime::find_core().ok_or("missing Xray")?;
    let (a, node_a) = exit(&xray)?;
    let (b, node_b) = exit(&xray)?;
    for engine in mimo_engine::ALL {
        let mut s = Session::new();
        let port = vacant_port()?;
        s.profile.nodes = vec![node_a.clone(), node_b.clone()];
        s.profile.port = port;
        s.profile.engine = Selection(Some(engine));
        s.switch_probe = Some((format!("https://{HOST}/probe"), b.root.clone()));
        s.act(4, 0, "")?;
        settle(&mut s);
        assert!(!s.error, "{engine:?}: {}", s.status);
        let original = s.core.as_ref().unwrap().0.id();
        // No proxy settings are read or written. The fake helper only reacts
        // to RESTORE or a pipe close, just like the actual lease protocol.
        s.system = Some(lease::test_lease());
        let helper = s.system.as_ref().unwrap().id();
        check(&s, helper, port, 0, 0);
        assert!(s.act(3, 2, "").is_err());
        assert!(s.pending.is_none() && !s.changed);
        assert_eq!(s.core.as_ref().unwrap().0.id(), original);
        check(&s, helper, port, 0, 0);
        payload(&a, port)?;

        // A still serves requests while B is awaiting its verification. Even
        // a valid late response cannot commit a cancelled candidate.
        s.act(3, 1, "")?;
        let mut cancelled = incoming(&b, "/probe")?;
        check(&s, helper, port, 0, 0);
        payload(&a, port)?;
        s.act(76900, 0, "")?;
        let ok = b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n";
        let _ = cancelled.write_all(ok);
        drop(cancelled);
        settle(&mut s);
        check(&s, helper, port, 0, 0);
        assert_eq!(s.core.as_ref().unwrap().0.id(), original);

        s.act(3, 1, "")?;
        incoming(&b, "/probe")?.write_all(
            b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        settle(&mut s);
        assert!(s.error && !s.changed, "{engine:?}: {}", s.status);
        check(&s, helper, port, 0, 0);
        assert_eq!(s.core.as_ref().unwrap().0.id(), original);
        payload(&a, port)?;

        s.act(3, 1, "")?;
        incoming(&b, "/probe")?.write_all(ok)?;
        settle(&mut s);
        assert!(!s.error && s.changed, "{engine:?}: {}", s.status);
        check(&s, helper, port, 1, 0);
        payload(&b, port)?;

        // Simulate the replacement executable disappearing after planning.
        // Unlike a failed preflight, this exercises the actual rollback path.
        let previous = s.core.as_ref().unwrap().0.id();
        let dir = tempfile::tempdir()?;
        let mut broken = s.launch(s.profile.engine, None)?;
        broken.path = dir.path().join("missing");
        s.changed = false;
        s.restart_reason(broken, StartReason::Switch(Change::Mode(2)))?;
        settle(&mut s);
        assert!(s.error && !s.changed, "{engine:?}: {}", s.status);
        assert_ne!(s.core.as_ref().unwrap().0.id(), previous);
        check(&s, helper, port, 1, 0);
        payload(&b, port)?;

        // Both the matching HTTPS destination and a nonmatching direct
        // loopback request must keep working after the live group commit.
        s.act(60, 0, &format!("1,1\n2\nLive\n{HOST}"))?;
        settle(&mut s);
        assert!(!s.error, "{engine:?}: {}", s.status);
        check(&s, helper, port, 1, 1);
        payload(&b, port)?;
        s.act(58, 1, "draft.test")?;
        for enabled in [false, true] {
            s.act(76901, 0, "")?;
            assert_ne!(s.profile.lists[0].enabled, enabled);
            assert!(s.act(76901, 0, "").is_err());
            settle(&mut s);
            assert!(!s.error, "{engine:?}: {}", s.status);
            assert_eq!(s.profile.lists[0].enabled, enabled);
            assert_eq!(s.display(83, 0), "draft.test");
            check(&s, helper, port, 1, 1);
        }
        payload(&b, port)?;
        s.act(60, 1, "1,1\n1\nLocal\nlocal.test")?;
        settle(&mut s);
        assert!(!s.error, "{engine:?}: {}", s.status);
        for (op, index) in [(76904, 1), (76902, 0), (76903, 3), (76903, 1)] {
            s.act(op, index, "")?;
            settle(&mut s);
            assert!(!s.error, "{engine:?}: {}", s.status);
            check(&s, helper, port, 1, 1);
            if op == 76904 {
                assert_eq!(s.profile.lists[0].name, "Local");
            }
            if op == 76903 {
                assert_eq!(s.value(81), index as u64);
            }
        }
        assert_eq!(s.profile.lists.len(), 1);
        assert_eq!(s.profile.lists[0].name, "Live");
        let echo = TcpListener::bind((LOCAL, 0))?;
        exchange(&echo, port, echo.local_addr()?.port(), http)?;

        s.act(13, 2, "")?;
        settle(&mut s);
        assert!(!s.error, "{engine:?}: {}", s.status);
        check(&s, helper, port, 1, 2);
        assert!(s.act(76901, 0, "").is_err());
        assert!(s.pending.is_none());
        let direct_pid = s.core.as_ref().unwrap().0.id();
        s.act(3, 0, "")?;
        check(&s, helper, port, 0, 2);
        s.act(3, 1, "")?;
        assert_eq!(direct_pid, s.core.as_ref().unwrap().0.id());
        exchange(&echo, port, echo.local_addr()?.port(), http)?;
        s.act(13, 0, "")?;
        incoming(&b, "/probe")?.write_all(ok)?;
        settle(&mut s);
        assert!(!s.error, "{engine:?}: {}", s.status);
        check(&s, helper, port, 1, 0);
        assert_eq!(s.active_engine, Some(engine));
        payload(&b, port)?;
        // Replacement and recovery both fail. The lease must receive RESTORE
        // and the client must stop without committing the candidate.
        let mut bad = s.launch(s.profile.engine, None)?;
        let mut fallback = s.launch(s.profile.engine, None)?;
        bad.path = dir.path().join("absent");
        fallback.path = bad.path.clone();
        s.changed = false;
        s.handoff(bad, StartReason::Switch(Change::Mode(2)), Some(fallback));
        settle(&mut s);
        assert!(s.error && !s.changed && s.profile.mode == 0);
        assert!(s.system.is_none() && s.core.is_none());
        TcpListener::bind((LOCAL, port))?;
        println!(
            "{engine:?}: cancelled, 503, A→B, rollback, groups, direct, global, unchanged helper, double failure restored lease"
        );
    }
    Ok(())
}
