// Keep the AppKit glue in the Rust staticlib used by both macOS entry points.
use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=src/mac_app.m");
    println!("cargo:rerun-if-changed=src/mac_scan.m");
    println!("cargo:rustc-check-cfg=cfg(mimo_tray_lab)");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => panic!("unsupported Mac CPU"),
    };
    assert!(
        Command::new("xcrun")
            .args([
                "clang",
                "-arch",
                arch,
                "-O2",
                "-fobjc-arc",
                "-c",
                "src/mac_app.m",
                "-o"
            ])
            .arg(out.join("menu.o"))
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("xcrun")
            .args(["libtool", "-static", "-o"])
            .arg(out.join("libmac_menu.a"))
            .arg(out.join("menu.o"))
            .status()
            .unwrap()
            .success()
    );
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=mac_menu");
    println!("cargo:rustc-link-lib=framework=AppKit");
}
