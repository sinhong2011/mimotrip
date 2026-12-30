//! Exercise the desktop launch path with metering on and inspection off.
use super::{Done, Engine, Launch, Selection, StartReason};
use mimo_engine::bench;
use std::{
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[test]
#[ignore = "requires MIMOTRIP_XRAY, loopback only"]
fn xray() {
    check(Engine::Xray, "MIMOTRIP_XRAY");
}

#[test]
#[ignore = "requires MIMOTRIP_XRAY_RUST, loopback only"]
fn rust_lite() {
    check(Engine::RustLite, "MIMOTRIP_XRAY_RUST");
}

#[test]
#[ignore = "requires MIMOTRIP_SING_BOX, loopback only"]
fn sing_box() {
    check(Engine::SingBox, "MIMOTRIP_SING_BOX");
}

#[test]
#[ignore = "requires MIMOTRIP_MIHOMO, loopback only"]
fn mihomo() {
    check(Engine::Mihomo, "MIMOTRIP_MIHOMO");
}

fn check(engine: Engine, variable: &str) {
    let path = PathBuf::from(std::env::var_os(variable).expect(variable));
    assert!(path.is_absolute() && path.is_file(), "{variable}");
    // A real mixed inbound with all non-loopback destinations rejected.
    let (port, plan) = bench::prepare(engine).unwrap();
    let launch = Launch {
        #[cfg(windows)]
        pac_script: None,
        verify_tun_exit: false,
        track_connections: false,
        plan,
        path,
        port,
        metered: true,
        observing: false,
        selection: Selection(Some(engine)),
    };
    let Done::Started(core, meter, actual, ..) = launch.start(StartReason::Normal).unwrap() else {
        panic!("expected a running core")
    };
    assert_eq!(actual, engine);
    assert!(core.tracker.is_none(), "inspection must stay off");
    let meter = meter.expect("missing traffic source");
    let deadline = Instant::now() + Duration::from_secs(5);
    let before = loop {
        let s = meter.snapshot();
        if s.status() == 1 {
            assert_eq!((s.up, s.down), (0, 0), "idle {engine:?}");
            break s;
        }
        assert!(Instant::now() < deadline, "no idle reading on {engine:?}");
        thread::sleep(Duration::from_millis(50));
    };
    // The fixture sends a four-byte token over SOCKS5 and verifies 32 MiB
    // in reply. It closes both peers before returning, so a live-row sum fails.
    let bytes = bench::transfer(port).unwrap()["bytes"].as_u64().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let s = meter.snapshot();
        let up = s.up - before.up;
        let down = s.down - before.down;
        if s.status() == 1 && up >= 4 && down >= bytes {
            // Some cores include the SOCKS handshake in their inbound totals.
            assert!(up <= 1028 && down <= bytes + 1024, "↑{up} ↓{down}");
            assert!(s.up_history.iter().any(|&n| n > 0));
            assert!(s.down_history.iter().any(|&n| n > 0));
            println!("{engine:?} ↑{up} ↓{down} bytes");
            thread::sleep(Duration::from_millis(1250));
            let idle = meter.snapshot();
            assert_eq!(idle.status(), 1);
            assert_eq!((idle.up, idle.down), (s.up, s.down));
            assert_eq!((idle.up_rate, idle.down_rate), (0, 0));
            #[cfg(windows)]
            {
                let mut session = crate::Session::new();
                session.active_engine = Some(engine);
                session.core = Some((core, Instant::now()));
                session.meter = Some(meter);
                session.traffic = s;
                crate::tray::assert_chart_snapshot(&session);
                session.traffic = idle;
                crate::tray::assert_chart_snapshot(&session);
            }
            break;
        }
        assert!(
            Instant::now() < deadline,
            "{engine:?} status={} ↑{up} ↓{down} expected ↓{bytes}",
            s.status()
        );
        thread::sleep(Duration::from_millis(50));
    }
}
