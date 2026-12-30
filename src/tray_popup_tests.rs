//! Exercise USER32's final geometry, not just our WM_MEASUREITEM reply.
//! Run on a private non-input desktop. Never change the visible desktop or
//! send input. A timer ends each popup from its own modal loop.
use super::super::{
    Model, State, create_native, detail,
    info::{Info, Traffic},
    paint,
    state::{CANCEL_SWITCH, Groups, Phase, TOGGLE_GROUP},
};
use super::*;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::RECT,
    System::StationsAndDesktops::*,
    UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
};

thread_local! {
    static BOUNDS: std::cell::RefCell<Vec<RECT>> = const { std::cell::RefCell::new(Vec::new()) };
}

unsafe extern "system" fn sample(hwnd: HWND, _: u32, id: usize, _: u32) {
    // SAFETY: timer id is the live HMENU being tracked on this thread.
    unsafe {
        KillTimer(hwnd, id);
        let menu = id as HMENU;
        for i in 0..GetMenuItemCount(menu) {
            let mut rect = RECT::default();
            if GetMenuItemRect(null_mut(), menu, i as u32, &mut rect) != 0 {
                BOUNDS.with_borrow_mut(|v| v.push(rect));
            }
        }
        capture::snapshot(menu);
        EndMenu();
    }
}

fn popup(hwnd: HWND, menu: HMENU, root: bool, delay: u32) {
    // SAFETY: HWND and menu belong to this thread and outlive the timer.
    unsafe {
        let token = SetTimer(hwnd, menu as usize, delay, Some(sample));
        assert_ne!(token, 0);
        TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NOANIMATION,
            20,
            20,
            0,
            hwnd,
            null(),
        );
        KillTimer(hwnd, token);
    }
    capture::verify(menu);
    let rows = BOUNDS.take();
    assert_eq!(rows.len(), unsafe { GetMenuItemCount(menu) } as usize);
    let dpi = POPUP_DPI.get();
    if TEST_DPI.get() != 0 {
        assert_eq!(dpi, TEST_DPI.get());
    }
    if root {
        // The 28 DIP plane and 22 DIP badge must fit even if the
        // measured row height itself regresses.
        assert!(rows[0].bottom - rows[0].top >= (dpi * 28).div_ceil(96) as i32);
    }
    eprintln!(
        "root={root} dpi={dpi} heights={:?}",
        rows.iter().map(|r| r.bottom - r.top).collect::<Vec<_>>()
    );
    for (i, r) in rows.iter().enumerate() {
        let separator = item(menu, i as u32).unwrap().fType & MFT_SEPARATOR != 0;
        let (width, height) = paint::size(root, i, separator, dpi);
        assert_eq!(r.bottom - r.top, height as i32, "row {i}, root={root}");
        assert!(r.right - r.left >= width as i32);
        if i > 0 {
            assert_eq!(r.top, rows[i - 1].bottom);
        }
    }
}

#[test]
#[ignore = "requires Win32 private desktop and normal contrast"]
fn native_header_and_submenu_bounds() {
    let name: Vec<u16> = format!("MimoTrip-popup-test-{}\0", std::process::id())
        .encode_utf16()
        .collect();
    // SAFETY: no switch access requested. Join the only thread using this
    // desktop before closing it, even on test failure.
    let desktop = unsafe {
        CreateDesktopW(
            name.as_ptr(),
            null(),
            null(),
            0,
            DESKTOP_CREATEWINDOW | DESKTOP_CREATEMENU | DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS,
            null(),
        )
    };
    assert!(!desktop.is_null(), "{}", std::io::Error::last_os_error());
    let id = desktop as usize;
    let worker = std::thread::spawn(move || {
        // SAFETY: fresh thread, before creating any windows or menus.
        unsafe {
            assert_ne!(
                SetThreadDesktop(id as HDESK),
                0,
                "{}",
                std::io::Error::last_os_error()
            );
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        assert!(custom_enabled());

        // Use the same owner window, menu and submenu handles as the app.
        // No Explorer icon interaction or external node is needed.
        let mut tray = create_native().expect("native tray");
        let hwnd = tray.icon.window_handle().cast();
        let root = TEST_ROOT.take();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
        assert!(super::super::dispatch::SOURCE.with(|s| s.set(slot.clone()).is_ok()));
        assert!(!root.is_null());
        assert_eq!(unsafe { GetMenuItemCount(root) }, 16);
        // Exercise both palettes without changing the user's theme. Only
        // override the owner's scale choice. Zero probes the real system DPI.
        for dark in [false, true] {
            TEST_DARK.set(Some(dark));
            for scale in [96, 120, 192, 0] {
                TEST_DPI.set(scale);
                for variant in 0..4 {
                    use crate::language::Language;
                    use mimo_engine::Engine;
                    let lang = match variant {
                        3 => Language::En,
                        _ => Language::Hant,
                    };
                    let text = lang.menu();
                    let live = variant != 0;
                    let metered = variant >= 2;
                    let engine = if metered {
                        Engine::Xray
                    } else {
                        Engine::RustLite
                    };
                    let traffic = metered.then(|| {
                        let mut t = Traffic {
                            sampled: Some(Instant::now()),
                            up: 143_553_012,
                            down: 3_612_789_112,
                            ..Default::default()
                        };
                        for i in 0..32 {
                            t.uploads[i] = (i as u64 * 35 % 11 + 1).pow(2) * 912;
                            t.downloads[i] = (i as u64 * 13 % 29 + 1).pow(2) * 14_142;
                        }
                        Box::new(t)
                    });
                    let refresh = dark && scale == 0 && variant == 2;
                    let mut model = Model {
                        info: Info {
                            lang,
                            started: live.then(|| {
                                Instant::now()
                                    .checked_sub(Duration::from_secs(8321))
                                    .unwrap_or_else(Instant::now)
                            }),
                            active: live.then_some(engine),
                            system: metered,
                            nodes: 2,
                            ui_open: true,
                            protocol: "VLESS  ·  TCP  ·  REALITY".into(),
                            subscriptions: 1,
                            remaining: metered.then_some(40_000_000_000),
                            metered: true,
                            traffic,
                            ..Default::default()
                        },
                        state: State {
                            lang,
                            live,
                            system: metered,
                            tun: false,
                            mode: 1,
                            selected: 0,
                            port: 10818,
                            has_node: true,
                            can_probe: true,
                            available: 15,
                            groups: Groups {
                                revision: u64::from(live),
                                enabled: u16::from(live),
                            },
                            ..State::default()
                        },
                        labels: vec![
                            (0, "Hong Kong  ·  Harbour Express 01".into()),
                            (1, "Tokyo  ·  Central 02".into()),
                        ],
                        groups: if live {
                            vec!["AI".into(), "Music".into()]
                        } else {
                            vec![]
                        },
                        rates: metered.then(|| ("58 KB".into(), "6.1 MB".into())),
                        latency: live.then_some(36),
                    };
                    if refresh {
                        let mut pending = Model::capture(&crate::Session::new());
                        pending.info.started = model.info.started;
                        pending.info.system = true;
                        pending.info.traffic = model.info.traffic.take();
                        model.info.traffic = Some(Box::default());
                        slot.lock().unwrap().replace(pending);
                        paint::PAINTED_BYTES.set(None);
                    }
                    // Simulate the native provisional check and a changed
                    // pending state without injecting input or launching a core.
                    if variant == 2 {
                        model.state.phase = Phase::Checking;
                        tray.sync(&model);
                        assert!(!tray.mode.is_enabled() && !tray.engine_menu.is_enabled());
                        assert!(tray.command(tray.engine_options[1].id()).is_none());
                        assert_eq!(tray.command(tray.run.id()), Some((CANCEL_SWITCH, 0)));
                        assert!(tray.command(tray.choices[1].1.id()).is_none());
                        assert!(tray.command(tray.modes[2].id()).is_none());
                        assert!(tray.command(tray.groups[0].1.id()).is_none());
                        model.state.phase = Phase::Switching;
                        tray.sync(&model);
                        assert!(tray.command(tray.run.id()).is_none());
                        model.state.phase = Phase::Idle;
                    }
                    let core_enabled = !model.state.system;
                    tray.publish(model);
                    assert_eq!(tray.engine_menu.is_enabled(), core_enabled);
                    assert_eq!(
                        tray.command(tray.engine_options[1].id()),
                        core_enabled.then_some((29, 1))
                    );
                    assert!(tray.mode.is_enabled());
                    assert!(tray.modes.iter().all(|m| m.is_enabled()));
                    assert!(tray.choices.iter().all(|(_, m)| m.is_enabled()));
                    tray.choices[1].1.set_checked(true);
                    assert_eq!(tray.command(tray.choices[1].1.id()), Some((3, 1)));
                    assert!(!tray.choices[1].1.is_checked());
                    tray.modes[2].set_checked(true);
                    assert_eq!(tray.command(tray.modes[2].id()), Some((13, 2)));
                    assert!(!tray.modes[2].is_checked());
                    assert!(tray.command(tray.choices[0].1.id()).is_none());
                    assert!(tray.choices[0].1.is_checked());
                    assert!(tray.modes[1].is_checked());
                    if live {
                        assert_eq!(tray.mode.items().len(), 7);
                        for (idx, item) in &tray.groups {
                            assert!(item.is_enabled());
                            item.set_checked(*idx != 0);
                            assert_eq!(tray.command(item.id()), Some((TOGGLE_GROUP, *idx as u64)));
                            assert_eq!(item.is_checked(), *idx == 0);
                        }
                    } else {
                        assert!(tray.groups.is_empty());
                        assert_eq!(tray.mode.items().len(), 3);
                    }
                    let title = detail(text.open, if live { text.running } else { text.stopped });
                    popup(hwnd, root, true, if refresh { 1600 } else { 80 });
                    if refresh {
                        // The actual modal USER32 loop must repaint from the
                        // queued sample without consuming the command update.
                        assert_eq!(paint::PAINTED_BYTES.get(), Some(143_553_012));
                        assert!(slot.lock().unwrap().take().is_some());
                    }
                    assert_eq!(label(root, 0), title);
                    if metered {
                        continue;
                    }
                    // Track nodes, modes and engines directly, without input.
                    for index in 5..=7 {
                        let sub = unsafe { GetSubMenu(root, index) };
                        assert!(!sub.is_null());
                        popup(hwnd, sub, false, 80);
                    }
                }
            }
        }
    })
    .join();
    assert_ne!(unsafe { CloseDesktop(desktop) }, 0);
    worker.unwrap();
}
