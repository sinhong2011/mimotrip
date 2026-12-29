"""Fetch only pinned V2Fly assets. Run python tools/fetch-geo.py dist/cores/geo."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
from pathlib import Path
import tempfile
import urllib.request


# Archive digests and checksum-file digests from GitHub Releases. License
# digests are pinned to the same release tags on raw.githubusercontent.com.
GEO = [
    ("geoip", "202612050636", "geoip.dat", "geoip.dat",
     "abfb82e23d03573848fd58c2504813a95ad409abec6e2b234f287a69bae54579",
     "d2c1b12463e0cbf14927fc827e0ce2d1afdbd74804e5f8534f6c2242d25d6e8f",
     "5e436ff8ffbb77d8607220e9bce20c8915d860010feeb6c1ebef5a85688e9b39"),
    ("domain-list-community", "20261228130419", "dlc.dat", "geosite.dat",
     "867b9c270add868c9ae8c4847f0c53ededa00100cf3410803766c73711df0eee",
     "d75290e9d7ac9e5772124cc2b992fc41ad91f43813d1602d1b612b0df4bf5484",
     "b9d84a22870d3f21c91a4c6e410c9cc51d00902f5233ad0c84011479244bf7d2"),
]


def fetch(url, digest, limit):
    with urllib.request.urlopen(url, timeout=90) as response:
        if not response.url.startswith("https://"):
            raise RuntimeError("Refusing a non-TLS redirect")
        data = response.read(limit + 1)
    if len(data) > limit or hashlib.sha256(data).hexdigest() != digest:
        raise RuntimeError(f"Unexpected size or SHA-256 for {url}")
    return data


def dataset(entry):
    repo, tag, name, target, digest, checksum, license_hash = entry
    base = f"https://github.com/v2fly/{repo}"
    source = f"{base}/releases/download/{tag}/{name}"
    license_url = f"https://raw.githubusercontent.com/v2fly/{repo}/{tag}/LICENSE"
    declared = fetch(source + ".sha256sum", checksum, 512).decode("ascii").split()
    if declared != [digest, name]:
        raise RuntimeError(f"Unexpected upstream checksum for {source}")
    return {
        target: fetch(source, digest, 32 << 20),
        target + ".LICENSE": fetch(license_url, license_hash, 65536),
    }, f"{target}  {base}/tree/{tag}\n{source}\n{license_url}\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    dest = parser.parse_args().directory
    if dest.is_symlink():
        raise RuntimeError("Choose a real destination directory")
    contents = {}
    notice = """MimoTrip offline routing data. Files are unmodified.
geoip.dat from V2Fly, CC BY-SA 4.0. IP Geolocation by DB-IP (https://db-ip.com),
CC BY 4.0 https://creativecommons.org/licenses/by/4.0/
V2Fly converted DB-IP Lite Country records to the V2Ray GeoIP format.
geosite.dat is the V2Fly community domain list dlc.dat, renamed. MIT.
See adjacent license files and SHA256SUMS.txt. No runtime updater.

"""
    with ThreadPoolExecutor(max_workers=2) as pool:
        for files, source in pool.map(dataset, GEO):
            contents.update(files)
            notice += source + "\n"
    contents["NOTICE.txt"] = notice.encode()
    contents["SHA256SUMS.txt"] = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {name}\n"
        for name, data in contents.items()
    ).encode()
    dest.mkdir(parents=True, exist_ok=True)
    for name, data in contents.items():
        out = dest / name
        if out.is_symlink() or (out.exists() and out.read_bytes() != data):
            raise RuntimeError(f"Refusing to overwrite a different {out}")
    for name, data in contents.items():
        out = dest / name
        if not out.exists():
            with tempfile.NamedTemporaryFile(dir=dest, delete=False) as f:
                pending = Path(f.name)
                f.write(data)
            try:
                pending.replace(out)
            finally:
                pending.unlink(missing_ok=True)
        print(hashlib.sha256(data).hexdigest(), out)


if __name__ == "__main__":
    main()
