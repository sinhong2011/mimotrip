//! Dashboard metadata for the selected source. No fetches or traffic sampling.
use super::{Profile, Session, import::Usage, language::Language, size};
use std::time::{SystemTime, UNIX_EPOCH};

const UNKNOWN_PERCENT: u64 = 101;

impl Profile {
    // activate() moves URL, nodes, selection and usage together. A manual copy
    // may match a node in several past feeds; it doesn't belong to any of them.
    fn card_subscription(&self) -> Option<(&str, &Usage)> {
        let url = self.url.as_deref().filter(|url| !url.is_empty())?;
        if self.selected >= self.nodes.len().max(1) {
            return None;
        }
        Some((url, &self.usage))
    }

    fn quota(&self) -> Option<(u64, u64)> {
        let (_, usage) = self.card_subscription()?;
        let total = usage.total.filter(|&bytes| bytes > 0)?;
        // Subscription-Userinfo leaves remaining unset unless upload and
        // download are both present. Remaining is already capped at zero.
        Some((total.checked_sub(usage.remaining?)?, total))
    }
}

impl Session {
    pub(super) fn card_source(&self) -> String {
        self.profile
            .card_subscription()
            .and_then(|(raw, _)| url::Url::parse(raw).ok())
            .filter(|url| url.scheme() == "https")
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default()
    }

    pub(super) fn card_quota(&self) -> String {
        self.profile
            .quota()
            .map(|(used, total)| format!("{} / {}", size(used), size(total)))
            .unwrap_or_default()
    }

    pub(super) fn card_percent(&self) -> u64 {
        self.profile
            .quota()
            .map_or(UNKNOWN_PERCENT, |(used, total)| {
                // Truncate so 99.9% never implies a depleted quota.
                (u128::from(used) * 100 / u128::from(total)) as u64
            })
    }

    pub(super) fn card_expiry(&self) -> String {
        let expiry = self
            .profile
            .card_subscription()
            .and_then(|(_, usage)| usage.expiry);
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return String::new();
        };
        expiry_label(self.language, expiry, now.as_secs())
    }
}

fn expiry_label(language: Language, expiry: Option<u64>, now: u64) -> String {
    let Some(end @ 1..=253_402_300_799) = expiry else {
        return String::new();
    };
    if end <= now {
        return language.pick("已到期", "已到期", "Expired").into();
    }
    let days = (end - now) / 86_400;
    if days == 0 {
        return language
            .pick("不足 1 天", "不足 1 天", "<1 day left")
            .into();
    }
    match language {
        Language::En if days == 1 => "1 day left".into(),
        Language::En => format!("{days} days left"),
        Language::Hant => format!("剩餘 {days} 天"),
        Language::Hans => format!("剩余 {days} 天"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_follows_source_even_when_the_same_endpoint_is_copied() {
        let mut s = Session::new();
        let nodes = crate::session_tests::editable_session().profile.nodes;
        s.profile
            .install(
                nodes.clone(),
                Some("https://feed.test:8443/sub?id=example#tag".into()),
                Usage {
                    remaining: Some(7 << 20),
                    total: Some(10 << 20),
                    expiry: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        s.profile.install(nodes, None, Usage::default()).unwrap();
        assert!(
            s.card_source().is_empty() && s.card_quota().is_empty() && s.card_expiry().is_empty()
        );
        assert_eq!(s.card_percent(), UNKNOWN_PERCENT);
        let saved = s.profile.history.remove(0);
        s.profile.activate(saved);
        assert_eq!(s.card_source(), "feed.test");
        assert_eq!(s.card_quota(), "3.0 MB / 10.0 MB");
        assert_eq!(s.card_percent(), 30);
        assert!(!s.card_expiry().is_empty());
        s.profile.selected = 2;
        assert!(s.card_source().is_empty() && s.card_quota().is_empty());
    }

    #[test]
    fn absent_usage_is_distinct_from_zero_and_exhausted() {
        let mut s = Session::new();
        s.profile.url = Some("https://feed.test".into());
        assert_eq!(s.card_source(), "feed.test");
        for (total, remaining) in [
            (None, None),
            (Some(20), None),
            (Some(0), Some(0)),
            (Some(3), Some(4)),
        ] {
            s.profile.usage.total = total;
            s.profile.usage.remaining = remaining;
            assert_eq!(s.card_percent(), UNKNOWN_PERCENT);
            assert!(s.card_quota().is_empty());
        }
        s.profile.usage.total = Some(u64::MAX);
        for (remaining, expected) in [(u64::MAX, 0), (1, 99), (0, 100)] {
            s.profile.usage.remaining = Some(remaining);
            assert_eq!(s.card_percent(), expected);
        }
    }

    #[test]
    fn expiry_uses_complete_days_and_distinguishes_unknown_and_expired() {
        let label = |end| expiry_label(Language::En, end, 10);
        for end in [None, Some(0), Some(u64::MAX)] {
            assert!(label(end).is_empty());
        }
        assert_eq!(label(Some(10)), "Expired");
        assert_eq!(label(Some(86_409)), "<1 day left");
        assert_eq!(label(Some(86_410)), "1 day left");
        assert_eq!(label(Some(172_810)), "2 days left");
        assert_eq!(expiry_label(Language::Hant, Some(86_410), 10), "剩餘 1 天");
        assert_eq!(expiry_label(Language::Hans, Some(86_410), 10), "剩余 1 天");
    }
}
