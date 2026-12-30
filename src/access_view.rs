//! The UI reads one immutable snapshot. Pausing refresh freezes that snapshot,
//! while the core keeps its bounded ring until the user stops or leaves.
use super::{Engine, Session};
use regex::{Regex, RegexBuilder};

#[derive(Default)]
pub(super) struct AccessView {
    rows: Vec<String>,
    expression: Option<Regex>,
    invalid: bool,
    revision: u64,
}

impl AccessView {
    fn filter(&mut self, query: &str) {
        let query = query.trim();
        self.expression = if query.is_empty() || query.len() > 256 {
            None
        } else {
            RegexBuilder::new(query)
                .size_limit(256 * 1024)
                .nest_limit(32)
                .case_insensitive(true)
                .build()
                .ok()
        };
        self.invalid = !query.is_empty() && self.expression.is_none();
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn batch(&self) -> String {
        if self.invalid {
            return String::new();
        }
        self.rows
            .iter()
            .filter(|row| self.expression.as_ref().is_none_or(|re| re.is_match(row)))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn replace(&mut self, rows: Vec<String>) {
        if self.rows != rows {
            self.rows = rows;
            self.revision = self.revision.wrapping_add(1);
        }
    }
}

impl Session {
    pub(super) fn close_access(&mut self) {
        if let Some((core, _)) = &self.core
            && core.access_log_enabled()
        {
            core.set_access_log(false);
        }
        self.access = AccessView::default();
    }

    pub(super) fn access_action(&mut self, op: u64, index: usize, input: &str) {
        if op == 77100 && index == 0 {
            self.close_access();
            return;
        }
        let Some((core, _)) = &self.core else {
            self.access = AccessView::default();
            return;
        };
        if op == 77100 && index == 1 && !core.access_log_enabled() {
            self.access = AccessView::default();
            core.set_access_log(true);
            return;
        }
        if !core.access_log_enabled() {
            return;
        }
        match op {
            77101 => self.access.replace(core.access_log()),
            77102 => self.access.filter(input),
            77103 => {
                core.clear_access_log();
                self.access.replace(vec![]);
            }
            _ => {}
        }
    }

    pub(super) fn access_value(&self, key: u64) -> u64 {
        let Some((core, _)) = &self.core else {
            return 0;
        };
        match key {
            77100 if !core.access_log_available() => 0,
            77100 if !core.access_log_enabled() => 1,
            77100 if self.active_engine == Some(Engine::Xray) => 2,
            77100 => 3,
            77101 => self.access.revision,
            77102 => self.access.invalid as u64,
            77103 => self.access.rows.len() as u64,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_filtered_access_rows_preserve_order_and_fail_closed() {
        let mut v = AccessView::default();
        let a = "00:01:02.123\t127.0.0.1:2212\tsocks\tapi.example.org:443\tproxy";
        let b = "00:01:03.456\t127.0.0.1:2213\thttp\tother.test:80\tdirect";
        v.replace(vec![a.into(), b.into()]);
        let seen = v.revision;
        v.replace(vec![a.into(), b.into()]);
        assert_eq!(v.revision, seen);
        v.filter(r"API\.example|:2212\b");
        assert_eq!(v.batch(), a);
        v.filter("direct$");
        assert_eq!(v.batch(), b);
        for bad in ["[", &"a".repeat(257), "x{10000000}"] {
            v.filter(bad);
            assert!(v.invalid && v.batch().is_empty());
        }
        v.filter("");
        assert_eq!(v.batch(), format!("{a}\n{b}"));
        v.replace(vec![]);
        assert!(v.batch().is_empty());
    }
}
