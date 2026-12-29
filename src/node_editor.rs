//! An edit targets the source revision and row that the user actually opened.
//! The renderer only receives editable display fields. A pasted replacement
//! stays in the supervisor until the user commits or discards its preview.
use super::{Node, Session, import};
use mimo_engine::edit;
use std::collections::BTreeMap;
use zeroize::Zeroize;

pub(super) struct Editor {
    revision: u64,
    // A manual draft has no original row. It can only ever append.
    index: Option<usize>,
    replacement: Option<Node>,
}

const STALE: &str = "節點清單已變更，請重新開啟編輯";

fn check_fields(node: &Node) -> Result<(), String> {
    // Never save a truncated display string back over a valid configuration.
    if [&node.name[..], &node.host, edit::sni(node).unwrap_or("")]
        .iter()
        .any(|v| v.len() > 512 || v.chars().any(char::is_control))
    {
        return Err("節點欄位過長或含有控制字元，請改用匯入".into());
    }
    Ok(())
}

impl Session {
    fn edit_source(&self, idx: usize) -> Result<&Node, String> {
        let editor = self
            .editor
            .as_ref()
            .filter(|e| e.index == Some(idx) && e.revision == self.revision)
            .ok_or(STALE)?;
        let original = self.profile.nodes.get(idx).ok_or(STALE)?;
        Ok(editor.replacement.as_ref().unwrap_or(original))
    }

    pub(super) fn editor_field(&self, key: u64, idx: usize) -> String {
        let Some(n) = self
            .manual_draft(idx)
            .or_else(|| self.edit_source(idx).ok())
        else {
            return String::new();
        };
        match key {
            60 => n.name.clone(),
            61 => n.host.clone(),
            62 => n.port.to_string(),
            63 => edit::sni(n).unwrap_or("").to_owned(),
            64 => format!("{}  ·  {}  ·  {}", n.protocol, n.transport, n.security)
                .to_ascii_uppercase(),
            66 => n.security.clone(),
            _ => String::new(),
        }
    }

    fn manual_draft(&self, revision: usize) -> Option<&Node> {
        self.editor
            .as_ref()
            .filter(|e| {
                e.index.is_none() && e.revision == self.revision && revision as u64 == self.revision
            })?
            .replacement
            .as_ref()
    }

    pub(super) fn create_node(
        &mut self,
        op: u64,
        revision: usize,
        input: &str,
    ) -> Result<(), String> {
        if revision as u64 != self.revision {
            return Err(STALE.into());
        }
        if op == 44 {
            // A failed re-preview must not leave an older draft confirmable.
            self.editor = None;
            const KEYS: [&str; 19] = [
                "protocol",
                "name",
                "host",
                "port",
                "credential",
                "transport",
                "security",
                "sni",
                "fp",
                "alpn",
                "pbk",
                "sid",
                "spx",
                "flow",
                "httpHost",
                "path",
                "serviceName",
                "authority",
                "method",
            ];
            let fields: Vec<_> = input.splitn(KEYS.len() + 1, '\n').collect();
            if fields.len() != KEYS.len() || fields.iter().any(|v| v.chars().any(char::is_control))
            {
                return Err("每個欄位限輸入一行文字".into());
            }
            let mut form: BTreeMap<_, _> = KEYS
                .into_iter()
                .zip(fields)
                .filter(|(_, v)| !v.is_empty())
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .collect();
            let node = edit::create(&form);
            if let Some(credential) = form.get_mut("credential") {
                credential.zeroize();
            }
            let node = node?;
            check_fields(&node)?;
            self.editor = Some(Editor {
                revision: self.revision,
                index: None,
                replacement: Some(node),
            });
            self.notice("請確認節點資料，尚未加入清單", false);
            return Ok(());
        }
        let node = self.manual_draft(revision).ok_or("請先預覽節點")?.clone();
        let message = if self.profile.url.is_some() {
            self.profile
                .install(vec![node], None, import::Usage::default())?;
            self.latency = None;
            "已建立本機來源，原訂閱保留在「訂閱管理」"
        } else {
            if self.profile.nodes.len() >= 512 {
                return Err("此來源已達 512 個節點，無法加入新節點".into());
            }
            self.profile.nodes.push(node);
            "已加入節點，若要長期保留請另存至本機保險庫"
        };
        self.editor = None;
        self.revision += 1;
        self.changed = true;
        self.filter("");
        self.notice(message, false);
        Ok(())
    }

    pub(super) fn edit_node(&mut self, op: u64, idx: usize, input: &str) -> Result<(), String> {
        if op == 37 {
            if input.parse::<u64>().ok() != Some(self.revision) {
                return Err(STALE.into());
            }
            check_fields(self.profile.nodes.get(idx).ok_or(STALE)?)?;
            self.editor = Some(Editor {
                revision: self.revision,
                index: Some(idx),
                replacement: None,
            });
            self.notice("", false);
            return Ok(());
        }
        let original = self.edit_source(idx)?;
        if op == 38 {
            let candidate = edit::replacement(input)?;
            check_fields(&candidate)?;
            self.editor.as_mut().ok_or(STALE)?.replacement = Some(candidate);
            self.notice("已載入新連結，確認欄位後再儲存", false);
            return Ok(());
        }

        let parts: Vec<_> = input.splitn(6, '\n').collect();
        let [name, host, port, sni, secret] = parts.as_slice() else {
            return Err("請使用單行欄位，勿貼上多行文字".into());
        };
        let port = port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or("連接埠應為 1 至 65535 的整數")?;
        let edited = edit::update(
            original,
            name,
            host,
            port,
            edit::sni(original).map(|_| *sni),
            (!secret.is_empty()).then_some(*secret),
        )?;
        let result = if self.profile.url.is_some() {
            // Never detach, overwrite, or change the selection in the live
            // subscription. install checks the source limit before mutation.
            self.profile
                .install(vec![edited], None, import::Usage::default())?;
            self.latency = None;
            "已切換到本機副本，原訂閱保留在「訂閱管理」"
        } else if op == 42 {
            if self.profile.nodes.len() >= 512 {
                return Err("此來源已達 512 個節點，無法新增副本".into());
            }
            self.profile.nodes.push(edited);
            "已新增副本，保留原本選取的節點"
        } else {
            if self.profile.selected == idx {
                self.latency = None;
            }
            self.profile.nodes[idx] = edited;
            "已更新節點，可在本機保險庫儲存變更"
        };
        self.editor = None;
        self.revision += 1;
        self.changed = true;
        self.filter("");
        self.notice(result, false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> String {
        [
            "trojan",
            "Demo",
            "edge.test",
            "443",
            "example-key",
            "ws",
            "tls",
            "cdn.test",
            "chrome",
            "",
            "",
            "",
            "",
            "",
            "site.test",
            "/ws",
            "",
            "",
            "",
        ]
        .join("\n")
    }

    #[test]
    fn manual_node_needs_a_current_successful_preview() {
        let mut s = Session::new();
        let form = example();
        assert!(s.act(45, 0, "").is_err());
        for bad in [
            form.replace("443", "0"),
            form.replace("example-key", ""),
            format!("{form}\n"),
        ] {
            s.act(44, 0, &form).unwrap();
            assert_eq!(s.display(60, 0), "Demo");
            assert_eq!(s.display(61, 0), "edge.test");
            assert_eq!(s.display(62, 0), "443");
            assert_eq!(s.display(63, 0), "cdn.test");
            assert!(!s.display(64, 0).contains("example-key"));
            assert!(s.act(44, 0, &bad).is_err());
            assert!(s.display(60, 0).is_empty());
            assert!(s.act(45, 0, "").is_err());
        }
        s.act(44, 0, &form).unwrap();
        s.act(40, 0, "").unwrap();
        assert!(s.act(45, 0, "").is_err());
        s.act(44, 0, &form).unwrap();
        s.revision += 1;
        assert!(s.act(45, 0, "").is_err());
        assert!(s.act(45, 1, "").is_err());
        assert!(!s.changed && s.profile.nodes.is_empty());
    }

    #[test]
    fn manual_commit_appends_or_preserves_the_subscription_in_history() {
        let mut s = Session::new();
        for (rev, label) in ["first", "second", "third"].into_iter().enumerate() {
            s.act(44, rev, &example().replace("Demo", label)).unwrap();
            assert_eq!(s.profile.nodes.len(), rev);
            s.act(45, rev, "").unwrap();
            assert_eq!(s.profile.nodes[rev].name, label);
            assert!(s.act(45, rev + 1, "").is_err());
            if rev == 1 {
                s.profile.selected = 1;
            }
        }
        assert!(s.changed && s.profile.selected == 1);
        let url = "https://sub.test/feed";
        s.profile.url = Some(url.into());
        s.act(44, 3, &example()).unwrap();
        s.act(45, 3, "").unwrap();
        assert_eq!(s.profile.history.len(), 1);
        let old = &s.profile.history[0];
        assert_eq!(old.url.as_deref(), Some(url));
        assert_eq!(old.selected, 1);
        assert_eq!(old.nodes.len(), 3);
        assert!(s.profile.url.is_none());
        assert_eq!(s.profile.nodes.len(), 1);
        assert_eq!(s.profile.nodes[0].name, "Demo");
    }
}
