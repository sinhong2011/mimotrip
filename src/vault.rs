//! One optional local snapshot. V1 stores a version, 16-byte salt, 12-byte
//! nonce, then AES-256-GCM ciphertext and tag. The full header is authenticated.
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    env, fs,
    io::{ErrorKind, Read, Write},
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

const VERSION: &[u8; 4] = b"MTR1";
pub(crate) const MAX_DATA: usize = 4 * 1024 * 1024;
const INVALID: &str = "密碼錯誤或本機資料已損壞";
const WRITE_ERROR: &str = "無法儲存本機資料，請檢查磁碟空間和存取權限";
type Header = [u8; 32];

fn path() -> Result<PathBuf, String> {
    let dir = |name| {
        env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(windows)]
    let base = dir("LOCALAPPDATA");
    #[cfg(target_os = "macos")]
    let base = dir("HOME").map(|p| p.join("Library/Application Support"));
    #[cfg(not(any(windows, target_os = "macos")))]
    let base = dir("XDG_DATA_HOME").or_else(|| dir("HOME").map(|p| p.join(".local/share")));
    Ok(base.ok_or("找不到使用者資料夾")?.join("MimoTrip/vault.bin"))
}

pub(crate) fn components_root() -> Result<PathBuf, String> {
    Ok(path()?.with_file_name("components"))
}

pub fn exists() -> bool {
    path().is_ok_and(|p| p.is_file())
}

/// One interactive session per user. The file is empty; its OS lock, not its
/// presence, marks an active instance, so a forced exit cannot leave a stale lock.
pub fn instance() -> Result<fs::File, String> {
    let path = path()?.with_file_name("desktop.lock");
    fs::create_dir_all(path.parent().ok_or(WRITE_ERROR)?).map_err(|_| WRITE_ERROR)?;
    lock_at(&path)
}

fn lock_at(path: &Path) -> Result<fs::File, String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| "無法開啟本機執行鎖")?;
    file.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => {
            "MimoTrip 已在執行，請從系統匣開啟原視窗，或先停止 mimo-lite。"
        }
        std::fs::TryLockError::Error(_) => "無法鎖定本機狀態，請檢查資料夾權限。",
    })?;
    Ok(file)
}

#[test]
fn separate_instances_cannot_share_the_user_lock() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("test.lock");
    let first = lock_at(&path).unwrap();
    assert!(lock_at(&path).is_err());
    drop(first);
    assert!(lock_at(&path).is_ok());
}

pub fn save(password: &str, data: &[u8]) -> Result<(), String> {
    save_to(&path()?, password, data)
}

pub fn load(password: &str) -> Result<Vec<u8>, String> {
    load_from(&path()?, password)
}

pub fn forget() -> Result<(), String> {
    remove(&path()?)
}

fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(_) => Err("無法刪除本機資料，請檢查存取權限".into()),
    }
}

fn key_and_nonce(password: &str, header: &Header) -> Result<(LessSafeKey, Nonce), String> {
    if password.chars().take(8).count() < 8 {
        return Err("密碼至少需要 8 個字元".into());
    }
    let mut bytes = Zeroizing::new([0; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        &header[4..20],
        password.as_bytes(),
        bytes.as_mut(),
    );
    let key = UnboundKey::new(&aead::AES_256_GCM, bytes.as_ref()).map_err(|_| "無法建立金鑰")?;
    let nonce = Nonce::try_assume_unique_for_key(&header[20..]).map_err(|_| INVALID)?;
    Ok((LessSafeKey::new(key), nonce))
}

fn save_to(path: &Path, password: &str, data: &[u8]) -> Result<(), String> {
    let sealed = seal(password, data)?;
    let parent = path.parent().ok_or(WRITE_ERROR)?;
    fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?;
    let mut file = NamedTempFile::new_in(parent).map_err(|_| WRITE_ERROR)?;
    file.write_all(&sealed).map_err(|_| WRITE_ERROR)?;
    file.as_file().sync_all().map_err(|_| WRITE_ERROR)?;
    file.persist(path).map_err(|_| WRITE_ERROR)?;
    Ok(())
}

/// In-memory envelope shared by local snapshots and explicit WebDAV exports.
pub(super) fn seal(password: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() > MAX_DATA {
        return Err("本機資料超過 4 MiB 上限".into());
    }
    let mut header = Header::default();
    header[..4].copy_from_slice(VERSION);
    // Each save uses both a fresh salt (new key) and a fresh nonce.
    SystemRandom::new()
        .fill(&mut header[4..])
        .map_err(|_| "無法產生安全亂數")?;
    let (key, nonce) = key_and_nonce(password, &header)?;
    let mut sealed = Vec::with_capacity(header.len() + data.len() + aead::AES_256_GCM.tag_len());
    sealed.extend_from_slice(&header);
    sealed.extend_from_slice(data);
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(header), &mut sealed[header.len()..])
        .map_err(|_| "無法加密本機資料")?;
    sealed.extend_from_slice(tag.as_ref());
    Ok(sealed)
}

fn load_from(path: &Path, password: &str) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|_| "無法讀取本機資料")?;
    open(file, password)
}

pub(super) fn open(mut file: impl Read, password: &str) -> Result<Vec<u8>, String> {
    let mut header = Header::default();
    file.read_exact(&mut header).map_err(|_| INVALID)?;
    if &header[..4] != VERSION {
        return Err("不支援此本機資料格式".into());
    }
    let tag_len = aead::AES_256_GCM.tag_len();
    let mut body = Vec::new();
    file.take((MAX_DATA + tag_len + 1) as u64)
        .read_to_end(&mut body)
        .map_err(|_| INVALID)?;
    if !(tag_len..=MAX_DATA + tag_len).contains(&body.len()) {
        return Err(INVALID.into());
    }
    let (key, nonce) = key_and_nonce(password, &header)?;
    let len = key
        .open_in_place(nonce, Aad::from(header), &mut body)
        .map_err(|_| INVALID)?
        .len();
    body.truncate(len);
    Ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_round_trip_and_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test/vault.bin");
        let password = "測試密碼至少八個字";
        let secret = b"test subscription";
        save_to(&path, password, secret).unwrap();
        let first = fs::read(&path).unwrap();
        assert!(!first.windows(secret.len()).any(|s| s == secret));
        save_to(&path, password, secret).unwrap();
        let mut second = fs::read(&path).unwrap();
        assert_ne!(first, second);
        assert!(save_to(&path, "太短了", b"bad").is_err());
        assert_eq!(load_from(&path, password).unwrap(), secret);
        assert!(load_from(&path, "wrong-password").is_err());
        *second.last_mut().unwrap() ^= 1;
        fs::write(&path, second).unwrap();
        assert!(load_from(&path, password).is_err());
        remove(&path).unwrap();
        assert!(!path.exists());
        remove(&path).unwrap();
    }

    #[test]
    fn truncated_and_oversized_snapshots_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vault.bin");
        fs::write(&path, VERSION).unwrap();
        assert!(load_from(&path, "password").is_err());
        let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len((MAX_DATA + 128) as u64).unwrap();
        assert!(load_from(&path, "password").is_err());
        assert!(save_to(&path, "password", &vec![0; MAX_DATA + 1]).is_err());
    }
}
