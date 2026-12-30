//! Navigation only. No GitHub token, star request, user data or dynamic URL.
const REPO: &str = "https://github.com/sinhong2011/mimotrip";

pub(super) fn url(index: usize) -> Option<&'static str> {
    match index {
        0 => Some(REPO),
        1 => Some("https://github.com/sinhong2011/mimotrip/releases"),
        2 => Some("https://github.com/sinhong2011/mimotrip/issues"),
        _ => None,
    }
}

pub(super) fn build() -> String {
    let system = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        other => other,
    };
    format!("{system} {arch}")
}

pub(super) fn open(index: usize) -> Result<(), ()> {
    let target = url(index).ok_or(())?;
    #[cfg(windows)]
    {
        let link: Vec<u16> = target.encode_utf16().chain([0]).collect();
        // A null verb delegates the static https URL to the default browser.
        let result = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                link.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        if result as isize <= 32 {
            return Err(());
        }
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let opener = "/usr/bin/open";
        #[cfg(not(target_os = "macos"))]
        let opener = "/usr/bin/xdg-open";
        let mut child = std::process::Command::new(opener)
            .arg(target)
            .spawn()
            .map_err(|_| ())?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}

#[test]
fn project_links_are_fixed_browser_destinations() {
    assert_eq!(url(0), Some(REPO));
    for n in 1..=2 {
        assert_eq!(
            url(n).unwrap().strip_prefix(REPO),
            Some(if n == 1 { "/releases" } else { "/issues" })
        );
    }
    assert!(open(3).is_err() && open(usize::MAX).is_err());
}
