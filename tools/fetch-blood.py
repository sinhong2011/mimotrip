"""Verify Blood 0.0.30 and unpack it locally, without running an installer."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import sysconfig
import tarfile
import tempfile
import urllib.request
import zipfile

VERSION = "0.0.30"
# https://github.com/anomalyco/blood/releases/tag/v0.0.30
SHA256 = {
    "windows-x86_64": "cd2afe5aeeb4a63d72cf7800b27bb349a99b069ddbae7592852778dbf9fddbec",
    "linux-x86_64": "634709a5df3dcea0b6922ad6d48c426cfe92987f1457c4a13e678ab4915cf1ab",
    "linux-arm64": "db755c912a1de54152ba1cb7bebcc0cf7266356416df4f29e650df3bae96a387",
    "macos-arm64": "302e8fa1c7cdf15822870f8c4577eb7fd1f4796f06beedba6f545f2ac55007ed",
}
DEFAULT = Path(__file__).resolve().parents[1] / ".tools" / VERSION
MIB = 1024 * 1024


def host():
    system = platform.system().lower().replace("darwin", "macos")
    machine = platform.machine().lower()
    if system == "windows" and not machine:
        machine = sysconfig.get_platform().removeprefix("win-").lower()
    arch = {"amd64": "x86_64", "aarch64": "arm64"}.get(machine, machine)
    return f"{system}-{arch}"


class SecureRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if not newurl.startswith("https://"):
            raise ValueError("refusing non-HTTPS redirect")
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def verify(source, expected, copy=None):
    digest = hashlib.sha256()
    total = 0
    for block in iter(lambda: source.read(MIB), b""):
        total += len(block)
        if total > 256 * MIB:
            raise ValueError("archive exceeds 256 MiB")
        digest.update(block)
        if copy is not None:
            copy.write(block)
    if digest.hexdigest() != expected:
        raise ValueError(f"SHA-256 mismatch (got {digest.hexdigest()}, expected {expected})")


def safe_path(root, name):
    # Interpret path components identically on Windows and Unix.
    parts = name.removesuffix("/").split("/")
    for part in parts:
        if (not part or part.endswith((".", " ")) or "\\" in part or ":" in part or "\0" in part
                or re.fullmatch(r"(?i)(con|aux|nul|prn|com\d|lpt\d)(\..*)?", part)):
            raise ValueError("unsafe archive path")
    return root.joinpath(*parts)


def unpack(blob, root, windows):
    archive = zipfile.ZipFile(blob) if windows else tarfile.open(fileobj=blob, mode="r:gz")
    total = 0
    with archive:
        for index, item in enumerate(archive.infolist() if windows else archive):
            if windows:
                name, size = item.orig_filename, item.file_size
                directory, mode = item.is_dir(), item.external_attr >> 16
                regular = stat.S_IFMT(mode) in (0, stat.S_IFDIR if directory else stat.S_IFREG)
            else:
                name, size = item.name, item.size
                directory, mode = item.isdir(), item.mode
                regular = directory or item.isfile()
            total += size
            if not regular or size < 0 or index >= 4096 or total > 512 * MIB:
                raise ValueError("unsupported or oversized archive member")
            target = safe_path(root, name)
            if directory:
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            with (archive.open(item) if windows else archive.extractfile(item)) as src, target.open("xb") as dst:
                shutil.copyfileobj(src, dst, MIB)
                if dst.tell() != size:
                    raise ValueError("incomplete archive member")
            if os.name != "nt":
                target.chmod(0o755 if mode & 0o111 else 0o644)
    binary = Path("bin/blood.exe" if windows else "blood")
    store = Path("share/blood/std-store" if windows else "std-store")
    for path in (root / binary, root / store / "sysroot.k2"):
        if not path.is_file() or not path.stat().st_size:
            raise ValueError("missing compiler or sysroot")
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=SHA256, default=host(), help="release platform (default: build host)")
    parser.add_argument("--archive", type=Path, help="read an existing archive without downloading")
    action = parser.add_mutually_exclusive_group()
    action.add_argument("--output", type=Path, help=f"new directory (default: .tools/{VERSION})")
    action.add_argument("--verify-only", action="store_true", help="check SHA-256 only, without extracting")
    args = parser.parse_args()
    if args.platform not in SHA256:
        parser.error(f"no official Blood {VERSION} archive for {args.platform}")
    expected = SHA256[args.platform]
    windows = args.platform.startswith("windows-")
    filename = f"blood-{VERSION}-{args.platform}" + (".zip" if windows else ".tar.gz")
    url = f"https://github.com/anomalyco/blood/releases/download/v{VERSION}/{filename}"
    dest = (args.output or DEFAULT).absolute()
    if not args.verify_only and os.path.lexists(dest):
        parser.error(f"output already exists, choose a new --output directory: {dest}")

    source = args.archive.open("rb") if args.archive else urllib.request.build_opener(SecureRedirect).open(url, timeout=90)
    with source:
        if args.verify_only:
            verify(source, expected)
            print(f"{expected}  {filename}")
            return
        dest.parent.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dest.parent, prefix=".blood-") as staging:
            payload = Path(staging) / "payload"
            payload.mkdir()
            # Extract the same bytes we hashed, even if the source file changes.
            with tempfile.TemporaryFile(dir=staging) as blob:
                verify(source, expected, blob)
                blob.seek(0)
                binary = unpack(blob, payload, windows)
            if os.path.lexists(dest):
                raise FileExistsError(dest)
            payload.rename(dest)
    print(f"{expected}  {filename}")
    print(f"BLOOD_EXE={dest / binary}")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, EOFError, tarfile.TarError, zipfile.BadZipFile) as exc:
        raise SystemExit(f"fetch-blood: {exc}") from None
