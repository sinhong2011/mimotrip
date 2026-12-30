"""Build the optional MimoTrip xray-rust CLI or the iOS static SDK.

Python 3.12+ and Rust 1.96.0 with native build tools. Run from a clean directory:
  python3 tools/rust-lite.py cli --output dist/cores
  python3 tools/rust-lite.py ios --output ios/Vendor
The second command requires Xcode and LLVM objcopy. Set LLVM_OBJCOPY to
its path when using a non-standard installation. No toolchains are installed.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request
import zipfile

VERSION = "0.12.0"
CORE = "8a581cb2ffb6028408c3c56d6e72b3c4c06a630b7258e6530e547c39dae5f7f0"
APPLE = "6204a359fe5be3e602e350acf8aa35c12f43e089dbadcec7edb2678f0abaa8df"
BASE = "https://github.com/aimalygin/{}/releases/download/v" + VERSION + "/"


def digest(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def get(folder, repo, name, expected):
    target = folder / name
    with urllib.request.urlopen(BASE.format(repo) + name, timeout=120) as response:
        with target.open("xb") as out:
            shutil.copyfileobj(response, out)
    if digest(target) != expected:
        raise SystemExit("Unexpected SHA-256 for " + name)
    return target


def adapt_observer(root):
    """Expose a bounded, on-demand snapshot over the existing parent pipes."""
    src = root / "crates/xray-core-rs/src"
    for name, checksum, marker, extra in [
        ("lib.rs", "4f9c751bcfdd16fa1c7db3eecb55e280781c510c60e7cb0bf7d06711d89ea7e3",
         "    pub fn connection_snapshot(&self)", """
    pub fn mimo_registry(&self) -> Arc<ConnectionRegistry> {
        Arc::clone(&self.connection_registry)
    }

"""),
        ("connection.rs", "e7b10509577aafdfc38a21d2bde01a00342d63577d32bf17f3e4a6f9ed187637",
         "    pub fn snapshot(&self) -> ConnectionSnapshot", """
    // Clone only the most recent 100 active targets. Never expose credentials,
    // remote source addresses, config, URLs or request bodies to the supervisor.
    pub fn mimo_rows(&self) -> Vec<(u64, String, u16, bool, String, u64, u64, String)> {
        use xray_routing::{Network, TargetAddr};
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.active.values().rev().filter_map(|entry| {
            let c = &entry.info;
            if c.state != ConnectionState::Active { return None; }
            let host = match &c.target.addr {
                TargetAddr::Domain(s) if s.len() <= 253 && s.bytes().all(|b|
                    b.is_ascii_alphanumeric() || b".-_".contains(&b)) => s.clone(),
                TargetAddr::Ip(ip) => ip.to_string(),
                _ => return None,
            };
            let tag = match c.outbound_tag.as_deref().unwrap_or("") {
                name @ ("direct" | "proxy" | "block" | "reject") => name,
                name if name.strip_prefix("mimo-group-").is_some_and(|n|
                    n.len() <= 2 && n.bytes().all(|b| b.is_ascii_digit())) => name,
                _ => "",
            };
            Some((c.id.get(), host, c.target.port, c.network == Network::Udp, tag.to_owned(),
                entry.traffic.uplink_bytes.load(Ordering::Acquire),
                entry.traffic.downlink_bytes.load(Ordering::Acquire),
                entry.mimo_peer.map(|addr| addr.to_string()).unwrap_or_default()))
        }).take(100).collect()
    }

"""),
    ]:
        path = src / name
        code = path.read_text(encoding="utf-8")
        if digest(path) != checksum or code.count(marker) != 1:
            raise SystemExit("Unexpected Rust Lite source " + name)
        code = code.replace(marker, extra + marker)
        if name == "connection.rs":
            code = code.replace("struct ConnectionEntry {", """struct ConnectionEntry {
    mimo_peer: Option<std::net::SocketAddr>,""").replace(
                "            ConnectionEntry {\n                info,", """            ConnectionEntry {
                mimo_peer,
                info,""").replace(
                "    ) -> ConnectionLease {\n        let id = loop {", """    ) -> ConnectionLease {
        self.register_with_peer(None, inbound_tag, outbound_tag, target)
    }

    pub(crate) fn register_with_peer(
        self: &Arc<Self>,
        peer: Option<std::net::SocketAddr>,
        inbound_tag: Option<String>,
        outbound_tag: Option<String>,
        target: Target,
    ) -> ConnectionLease {
        static TRACKING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let mimo_peer = peer.filter(|addr| {
            target.network == xray_routing::Network::Tcp && addr.port() != 0
                && addr.ip().is_loopback()
                && *TRACKING.get_or_init(|| std::env::var("MIMO_LITE_CONTROL").as_deref() == Ok("1"))
        });
        let id = loop {""")
        path.write_text(code, encoding="utf-8", newline="\n")
    # Reuse the actual TCP peer captured before routing. UDP associations,
    # TUN flows and reverse connections retain the unmodified register path.
    for name, receiver, checksum in [
        ("socks.rs", "connection_registry", "ecb5d2a19758ab41eb9d9665027d8ac886b54ecd3cd634b7b1c0a8a268e06dbe"),
        ("http_forward.rs", "context.registry", "30375a6cbd7dd5f3113db0096b3b6d335969da04171f361036d53990b4c968c4"),
    ]:
        path = src / name
        code = path.read_text(encoding="utf-8")
        marker = f"let connection = {receiver}.register("
        if digest(path) != checksum or code.count(marker) != 1:
            raise SystemExit("Unexpected Rust Lite TCP source " + name)
        code = code.replace(marker, f"let connection = {receiver}.register_with_peer(\n        route.source,")
        path.write_text(code, encoding="utf-8", newline="\n")


def adapt_cli(root):
    """Load run -config - from a bounded private pipe."""
    lib = root / "crates/xray-cli/src/lib.rs"
    if digest(lib) != "d4688c980213352631f1534bbde6ac2217d742fe37c736d1c02429766d607eaa":
        raise SystemExit("Unexpected upstream CLI source")
    old = "let raw = fs::read_to_string(path).map_err("
    new = r"""let raw = if path == Path::new("-") {
        use std::io::{self, BufRead, Read};
        const LIMIT: u64 = 4 * 1024 * 1024;
        let mut data = String::new();
        let mut input = io::stdin().lock().take(LIMIT + 1);
        let framed = env::var("MIMO_LITE_CONTROL").as_deref() == Ok("1");
        let read = if framed { input.read_line(&mut data) } else { input.read_to_string(&mut data) };
        read.and_then(|size| {
                if size as u64 > LIMIT {
                    Err(io::Error::new(io::ErrorKind::InvalidData, "configuration too large"))
                } else {
                    Ok(data)
                }
            })
    } else {
        fs::read_to_string(path)
    }.map_err("""
    text = lib.read_text(encoding="utf-8")
    if text.count(old) != 1:
        raise SystemExit("Unexpected configuration reader")
    adapt_observer(root)
    start = "    core.start().await?;"
    if text.count(start) != 1:
        raise SystemExit("Unexpected core start")
    hook = r"""
    if env::var("MIMO_LITE_CONTROL").as_deref() == Ok("1") {
        let registry = core.mimo_registry();
        std::thread::spawn(move || {
            use std::io::{self, BufRead, Read, Write};
            let mut input = io::stdin().lock();
            let mut output = io::stdout().lock();
            loop {
                let mut line = String::new();
                if (&mut input).take(24).read_line(&mut line).is_err() { break; }
                let Some(command) = line.strip_suffix('\n') else { break };
                let result = if command == "00" {
                    // One registry snapshot counts bytes exactly once across close.
                    // Never derive totals from the capped active connection list.
                    let (mut up, mut down) = (0u64, 0u64);
                    for tag in registry.accounting_snapshot().outbounds {
                        up = up.saturating_add(tag.uplink_bytes).saturating_add(tag.active_uplink_bytes);
                        down = down.saturating_add(tag.downlink_bytes).saturating_add(tag.active_downlink_bytes);
                    }
                    serde_json::to_writer(&mut output, &(up, down))
                } else {
                    // Zero requests a snapshot. A nonzero ID closes only that connection.
                    let Ok(id) = command.parse::<u64>() else { break };
                    let ok = id == 0 || xray_core_rs::ConnectionId::from_raw(id)
                        .is_some_and(|id| registry.close(id).is_ok());
                    serde_json::to_writer(&mut output, &(ok, registry.mimo_rows()))
                };
                if result.is_err()
                    || output.write_all(b"\n").and_then(|_| output.flush()).is_err() { break; }
            }
        });
    }
"""
    lib.write_text(text.replace(old, new).replace(start, start + hook), encoding="utf-8", newline="\n")
    if os.name == "nt":
        # The bundled fork declares Wintun optional, but its downcast was
        # compiled even without the 'tun' feature. Retain normal I/O checks.
        tun = root / "vendor/gotatun/src/tun/buffer.rs"
        if digest(tun) != "0905dae8edbd039d85c39cb0d4ecbf4004b63db60a715031c1da3ccb6095d7f9":
            raise SystemExit("Unexpected gotatun source")
        code = tun.read_text(encoding="utf-8")
        test = "        if let Some(ERROR_HANDLE_EOF) = err"
        tun.write_text(code.replace(test, '        #[cfg(feature = "tun")]\n' + test),
                       encoding="utf-8", newline="\n")


def cli(root, out):
    name = "xray-rust.exe" if os.name == "nt" else "xray-rust"
    if (out / name).exists():
        raise SystemExit("Choose an empty output directory")
    adapt_cli(root)
    environment = {**os.environ, "CARGO_TARGET_DIR": str(root / "target")}
    # Keep local source paths out of panic messages in the bundled CLI.
    # Cargo prefers the encoded form, which also handles paths with spaces.
    flags = environment.get("CARGO_ENCODED_RUSTFLAGS", "").split("\x1f")
    if flags == [""]:
        flags = environment.get("RUSTFLAGS", "").split()
    # On macOS Cargo can record /tmp while rustc records /private/tmp.
    # Remap both spellings without assuming either path is a symlink.
    def remap(path, name):
        for source in dict.fromkeys((path.absolute(), path.resolve())):
            flags.append(f"--remap-path-prefix={source}={name}")

    remap(Path.home(), "/build")
    for key, prefix in (("CARGO_HOME", "/cargo"), ("RUSTUP_HOME", "/rustup")):
        if environment.get(key) and Path(environment[key]).is_absolute():
            remap(Path(environment[key]), prefix)
    remap(root, "/rust-lite")
    if os.name == "nt":
        # 0.12.0 denies the dead_code warning for its Unix-only mmap threshold.
        flags.append("--cap-lints=warn")
    environment["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join(flags)
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "xray-cli"],
                   cwd=root, check=True, env=environment)
    shutil.copy2(root / "target/release" / name, out / name)
    shutil.copy2(root / "crates/xray-cli/src/lib.rs", out / "xray-rust-cli-lib.rs")
    shutil.copy2(root / "crates/xray-core-rs/src/lib.rs", out / "xray-rust-core-lib.rs")
    for source_name in ("connection.rs", "socks.rs", "http_forward.rs"):
        shutil.copy2(root / "crates/xray-core-rs/src" / source_name, out / ("xray-rust-" + source_name))
    if os.name == "nt":
        shutil.copy2(root / "vendor/gotatun/src/tun/buffer.rs", out / "gotatun-buffer.rs")
    print(name, digest(out / name))


def isolate_unwind(archive, simulator):
    # MimoEngine and the SDK bundle different versions of the Rust standard
    # library. Keep every reference to each archive's own unwind personality.
    objcopy = os.environ.get("LLVM_OBJCOPY") or shutil.which("llvm-objcopy")
    if not objcopy:
        objcopy = next((str(p) for p in [
            Path("/opt/homebrew/opt/llvm/bin/llvm-objcopy"),
            Path("/usr/local/opt/llvm/bin/llvm-objcopy"),
        ] if p.is_file()), None)
    if not objcopy:
        raise SystemExit("LLVM objcopy is required for the iOS static libraries")
    slices = []
    for arch in (("arm64", "x86_64") if simulator else ("arm64",)):
        source = archive
        if simulator:
            source = archive.with_name(f"{arch}.a")
            subprocess.run(["lipo", archive, "-thin", arch, "-output", source], check=True)
        fixed = archive.with_name(f"fixed.{arch}.a")
        subprocess.run([objcopy, "--redefine-sym", "_rust_eh_personality=_mimo_lite_personality",
                        source, fixed], check=True)
        subprocess.run(["ranlib", fixed], check=True)
        slices.append(fixed)
    if simulator:
        subprocess.run(["lipo", "-create", *slices, "-output", archive], check=True)
    else:
        slices[0].replace(archive)


def apple(work, root, out):
    sdk = get(work, "xray-rust-mobile", "XrayRust.xcframework.zip", APPLE)
    args = ["xcodebuild", "-create-xcframework"]
    with zipfile.ZipFile(sdk) as archive:
        for arch in ("ios-arm64", "ios-arm64_x86_64-simulator"):
            lib = Path(archive.extract(f"XrayRust.xcframework/{arch}/libxray_ffi.a", work))
            isolate_unwind(lib, arch.endswith("simulator"))
            args.extend(["-library", lib, "-headers", str(root / "crates/xray-ffi/include")])
    subprocess.run([*args, "-output", str(out / "RustLite.xcframework")], check=True)


def notice(out, platform):
    origin = BASE.format("xray-rust") + f"xray-rust-{VERSION}.tar.gz"
    lines = [
        f"MimoTrip Rust Lite uses aimalygin/xray-rust v{VERSION} (MPL 2.0).",
        "See RustLite-LICENSE. Rebuild with tools/rust-lite.py.",
        "Corresponding upstream source archive", origin, f"SHA-256 {CORE}",
    ]
    if platform == "ios":
        lines += [
            "", "Apple SDK archive (C ABI 1.19)",
            BASE.format("xray-rust-mobile") + "XrayRust.xcframework.zip", f"SHA-256 {APPLE}",
            "The package contains the iOS libraries and matching headers. To coexist",
            "with MimoEngine, LLVM objcopy renames _rust_eh_personality and all its",
            "references to _mimo_lite_personality. No protocol code was changed.",
        ]
    else:
        lines += [
            "", "The adjacent xray-rust-cli-lib.rs replaces crates/xray-cli/src/lib.rs.",
            "It adds bounded stdin support for run -config - and optional private pipe inspection.",
            "The 00 command returns only cumulative upload and download bytes, including live traffic.",
            "xray-rust-core-lib.rs replaces crates/xray-core-rs/src/lib.rs.",
            "xray-rust-connection.rs replaces crates/xray-core-rs/src/connection.rs.",
            "xray-rust-socks.rs replaces crates/xray-core-rs/src/socks.rs.",
            "xray-rust-http_forward.rs replaces crates/xray-core-rs/src/http_forward.rs.",
            "They expose the active registry and a bounded snapshot of its counters.",
            "The optional snapshot includes local TCP loopback peers for app attribution.",
        ]
        if os.name == "nt":
            lines += [
                "The adjacent gotatun-buffer.rs replaces vendor/gotatun/src/tun/buffer.rs.",
                "It checks Wintun errors only when the optional tun feature is enabled.",
            ]
    (out / "RustLite-NOTICE.txt").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("platform", choices=("cli", "ios"))
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    files = ["RustLite-LICENSE", "RustLite-NOTICE.txt"]
    if args.platform == "ios":
        files.append("RustLite.xcframework")
    else:
        files.extend(["xray-rust-cli-lib.rs", "xray-rust-core-lib.rs", "xray-rust-connection.rs",
                      "xray-rust-socks.rs", "xray-rust-http_forward.rs", "gotatun-buffer.rs",
                      "xray-rust.exe" if os.name == "nt" else "xray-rust"])
    if any(os.path.lexists(out / name) for name in files):
        raise SystemExit("Rust Lite files already exist. Choose an empty output directory.")
    with tempfile.TemporaryDirectory(prefix="mimo-rustlite-") as folder:
        work = Path(folder)
        stem = f"xray-rust-{VERSION}"
        source = get(work, "xray-rust", stem + ".tar.gz", CORE)
        with tarfile.open(source) as archive:
            archive.extractall(work, filter="data")
        root = work / stem
        if args.platform == "cli":
            cli(root, out)
        else:
            apple(work, root, out)
        shutil.copy2(root / "LICENSE", out / "RustLite-LICENSE")
        notice(out, args.platform)


if __name__ == "__main__":
    main()
