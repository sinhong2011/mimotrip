//! User-initiated, stable desktop updates. GitHub supplies the asset digest and
//! the bytes. This detects corruption, not a compromised publisher. Never run
//! the downloaded file or replace the running app.
use reqwest::{StatusCode, Url, blocking::Response, redirect::Policy};
use ring::digest::{Context, SHA256};
use serde::Deserialize;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use tempfile::NamedTempFile;

const API: &str = "https://api.github.com/repos/sinhong2011/mimotrip/releases/latest";
const DOWNLOAD: &str = "https://github.com/sinhong2011/mimotrip/releases/download";
const METADATA_LIMIT: u64 = 512 * 1024;
const FILE_LIMIT: u64 = 128 * 1024 * 1024;
const NETWORK: &str = "無法連線至 GitHub，請稍後重試。";
const LIMITED: &str = "GitHub 暫時限制請求，請稍後再試。";
const INVALID: &str = "無法核對正式版資料，請稍後重試。";
const UNSUPPORTED: &str = "此平台暫無安裝程式。";
const CORRUPT: &str = "安裝檔的大小或 SHA-256 不符，請重新下載。";
const STORAGE: &str = "無法儲存安裝檔，請檢查磁碟空間與權限。";
const SHOW: &str = "無法顯示安裝檔，請重新下載。";

#[derive(Clone, Debug)]
pub(crate) struct Release {
    pub version: String,
    pub size: u64,
    sha256: [u8; 32],
}

#[derive(Deserialize)]
struct Metadata {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn filename() -> Result<&'static str, String> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("MimoTrip-Setup-x64.exe"),
        ("macos", "aarch64") => Ok("MimoTrip.dmg"),
        ("linux", "x86_64") => Ok("MimoTrip-Linux-amd64.deb"),
        _ => Err(UNSUPPORTED.into()),
    }
}

fn version(text: &str) -> Result<[u32; 3], String> {
    let mut parts = text.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let s = parts.next().ok_or(INVALID)?;
        if !s.bytes().all(|b| b.is_ascii_digit()) || s.len() > 1 && s.starts_with('0') {
            return Err(INVALID.into());
        }
        *n = s.parse().map_err(|_| INVALID)?;
    }
    if parts.next().is_some() {
        return Err(INVALID.into());
    }
    Ok(numbers)
}

fn parse(bytes: &[u8], current: &str, name: &str) -> Result<Option<Release>, String> {
    let meta: Metadata = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if meta.draft || meta.prerelease {
        return Err(INVALID.into());
    }
    let next = meta.tag_name.strip_prefix('v').ok_or(INVALID)?;
    if version(next)? <= version(current)? {
        return Ok(None);
    }
    let mut matches = meta.assets.into_iter().filter(|a| a.name == name);
    let asset = matches.next().ok_or(UNSUPPORTED)?;
    if matches.next().is_some()
        || asset.state != "uploaded"
        || !(1..=FILE_LIMIT).contains(&asset.size)
        || asset.browser_download_url != format!("{DOWNLOAD}/v{next}/{name}")
    {
        return Err(INVALID.into());
    }
    let hash = asset
        .digest
        .as_deref()
        .and_then(|v| v.strip_prefix("sha256:"))
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(INVALID)?;
    let mut sha256 = [0; 32];
    for (i, byte) in sha256.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hash[i * 2..i * 2 + 2], 16).map_err(|_| INVALID)?;
    }
    Ok(Some(Release {
        version: next.to_owned(),
        size: asset.size,
        sha256,
    }))
}

fn asset_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

fn fetch(asset: Option<&Release>) -> Result<Response, String> {
    let (url, timeout, redirects) = if let Some(release) = asset {
        let name = filename()?;
        let url = format!("{DOWNLOAD}/v{}/{name}", release.version);
        (
            url,
            240,
            Policy::custom(|attempt| {
                if attempt.previous().len() <= 3 && asset_redirect(attempt.url()) {
                    attempt.follow()
                } else {
                    attempt.stop()
                }
            }),
        )
    } else {
        (API.to_owned(), 20, Policy::none())
    };
    let response = reqwest::blocking::Client::builder()
        .user_agent(concat!("MimoTrip-Updates/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .redirect(redirects)
        .build()
        .map_err(|_| NETWORK)?
        .get(url)
        .send()
        .map_err(|_| NETWORK)?;
    match response.status() {
        StatusCode::OK => Ok(response),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::FORBIDDEN => Err(LIMITED.into()),
        _ => Err(NETWORK.into()),
    }
}

fn latest(current: &str) -> Result<Option<Release>, String> {
    let name = filename()?;
    let mut data = Vec::new();
    fetch(None)?
        .take(METADATA_LIMIT + 1)
        .read_to_end(&mut data)
        .map_err(|_| NETWORK)?;
    if data.len() as u64 > METADATA_LIMIT {
        return Err(INVALID.into());
    }
    parse(&data, current, name)
}

pub(crate) fn check() -> Result<Option<Release>, String> {
    latest(env!("CARGO_PKG_VERSION"))
}

fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
        {
            return false;
        }
    }
    !meta.is_symlink()
}

// Only create app-owned directories, validating each level before descending.
fn directory(root: &Path, version_name: &str) -> Result<PathBuf, String> {
    version(version_name)?;
    if !root.is_absolute() {
        return Err(STORAGE.into());
    }
    #[cfg(windows)]
    if !matches!(root.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(STORAGE.into());
    }
    let updates = root.join("updates");
    let dir = updates.join(format!("v{version_name}"));
    let app_dir = root.parent().ok_or(STORAGE)?;
    fs::create_dir_all(app_dir.parent().ok_or(STORAGE)?).map_err(|_| STORAGE)?;
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    for path in [app_dir, root, &updates, &dir] {
        #[cfg(unix)]
        let result = fs::DirBuilder::new().mode(0o700).create(path);
        #[cfg(not(unix))]
        let result = fs::create_dir(path);
        if let Err(error) = result
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(STORAGE.into());
        }
        let meta = path.symlink_metadata().map_err(|_| STORAGE)?;
        if !ordinary(&meta) || !meta.is_dir() {
            return Err(STORAGE.into());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.mode() & 0o022 != 0 {
                return Err(STORAGE.into());
            }
        }
    }
    Ok(dir)
}

fn transfer(
    release: &Release,
    mut source: impl Read,
    mut out: impl Write,
    progress: impl Fn(u64),
) -> Result<(), String> {
    let mut digest = Context::new(&SHA256);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = source.read(&mut buf).map_err(|_| NETWORK)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > release.size {
            return Err(CORRUPT.into());
        }
        digest.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|_| STORAGE)?;
        if total < release.size {
            progress(total);
        }
    }
    if total != release.size || digest.finish().as_ref() != release.sha256 {
        return Err(CORRUPT.into());
    }
    Ok(())
}

fn receive<R: Read>(
    root: &Path,
    release: &Release,
    progress: impl Fn(u64),
    source: impl FnOnce() -> Result<R, String>,
) -> Result<PathBuf, String> {
    if !(1..=FILE_LIMIT).contains(&release.size) {
        return Err(INVALID.into());
    }
    let dir = directory(root, &release.version)?;
    let target = dir.join(filename()?);
    match target.symlink_metadata() {
        Ok(meta) => {
            if !ordinary(&meta) || !meta.is_file() {
                return Err(STORAGE.into());
            }
            if meta.len() == release.size
                && let Ok(file) = File::open(&target)
                && transfer(release, file, io::sink(), |_| {}).is_ok()
            {
                progress(release.size);
                return Ok(target);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(STORAGE.into()),
    }
    let mut temp = NamedTempFile::new_in(&dir).map_err(|_| STORAGE)?;
    transfer(release, source()?, &mut temp, &progress)?;
    temp.as_file().sync_all().map_err(|_| STORAGE)?;
    // Preserve Windows' Internet zone prompt even when downloaded outside a browser.
    #[cfg(windows)]
    {
        let mut zone = temp.path().as_os_str().to_os_string();
        zone.push(":Zone.Identifier");
        fs::write(zone, b"[ZoneTransfer]\r\nZoneId=3\r\n").map_err(|_| STORAGE)?;
    }
    temp.persist(&target).map_err(|_| STORAGE)?;
    progress(release.size);
    Ok(target)
}

pub(crate) fn download(release: &Release, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    let root = crate::vault::components_root().map_err(|_| STORAGE)?;
    download_to(&root, release, progress)
}

fn download_to(root: &Path, release: &Release, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    receive(root, release, progress, || {
        let response = fetch(Some(release))?;
        if response
            .content_length()
            .is_some_and(|len| len != release.size)
        {
            return Err(CORRUPT.into());
        }
        Ok(response)
    })
}

/// Reveal only the installer. The user chooses whether and when to install.
pub(crate) fn reveal(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path.file_name() != Some(filename()?.as_ref())
        || !path
            .symlink_metadata()
            .is_ok_and(|m| ordinary(&m) && m.is_file())
    {
        return Err(SHOW.into());
    }
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new(
            PathBuf::from(std::env::var_os("SystemRoot").ok_or(SHOW)?).join("explorer.exe"),
        );
        c.arg("/select,").arg(path);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("/usr/bin/open");
        c.arg("-R").arg(path);
        c
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("/usr/bin/xdg-open");
        c.arg(path.parent().ok_or(SHOW)?);
        c
    };
    let mut child = cmd.spawn().map_err(|_| SHOW)?;
    // File managers can remain open indefinitely.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::cell::Cell;

    fn fixture() -> Value {
        let name = filename().unwrap();
        json!({
            "tag_name":"v0.10.1", "prerelease":false, "draft":false,
            "assets":[{
                "name":name, "state":"uploaded", "size":3,
                "digest":"sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "browser_download_url":format!("{DOWNLOAD}/v0.10.1/{name}")
            }]
        })
    }

    fn newer(input: &Value) -> Result<Option<Release>, String> {
        parse(&serde_json::to_vec(input).unwrap(), "0.9.99", filename()?)
    }

    #[test]
    fn only_newer_stable_tags() {
        let mut data = fixture();
        assert_eq!(newer(&data).unwrap().unwrap().version, "0.10.1");
        let raw = serde_json::to_vec(&data).unwrap();
        for current in ["0.10.1", "0.10.2", "1.0.0"] {
            assert!(parse(&raw, current, filename().unwrap()).unwrap().is_none());
        }
        for key in ["draft", "prerelease"] {
            data[key] = json!(true);
            assert!(newer(&data).is_err());
            data[key] = json!(false);
        }
        for invalid in [
            "",
            "0.10.1",
            "v0.10",
            "v1.+2.3",
            "v0.0.03",
            "v0.1.2-rc",
            "v1.2.3.4",
            "v../../",
            "v0.0.4294967296",
        ] {
            data["tag_name"] = json!(invalid);
            assert!(newer(&data).is_err());
        }
    }

    #[test]
    fn reject_bad_asset_or_untrusted_redirect() {
        for (key, value) in [
            ("size", json!(0)),
            ("size", json!(FILE_LIMIT + 1)),
            ("state", json!("open")),
            ("digest", Value::Null),
            ("digest", json!("sha256:abc")),
            ("digest", json!(format!("sha256:{}", "x".repeat(64)))),
            ("name", json!("../installer.exe")),
            (
                "browser_download_url",
                json!("https://example.test/app.exe"),
            ),
        ] {
            let mut data = fixture();
            data["assets"][0][key] = value;
            assert!(newer(&data).is_err());
        }
        let mut duplicate = fixture();
        let asset = duplicate["assets"][0].clone();
        duplicate["assets"].as_array_mut().unwrap().push(asset);
        assert!(newer(&duplicate).is_err());
        for url in [
            "http://release-assets.githubusercontent.com/a",
            "https://objects.githubusercontent.com.attacker.test/",
            "https://objects.githubusercontent.com:444/",
        ] {
            assert!(!asset_redirect(&Url::parse(url).unwrap()));
        }
        let mut trusted = Url::parse("https://release-assets.githubusercontent.com/ok").unwrap();
        assert!(asset_redirect(&trusted));
        trusted.set_username("fixture").unwrap();
        assert!(!asset_redirect(&trusted));
    }

    #[test]
    fn verify_before_publish_and_recheck_cached_installer() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("MimoTrip/components");
        let release = newer(&fixture()).unwrap().unwrap();
        let dir = directory(&root, &release.version).unwrap();
        let file = dir.join(filename().unwrap());
        let bytes = Cell::new(0);
        let save = |data: &[u8]| receive(&root, &release, |n| bytes.set(n), || Ok(data));
        for invalid in [b"ab".as_slice(), b"abd", b"abcd"] {
            assert_eq!(save(invalid).unwrap_err(), CORRUPT);
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
            assert!(bytes.get() < release.size);
        }
        assert_eq!(save(b"abc").unwrap(), file);
        assert_eq!(bytes.get(), 3);
        assert_eq!(save(b"").unwrap(), file);
        fs::write(&file, b"xyz").unwrap();
        assert!(save(b"bcd").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"xyz");
        save(b"abc").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"abc");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        #[cfg(windows)]
        {
            let mut zone = file.into_os_string();
            zone.push(":Zone.Identifier");
            assert!(fs::read_to_string(zone).unwrap().contains("ZoneId=3"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_follow_cache_symlink() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("MimoTrip/components");
        let release = newer(&fixture()).unwrap().unwrap();
        let dir = directory(&root, &release.version).unwrap();
        let target = dir.join(filename().unwrap());
        let other = temp.path().join("other");
        std::os::unix::fs::symlink(&other, target).unwrap();
        assert!(receive(&root, &release, |_| {}, || Ok(b"abc".as_slice())).is_err());
        assert!(!other.exists());
        std::os::unix::fs::symlink(temp.path(), root.join("updates/v0.11.0")).unwrap();
        assert!(directory(&root, "0.11.0").is_err());
    }

    #[test]
    #[ignore = "downloads the latest public installer to an isolated temporary directory"]
    fn github_download() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("MimoTrip/components");
        let release = latest("0.0.0").unwrap().unwrap();
        let progress = Cell::new(0);
        let path = download_to(&root, &release, |n| {
            assert!(n >= progress.get() && n <= release.size);
            progress.set(n);
        })
        .unwrap();
        assert_eq!(progress.get(), release.size);
        transfer(&release, File::open(&path).unwrap(), io::sink(), |_| {}).unwrap();
        eprintln!(
            "verified {} v{} ({} bytes)",
            filename().unwrap(),
            release.version,
            release.size
        );
    }
}
