"""Release checks shared by local builds and GitHub Actions (Python 3.10+)."""
import argparse
import hashlib
import plistlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PRODUCTS = {
    "MimoTrip-Setup-x64.exe": b"MZ",
    "MimoTrip-Windows-x64.zip": b"PK\x03\x04",
    "MimoTrip.dmg": None,
    "MimoTrip-macOS-arm64.tar.gz": b"\x1f\x8b",
    "MimoTrip-Linux-amd64.deb": b"!<arch>\n",
    "MimoTrip-Linux-x64.tar.gz": b"\x1f\x8b",
}


def version(tag=None):
    manifest = (ROOT / "Cargo.toml").read_text("utf-8")
    number = re.search(r'(?m)^version = "(\d+\.\d+\.\d+)"$', manifest).group(1)
    info = plistlib.loads((ROOT / "assets/Info.plist").read_bytes())
    if tag and tag != "v" + number:
        raise ValueError("Tag must match the desktop version")
    if info["CFBundleShortVersionString"] != number:
        raise ValueError("macOS bundle version mismatch")
    return number


def verify(folder):
    if {f.name for f in folder.iterdir()} - {"SHA256SUMS.txt"} != set(PRODUCTS):
        raise ValueError("Expected exactly six desktop downloads")
    lines = []
    for name, header in sorted(PRODUCTS.items()):
        file = folder / name
        if file.is_symlink() or not file.is_file() or not (1024**2 <= file.stat().st_size <= 128 * 1024**2):
            raise ValueError(f"Unexpected file or size for {name}")
        data = file.read_bytes()
        if not (data.startswith(header) if header else data[-512:-508] == b"koly"):
            raise ValueError(f"Incorrect file type for {name}")
        lines.append(f"{hashlib.sha256(data).hexdigest()}  {name}\n")
    output = folder / "SHA256SUMS.txt"
    if output.is_symlink():
        raise ValueError("Unsafe checksum destination")
    output.write_bytes("".join(lines).encode("ascii"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--tag")
    parser.add_argument("--assets", type=Path)
    options = parser.parse_args()
    print(version(options.tag))
    if options.assets:
        verify(options.assets)
