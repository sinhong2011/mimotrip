#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    #[cfg(windows)]
    mimo::windows_tray::run();
    #[cfg(target_os = "macos")]
    mimo::macos_tray::run();
}
