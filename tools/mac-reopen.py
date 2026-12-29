"""Run the release without a profile or a proxy. Test UI crash and second launch."""
import argparse
import ctypes as c
import importlib.util
import os
import json
from pathlib import Path
import shutil
import subprocess as sp
import sys
import tempfile
from time import monotonic, sleep

spec = importlib.util.spec_from_file_location("probe", Path(__file__).with_name("tray-memory-mac.py"))
probe = importlib.util.module_from_spec(spec)
spec.loader.exec_module(probe)


def smoke(dist):
    probe.lib = c.CDLL("/usr/lib/libproc.dylib")
    with tempfile.TemporaryDirectory() as name:
        home = Path(name)
        env = dict(HOME=name, CFFIXED_USER_HOME=name, TMPDIR=name, PATH="/usr/bin:/bin", LANG="en_US.UTF-8")
        host = Path(shutil.copy2(dist / "MimoTrip", home))
        ui = Path(shutil.copy2(dist / "MimoTrip-ui", home))

        def only(expected):
            end = monotonic() + 6
            while monotonic() < end:
                pids = probe.children(app)
                if len(pids) == 1:
                    try:
                        if probe.executable(pids[0]).samefile(expected):
                            return pids[0]
                    except (RuntimeError, FileNotFoundError):
                        pass  # Between two child lifetimes.
                sleep(.03)
            raise RuntimeError(f"No single {expected.name} child")

        with sp.Popen([host], env=env, cwd=home, start_new_session=True) as app:
            try:
                first = only(ui)
                sleep(1)
                born = probe.usage(first).started
                probe.check(first == only(ui) and probe.usage(first).started == born, "worker changed")
                os.kill(first, 9)
                probe.wait_for_exit(first, born)
                menu = only(host)
                menu_born = probe.usage(menu).started
                sleep(.7)
                sp.run([host], env=env, cwd=home, check=True, timeout=4)
                probe.wait_for_exit(menu, menu_born)
                second = only(ui)
                sleep(.8)
                probe.check(first != second and only(ui) == second, "second launch failed")
                started = probe.usage(second).started
                app.kill()
                app.wait(timeout=3)
                probe.wait_for_exit(second, started)
                print("PASS: release UI crash, menu fallback, second launch, host death")
            finally:
                if app.poll() is None:
                    app.kill()
                    app.wait()


def swaps(dist, cycles):
    """Extra zero-core stress on the isolated observer build only."""
    probe.lib = c.CDLL("/usr/lib/libproc.dylib")
    with tempfile.TemporaryDirectory() as home:
        env = dict(HOME=home, CFFIXED_USER_HOME=home, TMPDIR=home, PATH="/usr/bin:/bin", LANG="en_US.UTF-8")
        host = Path(shutil.copy2(dist / "MimoTrip", home))
        ui = Path(shutil.copy2(dist / "MimoTrip-ui", home))
        if os.getenv("MIMO_SWAP_TIMING") == "1":
            env["MIMO_SWAP_TIMING"] = "1"
        samples, hide_ms, restore_ms = [], [], []
        with sp.Popen([host], env=env, cwd=home, start_new_session=True,
                      stdin=sp.PIPE, stdout=sp.PIPE, bufsize=0) as app:
            try:
                probe.status(app, 1, live=0)
                prior, = probe.children(app)
                start = probe.usage(app.pid).started
                for i in range(2 * cycles):
                    born = probe.usage(prior).started
                    sent = monotonic()
                    app.stdin.write(b"S" if i % 2 else b"H")
                    probe.status(app, i % 2, live=0)
                    (restore_ms if i % 2 else hide_ms).append(round((monotonic() - sent) * 1000, 2))
                    probe.wait_for_exit(prior, born)
                    current, = probe.children(app)
                    probe.check(probe.executable(current).samefile(ui if i % 2 else host), "wrong presentation")
                    u = probe.usage(app.pid)
                    probe.check(u.started == start, "supervisor changed")
                    samples.append(round(u.footprint / 2**20, 3))
                    prior = current
                app.stdin.write(b"Q")
                probe.check(app.wait(timeout=5) == 0, "failed to quit in foreground")
                print(json.dumps(dict(cycles=cycles, host_footprint_mib=samples, foreground_quit=True,
                                      hide_ms=hide_ms, restore_ms=restore_ms)))
            finally:
                if app.poll() is None:
                    app.kill()
                    app.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=Path(__file__).resolve().parents[1] / "dist")
    if sys.platform != "darwin":
        parser.error("requires macOS")
    parser.add_argument("--swaps", type=int, help="use the observer host instead for 1–100 full cycles")
    args = parser.parse_args()
    if args.swaps is not None:
        if not 1 <= args.swaps <= 100:
            parser.error("choose 1–100 cycles")
        swaps(args.dist, args.swaps)
    else:
        smoke(args.dist)
