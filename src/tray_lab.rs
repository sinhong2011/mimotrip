//! Opt-in harness, excluded from the release. The observer only injects
//! predefined local tray commands via inherited pipes into an isolated home.
use super::{Session, View, Worker};
use std::{
    cell::Cell,
    io::{self, Read, Write},
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

pub(super) fn start() -> Receiver<u8> {
    let (tx, rx) = mpsc::sync_channel(32);
    thread::spawn(move || {
        for b in io::stdin().lock().bytes().map_while(Result::ok) {
            if tx.send(b).is_err() {
                return;
            }
        }
        let _ = tx.send(b'Q');
    });
    rx
}
// Keep control-pipe waits separate from the actual presentation handoff.
// This file is compiled exclusively into the observer host.
fn measure_swap(ui: &Worker) {
    thread_local! {
        static ENABLED: bool = std::env::var_os("MIMO_SWAP_TIMING").is_some();
        static SWAP: Cell<Option<Instant>> = const { Cell::new(None) };
    }
    if !ENABLED.with(|enabled| *enabled) {
        return;
    }
    if ui.closing {
        SWAP.set(Some(Instant::now()));
    } else if ui.status & 256 != 0
        && (!ui.window || ui.status & 3 == 3)
        && let Some(start) = SWAP.take()
    {
        let mode = if ui.window { "window" } else { "menu" };
        eprintln!(
            "PRESENT {mode} {:.3}",
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
}

pub(super) fn poll(rx: &Receiver<u8>, view: &mut View, s: &Session, ui: &Worker) {
    measure_swap(ui);
    for byte in rx.try_iter() {
        let code = match byte {
            b'1'..=b'4' => 29 * 1024 + (byte - b'0') as u64,
            b'D' => 13 * 1024 + 2,
            b'R' => 4 * 1024,
            b'H' => 51 * 1024,
            b'S' => 50 * 1024,
            b'Q' => 52 * 1024,
            b'?' => {
                let info = ui.status;
                let mut values = vec![
                    info & 1,
                    (info >> 1) & 1,
                    (info >> 2) & 1,
                    (info >> 3) & 1,
                    (info >> 16) & 65535,
                    (info >> 32) & 65535,
                ];
                values.extend(
                    [0, 2, 3, 4, 12, 14, 19, 29, 34]
                        .map(|k| if k == 19 { (info >> 8) & 1 } else { s.value(k) }),
                );
                println!(
                    "TRAY {}",
                    values
                        .iter()
                        .map(u64::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                );
                io::stdout().flush().unwrap();
                continue;
            }
            _ => continue,
        };
        view.queue.push_back(code);
    }
}
