//! Current resident memory in KiB. RSS includes shared pages. The Windows UI
//! shows the private working set instead. A missing sample is distinct from zero.

#[cfg(not(windows))]
pub fn display_kib(pid: u32) -> Option<u64> {
    rss_kib(pid)
}

#[cfg(windows)]
pub fn display_kib(pid: u32) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX2},
        Threading::PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let process = open_process(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
    // Older Windows builds may accept a larger buffer but only fill the prefix.
    // A zero private working set is valid, so detect an untouched field separately.
    let mut info = PROCESS_MEMORY_COUNTERS_EX2 {
        cb: size,
        PrivateWorkingSetSize: usize::MAX,
        ..Default::default()
    };
    // SAFETY: the API accepts EX2 through a pointer to its base structure.
    let ok =
        unsafe { K32GetProcessMemoryInfo(process.as_raw_handle(), (&raw mut info).cast(), size) };
    if ok != 0 && info.cb == size && info.PrivateWorkingSetSize != usize::MAX {
        return Some(info.PrivateWorkingSetSize as u64 / 1024);
    }
    count_private_kib(pid)
}

#[cfg(windows)]
fn open_process(pid: u32, rights: u32) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::OpenProcess;

    // SAFETY: a non-null result is a new owning handle closed by OwnedHandle.
    unsafe {
        let handle = OpenProcess(rights, 0, pid);
        (!handle.is_null()).then(|| OwnedHandle::from_raw_handle(handle))
    }
}

#[cfg(windows)]
fn count_private_kib(pid: u32) -> Option<u64> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;
    use windows_sys::Win32::{
        Foundation::{ERROR_BAD_LENGTH, GetLastError},
        System::{
            ProcessStatus::{K32GetPerformanceInfo, K32QueryWorkingSet, PERFORMANCE_INFORMATION},
            Threading::{PROCESS_QUERY_INFORMATION, PROCESS_VM_READ},
        },
    };

    let process = open_process(pid, PROCESS_QUERY_INFORMATION | PROCESS_VM_READ)?;
    static PAGE_SIZE: OnceLock<u64> = OnceLock::new();
    let page_bytes = match PAGE_SIZE.get() {
        Some(&size) => size,
        None => {
            let mut info = PERFORMANCE_INFORMATION::default();
            let size = size_of::<PERFORMANCE_INFORMATION>() as u32;
            // SAFETY: the output buffer has exactly the specified size.
            if unsafe { K32GetPerformanceInfo(&mut info, size) } == 0 {
                return None;
            }
            *PAGE_SIZE.get_or_init(|| info.PageSize as u64)
        }
    };

    // PSAPI_WORKING_SET_INFORMATION is one ULONG_PTR count followed by one
    // ULONG_PTR per resident page. Allow growth between sizing and sampling.
    let mut len = 2usize;
    for _ in 0..3 {
        let bytes = u32::try_from(len.checked_mul(size_of::<usize>())?).ok()?;
        let mut words = Vec::new();
        words.try_reserve_exact(len).ok()?;
        words.resize(len, 0usize);
        // SAFETY: the writable, pointer-aligned buffer spans exactly `bytes`.
        let ok = unsafe {
            K32QueryWorkingSet(process.as_raw_handle(), words.as_mut_ptr().cast(), bytes)
        };
        if ok != 0 {
            return Some(private_pages(&words)?.checked_mul(page_bytes)? / 1024);
        }
        // SAFETY: read the calling thread's error immediately after the query.
        if unsafe { GetLastError() } != ERROR_BAD_LENGTH {
            return None;
        }
        let count = words[0];
        len = count.checked_add(count / 8 + 64)?;
    }
    None
}

#[cfg(windows)]
fn private_pages(words: &[usize]) -> Option<u64> {
    // PSAPI_WORKING_SET_BLOCK.Shared follows Protection:5 and ShareCount:3.
    const SHARED: usize = 1 << 8;
    let (&count, entries) = words.split_first()?;
    let pages = entries.get(..count)?;
    Some(pages.iter().filter(|&&flags| flags & SHARED == 0).count() as u64)
}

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

#[cfg(all(test, windows))]
#[test]
fn private_working_set_is_available_with_and_without_ex2() {
    let pid = std::process::id();
    assert!(display_kib(pid).is_some_and(|kb| kb > 0));
    assert!(count_private_kib(pid).is_some_and(|kb| kb > 0));
    assert_eq!(display_kib(u32::MAX), None);
}

#[cfg(all(test, windows))]
#[test]
fn private_pages_excludes_shareable_pages_and_buffer_padding() {
    // Shared pages can still have only one user. Ignore their share count.
    assert_eq!(private_pages(&[3, 0x004, 0x121, 0x143, 0x004]), Some(1));
    assert_eq!(private_pages(&[0, 0]), Some(0));
    assert_eq!(private_pages(&[2, 0x004]), None);
}
