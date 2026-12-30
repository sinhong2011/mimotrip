//! Offline, password-authenticated configuration exchange. No OS settings,
//! executable core configs, vault state, logs or automatic network requests.
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD as B64, Engine as _};
use flate2::{
    Compression,
    read::{ZlibDecoder, ZlibEncoder},
};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, num::NonZeroU32};
use zeroize::{Zeroize, Zeroizing};

const PREFIX: &str = "mimotrip://config/v1/";
const MAGIC: &[u8; 4] = b"MQC1";
const SYNC_MAGIC: &[u8; 4] = b"MSS1";
const PART: usize = 950;
const MAX_PARTS: usize = 128;
const MAX_PLAIN: usize = 1024 * 1024;
/// Four version bytes, 16-byte salt, 12-byte nonce, JSON and a 16-byte tag.
pub const MAX_SYNC_BYTES: usize = MAX_PLAIN + 48;
const BAD: &str = "無效的加密設定碼。";
const MIXED: &str = "請勿混合不同批次的設定碼。";
const SIZE: &str = "設定太大，請分批分享。";
const INVALID: &str = "設定內容無效或不受支援。";
const PASSWORD: &str = "請輸入至少 10 個字元且不超過 128 位元組的密碼。";
const AUTH: &str = "密碼錯誤或設定碼已損壞。";
const FAILED: &str = "未能加密設定。";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize, Default, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub nodes: Vec<Node>,
    pub subscriptions: Vec<String>,
    pub groups: Vec<Group>,
    pub rules: Vec<String>,
    pub fallback: Option<String>,
    pub mode: Option<u8>,
    pub engine: Option<String>,
    pub selected: Option<usize>,
    /// A manual rule i is i, a group j is -1-j. Match desktop order by default.
    pub order: Option<Vec<i32>>,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    pub link: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    pub suffix: bool,
    pub enabled: bool,
    pub action: String,
    pub entries: Vec<String>,
}

impl Drop for Config {
    fn drop(&mut self) {
        for node in &mut self.nodes {
            node.link.zeroize();
            node.source.zeroize();
        }
        self.subscriptions.zeroize();
    }
}
fn safe(text: &str) -> bool {
    !text.trim().is_empty()
        && !text
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn valid_url(s: &str) -> bool {
    let Some((scheme, tail)) = s.split_once("://") else {
        return false;
    };
    let authority = tail.split(['/', '?', '#']).next().unwrap_or_default();
    scheme.eq_ignore_ascii_case("https")
        && !authority.is_empty()
        && !authority.contains('@')
        && s.len() <= 8192
        && safe(s)
        && !s.contains('\\')
        && !s.chars().any(char::is_whitespace)
        && url::Url::parse(s)
            .is_ok_and(|u| u.has_host() && u.username().is_empty() && u.password().is_none())
}
fn action(s: &str) -> bool {
    matches!(s, "PROXY" | "DIRECT" | "REJECT")
}
impl Node {
    pub fn parse(&self) -> Result<crate::subscription::Node> {
        if !safe(&self.name) || self.name.chars().count() > 256 || self.link.len() > 65536 {
            return Err(INVALID);
        }
        let mut n = if self.link.starts_with('{') {
            let v: serde_json::Value = serde_json::from_str(&self.link).map_err(|_| INVALID)?;
            if v.get("outbounds").is_some() || v.get("servers").is_some() {
                return Err(INVALID);
            }
            let mut parsed = crate::import(&self.link).map_err(|_| INVALID)?;
            if parsed.len() != 1 {
                return Err(INVALID);
            }
            parsed.remove(0)
        } else {
            crate::edit::replacement(&self.link).map_err(|_| INVALID)?
        };
        n.name = self.name.clone();
        Ok(n)
    }
}
impl Config {
    pub fn sequence(&self) -> Vec<i32> {
        self.order.clone().unwrap_or_else(|| {
            (0..self.rules.len() as i32)
                .chain((0..self.groups.len() as i32).map(|i| !i))
                .collect()
        })
    }
    fn validate(&mut self) -> Result<()> {
        let n = self.rules.len() + self.groups.len();
        if n + self.nodes.len() + self.subscriptions.len() == 0
            && self.fallback.is_none()
            && self.mode.is_none()
            && self.engine.is_none()
        {
            return Err(INVALID);
        }
        if self.nodes.len() > 8192
            || self.subscriptions.len() > 16
            || self.groups.len() > 16
            || self.rules.len() > 4096
        {
            return Err(SIZE);
        }
        if self.mode.is_some_and(|m| m > 2)
            || self.engine.as_deref().is_some_and(|e| {
                !matches!(e, "auto" | "xray" | "mihomo" | "sing-box" | "rust-lite")
            })
            || self.selected.is_some_and(|i| i >= self.nodes.len())
            || self
                .fallback
                .as_deref()
                .is_some_and(|s| s != "AUTO" && !action(s))
        {
            return Err(INVALID);
        }
        if let Some(seq) = &self.order {
            let mut v = seq.clone();
            v.sort_unstable();
            if !v
                .into_iter()
                .eq(-(self.groups.len() as i32)..self.rules.len() as i32)
            {
                return Err(INVALID);
            }
        }
        if self.subscriptions.iter().any(|s| !valid_url(s)) {
            return Err(INVALID);
        }
        for node in &mut self.nodes {
            if node
                .source
                .as_ref()
                .is_some_and(|s| !self.subscriptions.contains(s))
            {
                return Err(INVALID);
            }
            let parsed = node.parse()?;
            node.link.zeroize();
            node.link = parsed.outbound.to_string();
        }
        for row in &self.rules {
            if !safe(row)
                || row.contains('\u{feff}')
                || row.len() > 1024
                || crate::routing::shared(row).is_err()
            {
                return Err(INVALID);
            }
        }
        for group in &self.groups {
            if !safe(&group.name)
                || group.name.chars().count() > 32
                || !action(&group.action)
                || group.entries.is_empty()
                || group.entries.len() > 4096
            {
                return Err(INVALID);
            }
            for val in &group.entries {
                if !safe(val)
                    || val.trim() != val
                    || val.contains([',', '，', ';', '；', '%', '\\', '#'])
                    || val.len() > 512
                {
                    return Err(INVALID);
                }
                if val.parse::<std::net::IpAddr>().is_ok() {
                    continue;
                }
                let key = if val.contains('/') {
                    if val.contains(':') {
                        "IP-CIDR6"
                    } else {
                        "IP-CIDR"
                    }
                } else {
                    "DOMAIN"
                };
                crate::routing::validate(&format!("{key},{val},DIRECT")).map_err(|_| INVALID)?;
            }
        }
        Ok(())
    }
}
fn password_ok(s: &str) -> Result<()> {
    if s.len() > 128 || s.chars().count() < 10 || s.trim().is_empty() {
        Err(PASSWORD)
    } else {
        Ok(())
    }
}
fn key(password: &str, header: &[u8]) -> Result<(aead::LessSafeKey, aead::Nonce)> {
    password_ok(password)?;
    let mut k = Zeroizing::new([0u8; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        &header[4..20],
        password.as_bytes(),
        k.as_mut(),
    );
    let raw = aead::UnboundKey::new(&aead::AES_256_GCM, k.as_ref()).map_err(|_| FAILED)?;
    Ok((
        aead::LessSafeKey::new(raw),
        aead::Nonce::try_assume_unique_for_key(&header[20..32]).map_err(|_| BAD)?,
    ))
}
fn seal_packet(mut config: Config, password: &str, magic: &[u8; 4]) -> Result<Vec<u8>> {
    password_ok(password)?;
    config.validate()?;
    let plain = Zeroizing::new(serde_json::to_vec(&config).map_err(|_| INVALID)?);
    if plain.len() > MAX_PLAIN {
        return Err(SIZE);
    }
    let mut packet = Zeroizing::new(vec![0; 32]);
    packet[..4].copy_from_slice(magic);
    SystemRandom::new()
        .fill(&mut packet[4..])
        .map_err(|_| FAILED)?;
    if magic == MAGIC {
        ZlibEncoder::new(&plain[..], Compression::default())
            .read_to_end(&mut packet)
            .map_err(|_| FAILED)?;
    } else {
        // WebDAV stores a single encrypted file, independent of QR framing.
        packet.extend_from_slice(&plain);
    }
    let (header, body) = packet.split_at_mut(32);
    let (key, nonce) = key(password, header)?;
    let tag = key
        .seal_in_place_separate_tag(nonce, aead::Aad::from(&*header), body)
        .map_err(|_| FAILED)?;
    packet.extend_from_slice(tag.as_ref());
    Ok(std::mem::take(&mut *packet))
}

/// Encode an interoperable WebDAV sync file without applying QR frame limits.
pub fn seal_sync(config: Config, password: &str) -> Result<Vec<u8>> {
    seal_packet(config, password, SYNC_MAGIC)
}

pub fn seal(config: Config, password: &str) -> Result<Vec<String>> {
    let packet = seal_packet(config, password, MAGIC)?;
    let encoded = B64.encode(packet.as_slice());
    let count = encoded.len().div_ceil(PART);
    if count > MAX_PARTS {
        return Err(SIZE);
    }
    let id = B64.encode(&packet[4..16]);
    Ok((0..count)
        .map(|i| {
            let piece = &encoded[i * PART..encoded.len().min((i + 1) * PART)];
            format!("{PREFIX}{id}/{}/{count}/{piece}", i + 1)
        })
        .collect())
}

#[derive(Serialize)]
pub struct Collection {
    pub frames: Vec<String>,
    pub count: usize,
    pub complete: bool,
}
pub fn collect(frames: &[String]) -> Result<Collection> {
    if frames.is_empty() || frames.len() > MAX_PARTS * 2 {
        return Err(BAD);
    }
    let mut batch = None;
    let mut items = BTreeMap::new();
    let legal = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    for frame in frames {
        if frame.len() > 1024 {
            return Err(BAD);
        }
        let mut p = frame.strip_prefix(PREFIX).ok_or(BAD)?.split('/');
        let id = p.next().ok_or(BAD)?;
        let num = |s: &str| {
            s.parse::<usize>()
                .ok()
                .filter(|i| *i > 0 && *i <= MAX_PARTS && i.to_string() == s)
                .ok_or(BAD)
        };
        let i = num(p.next().ok_or(BAD)?)?;
        let count = num(p.next().ok_or(BAD)?)?;
        let piece = p.next().ok_or(BAD)?;
        if p.next().is_some()
            || !legal(id)
            || id.len() != 16
            || i > count
            || !legal(piece)
            || piece.len() > PART
            || (i < count && piece.len() != PART)
        {
            return Err(BAD);
        }
        if batch.replace((id, count)).is_some_and(|b| b != (id, count))
            || items.insert(i, frame).is_some_and(|prev| prev != frame)
        {
            return Err(MIXED);
        }
    }
    let count = batch.ok_or(BAD)?.1;
    Ok(Collection {
        count,
        complete: items.len() == count,
        frames: items.into_values().cloned().collect(),
    })
}
pub fn open(frames: &[String], password: &str) -> Result<Config> {
    let batch = collect(frames)?;
    if !batch.complete {
        return Err("尚未收齊設定碼。");
    }
    let encoded: String = batch
        .frames
        .iter()
        .filter_map(|s| s.rsplit('/').next())
        .collect();
    let mut packet = Zeroizing::new(B64.decode(&encoded).map_err(|_| BAD)?);
    if packet.len() <= 48
        || &packet[..4] != MAGIC
        || B64.encode(&packet[4..16]) != batch.frames[0][PREFIX.len()..PREFIX.len() + 16]
    {
        return Err(BAD);
    }
    let zipped = decrypt(&mut packet, password)?;
    let mut plain = Zeroizing::new(Vec::new());
    ZlibDecoder::new(zipped)
        .take(MAX_PLAIN as u64 + 1)
        .read_to_end(&mut plain)
        .map_err(|_| INVALID)?;
    if plain.len() > MAX_PLAIN {
        return Err(SIZE);
    }
    validated(&plain)
}

/// Authenticate the entire WebDAV file before parsing or using any settings.
pub fn open_sync(bytes: &[u8], password: &str) -> Result<Config> {
    if bytes.len() > MAX_SYNC_BYTES {
        return Err(SIZE);
    }
    if bytes.len() <= 48 || !bytes.starts_with(SYNC_MAGIC) {
        return Err(BAD);
    }
    let mut packet = Zeroizing::new(bytes.to_vec());
    validated(decrypt(&mut packet, password)?)
}

fn decrypt<'a>(packet: &'a mut [u8], password: &str) -> Result<&'a [u8]> {
    let (header, body) = packet.split_at_mut(32);
    let (key, nonce) = key(password, header)?;
    let plain = key
        .open_in_place(nonce, aead::Aad::from(&*header), body)
        .map_err(|_| AUTH)?;
    Ok(plain)
}

fn validated(plain: &[u8]) -> Result<Config> {
    if plain.first() != Some(&b'{') {
        return Err(INVALID);
    }
    let mut cfg: Config = serde_json::from_slice(plain).map_err(|_| INVALID)?;
    cfg.validate()?;
    Ok(cfg)
}

pub(super) fn command(op: &str, mut input: serde_json::Value) -> Result<serde_json::Value> {
    let password = Zeroizing::new(match input["password"].take() {
        serde_json::Value::String(p) => p,
        _ => String::new(),
    });
    let frames = || serde_json::from_value::<Vec<String>>(input["frames"].clone()).map_err(|_| BAD);
    match op {
        "sync_open" => {
            let data = input["data"].as_str().ok_or(BAD)?;
            if data.len() > MAX_SYNC_BYTES.div_ceil(3) * 4 {
                return Err(SIZE);
            }
            let bytes = BASE64_STANDARD.decode(data).map_err(|_| BAD)?;
            Ok(serde_json::json!({"config":open_sync(&bytes,&password)?}))
        }
        "sync_seal" => {
            let cfg = serde_json::from_value(input["config"].take()).map_err(|_| INVALID)?;
            let bytes = seal_sync(cfg, &password)?;
            Ok(serde_json::json!({"data":BASE64_STANDARD.encode(bytes)}))
        }
        "config_collect" => serde_json::to_value(collect(&frames()?)?).map_err(|_| BAD),
        "config_open" => Ok(serde_json::json!({"config":open(&frames()?,&password)?})),
        "config_seal" => {
            let cfg = serde_json::from_value(input["config"].take()).map_err(|_| INVALID)?;
            Ok(serde_json::json!({"frames":seal(cfg,&password)?}))
        }
        _ => Err(BAD),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const PASS: &str = "測試用密碼 only for tests";
    #[test]
    fn sync_file_exceeds_qr_capacity_and_roundtrips() {
        let mut cfg = Config::default();
        // Distinct names large enough to exhaust all 128 compressed QR frames.
        for i in 0..4096_u32 {
            let digest = ring::digest::digest(&ring::digest::SHA256, &i.to_le_bytes());
            let label: String = digest.as_ref()[..30]
                .iter()
                .map(|n| format!("{n:02x}"))
                .collect();
            cfg.rules.push(format!("DOMAIN,{label}.example.org,DIRECT"));
        }
        assert!(matches!(seal(cfg.clone(), PASS), Err(SIZE)));
        let data = seal_sync(cfg.clone(), PASS).unwrap();
        assert!(data.len() <= MAX_SYNC_BYTES && data.starts_with(SYNC_MAGIC));
        assert!(open_sync(&data, PASS).unwrap() == cfg);
    }

    #[test]
    fn sync_file_rejects_invalid_data_and_never_exposes_secrets() {
        let mut cfg = Config::default();
        cfg.subscriptions
            .push("https://feed.example.org/hidden".into());
        assert!(matches!(seal_sync(cfg.clone(), "short"), Err(PASSWORD)));
        let mut data = seal_sync(cfg.clone(), PASS).unwrap();
        assert!(!data.windows(6).any(|part| part == b"hidden"));
        assert_ne!(data, seal_sync(cfg.clone(), PASS).unwrap());
        assert!(matches!(open_sync(&data, "different password"), Err(AUTH)));
        assert!(matches!(open_sync(&data[..48], PASS), Err(BAD)));
        assert!(matches!(
            open_sync(&vec![0; MAX_SYNC_BYTES + 1], PASS),
            Err(SIZE)
        ));
        data[32] ^= 1;
        assert!(matches!(open_sync(&data, PASS), Err(AUTH)));
        data[..4].copy_from_slice(MAGIC);
        assert!(matches!(open_sync(&data, PASS), Err(BAD)));
        cfg.rules.push("MATCH,REJECT".into());
        assert!(matches!(seal_sync(cfg, PASS), Err(INVALID)));
    }

    #[test]
    fn authenticated_multipart_collects_out_of_order_rejects_damage_and_mixups() {
        let mut cfg = Config::default();
        cfg.subscriptions
            .push("https://feed.example.test/hidden-token".into());
        for i in 0..260 {
            cfg.rules
                .push(format!("DOMAIN,{}.example.test,PROXY", i * 7369));
        }
        let a = seal(cfg.clone(), PASS).unwrap();
        let b = seal(cfg.clone(), PASS).unwrap();
        assert!(a.len() > 1 && a.len() < MAX_PARTS && a != b);
        assert!(a.iter().all(|f| f.len() <= 1024
            && !f.contains("hidden-token")
            && !f.contains("example.test")));
        let mut unordered = a.clone();
        unordered.reverse();
        unordered.push(a[0].clone());
        assert!(open(&unordered, PASS).unwrap() == cfg);
        assert!(matches!(open(&a[..1], PASS), Err("尚未收齊設定碼。")));
        assert!(matches!(open(&a, "wrong password"), Err(AUTH)));
        assert!(matches!(collect(&[a[0].clone(), b[1].clone()]), Err(MIXED)));
        let mut tampered = a.clone();
        let part = &mut tampered[0];
        let last = part.pop().unwrap();
        part.push(if last == 'A' { 'B' } else { 'A' });
        assert!(matches!(open(&tampered, PASS), Err(AUTH)));
        assert!(matches!(
            collect(&[a[0].clone(), tampered[0].clone()]),
            Err(MIXED)
        ));
    }
    #[test]
    fn bounds_and_portability_are_enforced_before_export() {
        let mut c = Config::default();
        c.mode = Some(1);
        assert!(matches!(seal(c.clone(), "short"), Err(PASSWORD)));
        for u in [
            "http://example.test/token",
            concat!("https://", "other@", "example.test/a"),
            "file:///tmp/test",
            "https://example.test/\nfoo",
        ] {
            c.subscriptions = vec![u.into()];
            assert!(c.validate().is_err());
        }
        c.subscriptions.clear();
        c.rules = vec!["MATCH,DIRECT".into()];
        assert!(c.validate().is_err());
        c.rules = vec!["DOMAIN,example.test,DIRECT\nMATCH,PROXY".into()];
        assert!(c.validate().is_err());
        c.rules = vec!["DOMAIN,example.test,DIRECT".into()];
        c.order = Some(vec![1]);
        assert!(c.validate().is_err());
        c.order = None;
        c.selected = Some(0);
        assert!(c.validate().is_err());
        for t in [
            "/0/1/x",
            "/1/129/x",
            "/2/1/x",
            "/1/2/short",
            "/1/1/abc/xyz",
            "/1/1/foo?x",
        ] {
            assert!(collect(&[format!("{PREFIX}aaaaaaaaaaaaaaaa{t}")]).is_err());
        }
    }
}
