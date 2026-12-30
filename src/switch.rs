//! User-initiated changes to the running default route. A candidate is
//! distinct from both the active profile and any automatic failover target.
use super::{Done, Launch, Session, StartReason, desktop_tun, runtime, service_status};
use mimo_engine::{Inbound, Request, Selection};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy, Debug)]
pub(super) enum Change {
    Node(usize),
    Mode(u64),
}

#[derive(Default)]
pub(super) enum Phase {
    #[default]
    Idle,
    Checking(Arc<AtomicBool>),
    Applying,
}

impl Drop for Phase {
    fn drop(&mut self) {
        if let Self::Checking(cancelled) = self {
            cancelled.store(true, Ordering::Release);
        }
    }
}

impl Change {
    pub(super) fn commit(self, session: &mut Session) -> String {
        session.changed = true;
        match self {
            Self::Node(index) => {
                session.profile.selected = index;
                session.latency = None;
                session
                    .language
                    .pick("已切換節點", "已切换节点", "Node switched")
            }
            Self::Mode(mode) => {
                session.profile.mode = mode;
                session
                    .language
                    .pick("已切換分流模式", "已切换分流模式", "Routing mode changed")
            }
        }
        .to_owned()
    }
}

impl Session {
    pub(super) fn switching(&self) -> bool {
        !matches!(self.switch_phase, Phase::Idle)
    }
    pub(super) fn checking_switch(&self) -> bool {
        matches!(self.switch_phase, Phase::Checking(_))
    }

    pub(super) fn cancel_switch(&mut self) {
        if self.checking_switch() {
            self.switch_phase = Phase::Idle;
            // A queued result and even a successful late response are discarded.
            self.pending = None;
            self.notice(
                self.language.pick(
                    "已取消切換，保留原有連線",
                    "已取消切换，保留原有连接",
                    "Switch cancelled. Current connection kept.",
                ),
                false,
            );
        }
    }

    pub(super) fn live_change(&mut self, change: Change) -> Result<(), String> {
        let current = (self.profile.selected, self.profile.mode);
        let next = match change {
            Change::Node(i) => (i, current.1),
            Change::Mode(m) => (current.0, m),
        };
        if next == current {
            return Ok(());
        }
        // With per-app overrides a Direct base mode can still route a specific
        // executable through the default proxy. That plan must be recompiled.
        if matches!(change, Change::Node(_)) && current.1 == 2 && self.profile.apps.empty() {
            change.commit(self);
            self.notice(
                self.language.pick(
                    "已選擇節點，仍使用直連",
                    "已选择节点，仍使用直连",
                    "Node selected. Direct mode stays on.",
                ),
                false,
            );
            return Ok(());
        }
        self.available = super::installed();
        // Compile without cloning the vault. Restore both fields before any
        // possible return or worker handoff, including an incompatible plan.
        (self.profile.selected, self.profile.mode) = next;
        let launch = self.launch(self.profile.engine, None);
        (self.profile.selected, self.profile.mode) = current;
        let mut launch = launch?;
        let check = matches!(change, Change::Node(_)) || current.1 == 2;
        if self.tun {
            // Only the new TUN owner can test its own outbound. A separate
            // process here could be captured by the *old* default route.
            launch.verify_tun_exit = check;
        }
        if !check || self.tun {
            return self.restart_reason(launch, StartReason::Switch(change));
        }

        let engine = launch.plan.engine;
        let port = runtime::probe_port().map_err(|_| {
            self.language.pick(
                "無法取得節點測試埠。",
                "无法取得节点测试端口。",
                "Could not reserve a test port.",
            )
        })?;
        // Force this particular node. A user's MATCH,DIRECT or pinned group
        // must never count as a successful candidate probe.
        let probe = Request {
            node: self.profile.nodes.get(next.0),
            mode: 0,
            rules: "",
            inbound: Inbound::Mixed(port),
            selection: Selection(Some(engine)),
            available: engine.mask(),
            xray_stats: false,
        }
        .plan()?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let lang = self.language;
        #[cfg(test)]
        let test_site = self.switch_probe.clone();
        let label = lang.pick(
            "正透過候選節點測試 www.gstatic.com，原連線仍可用…",
            "正通过候选节点测试 www.gstatic.com，原连接仍可用…",
            "Testing www.gstatic.com via the candidate. Current connection stays up…",
        );
        self.work(label, move || {
            let failed = lang.pick(
                "新節點未通過 HTTPS 204 測試，已保留原設定。",
                "新节点未通过 HTTPS 204 测试，已保留原设置。",
                "HTTPS 204 check failed. Previous settings kept.",
            );
            if stop.load(Ordering::Acquire) {
                return Err(failed.into());
            }
            let candidate = runtime::start_engine(engine, &launch.path, &probe.config, port)?;
            if stop.load(Ordering::Acquire) {
                return Err(failed.into());
            }
            let builder = service_status::client_builder(port).map_err(|_| failed)?;
            #[cfg(not(test))]
            let site = super::node_health::TARGET;
            #[cfg(test)]
            let (site, builder) = {
                // Tests never use the public endpoint.
                let (url, root) = test_site.ok_or("Missing loopback test site")?;
                (url, builder.add_root_certificate(root))
            };
            // Dropping the probe process also interrupts a stalled TLS request.
            // Never wait on this worker in the UI or the tray owner.
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let aborted = stop.clone();
            std::thread::Builder::new()
                .name("mimo-switch-probe".into())
                .spawn(move || {
                    if aborted.load(Ordering::Acquire) {
                        return;
                    }
                    let result = builder.build().and_then(|c| c.get(site).send());
                    let _ = tx.send(result.is_ok_and(|r| r.status() == 204));
                })
                .map_err(|_| failed)?;
            let ok = loop {
                if stop.load(Ordering::Acquire) {
                    break false;
                }
                match rx.recv_timeout(std::time::Duration::from_millis(40)) {
                    Ok(ok) => break ok,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
                }
            };
            drop(candidate);
            if !ok || stop.load(Ordering::Acquire) {
                return Err(failed.to_owned());
            }
            Ok(Done::Verified(Box::new(launch), change))
        });
        if self.pending.is_some() {
            self.switch_phase = Phase::Checking(cancelled);
        }
        Ok(())
    }
}

// Do not tear down the current adapter if the replacement or recovery binary
// is untrusted. Startup checks them again immediately before execution.
pub(super) fn validate_tun(launch: &Launch) -> Result<(), String> {
    if desktop_tun::requested(&launch.plan.config) {
        desktop_tun::trusted(launch.plan.engine, &launch.path)?;
    }
    Ok(())
}
