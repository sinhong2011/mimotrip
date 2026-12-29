//! Local HAR summaries only. No request replay, external lookups or raw archive storage.
use serde::{
    Deserialize, Deserializer,
    de::{Error, SeqAccess, Visitor},
};
use std::{borrow::Cow, fmt};
use url::Url;

#[derive(Clone, Debug)]
pub struct Entry {
    pub host: String,
    pub method: String,
    pub status: u16,
    pub ms: u64,
    pub dns_ms: Option<u64>,
    pub bytes: u64,
}

#[derive(Deserialize)]
struct Archive {
    log: Log,
}

#[derive(Deserialize)]
struct Log {
    #[serde(deserialize_with = "summaries")]
    entries: Vec<Entry>,
}

// Deserialize one transaction at a time. Serde skips unknown fields, including
// headers, cookies, queryString, postData and response.content.text.
#[derive(Deserialize)]
struct Transaction<'a> {
    #[serde(borrow)]
    request: Option<Request<'a>>,
    response: Option<Response>,
    time: Option<f64>,
    timings: Option<Timings>,
}

#[derive(Deserialize)]
struct Timings {
    dns: Option<f64>,
}

#[derive(Deserialize)]
struct Request<'a> {
    #[serde(default, borrow)]
    url: Cow<'a, str>,
    #[serde(default, borrow)]
    method: Cow<'a, str>,
}

#[derive(Deserialize, Default)]
struct Response {
    status: Option<i64>,
    #[serde(rename = "_transferSize")]
    transferred: Option<i64>,
    #[serde(rename = "bodySize")]
    body: Option<i64>,
    content: Option<Content>,
}

#[derive(Deserialize)]
struct Content {
    size: Option<i64>,
}

pub fn parse(text: &str) -> Result<Vec<Entry>, &'static str> {
    if text.len() > 2 * 1024 * 1024 {
        return Err("HAR 超過 2 MiB，請縮小匯出範圍。");
    }
    let archive: Archive = serde_json::from_str(text.trim().trim_start_matches('\u{feff}'))
        .map_err(|_| "請提供含有 log.entries 的有效 HAR，最多 1,024 筆。")?;
    if archive.log.entries.is_empty() {
        return Err("這份 HAR 沒有可顯示的 HTTP 或 WebSocket 請求。");
    }
    Ok(archive.log.entries)
}

fn summaries<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Entry>, D::Error> {
    struct Rows;
    impl<'de> Visitor<'de> for Rows {
        type Value = Vec<Entry>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("HAR 請求陣列")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Entry>, A::Error> {
            let mut entries = Vec::new();
            let mut count = 0;
            while let Some(row) = seq.next_element::<Transaction<'de>>()? {
                count += 1;
                if count > 1024 {
                    return Err(A::Error::custom("HAR 超過 1,024 筆"));
                }
                if let Some(entry) = summarize(row) {
                    entries.push(entry);
                }
            }
            Ok(entries)
        }
    }
    de.deserialize_seq(Rows)
}

fn hostname(raw: &str) -> Option<String> {
    let (scheme, rest) = raw.split_once("://")?;
    if scheme.len() > 5
        || !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "http" | "https" | "ws" | "wss"
        )
    {
        return None;
    }
    // Strip paths and credentials before handing the authority to the URL parser.
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('\\') || authority.chars().any(char::is_control) {
        return None;
    }
    let address = authority.rsplit('@').next()?;
    if address.is_empty() || address.len() > 1024 {
        return None;
    }
    let url = Url::parse(&format!("https://{address}/")).ok()?;
    let host = url.host_str()?;
    (host.len() <= 253
        && host.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_' | b'[' | b']' | b':')
        }))
    .then(|| host.to_owned())
}

fn summarize(row: Transaction<'_>) -> Option<Entry> {
    let request = row.request?;
    let host = hostname(&request.url)?;
    // Unrecognized method strings must not become an arbitrary text channel.
    let method = [
        "GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH",
    ]
    .into_iter()
    .find(|m| request.method.eq_ignore_ascii_case(m))
    .unwrap_or("OTHER");
    let response = row.response.unwrap_or_default();
    let status = response
        .status
        .filter(|s| (100..=599).contains(s))
        .unwrap_or(0);
    // Prefer wire bytes. HAR represents unknown sizes with -1, while 0 is valid.
    let bytes = [
        response.transferred,
        response.body,
        response.content.and_then(|c| c.size),
    ]
    .into_iter()
    .flatten()
    .find_map(|n| u64::try_from(n).ok())
    .unwrap_or(0);
    Some(Entry {
        host,
        method: method.to_owned(),
        status: status as u16,
        dns_ms: row
            .timings
            .and_then(|t| t.dns)
            .filter(|ms| *ms >= 0.0 && ms.is_finite())
            .map(|ms| ms.round() as u64),
        ms: row.time.unwrap_or_default().max(0.0).round() as u64,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_summary_fields_survive() {
        let entries = parse(r#"{"log":{"entries":[{
            "time":12.6,
            "request":{"url":"https://user:secret@Example.ORG:443/secret?q=secret#secret","method":"post",
                       "cookies":[{"value":"secret"}],"headers":[{"value":"secret"}],"postData":{"text":"secret"}},
            "response":{"status":201,"_transferSize":250,"bodySize":160,"content":{"size":420,"text":"secret"}}
        }]}}"#).unwrap();
        let row = &entries[0];
        assert_eq!(row.host, "example.org");
        assert_eq!(row.method, "POST");
        assert_eq!((row.status, row.ms, row.bytes), (201, 13, 250));
        assert!(!format!("{row:?}").contains("secret"));
    }

    #[test]
    fn handles_missing_sizes_and_skips_non_network_schemes() {
        let entries = parse(
            r#"{"log":{"entries":[
          {"request":{"url":"file:///secret","method":"GET"}},
          {"request":{"url":"data:text/plain,secret","method":"GET"}},
          {"request":{"url":"wss://[::1]:9443/feed","method":"secret"},"time":-1,
           "response":{"status":101,"_transferSize":-1,"bodySize":-1,"content":{"size":31}}},
          {"request":{"url":"http:\/\/example.org\/secret","method":"GET"},
           "response":{"status":0,"bodySize":0,"content":{"size":12}}},
          {"request":{"url":"https://example.org/"}}
        ]}}"#,
        )
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].host, "[::1]");
        assert_eq!(entries[0].method, "OTHER");
        assert_eq!((entries[0].ms, entries[0].bytes), (0, 31));
        assert_eq!((entries[1].status, entries[1].bytes), (0, 0));
        assert_eq!((entries[2].status, entries[2].bytes), (0, 0));
    }

    #[test]
    fn limits_and_errors_do_not_disclose_input() {
        let row = r#"{"request":{"url":"https://example.org/"}}"#;
        let make = |n| format!(r#"{{"log":{{"entries":[{}]}}}}"#, vec![row; n].join(","));
        assert_eq!(parse(&make(1024)).unwrap().len(), 1024);
        assert!(parse(&make(1025)).is_err());
        assert!(parse(&" ".repeat(2 * 1024 * 1024 + 1)).is_err());
        assert!(
            !parse(r#"{"secret":"secret"}"#)
                .unwrap_err()
                .contains("secret")
        );
        assert!(parse(r#"{"log":{"entries":[]}}"#).is_err());
    }
}
