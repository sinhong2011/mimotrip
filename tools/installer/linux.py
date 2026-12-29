#!/usr/bin/env python3
"""Build Linux release assets from a minimal x64 tarball. Requires dpkg-dev and binutils."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
from tempfile import TemporaryDirectory

ICONS = Path(__file__).resolve().parents[2] / "assets/MimoTrip.iconset"
PORTABLE = "MimoTrip-Linux-x64.tar.gz"
INSTALLER = "MimoTrip-Linux-amd64.deb"
PROGRAMS = ("MimoTrip", "mimo-lite", "cores/xray-rust")
BINARIES = PROGRAMS + ("lib/libwgpu_native.so",)
DOCUMENTS = (".txt", ".md", ".py", ".rs", "LICENSE", "LICENSE.MIT", "LICENSE.APACHE")
DESKTOP = """[Desktop Entry]
Type=Application
Name=MimoTrip
GenericName=Proxy Client
Comment=Manage proxy nodes, subscriptions and routing rules
Comment[zh_TW]=管理代理節點、訂閱和分流規則
Comment[zh_CN]=管理代理节点、订阅和分流规则
Exec=/usr/bin/mimotrip
TryExec=/usr/bin/mimotrip
Icon=mimotrip
Terminal=false
Categories=Network;
"""


def stage_payload(archive, app, doc):
    # Copy files only. Never extract links, device nodes or archive ownership.
    seen = set()
    size = 0
    with tarfile.open(archive, "r|gz") as src:
        for item in src:
            name = item.name
            if name.startswith("./"):
                name = name[2:]
            if item.isdir() and name in ("", "."):
                continue
            if (name in seen or item.size < 0 or "\\" in name
                    or any(p in ("", ".", "..") for p in name.split("/"))
                    or not (item.isdir() or item.isreg())):
                raise ValueError(f"Invalid or duplicate archive member {name!r}")
            seen.add(name)
            size += item.size
            if len(seen) > 512 or size > 256 * 1024 * 1024:
                raise ValueError("Unexpected Linux archive size")
            if item.isdir():
                continue
            if name in BINARIES:
                dest = app / name
                if not item.size or (name in PROGRAMS and not item.mode & 0o111):
                    raise ValueError(f"Empty or non-executable program: {name}")
            else:
                # Keep the source and notice trees, without shipping extra executables.
                if not name.endswith(DOCUMENTS):
                    raise ValueError(f"Unexpected file in minimal Linux archive: {name}")
                dest = doc / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            with src.extractfile(item) as stream, dest.open("xb") as out:
                shutil.copyfileobj(stream, out)
            dest.chmod(0o755 if name in PROGRAMS else 0o644)
    for name in BINARIES:
        path = app / name
        if not path.is_file():
            raise ValueError(f"Missing {name}")
        with path.open("rb") as src:
            header = src.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or header[18:20] != b"\x3e\x00":
            raise ValueError(f"Expected an amd64 ELF file: {name}")
    # Symlinks in /usr/bin still resolve $ORIGIN relative to the real ELF path.
    dynamic = subprocess.check_output(["readelf", "-d", app / "MimoTrip"], text=True)
    if "$ORIGIN/lib" not in dynamic:
        raise ValueError("MimoTrip must search $ORIGIN/lib for the bundled WebGPU runtime")


def build(archive, output, version):
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[~+-][0-9A-Za-z.]+)?", version):
        raise ValueError("Expected a version such as 0.3.3")
    output.mkdir(parents=True, exist_ok=True)
    for target in (output / INSTALLER, output / PORTABLE):
        if target.is_symlink() or (target.exists() and not target.is_file()):
            raise ValueError(f"Invalid output path: {target}")
    # Use a native staging filesystem even when publishing onto a mounted Windows volume.
    with TemporaryDirectory() as tmp, TemporaryDirectory(dir=output) as publish:
        work = Path(tmp)
        pkg = work / "debian/mimotrip"
        app = pkg / "usr/lib/mimotrip"
        doc = pkg / "usr/share/doc/mimotrip"
        deb = Path(publish) / INSTALLER
        portable = Path(publish) / PORTABLE
        shutil.copyfile(archive, portable)
        stage_payload(portable, app, doc)

        (pkg / "usr/bin").mkdir()
        for command, binary in (("mimotrip", "MimoTrip"), ("mimo-lite", "mimo-lite")):
            (pkg / "usr/bin" / command).symlink_to(f"../lib/mimotrip/{binary}")
        desktop = pkg / "usr/share/applications/mimotrip.desktop"
        desktop.parent.mkdir()
        desktop.write_text(DESKTOP, encoding="utf-8")
        if shutil.which("desktop-file-validate"):
            subprocess.run(["desktop-file-validate", desktop], check=True)
        for size in (16, 32, 128, 256, 512):
            icon = pkg / f"usr/share/icons/hicolor/{size}x{size}/apps/mimotrip.png"
            icon.parent.mkdir(parents=True)
            shutil.copyfile(ICONS / f"icon_{size}x{size}.png", icon)

        (pkg / "DEBIAN").mkdir()
        (work / "debian/control").write_text("Source: mimotrip\n", encoding="ascii")
        # dpkg-shlibdeps reads the ELF version requirements without running the app.
        deps = subprocess.check_output(
            ["dpkg-shlibdeps", "-O", f"-l{app}/lib", *(app / name for name in BINARIES)],
            cwd=work, text=True,
        ).strip()
        if not deps.startswith("shlibs:Depends=") or "\n" in deps:
            raise ValueError("Unable to determine Linux runtime dependencies")
        # Vulkan and the QR file picker are loaded at runtime, outside ELF DT_NEEDED.
        depends = deps.removeprefix("shlibs:Depends=")
        size = sum((p.stat().st_size + 1023) // 1024 if p.is_file() and not p.is_symlink()
                   else 1 for p in (pkg / "usr").rglob("*"))
        (pkg / "DEBIAN/control").write_text(f"""Package: mimotrip
Version: {version}
Section: net
Priority: optional
Architecture: amd64
Maintainer: MimoTrip <sinhong2011@users.noreply.github.com>
Homepage: https://github.com/sinhong2011/mimotrip
Installed-Size: {size}
Depends: {depends}, ca-certificates, libvulkan1, zenity | kdialog
Recommends: vulkan-icd, fonts-noto-cjk, libglib2.0-bin, gsettings-desktop-schemas
Description: Desktop proxy client with routing rules and encrypted configuration sharing
 Includes the MimoTrip desktop app, the mimo-lite CLI and the Rust Lite engine.
""", encoding="utf-8")
        subprocess.run(["dpkg-deb", "--root-owner-group", "--build", pkg, deb], check=True)
        subprocess.run(["dpkg-deb", "--info", deb], check=True)
        for asset in (deb, portable):
            asset.replace(output / asset.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    os.umask(0o022)
    os.environ.setdefault("SOURCE_DATE_EPOCH", "0")
    build(args.archive, args.output, args.version)
