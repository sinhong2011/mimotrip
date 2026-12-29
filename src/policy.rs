//! Desktop-only routing extensions. Keep shared mobile and standard profiles unchanged.
use mimo_engine::{Engine, Plan, Request, routing};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    env, fs,
    io::{self, BufReader, Read, Seek},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

type Result<T> = std::result::Result<T, String>;

fn lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let line = line.trim();
            (!line.is_empty() && !line.starts_with('#')).then_some((i + 1, line))
        })
}

fn contains(text: &str, kinds: &[&str]) -> bool {
    lines(text).any(|(_, line)| {
        let first = line.split(',').next().unwrap_or("").trim();
        kinds.iter().any(|kind| first.eq_ignore_ascii_case(kind))
    })
}

pub fn needs_process(text: &str) -> bool {
    contains(text, &["PROCESS-NAME", "PROCESS-PATH"])
}

pub fn needs_geo(text: &str) -> bool {
    contains(text, &["GEOIP", "GEOSITE"])
}

fn advanced(text: &str) -> bool {
    needs_process(text) || needs_geo(text) || contains(text, &["MATCH"])
}

fn label(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value.bytes().any(|b| b.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !value.contains("..")
}

fn process(value: &str, path: bool) -> bool {
    if value.is_empty()
        || value.len() > 4096
        || value.contains(['*', '?', '"', '|', '<', '>'])
        || value.chars().any(char::is_control)
        || matches!(value, "." | "..")
    {
        return false;
    }
    if !path {
        return value.len() <= 255 && !value.contains([':', '/', '\\']);
    }
    let p = Path::new(value);
    p.is_absolute()
        && p.file_name().is_some()
        && !value.ends_with(['/', '\\'])
        && !value.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
        && !value.starts_with('\\')
        && !value.starts_with("//")
        && (!cfg!(windows) || !value[2..].contains(':'))
}

struct Rule {
    kind: String,
    value: String,
    tag: &'static str,
}

fn parse(text: &str) -> Result<Vec<Rule>> {
    if text.len() > 256 * 1024 {
        return Err("規則文字超過 256 KiB".into());
    }
    let mut result = Vec::new();
    let mut finished = false;
    for (idx, line) in lines(text) {
        let invalid = |why: &str| format!("規則第 {idx} 行{why}");
        if finished {
            return Err(invalid("在 MATCH 之後，永遠不會生效"));
        }
        if result.len() == 4096 {
            return Err("最多支援 4096 條自訂規則".into());
        }
        let mut parts = line.split(',').map(str::trim);
        let kind = parts.next().unwrap_or_default().to_ascii_uppercase();
        let value = if kind == "MATCH" {
            ""
        } else {
            parts.next().unwrap_or_default()
        };
        let tag = match parts
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase()
            .as_str()
        {
            "DIRECT" => "direct",
            "PROXY" => "proxy",
            "REJECT" | "BLOCK" => "reject",
            _ => return Err(invalid("的動作必須是 DIRECT、PROXY 或 REJECT")),
        };
        if parts.next().is_some() {
            return Err(invalid("有多餘的欄位"));
        }
        let value = match kind.as_str() {
            "MATCH" => {
                finished = true;
                String::new()
            }
            "PROCESS-NAME" | "PROCESS-PATH" => {
                if !process(value, kind == "PROCESS-PATH") {
                    return Err(invalid("需要完整執行檔名稱或本機絕對路徑，不接受萬用字元"));
                }
                value.to_owned()
            }
            "GEOIP" | "GEOSITE" => {
                let mut names = value.split('@');
                let list = names.next().unwrap_or_default();
                // V2Fly names include geolocation-!cn. Do not interpret a
                // leading '!' as an implicit negation operator.
                let valid = label(list)
                    || (kind == "GEOSITE"
                        && list.len() <= 128
                        && list
                            .split_once("-!")
                            .is_some_and(|(name, except)| label(name) && label(except)));
                if !valid || names.any(|attr| kind == "GEOIP" || !label(attr)) {
                    return Err(invalid("的地理資料集代碼或屬性無效"));
                }
                value.to_ascii_lowercase()
            }
            _ => {
                // Reuse the shared compiler's domain/IDNA, keyword and CIDR validation.
                routing::validate(line)
                    .map_err(|e| e.replacen("第 1 行", &format!("第 {idx} 行"), 1))?;
                match kind.as_str() {
                    "DOMAIN" | "DOMAIN-SUFFIX" => url::Host::parse(value)
                        .map_err(|_| invalid("的網域無效"))?
                        .to_string()
                        .trim_end_matches('.')
                        .to_owned(),
                    "DOMAIN-KEYWORD" => value.to_ascii_lowercase(),
                    _ => value.to_owned(),
                }
            }
        };
        result.push(Rule { kind, value, tag });
    }
    Ok(result)
}

pub fn validate(text: &str) -> Result<()> {
    if advanced(text) {
        parse(text).map(drop)
    } else {
        routing::validate(text)
    }
}

impl Rule {
    fn mihomo(&self) -> String {
        let target = match self.tag {
            "direct" => "DIRECT",
            "reject" => "REJECT",
            _ => "relay",
        };
        if self.kind == "MATCH" {
            return format!("MATCH,{target}");
        }
        // GeoIP and CIDR should never cause a resolver lookup just to match.
        let suffix = if self.kind.starts_with("IP-CIDR") || self.kind == "GEOIP" {
            ",no-resolve"
        } else {
            ""
        };
        format!("{},{},{target}{suffix}", self.kind, self.value)
    }
    fn xray(&self) -> Value {
        let mut r = json!({"type":"field","outboundTag":self.tag});
        let v = &self.value;
        match self.kind.as_str() {
            "MATCH" => r["network"] = "tcp,udp".into(),
            "GEOIP" => r["ip"] = json!([format!("geoip:{v}")]),
            "GEOSITE" => r["domain"] = json!([format!("geosite:{v}")]),
            "PROCESS-NAME" | "PROCESS-PATH" => r["process"] = json!([v]),
            "IP-CIDR" | "IP-CIDR6" => r["ip"] = json!([v]),
            "DOMAIN" => r["domain"] = json!([format!("full:{v}")]),
            "DOMAIN-SUFFIX" => r["domain"] = json!([format!("domain:{v}")]),
            "DOMAIN-KEYWORD" => r["domain"] = json!([v]),
            _ => unreachable!(),
        }
        r
    }
}

// On Darwin 27, mihomo 1.19.36 reports "process not found" for a live local
// socket. Both positive and negative rules silently fall through to MATCH.
fn mihomo_process_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::utsname>::uninit();
        // SAFETY: uname fills the supplied structure and terminates release on success.
        let major = unsafe {
            if libc::uname(info.as_mut_ptr()) != 0 {
                return false;
            }
            std::ffi::CStr::from_ptr(info.assume_init_ref().release.as_ptr())
        };
        major
            .to_str()
            .ok()
            .and_then(|v| v.split('.').next()?.parse::<u32>().ok())
            .is_some_and(|v| v < 27)
    }
    #[cfg(not(target_os = "macos"))]
    true
}

pub fn plan(req: &Request<'_>, tun: bool) -> Result<Plan> {
    compile(req, tun, mihomo_process_supported())
}

fn compile(req: &Request<'_>, tun: bool, mihomo_process: bool) -> Result<Plan> {
    if req.mode != 1 || !advanced(req.rules) {
        return req.plan();
    }
    let rules = parse(req.rules)?;
    let mut allowed = Engine::Mihomo.mask() | if tun { 0 } else { Engine::Xray.mask() };
    if !mihomo_process && needs_process(req.rules) {
        if tun
            || req.selection.0 == Some(Engine::Mihomo)
            || req.available & Engine::Xray.mask() == 0
        {
            return Err("此版 macOS 的 mihomo 無法可靠辨識程式。請關閉 TUN 並使用 Xray-core，或移除程式規則。".into());
        }
        allowed = Engine::Xray.mask();
    }
    if req.available & allowed == 0 || req.selection.0.is_some_and(|e| e.mask() & allowed == 0) {
        return Err(if tun {
            "TUN 進階規則需要 mihomo"
        } else {
            "進階規則需要 mihomo 或 Xray-core"
        }
        .into());
    }
    let mut plan = Request {
        node: req.node,
        mode: 1,
        rules: "",
        inbound: req.inbound,
        selection: req.selection,
        available: req.available & allowed,
        xray_stats: req.xray_stats,
    }
    .plan()?;
    let cfg = &mut plan.config;
    let catch_all = rules.last().is_some_and(|r| r.kind == "MATCH");
    match plan.engine {
        Engine::Mihomo => {
            let mut ordered = rules
                .iter()
                .map(|r| Value::String(r.mihomo()))
                .collect::<Vec<_>>();
            if !catch_all {
                ordered.append(cfg["rules"].as_array_mut().ok_or("mihomo 規則缺失")?);
            }
            cfg["rules"] = Value::Array(ordered);
            if needs_process(req.rules) {
                cfg["find-process-mode"] = "strict".into();
            }
            if needs_geo(req.rules) {
                cfg["geodata-mode"] = true.into();
                cfg["geodata-loader"] = "memconservative".into();
                cfg["geo-auto-update"] = false.into();
                // Mihomo otherwise retries a download even on invalid local files.
                cfg["geox-url"] = json!({"geoip":"","geosite":"","mmdb":"","asn":""});
            }
        }
        Engine::Xray => {
            let mut ordered = rules.iter().map(Rule::xray).collect::<Vec<_>>();
            if !catch_all {
                ordered.append(
                    cfg["routing"]["rules"]
                        .as_array_mut()
                        .ok_or("Xray 規則缺失")?,
                );
            }
            cfg["routing"]["rules"] = Value::Array(ordered);
            if rules.iter().any(|r| r.tag == "reject") {
                cfg["outbounds"]
                    .as_array_mut()
                    .ok_or("Xray 出站缺失")?
                    .push(json!({"tag":"reject","protocol":"blackhole"}));
            }
            // Preserve AsIs even for GeoIP: never resolve the destination for routing.
            debug_assert_eq!(cfg["routing"]["domainStrategy"], "AsIs");
        }
        _ => return Err("目前核心不支援進階分流".into()),
    }
    Ok(plan)
}

fn required(engine: Engine, config: &Value) -> [BTreeSet<String>; 2] {
    let mut sets: [BTreeSet<String>; 2] = Default::default();
    if engine == Engine::Mihomo {
        for line in config["rules"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let mut parts = line.split(',');
            match (parts.next(), parts.next()) {
                (Some("GEOIP"), Some(name)) if !name.eq_ignore_ascii_case("lan") => {
                    sets[0].insert(name.to_ascii_uppercase());
                }
                (Some("GEOSITE"), Some(name)) => {
                    sets[1].insert(name.split('@').next().unwrap().to_ascii_uppercase());
                }
                _ => {}
            }
        }
        // Mihomo itself verifies both formats by opening the CN list first.
        for set in &mut sets {
            if !set.is_empty() {
                set.insert("CN".into());
            }
        }
    } else if engine == Engine::Xray {
        for rule in config["routing"]["rules"].as_array().into_iter().flatten() {
            for (idx, field, prefix) in [(0, "ip", "geoip:"), (1, "domain", "geosite:")] {
                for v in rule[field]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if let Some(name) = v.strip_prefix(prefix) {
                        sets[idx].insert(name.split('@').next().unwrap().to_ascii_uppercase());
                    }
                }
            }
        }
    }
    sets
}

fn geo_root(exe: &Path) -> Result<PathBuf> {
    let root = if let Some(dir) = env::var_os("MIMOTRIP_GEO_DIR") {
        PathBuf::from(dir)
    } else {
        let dir = exe.parent().ok_or("找不到核心目錄")?;
        let mut root = dir.join("geo");
        if cfg!(target_os = "macos") && !root.exists() && dir.ends_with("Contents/MacOS") {
            root = dir.parent().ok_or("找不到資源目錄")?.join("Resources/geo");
        }
        root
    };
    if !root.is_absolute()
        || root.to_string_lossy().starts_with("\\\\")
        || root.to_string_lossy().starts_with("//")
    {
        return Err("MIMOTRIP_GEO_DIR 必須是本機絕對路徑".into());
    }
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err("請建立 cores/geo 或在 MIMOTRIP_GEO_DIR 指定本機資料目錄".into());
    }
    Ok(root)
}

pub fn stage(
    engine: Engine,
    config: &Value,
    exe: &Path,
    command: &mut Command,
    workspace: &mut Option<TempDir>,
) -> Result<()> {
    let sets = required(engine, config);
    if sets.iter().all(BTreeSet::is_empty) {
        return Ok(());
    }
    let root = geo_root(exe).or_else(|error| {
        if env::var_os("MIMOTRIP_GEO_DIR").is_some() {
            return Err(error);
        }
        crate::vault::components_root()
    })?;
    stage_files(
        engine,
        &sets,
        &root,
        command,
        workspace,
        env::var_os("MIMOTRIP_GEO_DIR").is_none(),
    )
}

#[cfg(test)]
fn stage_from(
    engine: Engine,
    sets: &[BTreeSet<String>; 2],
    root: &Path,
    command: &mut Command,
    workspace: &mut Option<TempDir>,
) -> Result<()> {
    stage_files(engine, sets, root, command, workspace, false)
}

fn stage_files(
    engine: Engine,
    sets: &[BTreeSet<String>; 2],
    root: &Path,
    command: &mut Command,
    workspace: &mut Option<TempDir>,
    managed: bool,
) -> Result<()> {
    if workspace.is_none() {
        if engine != Engine::Xray {
            return Err("mihomo 缺少獨立工作目錄".into());
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix("mimo-geo-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        *workspace = Some(builder.tempdir().map_err(|_| "無法建立地理資料暫存目錄")?);
    }
    let home = workspace.as_ref().unwrap().path();
    for (names, file) in sets.iter().zip(["geoip.dat", "geosite.dat"]) {
        if names.is_empty() {
            continue;
        }
        let mut path = root.join(file);
        if managed && !path.exists() {
            let index = if file == "geoip.dat" {
                crate::components::GEOIP
            } else {
                crate::components::GEOSITE
            };
            path = crate::components::cached(index)
                .ok_or_else(|| format!("請到「偏好設定 → 下載元件」安裝 {file}。"))?;
            crate::components::verify(index, &path)?;
        }
        let meta = path
            .symlink_metadata()
            .map_err(|_| format!("請將 {file} 放入 cores/geo 或指定 MIMOTRIP_GEO_DIR"))?;
        const MAX: u64 = 256 << 20;
        if !meta.is_file() || !(1..=MAX).contains(&meta.len()) {
            return Err(format!("{file} 須為不超過 256 MiB 的一般檔案"));
        }
        // Copy, never symlink/hardlink. A core may delete an invalid private copy.
        let target = home.join(file);
        let mut source = fs::File::open(path)
            .map_err(|_| format!("無法讀取 {file}"))?
            .take(MAX + 1);
        let mut out = fs::File::create_new(&target).map_err(|_| format!("無法暫存 {file}"))?;
        if io::copy(&mut source, &mut out).ok() != Some(meta.len()) {
            return Err(format!("{file} 複製失敗或內容已變更"));
        }
        drop(out);
        check_lists(&target, names, meta.len(), file)?;
    }
    if engine == Engine::Xray {
        command
            .env("xray.location.asset", home)
            .env("XRAY_LOCATION_ASSET", home);
    }
    Ok(())
}

// Standard GeoIPList/GeoSiteList .dat has repeated length-delimited field 1,
// each entry starting with its country_code. Skip records, never load a database
// into the UI process. The engine remains responsible for decoding the payload.
fn varint(r: &mut impl Read) -> io::Result<u64> {
    let mut n = 0u64;
    for shift in (0..35).step_by(7) {
        let mut byte = [0];
        r.read_exact(&mut byte)?;
        n |= u64::from(byte[0] & 127) << shift;
        if byte[0] < 128 {
            return Ok(n);
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

fn check_lists(path: &Path, names: &BTreeSet<String>, size: u64, file: &str) -> Result<()> {
    let mut missing = names.clone();
    let mut scan = || -> io::Result<()> {
        let mut r = BufReader::new(fs::File::open(path)?);
        let mut records = 0;
        while r.stream_position()? < size {
            records += 1;
            if records > 262144 || varint(&mut r)? != 10 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let len = varint(&mut r)?;
            let end = r.stream_position()? + len;
            if end > size || varint(&mut r)? != 10 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let n = varint(&mut r)?;
            let after = r.stream_position()? + n;
            if n == 0 || n > 512 || after > end {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut bytes = [0; 512];
            let code = &mut bytes[..n as usize];
            r.read_exact(code)?;
            if after < end
                && let Ok(name) = std::str::from_utf8(code)
            {
                missing.remove(&name.to_ascii_uppercase());
            }
            r.seek_relative((end - after) as i64)?;
        }
        Ok(())
    };
    scan().map_err(|_| format!("{file} 不是有效的 Geo 資料庫"))?;
    if let Some(name) = missing.first() {
        return Err(format!("{file} 缺少 {name} 清單"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mimo_engine::{Inbound, Selection, import};
    use std::{
        io::Write,
        net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
        process::Stdio,
        thread,
        time::{Duration, Instant},
    };

    fn desktop(engine: Option<Engine>, rules: &str, tun: bool) -> Result<Plan> {
        fixture_plan(engine, rules, tun, true)
    }

    fn fixture_plan(
        engine: Option<Engine>,
        rules: &str,
        tun: bool,
        mihomo_process: bool,
    ) -> Result<Plan> {
        let nodes =
            import("vless://00000000-0000-4000-a000-000000000001@127.0.0.1:34567?encryption=none")
                .unwrap();
        compile(
            &Request {
                mode: 1,
                rules,
                inbound: Inbound::Mixed(19321),
                node: Some(&nodes[0]),
                selection: Selection(engine),
                available: 15,
                xray_stats: false,
            },
            tun,
            mihomo_process,
        )
    }

    #[test]
    fn unsupported_process_lookup_fails_closed() {
        let text = "PROCESS-NAME,Browser,REJECT\nMATCH,PROXY";
        assert_eq!(
            fixture_plan(None, text, false, false).unwrap().engine,
            Engine::Xray
        );
        assert!(fixture_plan(None, text, true, false).is_err());
        assert!(fixture_plan(Some(Engine::Mihomo), text, false, false).is_err());
        assert_eq!(
            fixture_plan(None, "GEOIP,TW,PROXY", true, false)
                .unwrap()
                .engine,
            Engine::Mihomo
        );
    }

    fn sample() -> String {
        let program = if cfg!(windows) {
            r"C:\Program Files\Mimo\sample.exe"
        } else {
            "/opt/Mimo/sample"
        };
        format!(
            "\u{feff}# ordered\nPROCESS-NAME,sample.exe,REJECT\nPROCESS-PATH,{program},DIRECT\nGEOSITE,LAB,REJECT\nGEOIP,LAB,PROXY\nDOMAIN,BÜCHER.test,DIRECT\nIP-CIDR6,2001:db8::/32,REJECT\nMATCH,REJECT"
        )
    }

    #[test]
    fn exact_order_and_catchall() {
        let text = sample();
        validate(&text).unwrap();
        let p = desktop(None, &text, true).unwrap();
        assert_eq!(p.engine, Engine::Mihomo);
        let cfg = p.config;
        assert_eq!(cfg["rules"].as_array().unwrap().len(), 7);
        assert_eq!(cfg["rules"][0], "PROCESS-NAME,sample.exe,REJECT");
        assert_eq!(cfg["rules"][3], "GEOIP,lab,relay,no-resolve");
        assert_eq!(cfg["rules"][4], "DOMAIN,xn--bcher-kva.test,DIRECT");
        assert_eq!(cfg["rules"][5], "IP-CIDR6,2001:db8::/32,REJECT,no-resolve");
        assert_eq!(cfg["rules"][6], "MATCH,REJECT");
        assert_eq!(cfg["find-process-mode"], "strict");
        assert_eq!(cfg["geox-url"]["geoip"], "");
        assert_eq!(cfg["geo-auto-update"], false);
        let x = desktop(Some(Engine::Xray), &text, false).unwrap().config;
        assert_eq!(x["routing"]["domainStrategy"], "AsIs");
        assert_eq!(x["routing"]["rules"][0]["process"][0], "sample.exe");
        assert_eq!(x["routing"]["rules"][2]["domain"][0], "geosite:lab");
        assert_eq!(x["routing"]["rules"][3]["ip"][0], "geoip:lab");
        assert_eq!(x["routing"]["rules"][6]["network"], "tcp,udp");
        assert_eq!(x["outbounds"][2]["protocol"], "blackhole");
    }

    #[test]
    fn default_lan_rules_and_capability_checks() {
        let text = "PROCESS-NAME,sample.exe,PROXY";
        let p = desktop(None, text, false).unwrap();
        let rules = p.config["rules"].as_array().unwrap();
        assert!(rules.len() > 2);
        assert_eq!(rules.last().unwrap(), "MATCH,relay");
        assert!(!needs_geo(text));
        for engine in [Engine::RustLite, Engine::SingBox] {
            assert!(desktop(Some(engine), text, false).is_err());
        }
        assert!(desktop(Some(Engine::Xray), text, true).is_err());
        assert!(desktop(Some(Engine::SingBox), "DOMAIN,test.example,PROXY", false).is_ok());
        assert!(!needs_process("# PROCESS-NAME,example.exe"));
    }

    #[test]
    fn invalid_lists_and_ambiguous_rules_fail() {
        validate(
            "geosite,category-ads-all@ads,REJECT\ngeoip,TW,DIRECT\nGEOSITE,geolocation-!cn,PROXY",
        )
        .unwrap();
        for line in [
            "PROCESS-NAME,*,PROXY",
            "PROCESS-NAME,../foo,REJECT",
            "PROCESS-NAME,,REJECT",
            "PROCESS-PATH,relative,PROXY",
            "PROCESS-PATH,/bin/../sample,REJECT",
            "GEOIP,tw@foo,DIRECT",
            "GEOIP,,DIRECT",
            "GEOSITE,ext:rules,DIRECT",
            "GEOSITE,!cn,DIRECT",
            "GEOSITE,foo@@ads,REJECT",
            "GEOSITE,foo,REJECT,extra",
            "DOMAIN,*.example.test,REJECT",
            "IP-CIDR,192.0.2.1/24,DIRECT",
            "MATCH,FAIL",
            "MATCH,REJECT\nMATCH,PROXY",
        ] {
            assert!(
                validate(&format!("GEOIP,TW,DIRECT\n{line}")).is_err(),
                "{line}"
            );
        }
        assert!(validate(&"PROCESS-NAME,app,REJECT\n".repeat(4097)).is_err());
    }

    // Tiny synthetic V2Ray-compatible lists. No network or third-party datasets.
    fn entry(code: &str, site: bool) -> Vec<u8> {
        fn field(tag: u8, bytes: &[u8]) -> Vec<u8> {
            assert!(bytes.len() < 128);
            [vec![tag, bytes.len() as u8], bytes.to_vec()].concat()
        }
        let item = if site {
            [vec![8, 3], field(18, b"mimo.test")].concat()
        } else {
            vec![10, 4, 192, 0, 2, 0, 16, 24]
        };
        field(10, &[field(10, code.as_bytes()), field(18, &item)].concat())
    }
    fn fixture() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (file, site) in [("geoip.dat", false), ("geosite.dat", true)] {
            fs::write(
                dir.path().join(file),
                [entry("CN", site), entry("LAB", site)].concat(),
            )
            .unwrap();
        }
        dir
    }

    #[test]
    fn geo_is_local_checked_and_disposable() {
        let src = fixture();
        let engine = Engine::Xray;
        let mut cmd = Command::new("unused");
        let stage_geo = |label: &str, cmd: &mut Command, home: &mut Option<TempDir>| {
            let p = desktop(Some(engine), &format!("GEOIP,{label},DIRECT"), false).unwrap();
            stage_from(engine, &required(engine, &p.config), src.path(), cmd, home)
        };
        let path = src.path().join("geoip.dat");
        let mut home = None;
        stage_geo("lab", &mut cmd, &mut home).unwrap();
        let copy = home.as_ref().unwrap().path();
        assert_eq!(
            fs::read(copy.join("geoip.dat")).unwrap(),
            fs::read(&path).unwrap()
        );
        assert!(!copy.join("geosite.dat").exists());
        drop(home);
        assert!(
            stage_geo("missing", &mut cmd, &mut None)
                .unwrap_err()
                .contains("MISSING")
        );
        fs::write(&path, [10, 33, 10, 2, 67, 78]).unwrap();
        assert!(stage_geo("CN", &mut cmd, &mut None).is_err());
        fs::remove_file(path).unwrap();
        assert!(stage_geo("CN", &mut cmd, &mut None).is_err());
    }

    #[test]
    #[ignore = "set MIMOTRIP_XRAY to a trusted Xray with a sibling mihomo executable"]
    fn engines_accept_isolated_geo_and_process_policy() {
        let src = fixture();
        validate_with_engines(&sample(), Some(src.path()))
    }

    #[test]
    #[ignore = "requires trusted Xray and mihomo binaries and local Geo datasets"]
    fn packaged_databases_work_with_both_engines() {
        let text = sample()
            .replace(
                "GEOSITE,LAB,",
                "GEOSITE,geolocation-!cn,PROXY\nGEOSITE,category-ads-all,",
            )
            .replace("GEOIP,LAB,", "GEOIP,TW,");
        validate_with_engines(&text, None)
    }

    #[test]
    #[ignore = "requires trusted Xray, mihomo and V2Fly Geo data; uses only localhost TCP"]
    fn loopback_process_and_geo_decisions() {
        let xray = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        assert!(xray.is_absolute());
        let test = env::current_exe().unwrap();
        #[cfg(target_os = "macos")]
        let test = test.canonicalize().unwrap();
        let filename = test.file_name().unwrap().to_str().unwrap();
        let path = test.to_str().unwrap();
        let mut failures = Vec::new();
        for engine in [Engine::Mihomo, Engine::Xray] {
            let exe = if engine == Engine::Mihomo {
                xray.with_file_name(format!("mihomo{}", env::consts::EXE_SUFFIX))
            } else {
                xray.clone()
            };
            for (rule, allowed) in [
                (format!("PROCESS-NAME,{filename},PROXY\nMATCH,REJECT"), true),
                (
                    format!("PROCESS-NAME,{filename},REJECT\nMATCH,PROXY"),
                    false,
                ),
                (format!("PROCESS-PATH,{path},PROXY\nMATCH,REJECT"), true),
                (format!("PROCESS-PATH,{path},REJECT\nMATCH,PROXY"), false),
                ("GEOSITE,private,PROXY\nMATCH,REJECT".to_owned(), true),
                ("GEOSITE,private,REJECT\nMATCH,PROXY".to_owned(), false),
                ("GEOIP,private,PROXY\nMATCH,REJECT".to_owned(), true),
                ("GEOIP,private,REJECT\nMATCH,PROXY".to_owned(), false),
            ] {
                // Only choices: drop, or send the VLESS header to our local sink.
                // The sink never decodes or forwards a request and there is no DNS server.
                let sink = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                sink.set_nonblocking(true).unwrap();
                let dest = sink.local_addr().unwrap();
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
                let port = listener.local_addr().unwrap().port();
                let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
                let nodes = import(&format!(
                    "vless://00000000-0000-4000-a000-000000000001@{dest}?encryption=none"
                ))
                .unwrap();
                let result = plan(
                    &Request {
                        mode: 1,
                        rules: &rule,
                        inbound: Inbound::Mixed(port),
                        node: Some(&nodes[0]),
                        selection: Selection(Some(engine)),
                        available: 15,
                        xray_stats: false,
                    },
                    false,
                );
                if engine == Engine::Mihomo && needs_process(&rule) && !mihomo_process_supported() {
                    assert!(result.is_err_and(|e| e.contains("macOS")));
                    eprintln!("macOS: rejected unsupported mihomo process policy before startup");
                    continue;
                }
                let cfg = result.unwrap().config;
                drop((listener, udp));
                let _core = crate::runtime::start_engine(engine, &exe, &cfg, port).unwrap();
                if engine == Engine::Mihomo {
                    // The socket is bound before mihomo finishes installing its rule table.
                    thread::sleep(Duration::from_millis(350));
                }
                let mut conn = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
                // Complete the SOCKS5 handshake before sending the test payload.
                // Use explicit domain and IPv4 address types for deterministic inputs.
                conn.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                conn.write_all(&[5, 1, 0]).unwrap();
                let mut reply = [0; 2];
                conn.read_exact(&mut reply).unwrap();
                assert_eq!(reply, [5, 0]);
                if rule.starts_with("GEOIP") {
                    conn.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 1, 187]).unwrap();
                } else {
                    conn.write_all(b"\x05\x01\x00\x03\x0cmimo.invalid\x01\xbb")
                        .unwrap();
                }
                let mut response = [0; 10];
                let _ = conn.read_exact(&mut response);
                let _ = conn.write_all(b"probe");
                let until = Instant::now() + Duration::from_secs(2);
                let mut arrived = false;
                while Instant::now() < until {
                    if let Ok((mut stream, peer)) = sink.accept() {
                        assert!(peer.ip().is_loopback());
                        // Darwin may inherit O_NONBLOCK from the listener.
                        stream.set_nonblocking(false).unwrap();
                        stream
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        let mut tag = [0; 17];
                        stream.read_exact(&mut tag).unwrap();
                        assert_eq!(tag[0], 0);
                        arrived = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let kind = rule.split(',').next().unwrap();
                if arrived != allowed {
                    failures.push(format!(
                        "{engine:?} {kind} expected {allowed}, observed {arrived}"
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    fn validate_with_engines(text: &str, fixture_dir: Option<&Path>) {
        let xray = PathBuf::from(env::var_os("MIMOTRIP_XRAY").unwrap());
        assert!(xray.is_absolute());
        for engine in [Engine::Mihomo, Engine::Xray] {
            let cfg = desktop(Some(engine), text, false).unwrap().config;
            let exe = if engine == Engine::Mihomo {
                xray.with_file_name(format!("mihomo{}", env::consts::EXE_SUFFIX))
            } else {
                xray.clone()
            };
            let mut cmd = Command::new(&exe);
            cmd.env_clear();
            for key in ["SystemRoot", "WINDIR"] {
                if let Some(v) = env::var_os(key) {
                    cmd.env(key, v);
                }
            }
            let mut home = if engine == Engine::Mihomo {
                Some(tempfile::tempdir().unwrap())
            } else {
                None
            };
            if let Some(root) = fixture_dir {
                stage_from(engine, &required(engine, &cfg), root, &mut cmd, &mut home).unwrap();
            } else {
                stage(engine, &cfg, &exe, &mut cmd, &mut home).unwrap()
            }
            let dir = home.as_ref().unwrap().path();
            cmd.current_dir(dir);
            for key in [
                "HOME",
                "TEMP",
                "TMP",
                "TMPDIR",
                "USERPROFILE",
                "LOCALAPPDATA",
                "APPDATA",
            ] {
                cmd.env(key, dir);
            }
            if engine == Engine::Mihomo {
                cmd.arg("-t").arg("-d").arg(dir).args(["-f", "-"]);
            } else {
                cmd.args(["run", "-test", "-format=json", "-config=stdin:"]);
            }
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            serde_json::to_writer(child.stdin.take().unwrap(), &cfg).unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(
                out.status.success(),
                "{engine:?}\n{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
