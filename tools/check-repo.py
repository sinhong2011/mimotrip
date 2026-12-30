#!/usr/bin/env python3
"""Offline, read-only source tree guard. Python 3.10+, standard library only."""
import argparse
import base64
import binascii
import hashlib
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
MAX_BYTES = 4 * 1024 * 1024
MAX_FILES = 5000
GENERATED = {
    "target", "dist", ".tools", "rustup", "engine/target", "desktop/lib",
    "desktop/blood-out", "ios/build",
}
CACHES = {
    "__pycache__", ".venv", "venv", ".pytest_cache", ".mypy_cache", ".ruff_cache",
    ".build", "deriveddata", ".vscode", ".idea", "xcuserdata",
}
PRIVATE_DIRS = {".git", ".ssh", ".aws", ".gnupg", ".mitmproxy", "secrets", "private"}
PRODUCTS = (".xcframework", ".framework", ".xcodeproj", ".xcworkspace", ".xcarchive",
            ".xcresult", ".app", ".appex", ".dsym", ".trace")
TEXT = set("""
    .blood .rs .swift .go .py .sh .ps1 .iss .mjs .js .ts .h .c .m .mm .cpp .hpp
    .md .txt .toml .lock .json .jsonl .yml .yaml .mod .sum .modulemap .plist
    .entitlements .rc .css .html .xml .csv .strings .xcstrings .xcprivacy
""".split())
NAMED = {".gitignore", ".gitattributes", ".dockerignore", ".editorconfig", "dockerfile",
         "license", "notice", "makefile", "copying", "authors"}
PRIVATE_NAMES = re.compile(
    r"(^|[._-])(env|secrets?|credentials?|private|id_rsa|id_ed25519|netrc|npmrc|pypirc|"
    r"keychain|mobileprovision|provisionprofile|p12|pfx|p8|pem|cer|der|crt|key|"
    r"sealed|challenge|pcap(?:ng)?|mitmproxy)([._-]|$)|\.(?:local|har|vault)(?:\.|$)|"
    r"-(wan\.jsonl|power\.json)$|^(?:desktop\.lock|vault\.bin.*)$", re.I)
NODE = re.compile(
    r"""\b(?:vless|vmess|trojan|ssr?|hysteria2?|hy2|tuic|wireguard|socks5?|anytls)\\?://([^\s"'<>]+)""", re.I)
URL = re.compile(r"""\bhttps?://[^\s"'<>]+""", re.I)
SUB = re.compile(r"(?i)/(?:sub(?:scribe)?|api/v1/client|json|link|clash)/[^/?#]+|"
                 r"[?&](?:token|access_token|key|api[_-]?key|auth|password|secret)=[^&\s]+")
ID = re.compile(r"(?i)\b[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\b")
CREDENTIAL = re.compile(
    r"""(?im)(?:\b(?:password|passwd|secret|api[_-]?key|auth[_-]?token|access[_-]?token|token|"""
    r"""private[_-]?key|authorization)\b["']?[ \t]*[:=][ \t]*["']([^"'\r\n]{6,})["']|"""
    r"""^[ \t-]*(?:\w+_)?(?:password|passwd|secret|token|api[_-]?key|private[_-]?key|uuid)"""
    r"""[ \t]*[:=][ \t]*([a-z0-9+/_.=-]{6,})[ \t]*(?:#.*)?$)""")
PATTERNS = {
    "certificate-or-key": re.compile(r"-----BEGIN [A-Z0-9 ]*(?:PRIVATE KEY|CERTIFICATE|PKCS7|OPENSSH KEY)-----"),
    "provider-token": re.compile(
        r"\b(?:gh[pousr]_[\w]{20,}|github_pat_[\w]{20,}|(?:AKIA|ASIA)[0-9A-Z]{16}|"
        r"sk-(?:proj-)?[a-zA-Z0-9_-]{24,}|xox[baprs]-[0-9a-zA-Z-]{12,})\b"),
    "device-or-signing": re.compile(
        r"\b[0-9A-Fa-f]{8}-[0-9A-Fa-f]{16}\b|\bDEVELOPMENT_TEAM\s*[:=]\s*['\"]?[A-Z0-9]{10}\b"),
    "authorization": re.compile(r"(?i)\b(?:bearer|basic) [A-Za-z0-9+/_=.-]{20,}"),
    "encoded-profile": re.compile(r"(?i)\b(?:vless|vmess|trojan|ssr?|hy2|hysteria2?)%3a(?:%2f|/){2}"),
    "private-home": re.compile(r"(?i)(?:[a-z]:[\\/]+users[\\/]+[\w.-]+[\\/]|/(?:Users|home)/[\w.-]+/)"),
}
PROFILE_FIELD = re.compile(
    r"""(?im)(?<![\w-])(?:["']?(?:uuid|password|passwd|server_password|private[_-]?key|"""
    r"""access[_-]?token|api[_-]?key|authorization|psk)["']?[ \t]*[:=][ \t]*["']?[^,\s"'{}\[\]]|"""
    r"""["']?(?:protocol|type)["']?[ \t]*:[ \t]*["']?(?:vless|vmess|trojan|ss|shadowsocks|hysteria2|tuic)\b)""")
BASE64 = re.compile(r"(?<![\w/-])[a-zA-Z0-9+/_-]{32,}={0,2}")
TEMPLATE_FILES = {
    "desktop/interaction_tests.blood", "engine/src/edit.rs",
    "engine/src/bridge.rs", "engine/src/lib.rs", "engine/src/subscription.rs",
    "ios/App/ImportSource.swift", "ios/App/Model.swift", "ios/App/RuleQuick.swift", "ios/App/TunnelLab.swift",
    "ios/Tests/ProfilesTests.swift", "lab/services.py",
    "src/desktop_tun.rs", "src/engine_runtime.rs", "src/import.rs", "src/loopback.rs",
    "src/policy.rs", "src/quick_route_test.rs", "src/quick_rules.rs", "src/session_tests.rs", "src/tray.rs", "src/tray_linux.rs",
}


def fingerprint(value):
    return hashlib.sha256(value.encode("utf-8", "surrogateescape")).hexdigest()[:16]


# Only exact, reviewed dummy literals qualify. A different credential in
# the same file still fails. Never print candidate contents or their hashes.
FIXTURES = {
    "engine/src/subscription.rs": {"6353de988bb15f61", "70eeb54867326150", "2bb80d537b1da3e3",
                                   "50d858e0985ecc7f", "6222ce104441716b", "c8382881f1256af9",
                                   "df5903e2f9b93549"},
    "ios/Tests/ProfilesTests.swift": {"6d331602a5a25701"},
    "lab/services.py": {"2b9cc4a9db471dbe", "b29996555f1b22b9"},
    "lab/inspect/test_inspect.py": {"c182c9ae59a21699"},
    "src/loopback.rs": {"0cd28b2bacf23160"},
    "src/har.rs": {"2bb80d537b1da3e3", "f80d0f9e3903eff5"},
    "src/import.rs": {"af2bdbe1aa9b6ec1", "2a5c7c7670f4ca39", "9a6363e6e54580a8",
                      "f2ce6e2ac4afa3b5", "078c636e8944afb9", "10ed1cbd60532076"},
    "src/inspect.rs": {"328bb488108f74db"},
    "src/runtime.rs": {"5a9beb598a766536", "a15557078879c73b"},
    # Exact .test redaction fixtures and the example.org handoff test only.
    "src/runtime/access_log.rs": {"c8ab526b54312f98", "6eb94ae7967b8edb"},
    "src/session_pipe.rs": {"347435be57ceab37", "5c54c95cf57678d3"},
    "src/vault.rs": {"816c04abf98cda18"},
}


def example_node(path, value):
    # Only source/test code may contain template nodes or reserved example hosts.
    if path not in TEMPLATE_FILES:
        return False
    authority = re.split(r"[/?#]", value, maxsplit=1)[0]
    if "@" not in authority:
        return bool(re.fullmatch(r"\{\w*\}", value))
    hostport = authority.rsplit("@", 1)[1]
    host = hostport.split(":", 1)[0].lower()
    return (host in {"localhost", "127.0.0.1", "example.org", "example.com", "example.net"}
            or host.endswith((".test", ".example", ".invalid", ".example.org", ".example.com", ".example.net"))
            or hostport.lower().startswith(("[2001:db8:", "[::1]"))
            or bool(re.fullmatch(r"\{\w+\}", host))
            or (path == "engine/src/subscription.rs" and host == "host"))


def risk(path, text, decode=True):
    fixtures = FIXTURES.get(path, ())
    text = text.replace(r"\/", "/")
    if not path or path.lower().endswith((".json", ".jsonl", ".toml", ".txt", ".yml", ".yaml", ".csv")):
        match = PROFILE_FIELD.search(text)
        if match:
            return "profile-field", match.start()
    for name, pattern in PATTERNS.items():
        match = pattern.search(text)
        if match:
            return name, match.start()
    for match in ID.finditer(text):
        if (match[0] != "00000000-0000-4000-a000-000000000001"
                and fingerprint(match[0]) not in fixtures):
            return "profile-or-device-id", match.start()
    for match in NODE.finditer(text):
        if not example_node(path, match[1]) and fingerprint(match[0]) not in fixtures:
            return "node-link", match.start()
    for match in URL.finditer(text):
        value = unquote(match[0])
        if ("@" in value.split("/", 3)[2] or SUB.search(value)) and fingerprint(match[0]) not in fixtures:
            return "private-url", match.start()
    for match in CREDENTIAL.finditer(text):
        if fingerprint(match[1] or match[2]) not in fixtures:
            return "credential", match.start()
    if decode:
        # Inspect one layer of standalone standard/URL-safe Base64, including subscriptions.
        if "\n" in text and re.fullmatch(r"[a-zA-Z0-9+/_=\r\n-]+", text):
            text = "".join(text.splitlines())
        for match in BASE64.finditer(text):
            try:
                raw = base64.b64decode(match[0] + "===", altchars=b"-_")
                inner = raw.decode("utf-8")
            except (ValueError, binascii.Error):
                continue
            if risk("", inner, decode=False):
                return "encoded-secret", match.start()
    return None


def forbidden(name):
    parts = name.lower().split("/")
    if any(p in PRIVATE_DIRS | CACHES or p.endswith(PRODUCTS) for p in parts):
        return True
    if any("/".join(parts[:i + 1]) in GENERATED for i in range(len(parts))):
        return True
    if name.lower().startswith("desktop/.blood") or any(PRIVATE_NAMES.search(p) for p in parts):
        return True
    return False


def check_data(name, data):
    if len(data) > MAX_BYTES:
        return "oversize", 0
    ext = Path(name).suffix.lower()
    if ext == ".png" and name.startswith(("assets/MimoTrip.iconset/", "ios/App/Assets.xcassets/")):
        if data.startswith(b"\x89PNG\r\n\x1a\n") and data.endswith(b"IEND\xaeB\x60\x82"):
            return None
    if name == "assets/app.ico" and data.startswith(b"\x00\x00\x01\x00"):
        return None
    base = name.rsplit("/", 1)[-1].lower()
    if ext not in TEXT and base not in NAMED and not base.endswith("-license"):
        return "non-source", 0
    try:
        text = data.decode("utf-8-sig")
    except UnicodeDecodeError:
        return "non-utf8", 0
    if "\x00" in text or text.startswith("version https://git-lfs.github.com/spec/"):
        return "binary-or-lfs", 0
    finding = risk(name, text)
    if finding:
        reason, position = finding
        return reason, text.count("\n", 0, position) + 1
    return None


def link(info):
    return stat.S_ISLNK(info.st_mode) or bool(getattr(info, "st_file_attributes", 0) & 0x400)


def files(root, strict):
    if not strict and (root / ".git").exists():
        env = dict(os.environ, GIT_NO_LAZY_FETCH="1", GIT_OPTIONAL_LOCKS="0", GIT_TERMINAL_PROMPT="0")
        result = subprocess.run(
            ["git", "-c", "core.fsmonitor=false", "ls-files", "-z", "--cached", "--others",
             "--exclude-standard"], cwd=root, env=env, stdin=subprocess.DEVNULL,
            capture_output=True, timeout=30, check=True)
        for item in sorted(set(result.stdout.split(b"\0")) - {b""}):
            path = Path(os.fsdecode(item))
            if path.is_absolute() or path.drive or ".." in path.parts:
                raise ValueError
            for parent in path.parents:
                if link((root / parent).lstat()):
                    raise ValueError
            yield path
        return
    # Unpacked trees have no Git index. Never follow a link/junction into another directory.
    stack = [Path(".")]
    while stack:
        folder = stack.pop()
        for child in sorted((root / folder).iterdir()):
            rel = child.relative_to(root)
            name = rel.as_posix().lower()
            info = child.lstat()
            if link(info):
                yield rel
            elif stat.S_ISDIR(info.st_mode):
                if not strict and (name in GENERATED or child.name.lower() in CACHES
                                   or name.endswith(PRODUCTS) or name.startswith("desktop/.blood")):
                    continue
                if forbidden(name):
                    yield rel
                else:
                    stack.append(rel)
            elif not strict and child.name in {".DS_Store", "Thumbs.db"}:
                continue
            else:
                yield rel


def scan(root, strict):
    checked = rejected = 0
    for rel in files(root, strict):
        name = rel.as_posix()
        path = root / rel
        info = path.lstat()
        if link(info) or not stat.S_ISREG(info.st_mode) or forbidden(name):
            finding = "private-path-or-product", 0
        elif info.st_size > MAX_BYTES:
            finding = "oversize", 0
        else:
            with path.open("rb") as stream:
                finding = check_data(name, stream.read(MAX_BYTES + 1))
        checked += 1
        if checked > MAX_FILES:
            raise ValueError
        if finding:
            rejected += 1
            if rejected <= 20:
                reason, line = finding
                print(f"REJECT file={fingerprint(name)} line={line} category={reason}", file=sys.stderr)
    if not checked:
        raise ValueError
    print(f"Source check: {checked} entries, {rejected} rejected.")
    return int(bool(rejected))


def self_test():
    import contextlib
    import io
    import tempfile
    from unittest.mock import patch

    marker = "UNPUBLISHED" + "-FIXTURE"
    node = "vless" + "://" + marker + "@service.invalid:443"
    samples = [
        ("private.p12", b"not a certificate"),
        ("ios/App/dev.mobileprovision", b"not a profile"),
        ("settings/.env.production", marker.encode()),
        ("dist/local.txt", b"artifact"),
        ("ios/Vendor/SDK.xcframework/Info.plist", b"artifact"),
        ("app.swift", b"\0binary"),
        ("archive.zip", b"PK"),
        ("profile.txt", node.encode()),
        ("src/added.rs", node.encode()),
        ("profile.md", node.replace(":", "\\:", 1).encode()),
        ("profile.json", node.replace("/", r"\/").encode()),
        ("list.txt", base64.b64encode(node.encode())),
        ("lines.txt", base64.encodebytes((node * 3).encode())),
        ("data.json", ('{"password":"' + marker + '"}').encode()),
        ("sample.yml", ("type: " + "trojan").encode()),
        ("sample.toml", ("password = " + '"abc"').encode()),
        ("notes.txt", ("-----BEGIN " + "PRIVATE KEY-----").encode()),
        ("readme.md", ("https://" + "dev.invalid/sub/" + marker).encode()),
        ("build.yml", ("api_key: " + marker).encode()),
        ("device.md", ("a" * 8 + "-" + "b" * 16).encode()),
        ("leak.md", ("/Users/" + marker + "/file").encode()),
        ("challenge.sealed", marker.encode()),
        ("test.lock", b"\xff\xfe"),
        ("oversize.txt", b"x" * (MAX_BYTES + 1)),
        (marker + ".key", b"private"),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / "ok.rs").write_text('let message = "hello";\n', encoding="utf-8")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            if scan(root, True) or scan(root, False):
                raise ValueError
            # Simulate Git's NUL-separated response, including a forced tracked
            # product. This exercises the checkout path without touching any index.
            (root / ".git").mkdir()
            forced = root / "forced.pem"
            forced.write_bytes(b"dummy")
            with patch.object(subprocess, "run") as git:
                git.return_value.stdout = b"ok.rs\0"
                if scan(root, False):
                    raise ValueError
                git.return_value.stdout = b"ok.rs\0forced.pem\0"
                if scan(root, False) != 1:
                    raise ValueError
            forced.unlink()
            (root / ".git").rmdir()
            for name, data in samples:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
                if scan(root, True) != 1:
                    raise ValueError
                path.unlink()
                for folder in path.parents:
                    if folder == root:
                        break
                    folder.rmdir()
        if marker in output.getvalue() or str(root) in output.getvalue():
            raise ValueError
    print(f"Source check self-test passed ({len(samples) + 1} synthetic rejection cases).")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=ROOT, help="tree to inspect")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--source-only", action="store_true", help="inspect every entry in unpacked source")
    group.add_argument("--self-test", action="store_true", help="test synthetic fixtures only")
    args = parser.parse_args()
    try:
        if args.self_test:
            return self_test()
        return scan(args.root.resolve(strict=True), args.source_only)
    except Exception:
        # Exception messages may contain paths, tokens, undecodable bytes or subprocess output.
        print("Source check failed closed: unreadable tree, Git error, limit or self-test failure.", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
