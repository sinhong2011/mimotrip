//! Local, bounded application events. No core output or traffic records.
use crate::{Session, language::Language, messages};
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) const LIMIT: usize = 64;
pub(super) const BATCH: u64 = 71000;
const ROW_BYTES: usize = 512;

pub(super) struct Event {
    utc: u64,
    error: bool,
    pub(super) message: String,
}

impl Event {
    pub(super) fn new(text: &str, error: bool) -> Self {
        let utc = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        Self {
            utc,
            error,
            message: messages::log_message(text).to_owned(),
        }
    }

    fn row(&self, lang: Language) -> String {
        let mut line = format!(
            "{:02}:{:02}:{:02}\t{}\t{}",
            self.utc / 3600 % 24,
            self.utc / 60 % 60,
            self.utc % 60,
            if self.error { "ERROR" } else { "INFO" },
            messages::translate(lang, &self.message),
        );
        line.truncate(line.floor_char_boundary(ROW_BYTES - 1));
        line
    }
}

impl Session {
    // A single IPC request gives the viewer and its Copy action a consistent
    // snapshot even if the supervisor records another event during rendering.
    pub(super) fn activity_rows(&self) -> String {
        self.log
            .iter()
            .take(LIMIT)
            .map(|event| event.row(self.language))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_localized_timestamped_and_redacted_before_storage() {
        let mut s = Session::new();
        s.language = Language::En;
        s.notice("已匯入 3 個節點", false);
        s.notice("本機代理已啟動 · Xray-core", false);
        s.notice("請先選擇節點", true);
        s.notice("正在讀取訂閱…", false);
        s.notice("", false);
        assert_eq!(s.log.len(), 4);
        s.log[0].utc = 86400 + 3659;
        let data = s.display(BATCH, 0);
        assert!(data.starts_with("01:00:59\tERROR\t"));
        assert!(data.contains("INFO\tLocal proxy started · Xray-core"));
        assert!(data.contains("INFO\tNodes imported: 3"));
        for text in [
            "secret@node.test",
            "無法讀取 https://node.test/secret",
            "核心偏好 · secret",
            "本機代理已重新啟動。secret · Xray-core",
            "已匯入 3 個節點\nsecret",
        ] {
            s.notice(text, true);
            assert!(!s.log[0].message.contains("secret"));
            assert_eq!(s.display(8, 0), "Event details hidden");
        }
        assert!(!s.display(BATCH, 0).contains("secret"));
        s.language = Language::Hans;
        assert!(s.display(BATCH, 0).contains("已导入 3 个节点"));
    }

    #[test]
    fn history_is_bounded_newest_first_and_clearable() {
        let mut s = Session::new();
        s.language = Language::Hant;
        for i in 0..=LIMIT {
            s.notice(&format!("TCP 連線耗時 {i} ms"), false);
        }
        let data = s.display(BATCH, 0);
        assert_eq!(data.lines().count(), LIMIT);
        assert!(data.len() < LIMIT * ROW_BYTES);
        assert_eq!(s.display(8, 0), "TCP 連線耗時 64 ms");
        assert_eq!(s.display(8, LIMIT - 1), "TCP 連線耗時 1 ms");
        s.act(21, 0, "").unwrap();
        assert!(s.display(BATCH, 0).is_empty());
        assert_eq!(s.value(17), 0);
    }
}
