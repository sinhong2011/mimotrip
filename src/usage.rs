//! Desktop-only dashboard preferences and opt-in, aggregate core usage.
//! No destinations, node identifiers, profiles or session timestamps on disk.
use crate::{Session, import::utc_date, size, vault};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write as _},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const DAY: u64 = 86400;
const DEFAULT_ORDER: [usize; 3] = [0, 1, 2];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Services {
    order: [usize; 3],
    hidden: u8,
}
impl Default for Services {
    fn default() -> Self {
        Self {
            order: DEFAULT_ORDER,
            hidden: 0,
        }
    }
}
fn today() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / DAY
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preferences {
    // Hidden LAN, profile, services, memory, policy pane, download first.
    layout: u8,
    feed: u8,
    #[serde(default)]
    services: Services,
    record: bool,
    days: BTreeMap<u64, [u64; 2]>,
}
impl Preferences {
    fn load(file: &Path) -> Self {
        let Ok(meta) = file.symlink_metadata() else {
            return Self::default();
        };
        if !meta.is_file() || meta.len() > 16384 {
            return Self::default();
        }
        let mut prefs: Self = fs::read(file)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        prefs.layout &= 63;
        prefs.feed = prefs.feed.min(3);
        let mut sorted = prefs.services.order;
        sorted.sort_unstable();
        if sorted != DEFAULT_ORDER {
            prefs.services.order = DEFAULT_ORDER;
        }
        prefs.services.hidden &= 7;
        prefs
    }
    fn save(&self, file: &Path) -> io::Result<()> {
        let mut tmp =
            tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.persist(file)?;
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Usage {
    prefs: Preferences,
    previous: [u64; 2],
    last_write: Option<Instant>,
    day: u64,
    dirty: bool,
    failed: bool,
    revision: u64,
}
impl Usage {
    // Order controls both the card and the worker. Hiding the entire card
    // suppresses every probe without erasing its individual switches.
    pub(super) fn service_checks(&self) -> crate::service_status::Checks {
        let services = self.prefs.services;
        let visible = self.prefs.layout & 4 == 0;
        services
            .order
            .map(|id| (visible && services.hidden & (1 << id) == 0).then_some(id))
    }

    pub(super) fn service_slot(&self, slot: usize) -> u64 {
        let services = self.prefs.services;
        let id = services.order[slot];
        id as u64
            + if services.hidden & (1 << id) != 0 {
                4
            } else {
                0
            }
    }
    fn prune(&mut self, day: u64) {
        if self.day == day {
            return;
        }
        self.day = day;
        let len = self.prefs.days.len();
        self.prefs.days.retain(|d, _| *d <= day && day - *d < 90);
        self.dirty |= len != self.prefs.days.len();
        self.revision = self.revision.wrapping_add(1);
    }
    fn sample(&mut self, day: u64, current: [u64; 2]) {
        self.prune(day);
        let old = std::mem::replace(&mut self.previous, current);
        if !self.prefs.record || current == old {
            return;
        }
        for i in 0..2 {
            // Meters start at zero again when the user changes core.
            let delta = current[i].checked_sub(old[i]).unwrap_or(current[i]);
            if delta != 0 {
                let entry = self.prefs.days.entry(day).or_default();
                entry[i] = entry[i].saturating_add(delta);
                self.dirty = true;
            }
        }
        self.revision = self.revision.wrapping_add(1);
    }
    fn chart(&self, range: usize) -> String {
        use std::fmt::Write;
        let days = match range {
            7 | 30 | 90 => range,
            _ => 7,
        };
        let width = if days == 90 { 3 } else { 1 };
        let mut buckets = [[0u64; 2]; 30];
        let mut totals = [0u64; 2];
        let mut high = 0;
        let mut peak = None;
        for (&day, &pair) in &self.prefs.days {
            let Some(age) = self.day.checked_sub(day) else {
                continue;
            };
            if age >= days as u64 {
                continue;
            }
            let b = &mut buckets[(days - 1 - age as usize) / width];
            for i in 0..2 {
                b[i] = b[i].saturating_add(pair[i]);
                totals[i] = totals[i].saturating_add(pair[i]);
            }
            let sum = pair[0].saturating_add(pair[1]);
            if sum > high {
                high = sum;
                peak = Some(day)
            }
        }
        let mut message = format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            size(totals[0]),
            size(totals[1]),
            size(high),
            peak.map(|d| utc_date(d * DAY))
                .unwrap_or_else(|| "—".into()),
            utc_date(self.day.saturating_sub(days as u64 - 1) * DAY),
            utc_date(self.day * DAY)
        );
        for [u, d] in &buckets[..days / width] {
            let _ = write!(message, "\n{u}\t{d}");
        }
        message
    }
}

impl Session {
    pub(super) fn load_usage(&mut self) {
        if let Ok(dir) = vault::components_root() {
            self.usage.prefs = Preferences::load(&dir.with_file_name("dashboard.json"));
        }
        self.usage.prune(today());
        self.flush_usage(true);
    }
    fn flush_usage(&mut self, force: bool) {
        let u = &mut self.usage;
        if !u.dirty
            || (!force
                && u.last_write
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(60)))
        {
            return;
        }
        u.last_write = Some(Instant::now());
        let ok = self.instance.is_none()
            || vault::components_root()
                .is_ok_and(|d| u.prefs.save(&d.with_file_name("dashboard.json")).is_ok());
        u.dirty = !ok;
        u.failed = !ok;
    }
    pub(super) fn tick_usage(&mut self) {
        self.usage
            .sample(today(), [self.traffic.up, self.traffic.down]);
        self.flush_usage(false);
    }
    pub(super) fn end_meter(&mut self) {
        self.diagnosis.clear();
        self.close_atlas();
        if let Some(m) = self.meter.take() {
            let snap = m.snapshot();
            self.usage.sample(today(), [snap.up, snap.down]);
        }
        self.usage.previous = [0, 0];
        self.traffic = Default::default();
        self.flush_usage(true);
    }
    pub(super) fn usage_action(&mut self, i: usize) -> Result<(), String> {
        // Use current totals as baseline when enabling or clearing mid-session.
        if let Some(m) = self.meter.as_ref() {
            self.traffic = m.snapshot()
        }
        self.tick_usage();
        let u = &mut self.usage;
        let before = u.prefs.clone();
        let p = &mut u.prefs;
        match i {
            0..=5 => p.layout ^= 1 << i,
            10..=13 => p.feed = (i - 10) as u8,
            14 => {
                p.layout = 0;
                p.feed = 0;
                p.services = Default::default();
            }
            20 => p.record = !p.record,
            21 => p.days.clear(),
            30..=32 => p.services.hidden ^= 1 << (i - 30),
            33..=34 => p.services.order.swap(i - 33, i - 32),
            _ => return Err("無效的顯示設定".into()),
        }
        u.dirty = true;
        u.revision = u.revision.wrapping_add(1);
        self.flush_usage(true);
        if self.usage.failed {
            self.usage.prefs = before;
            return Err(self
                .language
                .pick(
                    "無法儲存首頁與流量設定",
                    "无法保存首页与流量设置",
                    "Could not save dashboard preferences",
                )
                .into());
        }
        if before.services != self.usage.prefs.services
            || (before.layout ^ self.usage.prefs.layout) & 4 != 0
        {
            self.dashboard.reset_services();
        }
        Ok(())
    }
    pub(super) fn usage_text(&self, range: usize) -> String {
        self.usage.chart(range)
    }
    /// Only days with data. Never show an unobserved day as measured zero.
    pub(super) fn usage_days(&self, range: usize) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        for (&day, &[up, down]) in self.usage.prefs.days.iter().rev() {
            if self.usage.day.saturating_sub(day) >= range.min(90) as u64 {
                break;
            }
            let _ = writeln!(
                out,
                "{}\t{}\t{}\t{}",
                utc_date(day * DAY),
                size(up),
                size(down),
                size(up.saturating_add(down))
            );
        }
        out
    }
    pub(super) fn usage_number(&self, key: u64) -> u64 {
        let p = &self.usage.prefs;
        match key {
            76400 => p.layout as u64,
            76401 => p.feed as u64,
            76402 => p.record as u64,
            76403 => self.usage.revision,
            76404 => p.days.len() as u64,
            76405 => self.usage.failed as u64,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_pause_counter_rollover_and_expiry() {
        let mut u = Usage::default();
        u.sample(200, [100, 200]);
        u.prefs.record = true;
        u.sample(200, [120, 250]);
        u.sample(200, [120, 250]);
        u.sample(201, [4, 3]);
        assert_eq!(u.prefs.days[&200], [20, 50]);
        assert_eq!(u.prefs.days[&201], [4, 3]);
        assert!(u.chart(7).starts_with("24 B\t53 B\t70 B\t"));
        assert!(u.chart(7).ends_with("\n20\t50\n4\t3"));
        assert_eq!(u.chart(90).lines().count(), 31);
        assert!(u.chart(90).ends_with("\n24\t53"));
        u.prefs.record = false;
        u.sample(290, [500, 500]);
        assert_eq!(u.prefs.days.len(), 1);
        u.sample(291, [500, 500]);
        assert!(u.prefs.days.is_empty());
    }
    #[test]
    fn service_order_migrates_validates_and_restores_disabled_sites() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("prefs");
        fs::write(&path, br#"{"layout":1,"feed":2,"record":true,"days":{}}"#).unwrap();
        let mut s = Session::new();
        s.usage.prefs = Preferences::load(&path);
        assert_eq!(s.value(76401), 2);
        assert_eq!(s.usage.service_checks(), [Some(0), Some(1), Some(2)]);
        s.usage_action(30).unwrap();
        s.usage_action(33).unwrap();
        s.usage.prefs.save(&path).unwrap();
        s.usage.prefs = Preferences::load(&path);
        assert_eq!(s.usage.service_checks(), [Some(1), None, Some(2)]);
        assert_eq!(s.value(75012), 4);
        s.usage.prefs.services.order = [55, 2, 2];
        s.usage.prefs.save(&path).unwrap();
        s.usage.prefs = Preferences::load(&path);
        assert_eq!(s.usage.service_checks(), [None, Some(1), Some(2)]);
        s.usage_action(14).unwrap();
        assert_eq!(s.usage.service_checks(), [Some(0), Some(1), Some(2)]);
        assert!(s.usage.prefs.record);
    }
    #[test]
    fn settings_roundtrip_and_clear_without_profile_io() {
        let mut s = Session::new();
        s.usage_action(2).unwrap();
        s.usage_action(13).unwrap();
        s.usage_action(20).unwrap();
        s.traffic.up = 15;
        s.tick_usage();
        s.end_meter();
        s.traffic.up = 17;
        s.tick_usage();
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("prefs");
        s.usage.prefs.save(&path).unwrap();
        let prefs = Preferences::load(&path);
        assert!(prefs.record);
        assert_eq!((prefs.layout, prefs.feed), (4, 3));
        assert_eq!(prefs.days[&today()], [32, 0]);
        assert!(s.usage_days(7).ends_with("\t32 B\t0 B\t32 B\n"));
        s.usage_action(21).unwrap();
        s.tick_usage();
        assert_eq!(s.usage_number(76404), 0);
        assert!(s.usage_days(90).is_empty());
        s.usage_action(14).unwrap();
        assert!(s.usage.prefs.record);
        assert_eq!(s.usage_number(76400), 0);
        assert!(s.usage_action(19).is_err());
    }
}
