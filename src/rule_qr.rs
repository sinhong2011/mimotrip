//! Portable v1 rule groups shared with iOS RuleGroupModel.Shared.
use super::{List, MAX_QR_LINK, TARGETS, fallback};
use crate::{Session, policy};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};

const PREFIX: &str = "mimotrip://rules/v1/";
const INVALID: &str = "規則群組分享內容無效。";
const TOO_LARGE: &str = "分享連結超過 1800 位元組，請拆分群組。";

// An allowlist independent of the vault schema. Enabled state stays local.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    name: String,
    suffix: bool,
    action: String,
    fallback: String,
    entries: Vec<String>,
}

#[derive(Default)]
pub(crate) struct QrPreview {
    pub name: String,
    pub kind: u64,
    pub action: u64,
    pub fallback: u64,
}

fn validate(group: &List) -> Result<(), &'static str> {
    if group.kind > 1 {
        return Err("程式名稱群組無法分享。");
    }
    if group.name.trim().is_empty()
        || group.name.contains(['\u{2028}', '\u{2029}'])
        || group.name.contains("://")
        || group.entries.is_empty()
        || group.entries.iter().any(|entry| {
            entry.is_empty()
                || entry.len() > 1024
                || entry.contains([',', '，', ';', '；', '\\', '#', '\u{feff}'])
                || entry.chars().any(|c| c.is_whitespace() || c.is_control())
        })
    {
        return Err(INVALID);
    }
    // Validate the original tokens before the paste parser can trim, split
    // or deduplicate them. This also checks disabled groups on export.
    policy::validate(&group.lines().map_err(|_| INVALID)?).map_err(|_| INVALID)
}

fn link(group: &List, other: usize) -> Result<String, &'static str> {
    if group.entries.iter().map(String::len).sum::<usize>() > MAX_QR_LINK {
        return Err(TOO_LARGE);
    }
    validate(group)?;
    let payload = Payload {
        name: group.name.clone(),
        suffix: group.kind == 1,
        action: TARGETS[group.action].into(),
        fallback: TARGETS[other].into(),
        entries: group.entries.clone(),
    };
    let bytes = serde_json::to_vec(&payload).map_err(|_| INVALID)?;
    let text = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    if text.len() > MAX_QR_LINK {
        return Err(TOO_LARGE);
    }
    Ok(text)
}

fn decode(input: &str) -> Result<(QrPreview, Vec<String>), &'static str> {
    if input.len() > MAX_QR_LINK {
        return Err(TOO_LARGE);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(input.strip_prefix(PREFIX).ok_or(INVALID)?)
        .map_err(|_| INVALID)?;
    // Serde's derived struct deserializer also accepts positional arrays.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(INVALID);
    }
    let payload: Payload = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    let target = |tag: &str| TARGETS.iter().position(|&s| s == tag).ok_or(INVALID);
    let other = target(&payload.fallback)?;
    let group = List {
        binding: None,
        before_manual: None,
        name: payload.name,
        enabled: true,
        kind: usize::from(payload.suffix),
        action: target(&payload.action)?,
        entries: payload.entries,
    };
    validate(&group)?;
    let entries = List::entries(group.kind, &group.content()).map_err(|_| INVALID)?;
    let preview = QrPreview {
        name: group.name.trim().to_owned(),
        kind: group.kind as u64,
        action: group.action as u64,
        fallback: other as u64,
    };
    Ok((preview, entries))
}

pub(crate) fn bitmap(text: &str) -> String {
    let Ok(code) = QrCode::encode_text(text, QrCodeEcc::Medium) else {
        return String::new();
    };
    let size = code.size();
    let mut rows = String::with_capacity((size * (size + 1) - 1) as usize);
    for y in 0..size {
        if y != 0 {
            rows.push('\n');
        }
        for x in 0..size {
            rows.push(if code.get_module(x, y) { '1' } else { '0' });
        }
    }
    rows
}

impl Session {
    pub(crate) fn display_group_qr(&self, idx: usize, image: bool) -> String {
        let result = self
            .profile
            .lists
            .get(idx)
            .ok_or("請先套用群組。")
            .and_then(|list| link(list, fallback(&self.profile.rules)));
        if image {
            result.map(|text| bitmap(&text)).unwrap_or_default()
        } else {
            result.unwrap_or_else(str::to_owned)
        }
    }

    pub(super) fn preview_group_qr(&mut self, input: &str) -> Result<(), String> {
        let (preview, entries) = decode(input)?;
        self.qr_preview = preview;
        self.list_draft = entries;
        self.notice("已讀取分享內容。請確認群組和其餘連線設定後再套用。", false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shared fixture from ios/Tests/RuleGroupTests.swift.
    const EXAMPLE: &str = concat!(
        "mimotrip://rules/v1/",
        "eyJuYW1lIjoiQUkiLCJzdWZmaXgiOnRydWUsImFjdGlvbiI6IlBST1hZIiwi",
        "ZmFsbGJhY2siOiJESVJFQ1QiLCJlbnRyaWVzIjpbImV4YW1wbGUuY29tIl19"
    );

    fn wrap(json: &str) -> String {
        format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(json))
    }

    #[test]
    fn ios_fixture_is_identical_and_preview_never_changes_the_profile() {
        let mut sender = Session::new();
        sender.profile.url = Some("https://example.test/private".into());
        sender.act(14, 0, "DOMAIN,local.test,REJECT").unwrap();
        sender.act(46, 0, "1,1\n2\nAI\nexample.com").unwrap();
        sender.act(47, 0, "").unwrap();
        sender.act(46, 1, "2\n1\nApps\nExample.exe").unwrap();
        assert_eq!(sender.display(94, 0), EXAMPLE);
        sender.act(47, 1, "").unwrap();
        for index in [1, 2] {
            assert!(!sender.display(94, index).starts_with(PREFIX));
            assert!(sender.display(95, index).is_empty());
        }

        let mut s = Session::new();
        let before = serde_json::to_vec(&s.profile).unwrap();
        s.apply(61, 0, EXAMPLE.as_bytes());
        assert!(!s.error && !s.changed && s.pending.is_none());
        assert_eq!(s.display(96, 0), "AI");
        assert_eq!((s.value(96), s.value(97), s.value(98)), (1, 2, 1));
        assert_eq!(s.display(83, 0), "example.com");
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), before);
        for (op, input) in [(59, "1\nnew.test"), (59, ""), (58, "test"), (96, "")] {
            s.act(61, 0, EXAMPLE).unwrap();
            s.act(op, 0, input).unwrap();
            assert!(s.display(96, 0).is_empty());
            assert_eq!((s.value(96), s.value(97), s.value(98)), (0, 0, 0));
        }
        assert_eq!(s.value(82), 0);
    }

    #[test]
    fn round_trip_all_routes_unicode_and_normalized_targets() {
        let mut s = Session::new();
        let name = "🌱".repeat(32);
        for kind in 0..=1 {
            for action in 1..=3 {
                for other in 0..=3 {
                    let fields = format!(
                        "{kind},{other}\n{action}\n{name}\nExample.COM.,192.0.2.1,2001:db8::/32"
                    );
                    s.act(46, 0, &fields).unwrap();
                    assert!(s.display(96, 0).is_empty());
                    s.act(61, 0, &s.display(94, 0)).unwrap();
                    assert_eq!(s.display(96, 0), name);
                    assert_eq!(
                        (s.value(96), s.value(97), s.value(98)),
                        (kind, action, other)
                    );
                    assert_eq!(s.display(83, 0), "example.com, 192.0.2.1, 2001:db8::/32");
                }
            }
        }
        let sorted = r#"{"action":"PROXY","entries":["Example.COM.","example.com"],"fallback":"AUTO","name":"AI","suffix":true}"#;
        s.act(61, 0, &wrap(sorted)).unwrap();
        assert_eq!(s.display(83, 0), "example.com");
    }

    #[test]
    fn thirty_two_domains_fit_a_complete_unpadded_bitmap_and_oversize_is_rejected() {
        let mut s = Session::new();
        let group = |n| {
            let sites = (0..n)
                .map(|i| format!("service-{i}.east.example.com"))
                .collect::<Vec<_>>()
                .join(",");
            format!("1,1\n2\nAI\n{sites}")
        };
        s.act(46, 0, &group(32)).unwrap();
        let text = s.display(94, 0);
        let rows = s.display(95, 0);
        assert!(text.len() > 512 && text.len() <= MAX_QR_LINK);
        assert_eq!(decode(&text).unwrap().1.len(), 32);
        let code = QrCode::encode_text(&text, QrCodeEcc::Medium).unwrap();
        let size = code.size() as usize;
        assert_eq!(rows.split('\n').count(), size);
        for (y, row) in rows.lines().enumerate() {
            assert_eq!(row.len(), size);
            for (x, b) in row.bytes().enumerate() {
                assert_eq!(b, b'0' + u8::from(code.get_module(x as i32, y as i32)));
            }
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            assert!(text.len() <= crate::ui_pipe::display_limit(94));
            assert!(rows.len() <= crate::ui_pipe::display_limit(95));
        }
        s.act(46, 0, &group(50)).unwrap();
        assert_eq!(s.display(94, 0), TOO_LARGE);
        assert!(s.display(95, 0).is_empty());
    }

    #[test]
    fn invalid_input_is_rejected_without_leaking_or_overwriting_an_edit() {
        let mut s = Session::new();
        s.act(58, 0, "local.test").unwrap();
        let mut bad = vec![
            PREFIX.into(),
            EXAMPLE.replace("v1", "v2"),
            format!("{EXAMPLE}="),
            format!("{EXAMPLE}#fragment"),
            format!("{PREFIX}{}", "a".repeat(MAX_QR_LINK)),
            wrap(r#"["AI",true,"PROXY","DIRECT",["example.com"]]"#),
        ];
        let json = r#"{"name":"AI","suffix":true,"action":"PROXY","fallback":"DIRECT","entries":["example.com"]}"#;
        for (pattern, replacement) in [
            ("AI", " "),
            ("AI", &"🌱".repeat(33)),
            ("AI", "a\\nb"),
            ("AI", "https://example.test/secret"),
            ("true", "1"),
            ("PROXY", "AUTO"),
            ("DIRECT", "BLOCK"),
            ("example.com", "PROCESS-NAME,Example.exe,PROXY"),
            ("example.com", "https://example.com"),
            ("example.com", "a.test;other.test"),
            ("example.com", "a.test,a.test"),
            ("example.com", "a.test\\n#hidden"),
            ("example.com", "a.test#hidden"),
            ("example.com", "192.0.2.1/24"),
            ("example.com", "192.0.2.0/024"),
            ("example.com", "a..test"),
            (r#""example.com""#, ""),
            (r#""example.com""#, "null"),
            (r#""suffix":true,"#, ""),
            ("}", r#","enabled":true}"#),
            ("}", r#","name":"other"}"#),
            ("}", r#","node":"secret"}"#),
            ("}", ",}"),
        ] {
            bad.push(wrap(&json.replace(pattern, replacement)));
        }
        for input in bad {
            s.apply(61, 0, input.as_bytes());
            assert!(s.error && !s.changed && s.status != input, "{input}");
            assert!(!s.status.contains("secret"));
            assert!(s.profile.lists.is_empty() && s.display(96, 0).is_empty());
            assert_eq!(s.display(83, 0), "local.test");
        }
    }
}
