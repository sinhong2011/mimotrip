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


def adapt_cli(root):
    """Load run -config - from a bounded private pipe."""
    lib = root / "crates/xray-cli/src/lib.rs"
    if digest(lib) != "d4688c980213352631f1534bbde6ac2217d742fe37c736d1c02429766d607eaa":
        raise SystemExit("Unexpected upstream CLI source")
    old = "let raw = fs::read_to_string(path).map_err("
    new = """let raw = if path == Path::new("-") {
        use std::io::{self, Read};
        const LIMIT: u64 = 4 * 1024 * 1024;
        let mut data = String::new();
        io::stdin().lock().take(LIMIT + 1).read_to_string(&mut data)
            .and_then(|size| {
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
    lib.write_text(text.replace(old, new), encoding="utf-8", newline="\n")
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
    if os.name == "nt":
        # 0.12.0 denies the dead_code warning for its Unix-only mmap threshold.
        environment["RUSTFLAGS"] = "--cap-lints=warn"
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "xray-cli"],
                   cwd=root, check=True, env=environment)
    shutil.copy2(root / "target/release" / name, out / name)
    shutil.copy2(root / "crates/xray-cli/src/lib.rs", out / "xray-rust-cli-lib.rs")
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
            "It adds bounded standard input support for run -config -.",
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
        files.extend(["xray-rust-cli-lib.rs", "gotatun-buffer.rs",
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
