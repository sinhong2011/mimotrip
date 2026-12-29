//! Desktop component store. Only an explicit action can make a network request.
//! The catalog is part of the build, never fetched from an update server.
use flate2::read::GzDecoder;
use mimo_engine::Engine;
use ring::digest::{Context, SHA256};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{Read, Seek, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
    time::Duration,
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, String>;
#[derive(Deserialize)]
struct Asset {
    name: String,
    url: String,
    download: u64,
    archive: String,
    size: u64,
    sha256: String,
}
type Catalog = BTreeMap<String, Vec<Asset>>;
const NAMES: [&str; 6] = [
    "Xray-core",
    "sing-box",
    "mihomo",
    "HTTPS 檢視工具",
    "GeoIP",
    "GeoSite",
];
pub const INSPECT: usize = 3;
pub const GEOIP: usize = 4;
pub const GEOSITE: usize = 5;
const IO: &str = "無法寫入元件目錄，請檢查磁碟空間與權限。";
const INVALID: &str = "元件的大小或 SHA-256 不符，已中止。請重新下載。";
const ARCHIVE: &str = "找不到正確的元件檔案。";

fn asset(index: usize) -> Result<&'static Asset> {
    static ITEMS: OnceLock<Catalog> = OnceLock::new();
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("macos", "aarch64") => "mac-arm64",
        ("linux", "x86_64") => "linux-x64",
        _ => return Err("此平台僅支援手動安裝元件。".into()),
    };
    ITEMS
        .get_or_init(|| {
            serde_json::from_str(include_str!("components.json")).expect("build-time catalog")
        })
        .get(platform)
        .and_then(|items| items.get(index))
        .ok_or_else(|| "未知元件。".into())
}

fn filename(a: &Asset) -> String {
    if a.name.ends_with(".dat") {
        a.name.clone()
    } else {
        format!("{}{}", a.name, std::env::consts::EXE_SUFFIX)
    }
}
fn path(a: &Asset) -> Result<PathBuf> {
    let root = crate::vault::components_root()?;
    if root.to_string_lossy().starts_with("\\\\") || root.to_string_lossy().starts_with("//") {
        return Err("元件需要本機目錄。".into());
    }
    Ok(root.join(&a.sha256).join(filename(a)))
}

pub fn cached(index: usize) -> Option<PathBuf> {
    let a = asset(index).ok()?;
    let f = path(a).ok()?;
    let meta = f.symlink_metadata().ok()?;
    (meta.is_file() && meta.len() == a.size && !f.parent()?.is_symlink()).then_some(f)
}

pub fn engine_index(e: Engine) -> Option<usize> {
    (e != Engine::RustLite).then_some(e as usize - 1)
}
pub fn is_managed(engine: Engine, exe: &Path) -> bool {
    engine_index(engine).and_then(cached).as_deref() == Some(exe)
}

fn transfer(mut source: impl Read, mut out: impl Write, size: u64, hash: &str) -> Result<()> {
    let mut digest = Context::new(&SHA256);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0;
    loop {
        let n = source
            .read(&mut buf)
            .map_err(|_| "元件讀取中斷，請重試。")?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > size {
            return Err(INVALID.into());
        }
        digest.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|_| IO)?;
    }
    let actual: String = digest
        .finish()
        .as_ref()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    if total != size || actual != hash {
        return Err(INVALID.into());
    }
    Ok(())
}

/// Recheck in a worker before launching downloaded executables. Do not hash in
/// installed() or in the regular display loop.
pub fn verify(index: usize, file: &Path) -> Result<()> {
    if let Ok(a) = asset(index)
        && path(a).ok().as_deref() == Some(file)
    {
        if cached(index).as_deref() != Some(file) {
            return Err(INVALID.into());
        }
        transfer(
            File::open(file).map_err(|_| INVALID)?,
            std::io::sink(),
            a.size,
            &a.sha256,
        )?;
    }
    Ok(())
}

fn extract(a: &Asset, archive: File, dest: &mut File) -> Result<()> {
    let copy = |reader: &mut dyn Read, out: &mut File| transfer(reader, out, a.size, &a.sha256);
    if a.url.ends_with(".zip") {
        let mut zip = zip::ZipArchive::new(archive).map_err(|_| ARCHIVE)?;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|_| ARCHIVE)?;
            if entry.is_file()
                && entry.size() == a.size
                && entry
                    .name()
                    .to_ascii_lowercase()
                    .ends_with(std::env::consts::EXE_SUFFIX)
            {
                return copy(&mut entry, dest);
            }
        }
        Err(ARCHIVE.into())
    } else if a.url.ends_with(".tar.gz") {
        let mut tar = tar::Archive::new(GzDecoder::new(archive));
        for item in tar.entries().map_err(|_| ARCHIVE)? {
            let mut item = item.map_err(|_| ARCHIVE)?;
            if item.header().entry_type().is_file()
                && item.size() == a.size
                && item.path().map_err(|_| ARCHIVE)?.ends_with(&a.name)
            {
                return copy(&mut item, dest);
            }
        }
        Err(ARCHIVE.into())
    } else if a.url.ends_with(".gz") {
        copy(&mut GzDecoder::new(archive), dest)
    } else {
        copy(&mut { archive }, dest)
    }
}

fn persist(a: &Asset, source: impl Read, target: &Path) -> Result<()> {
    let dir = target.parent().ok_or(IO)?;
    let mut archive = tempfile::tempfile_in(dir).map_err(|_| IO)?;
    transfer(source, &mut archive, a.download, &a.archive)?;
    archive.rewind().map_err(|_| IO)?;
    let mut output = NamedTempFile::new_in(dir).map_err(|_| IO)?;
    extract(a, archive, output.as_file_mut())?;
    #[cfg(unix)]
    if !a.name.ends_with(".dat") {
        use std::os::unix::fs::PermissionsExt;
        output
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(|_| IO)?;
    }
    output.as_file().sync_all().map_err(|_| IO)?;
    output
        .persist(target)
        .map_err(|_| "無法替換元件，請停止使用此元件後重試。")?;
    Ok(())
}

pub fn description(index: usize) -> String {
    match asset(index) {
        Err(e) => e,
        Ok(a) => format!("{:.1} MB", a.download as f64 / 1e6),
    }
}

pub fn install(index: usize) -> Result<&'static str> {
    let a = asset(index)?;
    let target = path(a)?;
    if cached(index).is_some() && verify(index, &target).is_ok() {
        return Ok(NAMES[index]);
    }
    let dir = target.parent().ok_or(IO)?;
    let root = dir.parent().ok_or(IO)?;
    fs::create_dir_all(root).map_err(|_| IO)?;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(IO.into());
    }
    fs::create_dir_all(dir).map_err(|_| IO)?;
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) || target.is_symlink() {
        return Err(IO.into());
    }
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .timeout(Duration::from_secs(240))
        .connect_timeout(Duration::from_secs(15))
        .user_agent(concat!("MimoTrip-Components/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let u = attempt.url();
            if attempt.previous().len() >= 5
                || u.scheme() != "https"
                || !matches!(
                    u.host_str(),
                    Some(
                        "github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                attempt.error("invalid release redirect")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|_| "無法建立元件下載連線。")?;
    let response = client
        .get(&a.url)
        .send()
        .map_err(|_| "無法連線至 GitHub，請檢查網路再重試。")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("GitHub 回應 {}，未安裝元件。", response.status()));
    }
    if response
        .content_length()
        .is_some_and(|len| len != a.download)
    {
        return Err(INVALID.into());
    }
    persist(a, response, &target)?;
    Ok(NAMES[index])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_has_all_targets() {
        let map: Catalog = serde_json::from_str(include_str!("components.json")).unwrap();
        assert_eq!(map.len(), 3);
        for items in map.values() {
            assert_eq!(items.len(), 6);
            for (a, name) in items.iter().zip([
                "xray",
                "sing-box",
                "mihomo",
                "mimo-inspect",
                "geoip.dat",
                "geosite.dat",
            ]) {
                assert_eq!(a.name, name);
                assert!(a.url.starts_with("https://github.com/"));
                for field in [&a.sha256, &a.archive] {
                    assert_eq!(field.len(), 64);
                    assert!(field.bytes().all(|v| v.is_ascii_hexdigit()))
                }
            }
        }
    }
    #[test]
    fn failed_or_interrupted_download_cannot_replace_a_working_file() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("previous");
        fs::write(&dest, b"before").unwrap();
        let raw = b"abc";
        let digest = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let mut a = Asset {
            name: "test.dat".into(),
            url: "fixture.dat".into(),
            download: 3,
            size: 3,
            archive: digest.into(),
            sha256: digest.into(),
        };
        for data in [b"ab".as_slice(), b"abd", b"abcd"] {
            assert!(persist(&a, data, &dest).is_err());
        }
        a.sha256.clear();
        assert!(persist(&a, raw.as_slice(), &dest).is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"before");
        a.sha256 = digest.into();
        persist(&a, raw.as_slice(), &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), raw);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    #[ignore = "requires GitHub and a disposable component directory"]
    fn download_and_verify() {
        for i in 0..NAMES.len() {
            if std::env::var_os("MIMO_UPSTREAM_ONLY").is_some() && i == INSPECT {
                continue;
            }
            let name = install(i).unwrap_or_else(|err| panic!("component {i}: {err}"));
            verify(i, &cached(i).unwrap()).unwrap();
            eprintln!("validated {name}");
        }
    }
}
