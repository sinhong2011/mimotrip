//! Map annotations from the local V2Fly GeoIPList. Keep a sparse index on
//! the map worker, not the complete set of networks or an open file handle.
use crate::components;
use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::File,
    io::{self, BufReader, Read, Seek, SeekFrom},
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    time::SystemTime,
};

type Country = [u8; 2];
const MAX_FILE: u64 = 256 << 20;
const MAX_BLOCKS: usize = 16_384;
const BLOCK_ROWS: usize = 256;
const CACHE: usize = 6144;
const BATCH: usize = 5200;

#[derive(PartialEq)]
struct Source {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
    managed: bool,
}

impl Source {
    fn local(root: &Path, managed: bool) -> Option<Self> {
        if !root.is_absolute()
            || root.to_string_lossy().starts_with("\\\\")
            || root.to_string_lossy().starts_with("//")
            || !root.symlink_metadata().ok()?.is_dir()
        {
            return None;
        }
        let path = root.join("geoip.dat");
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || !(1..=MAX_FILE).contains(&meta.len()) {
            return None;
        }
        Some(Self {
            path,
            size: meta.len(),
            modified: meta.modified().ok()?,
            managed,
        })
    }

    fn find() -> Option<Self> {
        if let Some(dir) = env::var_os("MIMOTRIP_GEO_DIR") {
            return Self::local(Path::new(&dir), false);
        }
        if let Ok(exe) = env::current_exe()
            && let Some(dir) = exe.parent()
        {
            for path in [dir.join("cores/geo"), dir.join("geo")] {
                if let Some(src) = Self::local(&path, false) {
                    return Some(src);
                }
            }
            if cfg!(target_os = "macos")
                && dir.ends_with("Contents/MacOS")
                && let Some(src) = Self::local(&dir.parent()?.join("Resources/geo"), false)
            {
                return Some(src);
            }
        }
        let file = components::cached(components::GEOIP)?;
        Self::local(file.parent()?, true)
    }
}

// The first 96 bits of mapped IPv4 ranges keep the two address families apart.
fn global(ip: IpAddr) -> Option<u128> {
    match ip.to_canonical() {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            if v.is_private()
                || v.is_documentation()
                || v.is_link_local()
                || v.is_loopback()
                || matches!(a, 0 | 224..=255)
                || matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
            {
                return None;
            }
            Some(v.to_ipv6_mapped().to_bits())
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            if !(0x2000..=0x3fff).contains(&a)
                || matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
            {
                return None;
            }
            Some(v.to_bits())
        }
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn varint(r: &mut impl Read) -> io::Result<u64> {
    let mut value = 0;
    for shift in (0..35).step_by(7) {
        let mut b = [0];
        r.read_exact(&mut b)?;
        value |= u64::from(b[0] & 127) << shift;
        if b[0] < 128 {
            return Ok(value);
        }
    }
    Err(invalid())
}

// GeoIP.cidr (field 2) contains the network bytes (field 1) and prefix (field 2).
// Accept the standard V2Fly format only. A reverse-match country list or a
// truncated prefix must never turn into a plausible geographical result.
fn range(r: &mut impl Read) -> io::Result<(u128, u128)> {
    if varint(r)? != 18 {
        return Err(invalid());
    }
    let len = varint(r)?;
    if len > 21 {
        return Err(invalid());
    }
    let mut msg = r.take(len);
    if varint(&mut msg)? != 10 {
        return Err(invalid());
    }
    let (base, extra) = match varint(&mut msg)? {
        4 => {
            let mut raw = [0; 4];
            msg.read_exact(&mut raw)?;
            (Ipv4Addr::from(raw).to_ipv6_mapped().to_bits(), 96)
        }
        16 => {
            let mut raw = [0; 16];
            msg.read_exact(&mut raw)?;
            (u128::from_be_bytes(raw), 0)
        }
        _ => return Err(invalid()),
    };
    if varint(&mut msg)? != 16 {
        return Err(invalid());
    }
    let prefix = varint(&mut msg)?;
    if msg.limit() != 0 || prefix == 0 || prefix + extra > 128 {
        return Err(invalid());
    }
    let mask = u128::MAX << (128 - prefix - extra);
    Ok((base & mask, base | !mask))
}

struct Block {
    start: u128,
    end: u128,
    offset: u32,
    length: u16,
    country: Country,
}

fn index(src: &Source) -> io::Result<Vec<Block>> {
    if src.managed {
        components::verify(components::GEOIP, &src.path).map_err(|_| invalid())?;
    }
    let mut reader = BufReader::new(File::open(&src.path)?).take(src.size);
    let mut blocks = Vec::new();
    let mut records = 0;
    while reader.limit() != 0 {
        records += 1;
        if records > 4096 || varint(&mut reader)? != 10 {
            return Err(invalid());
        }
        let len = varint(&mut reader)?;
        if len > reader.limit() {
            return Err(invalid());
        }
        let after = src.size - reader.limit() + len;
        let mut record = (&mut reader).take(len);
        if varint(&mut record)? != 10 {
            return Err(invalid());
        }
        let n = varint(&mut record)?;
        if !(1..=512).contains(&n) {
            return Err(invalid());
        }
        let mut label = [0; 512];
        let label = &mut label[..n as usize];
        record.read_exact(label)?;
        label.make_ascii_uppercase();
        if n != 2 || !label.iter().all(u8::is_ascii_uppercase) || label == b"ZZ" {
            io::copy(&mut record, &mut io::sink())?;
            continue;
        }
        let country = [label[0], label[1]];
        while record.limit() != 0 {
            if blocks.len() >= MAX_BLOCKS {
                return Err(invalid());
            }
            let before = record.limit();
            let mut start = u128::MAX;
            let mut end = 0;
            for _ in 0..BLOCK_ROWS {
                let (lo, hi) = range(&mut record)?;
                start = start.min(lo);
                end = end.max(hi);
                if record.limit() == 0 {
                    break;
                }
            }
            let length = before - record.limit();
            if length > BLOCK_ROWS as u64 * 24 {
                return Err(invalid());
            }
            blocks.push(Block {
                start,
                end,
                offset: (after - before) as u32,
                length: length as u16,
                country,
            });
        }
    }
    if blocks.is_empty() {
        return Err(invalid());
    }
    Ok(blocks)
}

#[derive(Default)]
struct Hit {
    specificity: u32,
    country: Option<Country>,
}

fn resolve(src: &Source, blocks: &[Block], wanted: &mut BTreeMap<u128, Hit>) -> io::Result<()> {
    let mut file = File::open(&src.path)?;
    let mut buffer = [0; BLOCK_ROWS * 24];
    // A valid country database has few overlaps. A malformed custom database
    // repeating broad prefixes must not multiply every prefix by every IP.
    let mut budget = wanted.len() * 256;
    for b in blocks {
        if wanted.range(b.start..=b.end).next().is_none() {
            continue;
        }
        file.seek(SeekFrom::Start(u64::from(b.offset)))?;
        let data = &mut buffer[..usize::from(b.length)];
        file.read_exact(data)?;
        let mut input = &data[..];
        while !input.is_empty() {
            let (lo, hi) = range(&mut input)?;
            let specificity = (lo ^ hi).leading_zeros();
            for hit in wanted.range_mut(lo..=hi).map(|(_, v)| v) {
                budget = budget.checked_sub(1).ok_or_else(invalid)?;
                if specificity > hit.specificity {
                    hit.specificity = specificity;
                    hit.country = Some(b.country);
                } else if specificity == hit.specificity && hit.country != Some(b.country) {
                    hit.country = None;
                }
            }
        }
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Geo {
    source: Option<Source>,
    blocks: Vec<Block>,
    known: HashMap<u128, Option<Country>>,
}

impl Geo {
    pub(super) fn available(&self) -> bool {
        !self.blocks.is_empty()
    }

    /// Worker only. Supports a full node list plus the current flow snapshot.
    /// Keys preserve caller address formatting including IPv4-mapped IPv6.
    pub(super) fn lookup_many(&mut self, ips: &[IpAddr]) -> HashMap<IpAddr, String> {
        self.lookup_from(Source::find(), ips)
    }

    fn lookup_from(&mut self, src: Option<Source>, ips: &[IpAddr]) -> HashMap<IpAddr, String> {
        if self.source != src {
            // Remember an invalid source until replacement, too. Don't keep
            // re-hashing or indexing a corrupt file on the refresh timer.
            self.known.clear();
            self.source = src;
            self.blocks = self
                .source
                .as_ref()
                .and_then(|s| index(s).ok())
                .unwrap_or_default();
        }
        let Some(src) = self.source.as_ref().filter(|_| self.available()) else {
            return HashMap::new();
        };
        let items = ips
            .iter()
            .take(BATCH)
            .filter_map(|&ip| Some((ip, global(ip)?)));
        let mut wanted: BTreeMap<_, _> = items
            .clone()
            .filter(|(_, k)| !self.known.contains_key(k))
            .map(|(_, k)| (k, Hit::default()))
            .collect();
        if !wanted.is_empty() {
            if resolve(src, &self.blocks, &mut wanted).is_err() {
                self.blocks = Vec::new();
                self.known.clear();
                return HashMap::new();
            }
            if self.known.len() + wanted.len() > CACHE {
                let active: std::collections::HashSet<_> = items.clone().map(|(_, k)| k).collect();
                self.known.retain(|key, _| active.contains(key));
            }
            self.known
                .extend(wanted.into_iter().map(|(k, v)| (k, v.country)));
        }
        items
            .filter_map(|(ip, k)| {
                let code = self.known.get(&k)?.as_ref()?;
                Some((ip, std::str::from_utf8(code).ok()?.to_owned()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(code: &str, ip: &str, prefix: u8) -> Vec<u8> {
        let raw = match ip.parse::<IpAddr>().unwrap() {
            IpAddr::V4(ip) => ip.octets().to_vec(),
            IpAddr::V6(ip) => ip.octets().to_vec(),
        };
        let mut cidr = vec![10, raw.len() as u8];
        cidr.extend(raw);
        cidr.push(16);
        if prefix == 128 {
            cidr.extend([128, 1]);
        } else {
            cidr.push(prefix);
        }
        let mut row = vec![10, code.len() as u8];
        row.extend(code.as_bytes());
        row.extend([18, cidr.len() as u8]);
        row.extend(cidr);
        let mut data = vec![10, row.len() as u8];
        data.extend(row);
        data
    }

    #[test]
    fn country_lookup_prefers_more_specific_prefix_and_skips_non_countries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("geoip.dat");
        let contents = [
            fixture("PRIVATE", "8.0.0.0", 8),
            fixture("US", "8.8.0.0", 16),
            fixture("jp", "8.8.8.0", 24),
            fixture("FR", "8.8.8.16", 32),
            fixture("DE", "8.8.8.16", 32),
            fixture("ZZ", "1.1.1.0", 24),
            fixture("GB", "2606:4700::", 32),
            fixture("TW", "2606:4700::1", 128),
        ]
        .concat();
        fs::write(&path, contents).unwrap();
        let mut geo = Geo::default();
        let ips = [
            "8.8.8.1",
            "8.8.9.255",
            "8.8.8.16",
            "::ffff:8.8.8.8",
            "1.1.1.1",
            "2606:4700::2",
            "2606:4700::1",
            "8.1.1.1",
        ]
        .map(|s| s.parse().unwrap());
        let lookup = |g: &mut Geo| g.lookup_from(Source::local(dir.path(), false), &ips);
        let first = lookup(&mut geo);
        assert!(geo.available());
        assert_eq!(first.len(), 5);
        for (i, c) in [(0, "JP"), (1, "US"), (3, "JP"), (5, "GB"), (6, "TW")] {
            assert_eq!(first[&ips[i]], c);
        }
        assert_eq!(lookup(&mut geo), first);
        fs::write(&path, fixture("AU", "8.8.0.0", 16)).unwrap();
        assert_eq!(lookup(&mut geo)[&ips[0]], "AU");
        fs::remove_file(&path).unwrap();
        assert!(lookup(&mut geo).is_empty());
        assert!(!geo.available());
    }

    #[test]
    fn no_pin_for_private_link_local_documentation_or_malformed_cidrs() {
        for ip in [
            "10.0.0.1",
            "192.168.1.10",
            "127.0.0.1",
            "100.64.0.1",
            "192.0.2.5",
            "169.254.1.1",
            "198.18.0.1",
            "203.0.113.1",
            "240.0.0.1",
            "::",
            "::1",
            "::ffff:10.0.0.2",
            "fc00::1",
            "fe80::1",
            "ff00::1",
            "2001:db8::1",
            "3fff::1",
        ] {
            assert_eq!(global(ip.parse().unwrap()), None, "{ip}");
        }
        let dir = tempfile::tempdir().unwrap();
        for bad in [
            vec![10, 255, 255, 255, 255, 255],
            fixture("US", "8.8.8.8", 33),
            vec![10, 50, 10, 2, b'U', b'S'],
            vec![10, 0],
        ] {
            fs::write(dir.path().join("geoip.dat"), bad).unwrap();
            let src = Source::local(dir.path(), false).unwrap();
            assert!(index(&src).is_err());
        }
    }

    #[test]
    fn batch_of_five_thousand_and_cache_eviction_are_bounded() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("geoip.dat"), fixture("JP", "8.0.0.0", 8)).unwrap();
        let mut geo = Geo::default();
        for base in [0, 3000] {
            let ips: Vec<IpAddr> = (base..base + 5000)
                .map(|k| Ipv4Addr::from(0x0800_0000u32 + k).into())
                .collect();
            let result = geo.lookup_from(Source::local(dir.path(), false), &ips);
            assert_eq!(result.len(), 5000);
            assert!(geo.known.len() <= CACHE);
        }
    }

    #[test]
    fn repeated_broad_prefixes_do_not_expand_into_an_unbounded_lookup() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("geoip.dat"),
            fixture("JP", "8.0.0.0", 8).repeat(257),
        )
        .unwrap();
        let mut geo = Geo::default();
        let batch = ["8.8.8.8".parse().unwrap()];
        assert!(
            geo.lookup_from(Source::local(dir.path(), false), &batch)
                .is_empty()
        );
        assert!(!geo.available());
    }

    #[test]
    fn local_distribution_if_present_decodes_without_dns_or_network() {
        let Some(src) = Source::local(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("dist/cores/geo")
                .as_path(),
            false,
        ) else {
            return;
        };
        let batch = ["8.8.8.8", "2606:4700:4700::1111", "192.0.2.5"].map(|ip| ip.parse().unwrap());
        let mut geo = Geo::default();
        let start = std::time::Instant::now();
        let result = geo.lookup_from(Some(src), &batch);
        println!(
            "{} blocks, {} allocated bytes, loaded and queried in {:?}",
            geo.blocks.len(),
            geo.blocks.capacity() * std::mem::size_of::<Block>(),
            start.elapsed()
        );
        assert!(geo.available());
        assert!(result.contains_key(&batch[0]));
        assert!(result.contains_key(&batch[1]));
        assert!(!result.contains_key(&batch[2]));
    }
}
