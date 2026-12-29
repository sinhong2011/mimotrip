"""Collect licenses from the exact interpreter and wheels used for this build."""
from importlib.metadata import distribution
from pathlib import Path
import platform
import ssl
import sys
import sysconfig

from cryptography.hazmat.backends.openssl.backend import backend

out = Path(sys.argv[1]) / "mimo-inspect-NOTICES.txt"
python_license = next(path / "LICENSE.txt" for path in
                      (Path(sys.base_prefix), Path(sysconfig.get_path("stdlib")))
                      if (path / "LICENSE.txt").is_file())
parts = [
    "MimoTrip single-origin HTTPS development helper",
    "CPython " + platform.python_version() + " | https://www.python.org/",
    "Python ssl: " + ssl.OPENSSL_VERSION,
    "cryptography backend: " + backend.openssl_version_text(),
    "OpenSSL Project | https://openssl-library.org/ | Apache License 2.0 (included below)",
    "PyInstaller bootloader and runtime files are used with the bundling exception in COPYING.txt.",
    python_license.read_text(encoding="utf-8")
]
for package in ("h11", "cryptography", "cffi", "pycparser", "pyinstaller"):
    dist = distribution(package)
    parts.append(f"{package} {dist.version} | https://pypi.org/project/{package}/{dist.version}/")
    files = [file for file in dist.files if file.name.startswith(("LICENSE", "COPYING", "NOTICE"))]
    if not files:
        raise SystemExit("Missing license for " + package)
    for file in files:
        parts.extend((file.name, dist.locate_file(file).read_text(encoding="utf-8")))
out.write_text("\n\n".join(parts) + "\n", encoding="utf-8")
