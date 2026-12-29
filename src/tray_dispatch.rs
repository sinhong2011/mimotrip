//! TrackPopupMenu runs a modal message loop. Give it its own thread and
//! coalesce updates while open. The supervisor continues servicing the UI,
//! monitoring the core and restoring system settings during that time.
use super::Model;
use crate::tray_windows::pump;
use std::sync::{
    Arc, Mutex,
    mpsc::{self, Receiver},
};
use windows_sys::Win32::{
    System::Threading::GetCurrentThreadId,
    UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP, WM_QUIT},
};

type Update = Arc<Mutex<Option<Model>>>;
type Event = (u64, u64);

pub struct Tray {
    thread: u32,
    changes: Update,
    events: Receiver<Event>,
}
fn wake(id: u32) {
    // SAFETY: only a wakeup, no pointer or private data in the Win32 queue.
    unsafe {
        PostThreadMessageW(id, WM_APP + 0x38, 0, 0);
    }
}
pub fn create() -> Option<Tray> {
    if !pump(0) {
        return None;
    }
    let host = unsafe { GetCurrentThreadId() };
    let changes: Update = Arc::default();
    let slot = changes.clone();
    let (ready, started) = mpsc::sync_channel(1);
    let (send, events) = mpsc::sync_channel(32);
    std::thread::Builder::new()
        .name("mimo-tray".into())
        .spawn(move || {
            let Some(mut native) = super::create_native() else {
                return;
            };
            if ready.send(unsafe { GetCurrentThreadId() }).is_err() {
                return;
            }
            while pump(u32::MAX) {
                // Read clicks against the state that the user actually saw,
                // before publishing a change that arrived while the menu was open.
                while let Some((op, idx)) = native.next() {
                    let expected = match (op, native.last) {
                        (4, Some(state)) => state.live as u64,
                        (16, Some(state)) => state.system as u64,
                        _ => idx,
                    };
                    if send.send((op, expected)).is_err() {
                        return;
                    }
                    wake(host);
                }
                let next = slot.lock().unwrap().take();
                if let Some(model) = next {
                    native.publish(model);
                }
            }
        })
        .ok()?;
    Some(Tray {
        thread: started.recv().ok()?,
        changes,
        events,
    })
}

impl Tray {
    pub fn publish(&mut self, model: Model) {
        if self.changes.lock().unwrap().replace(model).is_none() {
            wake(self.thread);
        }
    }
    pub fn next(&mut self) -> Option<Event> {
        match self.events.try_recv() {
            Ok(event) => Some(event),
            Err(mpsc::TryRecvError::Empty) => None,
            // Avoid a stranded invisible session after a menu thread failure.
            Err(mpsc::TryRecvError::Disconnected) => Some((52, 0)),
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: request shutdown of the thread created by this instance.
        unsafe {
            PostThreadMessageW(self.thread, WM_QUIT, 0, 0);
        }
    }
}
