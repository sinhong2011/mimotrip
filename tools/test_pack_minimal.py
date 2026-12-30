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

    def fixture(self, platform, extras=None, runtime=False):
        components, apps = tool["layout"](platform)
        files = {name: ("original " + name).encode() for name in [*components, *apps]}
        files[tool["lite_path"](platform)] = b"built-in Rust Lite"
        files["cores/geo/geoip.dat.LICENSE"] = b"keep geo license"
        files["tools/mimo-inspect-NOTICES.txt"] = b"keep notices"
        files["cores/xray-rust-cli-lib.rs"] = b"keep sources"
        files.update(extras or {})
        if runtime:
            for name in components:
                del files[name]
        basename = "MimoTrip-" + ("minimal-" if runtime else "") + platform
        if platform == "windows-x64":
            path = self.dist / (basename + ".zip")
            with zipfile.ZipFile(path, "w") as archive:
                for name, data in files.items():
                    archive.writestr(name, data)
        else:
            path = self.dist / (basename + ".tar.gz")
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

    def test_replace_lite_with_matching_sources_before_signing(self):
        headers = {
            "windows-x64": b"MZ" + bytes(58) + b"\x40\0\0\0PE\0\0\x64\x86",
            "linux-x64": b"\x7fELF\x02\x01" + bytes(12) + b"\x3e\0",
            "mac-arm64": b"\xcf\xfa\xed\xfe\x0c\0\0\x01",
        }
        for platform, binary in headers.items():
            with self.subTest(platform=platform):
                build = self.dist.parent / platform
                build.mkdir()
                lite = build / "lite"
                lite.mkdir()
                for app in tool["layout"](platform)[1].values():
                    (build / app).write_bytes(b"fresh desktop")
                resources = "cores/"
                if platform == "mac-arm64":
                    resources = tool["APP"] + "/Contents/Resources/"
                executable = tool["lite_path"](platform)
                updates = {
                    executable: binary,
                    resources + "RustLite-NOTICE.txt": b"new notice",
                    resources + "RustLite-LICENSE": b"new license",
                    resources + "xray-rust-cli-lib.rs": b"new source",
                }
                if platform == "windows-x64":
                    updates["cores/gotatun-buffer.rs"] = b"new windows patch"
                extras = {file: b"stale" for file in updates}
                updates[resources + "xray-rust-core-lib.rs"] = b"new core library source"
                updates[resources + "xray-rust-connection.rs"] = b"new observer source"
                updates[resources + "xray-rust-socks.rs"] = b"new socks source"
                updates[resources + "xray-rust-http_forward.rs"] = b"new http source"
                for file, contents in updates.items():
                    (lite / Path(file).name).write_bytes(contents)
                (lite / "other.bin").write_bytes(b"not shipped")
                if platform == "linux-x64":
                    extras["licenses/rust-lite.py"] = b"old script"
                    updates["licenses/rust-lite.py"] = (tool["ROOT"] / "tools/rust-lite.py").read_bytes()
                deps = resources + "RustLite-dependencies.txt"
                extras[deps] = b"dependency notices"
                source, _ = self.fixture(platform, extras, runtime=True)
                checksum = hashlib.sha256(source.read_bytes()).hexdigest()
                args = ["--runtime", "--platform", platform, "--" + platform.split("-")[0] + "-bin", str(build)]

                def sign(tree):
                    self.assertEqual((tree / executable).read_bytes(), binary)
                    self.assertEqual((tree / resources / "RustLite-NOTICE.txt").read_bytes(), b"new notice")
                    signature = tree / tool["APP"] / "Contents/_CodeSignature/CodeResources"
                    signature.parent.mkdir()
                    signature.write_bytes(b"signed")

                with patch.dict(tool["RUNTIME_SHA256"], {platform: checksum}), \
                        patch.object(sys, "platform", "darwin"), \
                        patch.dict(tool["package"].__globals__, {"sign_mac": sign}):
                    result = self.generate(*args, "--rust-lite-bin", str(lite))
                archive = self.out / result[platform]["archive"]["file"]
                actual = {name: stream.read() for name, _, _, stream in tool["entries"](archive)}
                self.assertEqual(actual[deps], b"dependency notices")
                self.assertNotIn(b"not shipped", actual.values())
                self.assertEqual({k: actual[k] for k in updates}, updates)
                self.assertEqual(hashlib.sha256(source.read_bytes()).hexdigest(), checksum)
                with self.assertRaisesRegex(ValueError, "pinned"):
                    self.generate(*args, "--rust-lite-bin", str(lite))

    def test_partial_lite_build_fails_without_falling_back_to_old_binary(self):
        self.fixture("linux-x64", {"cores/RustLite-NOTICE.txt": b"old notice",
                                   "cores/RustLite-LICENSE": b"license", "licenses/rust-lite.py": b"old script"})
        lite = self.dist.parent / "lite"
        lite.mkdir()
        args = ["--platform", "linux-x64", "--rust-lite-bin", str(lite)]
        for name in ["xray-rust", "RustLite-LICENSE", "xray-rust-cli-lib.rs", *tool["LITE_EXTRA_SOURCES"]]:
            (lite / name).write_bytes(b"wrong architecture")
        with self.assertRaisesRegex(ValueError, "RustLite-NOTICE"):
            self.generate(*args)
        (lite / "RustLite-NOTICE.txt").write_bytes(b"notice")
        with self.assertRaisesRegex(ValueError, "linux-x64 Rust Lite executable"):
            self.generate(*args)
        self.assertFalse(list(self.out.iterdir()))


if __name__ == "__main__":
    unittest.main()
