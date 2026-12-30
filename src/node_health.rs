//! Explicit desktop URL tests and session-only failover for the default node.
//! Probe cores have a private loopback listener, no TUN, no user routing,
//! no incoming client traffic, and no changes to the running proxy.
use super::{Node, Selection, Session, StartReason, language::Language, runtime};
use mimo_engine::{Inbound, Request};
use reqwest::{Proxy, Url, blocking::Client, redirect::Policy};
use std::{
    io::Read,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

const WORKERS: usize = 2;
const INTERVAL: Duration = Duration::from_secs(30);
const COOLDOWN: Duration = Duration::from_secs(180);
const THRESHOLD: usize = 3;
pub(super) const TARGET: &str = "https://www.gstatic.com/generate_204";
const SPEED_NODES: usize = 6;
const SPEED_LIMIT: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Reading {
    #[default]
    Waiting,
    Success(u64),
    MbpsHundredths(u64),
    Http(u16),
    Timeout,
    Failed,
    Unavailable,
}

impl Reading {
    fn success(self) -> bool {
        matches!(self, Self::Success(_))
    }
    fn order(self) -> u64 {
        match self {
            Self::Success(ms) => ms,
            Self::Waiting => u64::MAX - 1,
            _ => u64::MAX,
        }
    }
}

fn speed_url(input: &str) -> Option<Url> {
    let text = input.trim();
    if text.len() > 1024
        || !text.starts_with("https://")
        || text.contains(['@', '\\'])
        || text.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let host = url.domain()?.trim_end_matches('.');
    (url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.port().is_none()
        && host.contains('.')
        && !host.ends_with(".localhost")
        && !host.ends_with(".local"))
    .then_some(url)
}

fn sample(mut body: impl Read, bytes: u64, start: Instant, stop: &AtomicBool) -> Reading {
    if !(65536..=SPEED_LIMIT).contains(&bytes) {
        return Reading::Failed;
    }
    let mut block = [0; 16384];
    let mut left = bytes as usize;
    while left > 0 {
        if stop.load(Ordering::Acquire) {
            return Reading::Waiting;
        }
        let size = left.min(block.len());
        match body.read(&mut block[..size]) {
            Ok(0) | Err(_) => return Reading::Failed,
            Ok(n) => left -= n,
        }
    }
    let us = start.elapsed().as_micros().max(1) as u64;
    Reading::MbpsHundredths(bytes * 800 / us)
}

fn check_route(port: u16, download: Option<&Url>, stop: &AtomicBool) -> Reading {
    let Ok(proxy) = Proxy::all(format!("http://127.0.0.1:{port}")) else {
        return Reading::Unavailable;
    };
    let Ok(client) = Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(Policy::none())
        .https_only(true)
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(if download.is_some() { 15 } else { 7 }))
        .user_agent("MimoTrip")
        .build()
    else {
        return Reading::Unavailable;
    };
    // Timing excludes core and client startup. A portal redirect is not success.
    let start = Instant::now();
    if let Some(url) = download {
        let response = client
            .get(url.clone())
            .header("Accept-Encoding", "identity")
            .header("Range", format!("bytes=0-{}", SPEED_LIMIT - 1))
            .send();
        return match response {
            Ok(r) if matches!(r.status().as_u16(), 200 | 206) => {
                let bytes = r.content_length().unwrap_or(0);
                if r.headers()
                    .get("content-encoding")
                    .is_some_and(|v| v != "identity")
                    || r.headers()
                        .get("content-type")
                        .is_some_and(|v| v.as_bytes().starts_with(b"text/html"))
                {
                    Reading::Failed
                } else {
                    sample(r, bytes, start, stop)
                }
            }
            Ok(r) => Reading::Http(r.status().as_u16()),
            Err(e) if e.is_timeout() => Reading::Timeout,
            Err(_) => Reading::Failed,
        };
    }
    match client.get(TARGET).send() {
        Ok(r) if r.status() == 204 => Reading::Success(start.elapsed().as_millis().max(1) as u64),
        Ok(r) => Reading::Http(r.status().as_u16()),
        Err(e) if e.is_timeout() => Reading::Timeout,
        Err(_) => Reading::Failed,
    }
}

fn probe(
    node: &Node,
    selection: Selection,
    available: u8,
    cancelled: &AtomicBool,
    download: Option<&Url>,
) -> Reading {
    let Ok(port) = runtime::probe_port() else {
        return Reading::Unavailable;
    };
    let request = Request {
        node: Some(node),
        mode: 0,
        rules: "",
        inbound: Inbound::Mixed(port),
        selection,
        available,
        xray_stats: false,
    };
    let Ok(plan) = request.plan() else {
        return Reading::Unavailable;
    };
    let Some(path) = runtime::find_engine(plan.engine) else {
        return Reading::Unavailable;
    };
    if cancelled.load(Ordering::Acquire) {
        return Reading::Waiting;
    }
    let Ok(_core) = runtime::start_engine(plan.engine, &path, &plan.config, port) else {
        return Reading::Unavailable;
    };
    if cancelled.load(Ordering::Acquire) {
        return Reading::Waiting;
    }
    check_route(port, download, cancelled)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Purpose {
    All,
    Speed,
    Primary(usize),
    Backups(usize),
}

struct Batch {
    purpose: Purpose,
    results: Receiver<(usize, Reading)>,
    cancelled: Arc<AtomicBool>,
    best: Option<(u64, usize)>,
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release)
    }
}

impl Batch {
    fn spawn(
        purpose: Purpose,
        jobs: Vec<(usize, Node)>,
        check: impl Fn(&Node, &AtomicBool) -> Reading + Send + Sync + 'static,
    ) -> Option<Self> {
        let (tx, results) = mpsc::channel();
        let jobs = Arc::new(jobs);
        let next = Arc::new(AtomicUsize::new(0));
        let cancelled = Arc::new(AtomicBool::new(false));
        let check = Arc::new(check);
        let mut workers = 0;
        let limit = if purpose == Purpose::Speed {
            1
        } else {
            WORKERS
        };
        for _ in 0..limit.min(jobs.len()) {
            let (jobs, next, tx, stop, check) = (
                jobs.clone(),
                next.clone(),
                tx.clone(),
                cancelled.clone(),
                check.clone(),
            );
            let worker = thread::Builder::new()
                .name("mimo-node-204".into())
                .spawn(move || {
                    while !stop.load(Ordering::Acquire) {
                        let Some((i, node)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else {
                            break;
                        };
                        let reading = check(node, &stop);
                        if tx.send((*i, reading)).is_err() {
                            break;
                        }
                    }
                });
            workers += usize::from(worker.is_ok());
        }
        (workers > 0).then_some(Self {
            purpose,
            results,
            cancelled,
            best: None,
        })
    }
}

#[derive(Default)]
pub(super) struct Health {
    revision: u64,
    selection: Selection,
    rows: Vec<Reading>,
    rates: Vec<Reading>,
    rate_done: usize,
    batch: Option<Batch>,
    completed: usize,
    generation: u64,
    next: Option<Instant>,
    failures: usize,
    // Each eligible index completed at least one successful 204 test.
    eligible: Vec<usize>,
    rotation: usize,
}

impl Health {
    fn stop(&mut self) {
        if let Some(job) = &self.batch {
            job.cancelled.store(true, Ordering::Release)
        }
    }
    pub(super) fn disarm(&mut self) {
        self.next = None;
        self.failures = 0;
        if self
            .batch
            .as_ref()
            .is_some_and(|b| b.purpose != Purpose::All)
        {
            self.stop()
        }
    }
    pub(super) fn clear(&mut self) {
        self.disarm();
        self.stop();
        self.rows.clear();
        self.rates.clear();
        self.rate_done = 0;
        self.completed = 0;
        self.eligible.clear();
        self.rotation = 0;
        self.generation = self.generation.wrapping_add(1);
    }
    pub(super) fn label(&self, i: usize, revision: u64, lang: Language) -> String {
        if revision != self.revision {
            return String::new();
        }
        match self.rows.get(i) {
            Some(Reading::Waiting) if self.batch.is_some() => "…".into(),
            Some(Reading::Success(ms)) => format!("{ms} ms"),
            Some(Reading::Http(status)) => format!("HTTP {status}"),
            Some(Reading::Failed) => lang.pick("失敗", "失败", "Failed").into(),
            Some(Reading::Timeout) => lang.pick("逾時", "超时", "Timeout").into(),
            Some(Reading::Unavailable) => lang.pick("不可測", "不可测", "N/A").into(),
            _ => String::new(),
        }
    }
    pub(super) fn rate_label(&self, i: usize, revision: u64, lang: Language) -> String {
        if revision != self.revision {
            return String::new();
        }
        match self.rates.get(i) {
            Some(Reading::MbpsHundredths(rate)) => format!("{:.2} Mbps", *rate as f64 / 100.0),
            Some(Reading::Waiting) | None => String::new(),
            _ => lang.pick("測速失敗", "测速失败", "No speed").into(),
        }
    }
    fn fastest(&self) -> Vec<usize> {
        let mut ids: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.success())
            .map(|(i, _)| i)
            .collect();
        ids.sort_by_key(|&i| self.rows[i].order());
        ids.truncate(SPEED_NODES);
        ids
    }
    pub(super) fn sort(&self, ids: &mut Vec<usize>, order: usize, revision: u64) {
        if revision != self.revision || self.rows.is_empty() {
            return;
        }
        let read = |i: usize| self.rows.get(i).copied().unwrap_or_default();
        if (4..8).contains(&order) {
            ids.retain(|&i| read(i).success() || read(i) == Reading::Waiting);
        }
        if order % 4 == 3 {
            ids.sort_by_key(|&i| read(i).order())
        }
    }
    fn poll(&mut self, now: Instant, selected: usize) -> Option<usize> {
        let batch = self.batch.as_mut()?;
        let cancelled = batch.cancelled.load(Ordering::Acquire);
        loop {
            match batch.results.try_recv() {
                Ok((i, result)) if !cancelled => {
                    // A download is a separate observation. Its result must
                    // never change 204 eligibility or failover decisions.
                    if batch.purpose == Purpose::Speed {
                        if let Some(rate) = self.rates.get_mut(i) {
                            *rate = result;
                            self.rate_done += 1;
                        }
                        continue;
                    }
                    let Some(row) = self.rows.get_mut(i) else {
                        continue;
                    };
                    *row = result;
                    if batch.purpose == Purpose::All {
                        self.completed += 1;
                    }
                    // Include a recovered primary as a future backup too.
                    if result.success()
                        && (batch.purpose == Purpose::All || !self.eligible.contains(&i))
                    {
                        self.eligible.push(i);
                    }
                    if let Reading::Success(ms) = result {
                        batch.best = Some((ms, i).min(batch.best.unwrap_or((ms, i))))
                    }
                }
                Ok(_) => {}
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        let batch = self.batch.take()?;
        self.generation = self.generation.wrapping_add(1);
        if cancelled {
            return None;
        }
        match batch.purpose {
            Purpose::Speed => {}
            Purpose::All => {
                self.eligible.sort_by_key(|&i| (self.rows[i].order(), i));
            }
            Purpose::Primary(primary) if primary == selected && self.next.is_some() => {
                let current = self.rows[primary];
                // A missing executable or a failed local bind isn't evidence
                // that a remote node died.
                if current.success() || matches!(current, Reading::Unavailable | Reading::Waiting) {
                    self.failures = 0;
                } else {
                    self.failures += 1;
                }
                self.next = Some(if self.failures >= THRESHOLD {
                    now
                } else {
                    now + INTERVAL
                });
            }
            Purpose::Backups(primary) if primary == selected && self.next.is_some() => {
                if let Some((_, i)) = batch.best {
                    self.failures = 0;
                    self.next = Some(now + COOLDOWN);
                    return Some(i);
                }
                // A shared outage should not cause a restart loop.
                self.failures = 0;
                self.next = Some(now + INTERVAL);
            }
            _ => self.disarm(),
        }
        None
    }
}

impl Session {
    fn allowed_monitor(&self) -> bool {
        self.core.is_some()
            && self.active_engine.is_some()
            && self.system.is_none()
            && !self.tun
            && self.profile.mode != 2
            && self.profile.nodes.len() > 1
    }
    fn other_node(&self, i: usize) -> bool {
        let nodes = &self.profile.nodes;
        nodes
            .get(i)
            .zip(nodes.get(self.profile.selected))
            .is_some_and(|(a, b)| a.outbound != b.outbound)
    }
    fn can_arm(&self) -> bool {
        self.allowed_monitor()
            && self.pending.is_none()
            && self.health.batch.is_none()
            && self.revision == self.health.revision
            && self.health.eligible.iter().any(|&i| self.other_node(i))
    }
    pub(super) fn health_value(&self, key: u64) -> u64 {
        let h = &self.health;
        match key {
            76000 => h.generation,
            76001 => h.completed as u64,
            76002 => h.rows.len() as u64,
            76003 => h.batch.as_ref().map_or(0, |b| {
                if b.cancelled.load(Ordering::Acquire) {
                    2
                } else if b.purpose == Purpose::All {
                    1
                } else if b.purpose == Purpose::Speed {
                    4
                } else {
                    3
                }
            }),
            76004 => h.next.is_some() as u64,
            76005 => h.failures as u64,
            76006 => h.rows.iter().filter(|r| r.success()).count() as u64,
            76007 => self.can_arm() as u64,
            76008 => h.rate_done as u64,
            _ => 0,
        }
    }
    pub(super) fn sync_health(&mut self) {
        if !self.health.rows.is_empty()
            && (self.health.revision != self.revision
                || self.health.selection != self.profile.engine)
        {
            self.health.clear()
        }
        if self.health.next.is_some() && self.pending.is_none() && !self.allowed_monitor() {
            self.health.disarm()
        }
        if self.tun {
            self.health.stop()
        }
    }
    pub(super) fn health_action(
        &mut self,
        op: u64,
        revision: u64,
        input: &str,
    ) -> Result<(), String> {
        self.sync_health();
        let lang = self.language;
        match op {
            76001 => {
                self.health.stop();
                self.health.disarm();
                return Ok(());
            }
            76003 => {
                self.health.disarm();
                return Ok(());
            }
            _ => {}
        }
        if self.pending.is_some()
            || self.health.batch.is_some()
            || self.revision != revision
            || self.health.next.is_some()
        {
            return Err(lang
                .pick(
                    "狀態已變更，請稍後再試",
                    "状态已变更，请稍后再试",
                    "State changed. Try again shortly.",
                )
                .into());
        }
        match op {
            76000 => {
                let n = self.profile.nodes.len();
                if self.tun || !(1..=512).contains(&n) {
                    return Err(lang
                        .pick(
                            "請先關閉 TUN 並匯入節點",
                            "请先关闭 TUN 并导入节点",
                            "Turn off TUN and import nodes first.",
                        )
                        .into());
                }
                let available = super::installed();
                if available == 0 {
                    return Err(lang
                        .pick("請先安裝核心", "请先安装核心", "Install a core first.")
                        .into());
                }
                let selection = self.profile.engine;
                let jobs = self.profile.nodes.iter().cloned().enumerate().collect();
                let batch = Batch::spawn(Purpose::All, jobs, move |node, cancel| {
                    probe(node, selection, available, cancel, None)
                })
                .ok_or(lang.pick(
                    "無法啟動背景測試",
                    "无法启动后台测试",
                    "Could not start test workers.",
                ))?;
                self.health.clear();
                self.health.revision = self.revision;
                self.health.selection = selection;
                self.health.rows = vec![Reading::Waiting; n];
                self.health.batch = Some(batch);
            }
            76002 if self.can_arm() => {
                self.health.failures = 0;
                self.health.next = Some(Instant::now() + INTERVAL);
            }
            76004 if !self.tun && !self.health.rows.is_empty() => {
                let url = speed_url(input).ok_or(lang.pick(
                    "請輸入 HTTPS 網域網址，勿加入帳密、參數或非標準埠",
                    "请输入 HTTPS 域名网址，勿加入账号密码、参数或非标准端口",
                    "Use an HTTPS domain URL without credentials, query, fragment or custom port.",
                ))?;
                let jobs = self
                    .health
                    .fastest()
                    .into_iter()
                    .map(|i| (i, self.profile.nodes[i].clone()))
                    .collect();
                let selection = self.profile.engine;
                let available = super::installed();
                let batch = Batch::spawn(Purpose::Speed, jobs, move |node, cancel| {
                    probe(node, selection, available, cancel, Some(&url))
                })
                .ok_or(lang.pick(
                    "暫無可測節點",
                    "暂无可测节点",
                    "No eligible nodes.",
                ))?;
                self.health.rates = vec![Reading::Waiting; self.profile.nodes.len()];
                self.health.rate_done = 0;
                self.health.batch = Some(batch);
                self.notice("", false);
                return Ok(());
            }
            _ => {
                return Err(lang
                    .pick(
                        "需要正在運作的本機代理和通過測試的備用節點",
                        "需要正在运行的本地代理和通过测试的备用节点",
                        "Start a local proxy and test a backup node first.",
                    )
                    .into());
            }
        }
        self.notice("", false);
        Ok(())
    }
    pub(super) fn poll_health(&mut self) {
        self.sync_health();
        let now = Instant::now();
        if self.pending.is_some() && self.health.next.is_some() {
            return;
        }
        if let Some(i) = self.health.poll(now, self.profile.selected) {
            if let Err(e) = self.switch_default(i) {
                self.notice(&e, true);
            }
            return;
        }
        if self.health.batch.is_some()
            || self.health.next.is_none_or(|t| now < t)
            || !self.allowed_monitor()
        {
            return;
        }
        let Some(active) = self.active_engine else {
            return;
        };
        let selected = self.profile.selected;
        let (purpose, ids) = if self.health.failures >= THRESHOLD {
            let mut others = self
                .health
                .eligible
                .iter()
                .copied()
                .filter(|&i| self.other_node(i))
                .collect::<Vec<_>>();
            if others.is_empty() {
                self.health.disarm();
                return;
            }
            let n = others.len();
            others.rotate_left(self.health.rotation % n);
            self.health.rotation = (self.health.rotation + WORKERS) % n;
            others.truncate(WORKERS);
            (Purpose::Backups(selected), others)
        } else {
            (Purpose::Primary(selected), vec![selected])
        };
        let jobs = ids
            .into_iter()
            .map(|i| (i, self.profile.nodes[i].clone()))
            .collect();
        self.health.batch = Batch::spawn(purpose, jobs, move |node, stop| {
            probe(node, Selection(Some(active)), active.mask(), stop, None)
        });
        if self.health.batch.is_none() {
            self.health.disarm()
        }
    }
    fn switch_default(&mut self, i: usize) -> Result<(), String> {
        if self.pending.is_some() || !self.allowed_monitor() || !self.other_node(i) {
            return Ok(());
        }
        let Some(active) = self.active_engine else {
            return Ok(());
        };
        // Build the normal plan, including all explicit group overrides. Do
        // not commit the new selection to the profile until startup succeeds.
        let old = std::mem::replace(&mut self.profile.selected, i);
        let launch = self.launch(Selection(Some(active)), None);
        self.profile.selected = old;
        let mut launch = launch?;
        launch.selection = self.profile.engine;
        self.restart_reason(launch, StartReason::Failover(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};

    fn inject(health: &mut Health, purpose: Purpose, items: &[(usize, Reading)]) {
        let (tx, results) = mpsc::channel();
        for item in items {
            tx.send(*item).unwrap()
        }
        health.batch = Some(Batch {
            purpose,
            results,
            cancelled: Arc::new(AtomicBool::new(false)),
            best: None,
        });
    }

    #[test]
    fn speed_sample_budget_and_eligibility_are_independent_of_latency() {
        assert!(speed_url("https://static.example.org/test.bin").is_some());
        for url in [
            "http://example.org/",
            concat!("https://example.org/", "?token=x"),
            concat!("https://", "user:secret@example.org/"),
            "https://example.org/#fragment",
            "https://127.0.0.1/file",
            "https://localhost/file",
            "https://example.org:8080/file",
        ] {
            assert!(speed_url(url).is_none());
        }
        let stop = AtomicBool::new(false);
        let start = Instant::now();
        let mut data = std::io::repeat(0).take(SPEED_LIMIT + 3);
        assert_eq!(
            sample(&mut data, SPEED_LIMIT + 1, start, &stop),
            Reading::Failed
        );
        assert!(matches!(
            sample(&mut data, SPEED_LIMIT, start, &stop),
            Reading::MbpsHundredths(_)
        ));
        assert_eq!(data.limit(), 3);
        assert_eq!(
            sample(&mut data, SPEED_LIMIT, start, &stop),
            Reading::Failed
        );
        stop.store(true, Ordering::Release);
        assert_eq!(
            sample(std::io::repeat(0), SPEED_LIMIT, start, &stop),
            Reading::Waiting
        );
        let mut h = Health {
            rows: (0..8).map(|i| Reading::Success(8 - i)).collect(),
            rates: vec![Reading::Waiting; 8],
            ..Health::default()
        };
        assert_eq!(h.fastest(), [7, 6, 5, 4, 3, 2]);
        let old = h.rows.clone();
        inject(
            &mut h,
            Purpose::Speed,
            &[(7, Reading::MbpsHundredths(1250)), (6, Reading::Failed)],
        );
        assert_eq!(h.poll(Instant::now(), 0), None);
        assert_eq!(h.rate_done, 2);
        assert_eq!(h.rows, old);
        assert!(h.next.is_none() && h.eligible.is_empty());
    }

    #[test]
    fn ranking_preserves_ids_and_stale_results_are_ignored() {
        let mut h = Health {
            revision: 4,
            rows: vec![Reading::Waiting; 6],
            ..Health::default()
        };
        inject(
            &mut h,
            Purpose::All,
            &[
                (5, Reading::Success(22)),
                (2, Reading::Timeout),
                (3, Reading::Http(403)),
                (4, Reading::Success(22)),
                (0, Reading::Success(71)),
                (1, Reading::Unavailable),
            ],
        );
        assert_eq!(h.poll(Instant::now(), 0), None);
        assert_eq!(h.eligible, [4, 5, 0]);
        assert_eq!(h.completed, 6);
        let mut ids = (0..6).collect();
        h.sort(&mut ids, 7, 5);
        assert_eq!(ids, [0, 1, 2, 3, 4, 5]);
        h.sort(&mut ids, 3, 4);
        assert_eq!(ids, [4, 5, 0, 1, 2, 3]);
        h.sort(&mut ids, 7, 4);
        assert_eq!(ids, [4, 5, 0]);
        let mut s = Session::new();
        s.health = h;
        s.revision = 5;
        s.sync_health();
        assert_eq!(s.health_value(76002), 0);
        assert!(s.health_action(76000, 4, "").is_err());
        assert!(s.health_action(76002, 5, "").is_err());
        assert!(s.health.next.is_none());
    }

    #[test]
    fn threshold_requires_remote_failures_and_a_live_backup_then_cools_down() {
        let now = Instant::now();
        let mut h = Health {
            rows: vec![Reading::Waiting; 3],
            next: Some(now),
            ..Health::default()
        };
        for (result, count) in [
            (Reading::Timeout, 1),
            (Reading::Failed, 2),
            (Reading::Unavailable, 0),
            (Reading::Http(401), 1),
            (Reading::Success(55), 0),
            (Reading::Timeout, 1),
            (Reading::Timeout, 2),
            (Reading::Timeout, 3),
        ] {
            inject(&mut h, Purpose::Primary(0), &[(0, result)]);
            assert_eq!(h.poll(now, 0), None);
            assert_eq!(h.failures, count);
            assert_eq!(h.next, Some(if count == 3 { now } else { now + INTERVAL }));
        }
        inject(
            &mut h,
            Purpose::Backups(0),
            &[(2, Reading::Failed), (1, Reading::Timeout)],
        );
        assert_eq!(h.poll(now, 0), None);
        assert_eq!(h.failures, 0);
        assert_eq!(h.next, Some(now + INTERVAL));
        inject(
            &mut h,
            Purpose::Backups(0),
            &[(1, Reading::Success(49)), (2, Reading::Success(32))],
        );
        assert_eq!(h.poll(now, 0), Some(2));
        assert_eq!(h.next, Some(now + COOLDOWN));
        inject(&mut h, Purpose::Backups(2), &[(0, Reading::Success(1))]);
        h.disarm();
        assert_eq!(h.poll(now, 2), None);
        assert!(h.next.is_none());
    }

    #[test]
    fn workers_bound_concurrency_and_cancel_without_consuming_remaining_jobs() {
        let node = mimo_engine::import(concat!("vless://", "sample@one.test:443"))
            .unwrap()
            .remove(0);
        let started = Arc::new(AtomicUsize::new(0));
        let gate = started.clone();
        let batch = Batch::spawn(
            Purpose::All,
            (0..512).map(|i| (i, node.clone())).collect(),
            move |_, stop| {
                gate.fetch_add(1, Ordering::Relaxed);
                while !stop.load(Ordering::Acquire) {
                    thread::sleep(Duration::from_millis(1));
                }
                Reading::Waiting
            },
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while started.load(Ordering::Relaxed) < WORKERS {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        batch.cancelled.store(true, Ordering::Release);
        assert_eq!(batch.results.iter().count(), WORKERS);
        assert_eq!(started.load(Ordering::Relaxed), 2);
    }

    #[test]
    #[ignore = "set MIMOTRIP_XRAY_RUST to a trusted Rust Lite executable"]
    fn loopback_probe_failure_verified_switch_and_startup_rollback() {
        fn wait(s: &mut Session) {
            let deadline = Instant::now() + Duration::from_secs(22);
            while s.pending.is_some() || s.health.batch.is_some() {
                assert!(Instant::now() < deadline, "{}", s.status);
                thread::sleep(Duration::from_millis(10));
                s.poll();
            }
        }
        assert!(std::env::var_os("MIMOTRIP_XRAY_RUST").is_some());
        let upstream = [0, 1].map(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
        let nodes = upstream
            .iter()
            .enumerate()
            .map(|(i, listener)| {
                let scheme = "vless";
                let id = format!("00000000-0000-4000-a000-00000000000{}", i + 1);
                let addr = listener.local_addr().unwrap();
                format!("{scheme}://{id}@{addr}?encryption=none&type=tcp&security=none#server-{i}")
            })
            .collect::<Vec<_>>()
            .join("\n");
        // Closed loopback upstreams prevent any external connections.
        drop(upstream);
        let mut s = Session::new();
        s.profile.nodes = mimo_engine::import(&nodes).unwrap();
        s.profile.engine = Selection(Some(mimo_engine::Engine::RustLite));
        s.profile.port = runtime::probe_port().unwrap();
        s.act(4, 0, "").unwrap();
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        let id = s.core.as_ref().unwrap().0.id();
        let revision = s.revision as usize;
        s.act(76000, revision, "").unwrap();
        assert!(s.act(76000, revision, "").is_err());
        wait(&mut s);
        assert_eq!(s.health.completed, 2);
        assert!(
            s.health
                .rows
                .iter()
                .all(|r| matches!(*r, Reading::Failed | Reading::Timeout)),
            "Unexpected loopback probe results: {:?}",
            s.health.rows
        );
        assert_eq!(s.core.as_ref().unwrap().0.id(), id);
        assert!(s.act(76002, revision, "").is_err());
        // Use synthetic positive readings to exercise a real core restart.
        s.health.eligible.push(1);
        s.health.rows[1] = Reading::Success(21);
        s.act(76002, revision, "").unwrap();
        inject(
            &mut s.health,
            Purpose::Backups(0),
            &[(1, Reading::Success(32))],
        );
        s.poll();
        assert!(s.pending.is_some());
        assert_eq!(s.profile.selected, 0);
        wait(&mut s);
        assert!(!s.error, "{}", s.status);
        assert_eq!(s.profile.selected, 1);
        assert_ne!(s.core.as_ref().unwrap().0.id(), id);
        assert!(s.health.next.is_some());
        let mut launch = s.launch(s.profile.engine, None).unwrap();
        launch.path = std::path::PathBuf::from("missing-health-core-test.exe");
        s.restart_reason(launch, StartReason::Failover(0)).unwrap();
        wait(&mut s);
        assert!(s.error && s.core.is_some(), "{}", s.status);
        assert_eq!(s.profile.selected, 1);
        s.act(4, 0, "").unwrap();
        assert!(s.health.next.is_none());
        assert!(s.core.is_none());
    }
}
