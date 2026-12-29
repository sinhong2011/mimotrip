"""Exercise the label-cache reader, recovery paths and 2× output in private homes.

Run on macOS with the deployed UI executable, e.g.
python3 -B tools/mac-render/glyphs_test.py --exe dist/MimoTrip-ui
"""
import argparse
import ctypes as c
import hashlib
from pathlib import Path
import shutil
import stat
import struct
import subprocess
import tempfile
from time import monotonic, sleep
from unittest.mock import patch

import compare


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def mutations(valid):
    yield "empty", b""
    yield "truncated", valid[:-5]
    yield "old operating system", bytes(32) + valid[32:]
    yield "wrong digest", valid[:32] + bytes(32) + valid[64:]
    yield "oversized", bytes(64 + 512 * 1024 + 1)
    # A correct digest alone must never allow truncated records, invalid
    # floating point bounds or huge dimensions into the renderer.
    original = valid[64:]
    for name, data in (
        ("non-finite bounds", original[:32] + struct.pack("<d", float("nan")) + original[40:]),
        ("invalid width", original[:64] + struct.pack("<I", 0xFFFFFFFF) + original[68:]),
        ("partial last record", original[:-1]),
    ):
        yield name, valid[:32] + hashlib.sha256(data).digest() + data


def check_prefetch(exe, home, pixels, ref):
    """Open one empty test window and verify the short-lived process actually exited."""
    work = home / "prefetch"
    work.mkdir(mode=0o700)
    # Launch a standalone copy. The shipping basename redirects to the
    # supervisor and leaves its persistent child owning the output pipe.
    standalone = Path(shutil.copy2(exe, work / "RenderProbe"))
    cache = work / "Library/Caches/MimoTrip/Labels-v1.bin"
    lib = c.CDLL("/usr/lib/libproc.dylib")
    buf = (c.c_int * 16)()
    seen = set()
    with subprocess.Popen([standalone], cwd=work, env=compare.isolated(work), stdin=subprocess.DEVNULL,
                          stdout=subprocess.DEVNULL, stderr=subprocess.PIPE) as ui:
        try:
            deadline = monotonic() + 6
            while monotonic() < deadline:
                require(ui.poll() is None, "Window closed before the first render")
                count = lib.proc_listchildpids(ui.pid, buf, c.sizeof(buf))
                require(0 <= count <= len(buf), "Unexpected process list")
                if seen and count == 0 and cache.is_file():
                    break
                for pid in buf[:count]:
                    name = c.create_string_buffer(4096)
                    if lib.proc_pidpath(pid, name, len(name)) > 0 and Path(name.value.decode()).samefile(standalone):
                        seen.add(pid)
                sleep(.001)
            else:
                raise RuntimeError("Missing or unfinished prefetch worker")
            require(len(seen) == 1, "More than one prefetch worker")
            sleep(.4)
            require(lib.proc_listchildpids(ui.pid, buf, c.sizeof(buf)) == 0, "Late worker process")
        finally:
            if ui.poll() is None:
                ui.terminate()
            ui.communicate(timeout=5)
    size = cache.stat().st_size
    require(64 < size <= 512 * 1024 + 64, "Bad prefetch size")
    for page in range(11):
        png, _ = compare.render(exe, work, page, False)
        delta = subprocess.check_output([pixels, ref(page), png, str(page)], timeout=10, text=True)
        require(delta.split()[0] == "0", f"Prefetch changed pixels on page {page}: {delta}")
    print("PASS one UI worker, no late child, 11 prefetched pages at 2×,", size, "bytes")


def run_cases(exe, home, cold):
    pixels = home / "pixels"
    subprocess.run(["xcrun", "clang", "-O2", compare.HERE / "pixels.c", "-o", pixels,
                    "-framework", "CoreGraphics", "-framework", "CoreFoundation",
                    "-framework", "ImageIO"], check=True, timeout=60)
    cache = home / "Library/Caches/MimoTrip/Labels-v1.bin"
    disabled = dict(compare.isolated(home), MIMOTRIP_LABEL_CACHE="0")

    def reference(page):
        with patch.object(compare, "isolated", return_value=disabled):
            png, _ = compare.render(exe, home, page, False)
        return png.replace(home / "reference.png")

    def verify(case, ref, page=0):
        png, _ = compare.render(exe, home, page, False)
        delta = subprocess.check_output([pixels, ref, png, str(page)], timeout=10, text=True)
        require(delta.split()[0] == "0", f"{case} changed pixels on page {page}: {delta}")

    denied = subprocess.run([exe, "--mimo-prepare-labels"], env=compare.isolated(home),
                            cwd=home, capture_output=True, timeout=5)
    require(denied.returncode == 64 and not cache.exists(), "Unauthorised worker invocation")
    print("PASS rejected direct worker invocation")
    ref = reference(0)
    require(not cache.exists(), "Disabled renderer wrote a cache")
    verify("cold start", ref)
    require(cache.is_file(), "No label cache. This test needs the system PingFang UI font.")
    valid = cache.read_bytes()
    require(stat.S_IMODE(cache.parent.stat().st_mode) == 0o700, "Insecure cache directory")
    require(stat.S_IMODE(cache.stat().st_mode) == 0o600, "Insecure cache permissions")
    require(64 < len(valid) <= 512 * 1024 + 64, "Unexpected size")
    require(hashlib.sha256(valid[64:]).digest() == valid[32:64], "Invalid digest")
    verify("warm start", ref)
    require(cache.read_bytes() == valid, "Repeated render unexpectedly rewrote the label set")
    print("PASS cold, warm, private permissions and disabled mode", len(valid), "bytes")

    for case, bad in mutations(valid):
        cache.write_bytes(bad)
        verify(case, ref)
        require(cache.read_bytes() == valid, f"{case} failed to regenerate the cache")
        print("PASS", case)

    cache.unlink()
    target = home / "unrelated"
    target.write_bytes(b"untouched")
    cache.symlink_to(target)
    verify("symlink", ref)
    require(target.read_bytes() == b"untouched", "Followed a file symlink")
    cache.unlink()
    cache.parent.rmdir()
    external = home / "other"
    external.mkdir(mode=0o700)
    cache.parent.symlink_to(external)
    verify("symlink directory", ref)
    require(not list(external.iterdir()), "Followed a directory symlink")
    cache.parent.unlink()
    cache.parent.mkdir(mode=0o700)
    cache.parent.chmod(0o755)
    verify("shared directory", ref)
    require(not cache.exists(), "Wrote to a shared directory")
    cache.parent.chmod(0o700)
    print("PASS file and directory symlinks and insecure permissions")

    for page in range(11):
        ref = reference(page)
        verify("first visit", ref, page)
        verify("repeat visit", ref, page)
        require(cache.stat().st_size <= 512 * 1024 + 64, "Cache exceeded its budget")
    print("PASS 11 pages at 2320 × 1496, excluding the live RAM readout")
    if cold:
        check_prefetch(exe, home, pixels, reference)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--cold", action="store_true",
                        help="also open an isolated empty window and check the prefetch worker")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="mimo-glyphs-") as folder:
        run_cases(args.exe.resolve(strict=True), Path(folder), args.cold)
