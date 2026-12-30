//! Small local UI preferences, independent of the proxy profile and sync.
use crate::{language::Language, vault};
use std::{
    fs,
    io::{self, Write},
    ops::RangeInclusive,
    path::Path,
};

pub(super) const SIDEBAR_WIDTH: u64 = 99002;
pub(super) const COMPACT_NODES: u64 = 99003;
const DENSITY_FILE: &str = "node-density";
pub(super) const WIDTHS: RangeInclusive<usize> = 160..=320;
const DEFAULT_WIDTH: usize = 192;
const WIDTH_FILE: &str = "sidebar-width";

pub(super) fn read(file: &Path) -> Option<String> {
    let meta = file.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 16 {
        return None;
    }
    fs::read_to_string(file).ok()
}

pub(super) fn write(file: &Path, text: &str) -> io::Result<()> {
    let mut pending =
        tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    pending.write_all(text.as_bytes())?;
    pending.persist(file)?;
    Ok(())
}

fn width_at(file: &Path) -> usize {
    read(file)
        .filter(|s| s.len() == 3)
        .and_then(|s| s.parse().ok())
        .filter(|n| WIDTHS.contains(n))
        .unwrap_or(DEFAULT_WIDTH)
}

pub(super) fn load_sidebar_width() -> usize {
    vault::components_root()
        .map(|dir| width_at(&dir.with_file_name(WIDTH_FILE)))
        .unwrap_or(DEFAULT_WIDTH)
}

pub(super) fn save_sidebar_width(width: usize, lang: Language) -> Result<(), String> {
    let file = vault::components_root()?.with_file_name(WIDTH_FILE);
    write(&file, &width.to_string()).map_err(|_| {
        lang.pick(
            "無法儲存側欄寬度",
            "无法保存侧栏宽度",
            "Could not save the sidebar width",
        )
        .to_owned()
    })
}

fn compact_at(file: &Path) -> bool {
    read(file).as_deref() == Some("compact")
}

pub(super) fn load_compact_nodes() -> bool {
    vault::components_root().is_ok_and(|dir| compact_at(&dir.with_file_name(DENSITY_FILE)))
}

pub(super) fn save_compact_nodes(compact: bool, lang: Language) -> Result<(), String> {
    let file = vault::components_root()?.with_file_name(DENSITY_FILE);
    write(&file, if compact { "compact" } else { "standard" }).map_err(|_| {
        lang.pick(
            "無法儲存節點列表密度",
            "无法保存节点列表密度",
            "Could not save node list density",
        )
        .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn width_survives_restarts_with_invalid_files_falling_back() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(WIDTH_FILE);
        assert_eq!(width_at(&file), 192);
        for width in [160, 192, 247, 320] {
            write(&file, &width.to_string()).unwrap();
            assert_eq!(width_at(&file), width);
        }
        for bad in ["", "159", "321", "abc", "1920", "00000000000000000160"] {
            fs::write(&file, bad).unwrap();
            assert_eq!(width_at(&file), 192);
        }
    }

    #[test]
    fn compact_list_is_local_and_ignores_invalid_settings() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(DENSITY_FILE);
        assert!(!compact_at(&file));
        for value in ["compact", "standard", "corrupt", "compact extra", ""] {
            write(&file, value).unwrap();
            assert_eq!(compact_at(&file), value == "compact");
        }
        let mut s = crate::Session::new();
        let profile = serde_json::to_vec(&s.profile).unwrap();
        let (_tx, pending) = crate::PendingWork::channel(None);
        s.pending = Some(pending);
        for (value, expected) in [(1, 1), (2, 1), (0, 0), (u64::MAX, 0)] {
            s.apply(COMPACT_NODES, value, &[]);
            assert_eq!(s.value(COMPACT_NODES), expected);
        }
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), profile);
        assert!(s.pending.is_some() && !s.changed && !s.error);
    }

    #[test]
    fn resizing_while_busy_preserves_the_profile_and_pending_work() {
        let mut s = crate::Session::new();
        let profile = serde_json::to_vec(&s.profile).unwrap();
        let (_tx, pending) = crate::PendingWork::channel(None);
        s.pending = Some(pending);
        for width in [160, 320, 218] {
            s.apply(SIDEBAR_WIDTH, width, &[]);
            assert_eq!(s.value(SIDEBAR_WIDTH), width);
        }
        for invalid in [0, 159, 321, u64::MAX] {
            s.apply(SIDEBAR_WIDTH, invalid, &[]);
            assert_eq!(s.value(SIDEBAR_WIDTH), 218);
        }
        assert_eq!(serde_json::to_vec(&s.profile).unwrap(), profile);
        assert!(s.pending.is_some() && !s.changed && !s.error);
    }
}
