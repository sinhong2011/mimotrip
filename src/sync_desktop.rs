//! Explicit desktop WebDAV backup and opted-in per-source refresh. A downloaded
//! archive can never start the proxy, change the system, or schedule a download.
use crate::{Group, Profile, Session, import, policy, quick_rules::List, vault};
use mimo_engine::transfer::{self, Config};
use reqwest::{
    Url,
    blocking::Client,
    header::{ETAG, IF_MATCH, IF_NONE_MATCH},
    redirect::Policy,
};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
#[path = "sync_tests.rs"]
mod tests;

const INVALID: u64 = 10;
const NETWORK: u64 = 11;
const UNAUTHORIZED: u64 = 12;
const CONFLICT: u64 = 13;
const PASSWORD: u64 = 14;
const CORRUPT: u64 = 15;
const TOO_BIG: u64 = 16;
const BUSY: u64 = 17;
const INVALID_SELECTION: u64 = 18;
const NOT_FOUND: u64 = 19;
const NODATA: u64 = 20;
const REDIRECT: u64 = 21;
const HTTP_ERROR: u64 = 22;
const DESKTOP_ONLY: u64 = 23;
const RULE_CONFLICT: u64 = 24;
type Result<T> = std::result::Result<T, u64>;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub(crate) struct Schedule {
    hours: u64,
    due: u64,
    #[serde(skip)]
    failed: bool,
}
impl Schedule {
    fn new(hours: u64) -> Option<Self> {
        (1..=8760).contains(&hours).then(|| Self {
            hours,
            due: now().saturating_add(hours * 3600),
            failed: false,
        })
    }
    pub(super) fn reschedule(self) -> Option<Self> {
        Self::new(self.hours)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    version: u8,
    stamp: u64,
    current: Group,
    history: Vec<Group>,
    rules: String,
    lists: Vec<List>,
    mode: u64,
}

fn counts(p: &Profile) -> (usize, usize, usize) {
    let nodes = p.nodes.len() + p.history.iter().map(|g| g.nodes.len()).sum::<usize>();
    let feeds = usize::from(p.url.is_some()) + p.history.iter().filter(|g| g.url.is_some()).count();
    let rules = p.lists.len()
        + p.rules
            .lines()
            .filter(|r| !r.trim().is_empty() && !r.trim().starts_with('#'))
            .count();
    (nodes, feeds, rules)
}
impl Archive {
    fn take(p: &Profile) -> Result<Self> {
        if counts(p) == (0, 0, 0) {
            return Err(NODATA);
        }
        let mut archive = Self {
            version: 1,
            stamp: now(),
            current: Group {
                source_alias: p.source_alias.clone(),
                usage: p.usage.clone(),
                nodes: p.nodes.clone(),
                selected: p.selected,
                url: p.url.clone(),
            },
            history: p.history.clone(),
            rules: p.rules.clone(),
            lists: p.lists.clone(),
            mode: p.mode,
        };
        for g in std::iter::once(&mut archive.current).chain(archive.history.iter_mut()) {
            g.usage.refresh = None;
        }
        Ok(archive)
    }

    fn seal(&self, phrase: &str) -> Result<Vec<u8>> {
        let bytes = Zeroizing::new(serde_json::to_vec(self).map_err(|_| CORRUPT)?);
        if bytes.len() > vault::MAX_DATA {
            return Err(TOO_BIG);
        }
        vault::seal(phrase, &bytes).map_err(|_| CORRUPT)
    }
    fn open(sealed: &[u8], phrase: &str) -> Result<Self> {
        let bytes = Zeroizing::new(vault::open(sealed, phrase).map_err(|_| CORRUPT)?);
        let mut result: Self = serde_json::from_slice(&bytes).map_err(|_| CORRUPT)?;
        if result.version != 1
            || result.mode > 2
            || result.history.len() > 15
            || result.lists.len() > 16
            || result.rules.len() > 256 * 1024
        {
            return Err(CORRUPT);
        }
        // Disabled groups are skipped during normal routing validation but may
        // be enabled later. Validate each in isolation before opening preview.
        for group in &result.lists {
            if group.entries.is_empty() || group.entries.len() > 4096 {
                return Err(CORRUPT);
            }
            if !group.enabled {
                let mut enabled = group.clone();
                enabled.enabled = true;
                let rules = crate::quick_rules::combined("", &[enabled]).map_err(|_| CORRUPT)?;
                policy::validate(&rules).map_err(|_| CORRUPT)?;
            }
        }
        let mut urls = std::collections::HashSet::new();
        for g in std::iter::once(&mut result.current).chain(result.history.iter_mut()) {
            g.usage.refresh = None;
            if g.nodes.len() > 512
                || g.selected >= g.nodes.len().max(1)
                || g.source_alias.chars().count() > 32
                || g.source_alias.contains("://")
                || g.source_alias.chars().any(|c| {
                    c.is_control() || matches!(c,'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                })
            {
                return Err(CORRUPT);
            }
            if let Some(url) = &g.url
                && (!urls.insert(url.clone())
                    || !matches!(import::subscription_url(url), Ok(Some(_))))
            {
                return Err(CORRUPT);
            }
            // Use the same restricted outbound importer as encrypted QR. Never
            // feed arbitrary JSON from a server straight to a native core.
            for node in &mut g.nodes {
                let mut transfer = mimo_engine::transfer::Node {
                    name: node.name.clone(),
                    link: node.outbound.to_string(),
                    source: None,
                };
                let parsed = transfer.parse();
                transfer.link.zeroize();
                *node = parsed.map_err(|_| CORRUPT)?;
            }
        }
        Ok(result)
    }
    fn prepare(&self, profile: &Profile, mask: usize) -> Result<Profile> {
        if !(1..=3).contains(&mask) {
            return Err(INVALID_SELECTION);
        }
        let mut next = profile.clone();
        if mask & 1 != 0 {
            next.activate(self.current.clone());
            next.history.clone_from(&self.history);
        }
        if mask & 2 != 0 {
            next.mode = self.mode;
            next.rules.clone_from(&self.rules);
            next.lists.clone_from(&self.lists);
        }
        check_profile(&next)?;
        Ok(next)
    }
}
fn check_profile(profile: &Profile) -> Result<()> {
    policy::validate(&profile.effective_rules().map_err(|_| INVALID_SELECTION)?)
        .map_err(|_| INVALID_SELECTION)?;
    profile.validate_bindings().map_err(|_| INVALID_SELECTION)?;
    let bytes = Zeroizing::new(serde_json::to_vec(profile).map_err(|_| CORRUPT)?);
    if bytes.len() > vault::MAX_DATA {
        return Err(TOO_BIG);
    }
    Ok(())
}

// Portable sync shares the iOS transfer model. Desktop-only snapshots keep
// their original format, including process matchers and pinned exits.
enum Upload {
    Desktop(Archive),
    Portable(Config),
}

fn export_sync(p: &Profile, mask: usize) -> Result<Config> {
    if !matches!(mask, 2 | 3) {
        return Err(INVALID_SELECTION);
    }
    if p.lists.iter().any(|g| g.kind == 2 || g.binding.is_some()) {
        return Err(DESKTOP_ONLY);
    }
    let mut data = crate::config_share::portable_config(p, mask == 3);
    data.engine = None;
    if data
        .rules
        .iter()
        .any(|r| mimo_engine::routing::shared(r).is_err())
    {
        return Err(DESKTOP_ONLY);
    }
    if data.nodes.is_empty()
        && data.subscriptions.is_empty()
        && data.rules.is_empty()
        && data.groups.is_empty()
        && data.fallback.as_deref() == Some("AUTO")
    {
        return Err(NODATA);
    }
    Ok(data)
}

fn merge_sync(local: &Profile, remote: &Config, mask: usize) -> Result<Profile> {
    if !(1..=3).contains(&mask) {
        return Err(INVALID_SELECTION);
    }
    let mut selected = Config::default();
    if mask & 1 != 0 {
        selected.nodes.clone_from(&remote.nodes);
        selected.subscriptions.clone_from(&remote.subscriptions);
        if local.nodes.is_empty() {
            selected.selected = remote.selected;
        }
    }
    if mask & 2 != 0 {
        selected.rules.clone_from(&remote.rules);
        selected.groups.clone_from(&remote.groups);
        selected.fallback.clone_from(&remote.fallback);
        selected.order.clone_from(&remote.order);
        selected.mode = remote.mode;
        if local.lists.iter().any(|list| {
            list.binding.is_some()
                && selected
                    .groups
                    .iter()
                    .any(|g| g.name.eq_ignore_ascii_case(&list.name))
        }) {
            return Err(RULE_CONFLICT);
        }
    }
    if selected.nodes.is_empty()
        && selected.subscriptions.is_empty()
        && selected.rules.is_empty()
        && selected.groups.is_empty()
        && selected.mode.is_none()
        && selected.fallback.is_none()
    {
        return Err(INVALID_SELECTION);
    }
    let mut next = local.clone();
    next.merge_config(&selected).map_err(|e| {
        if e == crate::config_share::CONFLICT {
            RULE_CONFLICT
        } else {
            INVALID_SELECTION
        }
    })?;
    check_profile(&next)?;
    Ok(next)
}

struct Login {
    portable: bool,
    url: Url,
    user: Zeroizing<String>,
    password: Zeroizing<String>,
    phrase: Zeroizing<String>,
}
impl Login {
    fn parse(raw: &str) -> Result<Self> {
        let mut parts = raw.split('\n');
        let address = parts.next().ok_or(INVALID)?;
        let user = parts.next().ok_or(INVALID)?;
        let password = parts.next().ok_or(INVALID)?;
        let phrase = parts.next().ok_or(INVALID)?;
        if parts.next().is_some()
            || raw.len() > 4096
            || user.is_empty()
            || user.contains(':')
            || password.is_empty()
            || [user, password, phrase]
                .iter()
                .any(|s| s.chars().any(char::is_control))
        {
            return Err(INVALID);
        }
        if phrase.chars().count() < 10
            || phrase.len() > 128
            || phrase.trim().is_empty()
            || phrase == password
        {
            return Err(PASSWORD);
        }
        let url = import::subscription_url(address)
            .map_err(|_| INVALID)?
            .ok_or(INVALID)?;
        if url.query().is_some() || url.fragment().is_some() || url.path().ends_with('/') {
            return Err(INVALID);
        }
        Ok(Self {
            portable: false,
            url,
            user: Zeroizing::new(user.into()),
            password: Zeroizing::new(password.into()),
            phrase: Zeroizing::new(phrase.into()),
        })
    }
}
struct Ticket {
    url: Url,
    user: Zeroizing<String>,
    etag: String,
    // Re-authenticate the preview with the re-entered passphrase on the
    // worker before overwriting. Never retain passwords in the ticket.
    portable: Option<Vec<u8>>,
}
enum Reply {
    Portable(Box<Config>, Option<Ticket>),
    Put,
    Get(Box<Archive>, Option<Ticket>),
}
fn request(
    client: &Client,
    login: Login,
    upload: Option<Upload>,
    ticket: Option<Ticket>,
) -> Result<Reply> {
    let uploading = upload.is_some();
    let request = if let Some(archive) = upload {
        let mut req = client
            .put(login.url.clone())
            .header("Content-Type", "application/octet-stream");
        if let Some(t) = ticket {
            if t.url != login.url || t.user != login.user || t.portable.is_some() != login.portable
            {
                return Err(CONFLICT);
            }
            if let Some(bytes) = t.portable {
                transfer::open_sync(&bytes, &login.phrase).map_err(|_| CORRUPT)?;
            }
            req = req.header(IF_MATCH, t.etag);
        } else {
            req = req.header(IF_NONE_MATCH, "*");
        }
        let bytes = match archive {
            Upload::Desktop(a) if !login.portable => a.seal(&login.phrase)?,
            Upload::Portable(c) if login.portable => {
                transfer::seal_sync(c, &login.phrase).map_err(|_| INVALID_SELECTION)?
            }
            _ => return Err(INVALID),
        };
        req.body(bytes)
    } else {
        client.get(login.url.clone())
    };
    let response = request
        .basic_auth(login.user.as_str(), Some(login.password.as_str()))
        .header("Cache-Control", "no-store")
        .send()
        .map_err(|_| NETWORK)?;
    match response.status().as_u16() {
        401 | 403 => return Err(UNAUTHORIZED),
        404 => return Err(NOT_FOUND),
        409 | 412 | 423 => return Err(CONFLICT),
        300..=399 => return Err(REDIRECT),
        200 | 201 | 204 if uploading => return Ok(Reply::Put),
        200 if !uploading => {}
        _ => return Err(HTTP_ERROR),
    }
    let mut tag = response
        .headers()
        .get(ETAG)
        .and_then(|v| v.to_str().ok())
        .filter(|v| {
            v.len() >= 2
                && v.len() <= 512
                && v.starts_with('"')
                && v.ends_with('"')
                && !v[1..v.len() - 1].contains('"')
        })
        .map(|v| Ticket {
            url: login.url,
            user: login.user,
            etag: v.to_string(),
            portable: None,
        });
    let limit = if login.portable {
        transfer::MAX_SYNC_BYTES
    } else {
        vault::MAX_DATA + 48
    };
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(TOO_BIG);
    }
    let mut sealed = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut sealed)
        .map_err(|_| NETWORK)?;
    if sealed.len() > limit {
        return Err(TOO_BIG);
    }
    if login.portable {
        let portable = transfer::open_sync(&sealed, &login.phrase).map_err(|_| CORRUPT)?;
        if let Some(ticket) = &mut tag {
            ticket.portable = Some(sealed);
        }
        return Ok(Reply::Portable(Box::new(portable), tag));
    }
    let archive = Archive::open(&sealed, &login.phrase)?;
    archive.prepare(&Profile::default(), 3)?;
    Ok(Reply::Get(Box::new(archive), tag))
}

type Feed = (Vec<crate::Node>, Option<String>, import::Usage);
struct Refresh {
    slot: usize,
    url: Zeroizing<String>,
    revision: u64,
    schedule: Schedule,
    worker: Receiver<std::result::Result<Feed, String>>,
}
#[derive(Default)]
pub(super) struct Sync {
    page: usize,
    status: u64,
    preview: Option<Box<Archive>>,
    portable: Option<Box<Config>>,
    ticket: Option<Ticket>,
    worker: Option<Receiver<Result<Reply>>>,
    refresh: Option<Refresh>,
}
impl Sync {
    pub(super) fn leave(&mut self, page: usize) {
        self.page = page;
        self.status = 0;
        self.preview = None;
        self.portable = None;
        self.ticket = None;
        self.worker = None;
    }
    fn poll(&mut self) {
        let Some(rx) = &self.worker else { return };
        let reply = match rx.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Disconnected) => Err(NETWORK),
            Err(TryRecvError::Empty) => return,
        };
        self.worker = None;
        match reply {
            Ok(Reply::Put) => {
                self.status = 2;
                self.ticket = None;
                self.preview = None;
            }
            Ok(Reply::Portable(data, ticket)) => {
                self.status = 3;
                self.portable = Some(data);
                self.ticket = ticket;
            }
            Ok(Reply::Get(preview, ticket)) => {
                self.status = 3;
                self.preview = Some(preview);
                self.ticket = ticket;
            }
            Err(status) => self.status = status,
        }
    }
}
impl Profile {
    fn source(&self, slot: usize) -> Option<(&str, &import::Usage)> {
        if slot == 0 {
            Some((self.url.as_deref()?, &self.usage))
        } else {
            let g = self.history.get(slot - 1)?;
            Some((g.url.as_deref()?, &g.usage))
        }
    }
    fn usage_mut(&mut self, slot: usize) -> &mut import::Usage {
        if slot == 0 {
            &mut self.usage
        } else {
            &mut self.history[slot - 1].usage
        }
    }
    fn update_feed(&mut self, slot: usize, feed: Feed) -> Result<()> {
        let (nodes, url, mut usage) = feed;
        let (source, old) = self.source(slot).ok_or(INVALID)?;
        if nodes.is_empty() || nodes.len() > 512 || url.as_deref() != Some(source) {
            return Err(INVALID);
        }
        usage.refresh = old.refresh.and_then(Schedule::reschedule);
        let mut next = self.clone();
        let (prev, selected) = if slot == 0 {
            (&mut next.nodes, &mut next.selected)
        } else {
            let g = &mut next.history[slot - 1];
            (&mut g.nodes, &mut g.selected)
        };
        *selected = prev
            .get(*selected)
            .and_then(|old| nodes.iter().position(|n| n.outbound == old.outbound))
            .unwrap_or(0);
        *prev = nodes;
        *next.usage_mut(slot) = usage;
        check_profile(&next)?;
        *self = next;
        Ok(())
    }
}
impl Session {
    pub(crate) fn sync_enabled(&self) -> bool {
        self.sync.worker.is_some()
            || self.sync.refresh.is_some()
            || (0..=self.profile.history.len()).any(|i| {
                self.profile
                    .source(i)
                    .is_some_and(|(_, u)| u.refresh.is_some())
            })
    }
    pub(super) fn sync_action(&mut self, op: u64, idx: usize, input: &str) {
        if let Err(code) = self.try_sync(op, idx, input) {
            self.sync.status = code;
        }
    }
    fn try_sync(&mut self, op: u64, idx: usize, input: &str) -> Result<()> {
        if op == 76207 {
            self.sync.page = idx;
            return Ok(());
        }
        if op == 76204 {
            self.sync.leave(4);
            return Ok(());
        }
        if op == 76205 {
            let (_, usage) = self.profile.source(0).ok_or(INVALID)?;
            if idx != 0 && !matches!(idx, 1 | 6 | 24) && usage.interval != Some(idx as u64) {
                return Err(INVALID);
            }
            self.profile.usage.refresh = Schedule::new(idx as u64);
            self.changed = true;
            return Ok(());
        }
        if self.sync.worker.is_some() || self.pending.is_some() {
            return Err(BUSY);
        }
        if matches!(op, 76203 | 76213) {
            if self.core.is_some() || self.system.is_some() || self.tun || self.debug.running() {
                return Err(BUSY);
            }
            if op == 76213 {
                self.profile = merge_sync(
                    &self.profile,
                    self.sync.portable.as_deref().ok_or(INVALID)?,
                    idx,
                )?;
                self.sync.status = 4;
            } else {
                let archive = self.sync.preview.as_ref().ok_or(INVALID)?;
                self.profile = archive.prepare(&self.profile, idx)?;
                self.sync = Sync::default();
            }
            self.changed = true;
            self.latency = None;
            self.editor = None;
            self.clear_list_draft();
            self.filter("");
            self.revision += 1;
            self.notice(
                if op == 76213 {
                    self.language.pick(
                        "已合併 WebDAV 設定。請儲存至保險庫以保留變更。",
                        "已合并 WebDAV 配置。请保存到保险库以保留更改。",
                        "WebDAV settings merged. Save to the vault to keep changes.",
                    )
                } else {
                    self.language.pick(
                        "已從 WebDAV 還原。請儲存至保險庫以保留變更。",
                        "已从 WebDAV 还原。请保存到保险库以保留更改。",
                        "Restored from WebDAV. Save to the vault to keep changes.",
                    )
                },
                false,
            );
            return Ok(());
        }
        if !matches!(op, 76200..=76202 | 76210..=76212) {
            return Err(INVALID);
        }
        let mut login = Login::parse(input)?;
        login.portable = op >= 76210;
        let upload = match op {
            76201 | 76211 => None,
            76210 | 76212 => Some(Upload::Portable(export_sync(&self.profile, idx)?)),
            _ => Some(Upload::Desktop(Archive::take(&self.profile)?)),
        };
        let ticket = if matches!(op, 76202 | 76212) {
            Some(self.sync.ticket.take().ok_or(CONFLICT)?)
        } else {
            None
        };
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("mimo-webdav".into())
            .spawn(move || {
                let result = Client::builder()
                    .redirect(Policy::none())
                    .https_only(true)
                    .timeout(Duration::from_secs(25))
                    .connect_timeout(Duration::from_secs(6))
                    .build()
                    .map_err(|_| NETWORK)
                    .and_then(|client| request(&client, login, upload, ticket));
                let _ = tx.send(result);
            })
            .map_err(|_| NETWORK)?;
        self.sync.preview = None;
        self.sync.portable = None;
        self.sync.ticket = None;
        self.sync.status = 1;
        self.sync.worker = Some(rx);
        Ok(())
    }
    pub(super) fn sync_number(&self, key: u64) -> u64 {
        let schedule = self.profile.usage.refresh;
        match key {
            76200 => self.sync_enabled() as u64,
            76201 => self.sync.status,
            76202 => self.sync.ticket.is_some() as u64,
            76203 => (self.sync.preview.is_some() || self.sync.portable.is_some()) as u64,
            76204 => schedule.map_or(0, |s| s.hours),
            76205 => schedule.map_or(0, |s| s.due.saturating_sub(now()).div_ceil(60)),
            76206 => schedule.is_some_and(|s| s.failed) as u64,
            76207 => self.profile.usage.interval.unwrap_or(0),
            76208 => self.sync.refresh.is_some() as u64,
            76210..=76212 => {
                let (nodes, feeds, rules) = counts(&self.profile);
                [nodes, feeds, rules][key as usize - 76210] as u64
            }
            76213..=76217 if self.sync.portable.is_some() => {
                let p = self.sync.portable.as_ref().unwrap();
                [
                    p.nodes.len() as u64,
                    p.subscriptions.len() as u64,
                    (p.rules.len()
                        + p.groups.len()
                        + usize::from(p.fallback.as_deref().is_some_and(|s| s != "AUTO")))
                        as u64,
                    0,
                    p.mode.map_or(3, u64::from),
                ][key as usize - 76213]
            }
            76213..=76217 => self.sync.preview.as_ref().map_or(0, |p| {
                let nodes =
                    p.current.nodes.len() + p.history.iter().map(|g| g.nodes.len()).sum::<usize>();
                let feeds = usize::from(p.current.url.is_some())
                    + p.history.iter().filter(|g| g.url.is_some()).count();
                let rules = p.lists.len()
                    + p.rules
                        .lines()
                        .filter(|r| !r.trim().is_empty() && !r.trim().starts_with('#'))
                        .count();
                [
                    nodes as u64,
                    feeds as u64,
                    rules as u64,
                    now().saturating_sub(p.stamp).div_ceil(60),
                    p.mode,
                ][key as usize - 76213]
            }),
            _ => 0,
        }
    }
    fn can_refresh(&self) -> bool {
        self.sync.page == 0
            && self.pending.is_none()
            && self.core.is_none()
            && self.system.is_none()
            && self.editor.is_none()
            && self.transfer.number(70000) == 0
            && !self.debug.running()
            && self.sync.worker.is_none()
    }
    fn finish_refresh(&mut self, job: Refresh, result: std::result::Result<Feed, String>) {
        if self.revision != job.revision
            || !self
                .profile
                .source(job.slot)
                .is_some_and(|(url, usage)| url == *job.url && usage.refresh == Some(job.schedule))
        {
            return;
        }
        if !self.can_refresh() {
            return;
        }
        let success = result
            .ok()
            .is_some_and(|feed| self.profile.update_feed(job.slot, feed).is_ok());
        let mut schedule = job.schedule.reschedule();
        if let Some(s) = schedule.as_mut() {
            s.failed = !success;
        }
        self.profile.usage_mut(job.slot).refresh = schedule;
        if success {
            self.changed = true;
            self.latency = None;
            self.revision += 1;
            self.filter("");
        }
    }
    pub(super) fn poll_sync(&mut self) {
        self.sync.poll();
        if let Some(job) = self.sync.refresh.take() {
            match job.worker.try_recv() {
                Ok(result) => self.finish_refresh(job, result),
                Err(TryRecvError::Disconnected) => self.finish_refresh(job, Err(String::new())),
                Err(TryRecvError::Empty) => self.sync.refresh = Some(job),
            }
        }
        if !self.can_refresh() || self.sync.refresh.is_some() {
            return;
        }
        let time = now();
        for i in 0..=self.profile.history.len() {
            let Some((url, usage)) = self.profile.source(i) else {
                continue;
            };
            let Some(s) = usage.refresh else { continue };
            if s.due > time || !(1..=8760).contains(&s.hours) {
                continue;
            }
            let url = Zeroizing::new(url.to_owned());
            let source = url.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            let job = Refresh {
                slot: i,
                url,
                revision: self.revision,
                schedule: s,
                worker: rx,
            };
            if thread::Builder::new()
                .name("mimo-refresh".into())
                .spawn(move || {
                    let _ = tx.send(import::read_source(&source));
                })
                .is_ok()
            {
                self.sync.refresh = Some(job);
            } else {
                self.finish_refresh(job, Err(String::new()));
            }
            break;
        }
    }
}
