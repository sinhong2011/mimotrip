//! Current resident set in KiB, including shared pages. A process may exit
//! between samples, so an unavailable measurement is distinct from zero.

#[cfg(windows)]
pub fn rss_kib(pid: u32) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::{
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let mut info = PROCESS_MEMORY_COUNTERS {
        cb: size,
        ..Default::default()
    };
    // SAFETY: the buffer matches the provided size and the handle is closed
    // exactly once after the query, including when the process has just exited.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = K32GetProcessMemoryInfo(handle, &mut info, size);
        CloseHandle(handle);
        (ok != 0).then_some(info.WorkingSetSize as u64 / 1024)
    }
}

#[cfg(target_os = "macos")]
pub fn rss_kib(pid: u32) -> Option<u64> {
    let pid = i32::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
    let size = size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: PROC_PIDTASKINFO writes a proc_taskinfo. Read only a complete result.
    unsafe {
        let n = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        );
        (n == size).then(|| info.assume_init().pti_resident_size / 1024)
    }
}

#[cfg(target_os = "linux")]
pub fn rss_kib(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: u64 = stat.split_ascii_whitespace().nth(1)?.parse().ok()?;
    // SAFETY: sysconf accepts this fixed numeric selector and no pointers.
    let page_size = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    Some(pages.checked_mul(page_size)? / 1024)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn rss_kib(_pid: u32) -> Option<u64> {
    None
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
#[test]
fn current_process_has_resident_pages() {
    assert!(rss_kib(std::process::id()).is_some_and(|kb| kb > 0));
    assert_eq!(rss_kib(u32::MAX), None);
}
