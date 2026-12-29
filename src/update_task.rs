//! The tray owns the download. Updating never takes the proxy worker or its profile lock.
use crate::{
    app_update::{self, Release},
    language::Language,
    messages,
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
};

pub(super) const UPDATE: u64 = 74000;
pub(super) const PERCENT: u64 = 74001;
const INTERRUPTED: &str = "更新工作已中斷，請重試。";

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Release),
    Downloading(Release, Arc<AtomicU64>),
    Verified(Release, PathBuf),
    Failed(String),
}

#[derive(Default)]
pub(super) struct Update {
    state: State,
    pending: Option<Receiver<Result<State, String>>>,
}

impl Update {
    pub fn phase(&self) -> u64 {
        match self.state {
            State::Idle => 0,
            State::Checking => 1,
            State::Current => 2,
            State::Available(_) => 3,
            State::Downloading(..) => 4,
            State::Verified(..) => 5,
            State::Failed(_) => 6,
        }
    }

    pub fn percent(&self) -> u64 {
        match &self.state {
            State::Downloading(r, progress) => {
                // 100% is reserved for a successfully verified file.
                (progress.load(Ordering::Relaxed).saturating_mul(100) / r.size.max(1)).min(99)
            }
            State::Verified(..) => 100,
            _ => 0,
        }
    }

    pub fn label(&self, idx: usize, lang: Language) -> String {
        if idx == 0 {
            return env!("CARGO_PKG_VERSION").into();
        }
        if idx != 1 {
            return String::new();
        }
        match &self.state {
            State::Available(r) | State::Downloading(r, _) | State::Verified(r, _) => {
                format!("v{}  ·  {:.1} MiB", r.version, r.size as f64 / 1048576.0)
            }
            State::Failed(error) => messages::translate(lang, error),
            _ => String::new(),
        }
    }

    fn run(&mut self, state: State, f: impl FnOnce() -> Result<State, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new()
            .name("mimo-update".into())
            .spawn(move || {
                let _ = tx.send(f());
            }) {
            Ok(_) => {
                self.pending = Some(rx);
                self.state = state;
            }
            Err(_) => self.state = State::Failed(INTERRUPTED.into()),
        }
    }

    pub fn act(&mut self, index: usize) {
        if self.pending.is_some() {
            return;
        }
        match (index, &self.state) {
            (0, _) => self.run(State::Checking, || {
                Ok(match app_update::check()? {
                    Some(r) => State::Available(r),
                    None => State::Current,
                })
            }),
            (1, State::Available(r)) => {
                let r = r.clone();
                let bytes = Arc::new(AtomicU64::new(0));
                self.run(State::Downloading(r.clone(), bytes.clone()), move || {
                    let p = app_update::download(&r, |n| bytes.store(n, Ordering::Relaxed))?;
                    Ok(State::Verified(r, p))
                });
            }
            (2, State::Verified(_, path)) => {
                if let Err(e) = app_update::reveal(path) {
                    self.state = State::Failed(e);
                }
            }
            _ => {}
        }
    }

    pub fn poll(&mut self) {
        let Some(rx) = &self.pending else {
            return;
        };
        let next = match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => State::Failed(INTERRUPTED.into()),
            Ok(res) => res.unwrap_or_else(State::Failed),
        };
        self.pending = None;
        self.state = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn update_is_opt_in_and_does_not_block_proxy_actions() {
        let mut session = crate::Session::new();
        assert_eq!(session.value(UPDATE), 0);
        assert_eq!(session.display(UPDATE, 0), env!("CARGO_PKG_VERSION"));
        for index in [1, 2, 23] {
            session.act(UPDATE, index, "").unwrap();
            assert_eq!(session.value(UPDATE), 0);
        }
        let (tx, rx) = mpsc::channel();
        session.update.pending = Some(rx);
        session.update.state = State::Checking;
        session.act(UPDATE, 0, "").unwrap();
        session.update.poll();
        assert_eq!(session.value(UPDATE), 1);
        assert_eq!(session.value(4), 0);
        tx.send(Ok(State::Current)).ok().unwrap();
        session.update.poll();
        assert_eq!(session.value(UPDATE), 2);
        assert_eq!(session.value(PERCENT), 0);
        assert!(session.update.pending.is_none());
    }

    #[test]
    fn disconnected_worker_can_be_retried_without_showing_stale_progress() {
        let (_, rx) = mpsc::channel();
        let mut u = Update {
            pending: Some(rx),
            state: State::Checking,
        };
        u.poll();
        assert_eq!(u.phase(), 6);
        assert!(u.pending.is_none());
        assert_eq!(u.label(1, Language::En), "Update interrupted. Try again.");
        assert_eq!(u.percent(), 0);
    }
}
