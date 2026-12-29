"""Run with python -B tools/test_pack_minimal.py."""
import gzip
import hashlib
from io import BytesIO
import json
from pathlib import Path
import runpy
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch
import zipfile


tool = runpy.run_path(str(Path(__file__).with_name("pack-minimal.py")))


class MinimalTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.dist = Path(work.name) / "dist"
        self.out = Path(work.name) / "out"
        self.dist.mkdir()

    def fixture(self, platform, extras=None):
        components, apps = tool["layout"](platform)
        files = {name: ("original " + name).encode() for name in [*components, *apps]}
        files[tool["lite_path"](platform)] = b"built-in Rust Lite"
        files["cores/geo/geoip.dat.LICENSE"] = b"keep geo license"
        files["tools/mimo-inspect-NOTICES.txt"] = b"keep notices"
        files["cores/xray-rust-cli-lib.rs"] = b"keep sources"
        files.update(extras or {})
        if platform == "windows-x64":
            path = self.dist / ("MimoTrip-" + platform + ".zip")
            with zipfile.ZipFile(path, "w") as archive:
                for name, data in files.items():
                    archive.writestr(name, data)
        else:
            path = self.dist / ("MimoTrip-" + platform + ".tar.gz")
            with tarfile.open(path, "w:gz") as archive:
                for name, data in files.items():
                    info = tarfile.TarInfo(name)
                    info.mode = 0o755 if name in apps or name in components or name == tool["lite_path"](platform) else 0o644
                    info.size = len(data)
                    archive.addfile(info, BytesIO(data))
        return path, files

    def generate(self, *args):
        argv = ["pack-minimal", "--dist", str(self.dist), "--out", str(self.out), *args]
        with patch.object(sys, "argv", argv):
            tool["main"]()
        return json.loads((self.out / "manifest.json").read_bytes())

    def test_minimal_and_payloads(self):
        originals = {key: self.fixture(key) for key in tool["PLATFORMS"]}
        hashes = {path: hashlib.sha256(path.read_bytes()).hexdigest() for path, _ in originals.values()}
        with patch.object(sys, "platform", "win32"):
            result = self.generate()
        self.assertEqual(len(list(self.out.glob("*.gz"))), 4)  # Three payloads + Linux.
        for platform, (path, files) in originals.items():
            record = result[platform]
            self.assertEqual(record["source"]["sha256"], hashes[path])
            self.assertEqual(hashlib.sha256(path.read_bytes()).hexdigest(), hashes[path])
            self.assertEqual(set(record["components"]), {
                "xray", "sing-box", "mihomo", "mimo-inspect", "geoip.dat", "geosite.dat"})
            for name, item in record["components"].items():
                raw = files.pop(item["path"])
                self.assertEqual(item["sha256"], hashlib.sha256(raw).hexdigest())
                self.assertEqual(item["size"], len(raw))
                if name == "mimo-inspect":
                    asset = self.out / (name + "-" + platform + ".gz")
                    data = asset.read_bytes()
                    self.assertEqual(gzip.decompress(data), raw)
                    self.assertEqual(item["gzip"], {
                        "file": asset.name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()})
            if platform == "mac-arm64":
                self.assertIsNone(record["archive"])
                self.assertFalse(list(self.out.glob("*mac-arm64.tar.gz")))
            else:
                archive = self.out / record["archive"]["file"]
                actual = {name: source.read() for name, _, _, source in tool["entries"](archive)}
                self.assertEqual(files, actual)

    def test_replace_only_apps(self):
        _, files = self.fixture("linux-x64")
        replacement = self.dist.parent / "new"
        replacement.mkdir()
        for name in ["MimoTrip", "mimo-lite", "xray", "extra"]:
            (replacement / name).write_bytes(b"new " + name.encode())
        args = ["--platform", "linux-x64", "--linux-bin", str(replacement)]
        first = self.generate(*args)
        self.assertEqual(first, self.generate(*args))
        path = self.out / first["linux-x64"]["archive"]["file"]
        for name, mode, _, source in tool["entries"](path):
            if name in ("MimoTrip", "mimo-lite"):
                self.assertEqual(source.read(), b"new " + name.encode())
                self.assertEqual(mode, 0o755)
            elif name == "component-dependencies.txt":
                self.assertEqual(source.read(), (tool["ROOT"] / "docs" / name).read_bytes())
            else:
                self.assertEqual(source.read(), files[name])
        (replacement / "mimo-lite").unlink()
        with self.assertRaises(ValueError):
            self.generate(*args)
        self.assertEqual(first, json.loads((self.out / "manifest.json").read_bytes()))

    def test_reject_bad_source(self):
        self.fixture("windows-x64", {"../bad": b"bad"})
        with self.assertRaises(ValueError):
            self.generate("--platform", "windows-x64")
        self.assertFalse(list(self.out.iterdir()))
        self.fixture("linux-x64")
        (self.dist / "SHA256SUMS.txt").write_text("bad", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.generate("--platform", "linux-x64")
        self.assertFalse(list(self.out.iterdir()))

    def test_mac_requires_darwin_for_replacements(self):
        self.fixture("mac-arm64")
        with patch.object(sys, "platform", "win32"), self.assertRaises(ValueError):
            self.generate("--platform", "mac-arm64", "--mac-bin", str(self.out))
        self.assertFalse(list(self.out.iterdir()))


if __name__ == "__main__":
    unittest.main()
