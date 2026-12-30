"""Repack local MimoTrip releases into minimal desktop bundles and optional gzip assets.

Run with Python 3.10+. The original archives are read only. A non-Mac host can
extract macOS payloads but cannot issue a new signature for the reduced app.
"""
import argparse
from contextlib import contextmanager
import gzip
from hashlib import sha256
import json
import ntpath
from pathlib import Path, PureWindowsPath
import shutil
import stat
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import zipfile

ROOT = Path(__file__).resolve().parents[1]
WINDOWS, LINUX, MAC = "windows-x64", "linux-x64", "mac-arm64"
PLATFORMS = WINDOWS, LINUX, MAC
# Immutable sources for the native runtimes, licenses and fallback Rust Lite.
# The app, UI, CLI, plist, and current dependency supplement always come from this build.
RUNTIME_SHA256 = {
    WINDOWS: "29fdd40970d00860ca173ef94647b4bc1b850e8f1835a1006443e47657b19b68",
    MAC: "97784c06f949d06ab6e1574aeeaf5ddf2dfcd2b2d23a7ab52b9952c1e824d47f",
    LINUX: "19d3611fd0aab505176283f342913a6e8a6907632e49782445160a61e0851d08",
}
ENGINES = ("xray", "sing-box", "mihomo")
ASSETS = ("mimo-inspect",)
APP = "MimoTrip-mac-arm64/MimoTrip.app"
LITE_EXTRA_SOURCES = ("xray-rust-core-lib.rs", "xray-rust-connection.rs",
                      "xray-rust-socks.rs", "xray-rust-http_forward.rs")


def layout(platform):
    ext = ".exe" if platform == WINDOWS else ""
    binary = APP + "/Contents/MacOS/" if platform == MAC else ""
    core = binary if platform == MAC else "cores/"
    geo = APP + "/Contents/Resources/geo/" if platform == MAC else "cores/geo/"
    components = {core + name + ext: name for name in ENGINES}
    components[binary + "tools/mimo-inspect" + ext] = "mimo-inspect"
    for name in ("geoip.dat", "geosite.dat"):
        components[geo + name] = name
    apps = ["MimoTrip", "mimo-lite"]
    if platform != LINUX:
        apps.append("MimoTrip-ui")
    return components, {binary + name + ext: name + ext for name in apps}


def lite_path(platform):
    if platform == MAC:
        return APP + "/Contents/MacOS/xray-rust"
    return "cores/xray-rust" + (".exe" if platform == WINDOWS else "")


def check_lite_target(path, platform):
    """Reject an old build directory for a different host before signing."""
    with path.open("rb") as binary:
        header = binary.read(64)
        if platform == WINDOWS:
            binary.seek(int.from_bytes(header[60:64], "little"))
            valid = header[:2] == b"MZ" and binary.read(6) == b"PE\0\0\x64\x86"
        elif platform == MAC:
            valid = header[:8] == b"\xcf\xfa\xed\xfe\x0c\0\0\x01"
        else:
            valid = header[:6] == b"\x7fELF\x02\x01" and header[18:20] == b"\x3e\0"
    if not valid:
        raise ValueError(f"Expected a {platform} Rust Lite executable")


def lite_replacements(platform, directory):
    """Replace only the known CLI build outputs and their matching notices."""
    if not directory:
        return {}
    if directory.is_symlink() or not directory.is_dir():
        raise ValueError("Invalid Rust Lite build directory")
    executable = lite_path(platform)
    resources = APP + "/Contents/Resources/" if platform == MAC else "cores/"
    names = ["xray-rust-cli-lib.rs", "RustLite-NOTICE.txt", "RustLite-LICENSE", *LITE_EXTRA_SOURCES]
    if platform == WINDOWS:
        names.append("gotatun-buffer.rs")
    result = {resources + name: directory / name for name in names}
    result[executable] = directory / Path(executable).name
    if platform == LINUX:
        result["licenses/rust-lite.py"] = ROOT / "tools/rust-lite.py"
    for path in result.values():
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing or invalid Rust Lite output {path}")
    check_lite_target(result[executable], platform)
    return result


def digest(stream, dest=None):
    h = sha256()
    size = 0
    while chunk := stream.read(1024 * 1024):
        size += len(chunk)
        h.update(chunk)
        if dest is not None:
            dest.write(chunk)
    return {"size": size, "sha256": h.hexdigest()}


def metadata(path):
    with path.open("rb") as source:
        return {"file": path.name, **digest(source)}


@contextmanager
def gzip_writer(path):
    with path.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, compresslevel=6, mtime=0) as stream:
            yield stream


def component(source, platform, name, out):
    if name not in ASSETS:
        return digest(source)
    path = out / f"{name}-{platform}.gz"
    with gzip_writer(path) as stream:
        raw = digest(source, stream)
    with gzip.open(path, "rb") as check:
        if digest(check) != raw:
            raise ValueError(f"Gzip round trip failed for {path.name}")
    return {**raw, "gzip": metadata(path)}


def entries(archive):
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as source:
            for item in source.infolist():
                if stat.S_ISLNK(item.external_attr >> 16):
                    raise ValueError("Symbolic link in zip")
                mode = 0o755 if item.is_dir() or item.filename.endswith(".exe") else 0o644
                with source.open(item) as stream:
                    yield item.filename.rstrip("/"), mode, item.file_size, None if item.is_dir() else stream
    else:
        with tarfile.open(archive, "r|gz") as source:
            for item in source:
                if item.isdir():
                    yield item.name, item.mode, 0, None
                elif item.isfile():
                    with source.extractfile(item) as stream:
                        yield item.name, item.mode, item.size, stream
                else:
                    raise ValueError("Link or special file in tar")


def safe_name(name, seen):
    # Windows, macOS and Linux all read these same archives.
    reserved = getattr(ntpath, "isreserved", lambda part: PureWindowsPath(part).is_reserved())
    if (not name or "\\" in name or ":" in name or "\0" in name or name.casefold() in seen
            or any(part in ("", ".", "..") or part.endswith((" ", ".")) or reserved(part)
                   for part in name.split("/"))):
        raise ValueError(f"Unsafe or duplicate archive path {name!r}")
    seen.add(name.casefold())


def sign_mac(tree):
    if sys.platform != "darwin":
        raise RuntimeError("macOS is required to sign MimoTrip.app")
    app = tree / APP
    for helper in ("mimo-lite", "MimoTrip-ui", "xray-rust"):
        path = app / "Contents" / "MacOS" / helper
        subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", path], check=True)
    subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", app], check=True)
    subprocess.run(["/usr/bin/codesign", "--verify", "--deep", "--strict", app], check=True)


def write_package(tree, modes, path):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, mode in sorted(modes.items()):
                target = tree / name
                if target.is_dir():
                    archive.writestr(name + "/", b"")
                    continue
                item = zipfile.ZipInfo(name)
                item.create_system = 3
                item.external_attr = (stat.S_IFREG | mode) << 16
                item.compress_type = zipfile.ZIP_DEFLATED
                with target.open("rb") as src, archive.open(item, "w") as dst:
                    shutil.copyfileobj(src, dst)
    else:
        with gzip_writer(path) as stream, tarfile.open(fileobj=stream, mode="w|") as archive:
            for name, mode in sorted(modes.items()):
                item = archive.gettarinfo(str(tree / name), arcname=name)
                item.uid = item.gid = item.mtime = 0
                item.uname = item.gname = ""
                item.mode = mode
                if item.isdir():
                    archive.addfile(item)
                elif item.isfile():
                    with (tree / name).open("rb") as src:
                        archive.addfile(item, src)
                else:
                    raise ValueError("Unexpected staged file type")


def package(platform, dist, out, binaries=None, runtime=False, rust_lite_bin=None):
    suffix = ".zip" if platform == WINDOWS else ".tar.gz"
    source = dist / f"MimoTrip-{'minimal-' if runtime else ''}{platform}{suffix}"
    original = metadata(source)
    if runtime and (not binaries or original["sha256"] != RUNTIME_SHA256[platform]):
        raise ValueError("Release requires fresh binaries and the pinned v0.3.1 runtime archive")
    sums = dist / "SHA256SUMS.txt"
    if sums.is_file() and f"{original['sha256']}  {source.name}" not in sums.read_text(encoding="utf-8").splitlines():
        raise ValueError(f"Missing or incorrect source checksum for {source.name}")
    components, apps = layout(platform)
    can_pack = platform != MAC or sys.platform == "darwin"
    if not can_pack and (binaries or rust_lite_bin):
        raise ValueError("Replacing macOS executables requires macOS for ad-hoc signing")
    replacements = lite_replacements(platform, rust_lite_bin)
    record = {"source": original, "components": {}, "archive": None}
    modes, seen = {}, set()
    notice_name = (APP + "/Contents/Resources/" if platform == MAC else "") + "component-dependencies.txt"
    with TemporaryDirectory(dir=out) as temporary:
        tree = Path(temporary)
        for name, mode, size, stream in entries(source):
            safe_name(name, seen)
            if runtime and name == notice_name:
                continue
            if len(seen) > 512 or size > 128 * 1024 * 1024:
                raise ValueError("Unexpected release archive size")
            if name in components:
                if stream is None or not size:
                    raise ValueError(f"Missing executable or data for {name}")
                key = components[name]
                info = component(stream, platform, key, out)
                if info["size"] != size:
                    raise ValueError(f"Incorrect size for {name}")
                record["components"][key] = {"path": name, **info}
                continue
            if not can_pack:
                continue
            path = tree / name
            modes[name] = mode & 0o777
            if stream is None:
                if name in apps or name in replacements:
                    raise ValueError("Expected a regular file, found directory")
                path.mkdir(parents=True, exist_ok=True)
                continue
            path.parent.mkdir(parents=True, exist_ok=True)
            if name in replacements:
                shutil.copyfile(replacements[name], path)
            elif binaries and not runtime and name == lite_path(platform) and (binaries / name).exists():
                replacement = binaries / name
                if not replacement.is_file() or replacement.is_symlink():
                    raise ValueError("Invalid Rust Lite executable")
                shutil.copyfile(replacement, path)
            elif binaries and name in apps:
                built = binaries / apps[name]
                if built.is_symlink() or not built.is_file() or not built.stat().st_size:
                    raise ValueError(f"Missing replacement executable {built}")
                shutil.copyfile(built, path)
            elif binaries and name == APP + "/Contents/Info.plist":
                shutil.copyfile(ROOT / "assets/Info.plist", path)
            elif binaries and name in {"README.md", "README-linux.txt", "MimoTrip-mac-arm64/README.md"}:
                shutil.copyfile(ROOT / "docs/COMPONENTS.md", path)
            else:
                with path.open("xb") as file:
                    shutil.copyfileobj(stream, file)
            path.chmod(modes[name])
        if set(record["components"]) != (set() if runtime else set(components.values())):
            raise ValueError("Incomplete component set in source archive")
        if not can_pack:
            return record
        if not apps.keys() <= modes.keys():
            raise ValueError("Missing desktop executables")
        # The pinned runtime predates the connection observer. Ship the two
        # additional modified MPL files next to the CLI source on every host.
        for name in replacements.keys() - modes.keys():
            if Path(name).name not in LITE_EXTRA_SOURCES:
                raise ValueError(f"Source archive is missing Rust Lite file {name}")
            safe_name(name, seen)
            shutil.copyfile(replacements[name], tree / name)
            modes[name] = 0o644
        lite = tree / lite_path(platform)
        if not lite.is_file() or not lite.stat().st_size or (platform != WINDOWS and not (modes[lite_path(platform)] & 0o111)):
            raise ValueError("Missing bundled Rust Lite")
        if binaries:
            notices = ROOT / "docs/component-dependencies.txt"
            notice_name = (APP + "/Contents/Resources/" if platform == MAC else "") + notices.name
            if notice_name in modes:
                raise ValueError("Unexpected duplicate dependency notices")
            shutil.copyfile(notices, tree / notice_name)
            modes[notice_name] = 0o644
        if platform == MAC:
            sign_mac(tree)
            modes[APP + "/Contents/_CodeSignature/CodeResources"] = 0o644
        output = out / f"MimoTrip-minimal-{platform}{suffix}"
        write_package(tree, modes, output)
        record["archive"] = metadata(output)
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=ROOT / "dist")
    parser.add_argument("--runtime", action="store_true",
                        help="Use the pinned v0.3.1 minimal archive only for runtime dependencies")
    parser.add_argument("--out", type=Path, default=ROOT / "target/on-demand")
    parser.add_argument("--platform", action="append", choices=PLATFORMS)
    parser.add_argument("--rust-lite-bin", type=Path,
                        help="Fresh tools/rust-lite.py cli output for a single --platform")
    for os_name in ("windows", "linux", "mac"):
        parser.add_argument(f"--{os_name}-bin", type=Path,
                            help="Directory with newly built MimoTrip, mimo-lite and (except Linux) MimoTrip-ui")
    args = parser.parse_args()
    if args.rust_lite_bin and len(args.platform or []) != 1:
        parser.error("--rust-lite-bin requires exactly one --platform")
    dist, out = args.dist.resolve(), args.out.resolve()
    if out.is_relative_to(dist) or out.is_relative_to((ROOT / "dist").resolve()):
        parser.error("Output must be outside dist")
    out.mkdir(parents=True, exist_ok=True)
    manifest = out / "manifest.json"
    records = json.loads(manifest.read_text(encoding="utf-8")) if manifest.is_file() else {}
    with TemporaryDirectory(dir=out) as temporary:
        staging = Path(temporary)
        for platform in dict.fromkeys(args.platform or PLATFORMS):
            replacement = getattr(args, platform.split("-")[0] + "_bin")
            records[platform] = package(platform, dist, staging, replacement, args.runtime, args.rust_lite_bin)
            print(platform, records[platform]["archive"] or "payloads only (sign on macOS)")
        for file in staging.iterdir():
            file.replace(out / file.name)
        tmp = staging / manifest.name
        tmp.write_bytes((json.dumps(records, indent=2, sort_keys=True) + "\n").encode("utf-8"))
        tmp.replace(manifest)


if __name__ == "__main__":
    main()
