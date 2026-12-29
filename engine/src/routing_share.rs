//! Portable rule exchange. Local-only desktop rows are never exported.
//! Existing input comes from a validated profile, and desktop must run
//! policy::validate again on the combined result before committing it.
use super::parse_line;
use std::{collections::HashMap, net::IpAddr};

fn rows(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .map(|(n, s)| (n + 1, s.trim()))
        .filter(|(_, s)| !s.is_empty() && !s.starts_with('#'))
}

fn local(line: &str) -> bool {
    matches!(
        line.split(',')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_uppercase()
            .as_str(),
        "MATCH" | "GEOIP" | "GEOSITE" | "PROCESS-NAME" | "PROCESS-PATH"
    )
}

fn key(n: usize, line: &str) -> Result<(String, &'static str), String> {
    let (field, mut pattern, tag) =
        parse_line(line).map_err(|why| format!("規則第 {n} 行{why}"))?;
    if field == "ip"
        && let Some((addr, bits)) = pattern.split_once('/')
        && let Ok(addr) = addr.parse::<IpAddr>()
    {
        pattern = format!("{addr}/{bits}");
    }
    // Domain keywords cannot contain ':' and are distinct from full: and domain:.
    Ok((pattern, tag))
}

pub fn shared(rules: &str) -> Result<String, String> {
    let mut lines = Vec::new();
    for (n, line) in rows(rules).filter(|(_, s)| !local(s)) {
        key(n, line)?;
        lines.push(line);
    }
    if lines.is_empty() {
        return Err("目前沒有可共用的規則。".into());
    }
    let output = lines.join("\n");
    if output.len() > 128 * 1024 || lines.len() > 4096 {
        return Err("共用規則最多 128 KiB、4096 條。".into());
    }
    Ok(output)
}

pub fn merge(existing: &str, incoming: &str) -> Result<String, String> {
    if incoming.len() > 128 * 1024 || existing.len() > 256 * 1024 {
        return Err("匯入檔案最多 128 KiB，本機規則最多 256 KiB。".into());
    }
    let mut index = HashMap::new();
    let mut count = 0;
    let mut position = None;
    for (n, line) in rows(existing) {
        count += 1;
        if local(line) {
            if line
                .split(',')
                .next()
                .unwrap()
                .trim()
                .eq_ignore_ascii_case("MATCH")
            {
                position = Some(n - 1);
            }
        } else {
            let (name, tag) = key(n, line)?;
            index.entry(name).or_insert(tag);
        }
    }
    let mut additions = Vec::new();
    let mut read = 0;
    for (n, line) in rows(incoming) {
        read += 1;
        let (name, tag) = key(n, line)?;
        match index.insert(name, tag) {
            None => additions.push(line),
            Some(old) if old == tag => (),
            _ => return Err(format!("匯入第 {n} 行與相同條件的動作衝突，請先調整規則。")),
        }
    }
    if read == 0 {
        return Err("找不到可匯入的共用規則。".into());
    }
    if read > 4096 || count + additions.len() > 4096 {
        return Err("最多支援 4096 條自訂規則。".into());
    }
    if additions.is_empty() {
        return Ok(existing.to_owned());
    }
    let mut all: Vec<_> = existing.trim_start_matches('\u{feff}').lines().collect();
    let offset = position.unwrap_or(all.len());
    all.splice(offset..offset, additions);
    let result = all.join("\n");
    if result.len() > 256 * 1024 {
        return Err("合併後的規則超過 256 KiB。".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_is_ordered_and_idempotent() {
        let original = "# note\nPROCESS-NAME,app,PROXY\nDOMAIN,foo.test,REJECT\nGEOSITE,lab,DIRECT\nMATCH,DIRECT";
        let inc = "\u{feff}# secret\r\ndomain,FOO.test.,BLOCK\r\nDOMAIN-SUFFIX,foo.test,PROXY\nIP-CIDR6,::1/128,DIRECT\nIP-CIDR6,0:0:0:0:0:0:0:1/128,DIRECT";
        let full = merge(original, inc).unwrap();
        assert!(
            full.ends_with("DOMAIN-SUFFIX,foo.test,PROXY\nIP-CIDR6,::1/128,DIRECT\nMATCH,DIRECT")
        );
        let outgoing = shared(&full).unwrap();
        assert_eq!(
            outgoing,
            "DOMAIN,foo.test,REJECT\nDOMAIN-SUFFIX,foo.test,PROXY\nIP-CIDR6,::1/128,DIRECT"
        );
        assert_eq!(merge(&full, &outgoing).unwrap(), full);
        for bad in [
            "DOMAIN,foo.test,DIRECT",
            "MATCH,PROXY",
            "GEOIP,TW,DIRECT",
            "# none",
            "foo.test",
            "DOMAIN,x.test,PROXY\nDOMAIN,X.test,REJECT",
        ] {
            assert!(merge(original, bad).is_err());
        }
    }
}
