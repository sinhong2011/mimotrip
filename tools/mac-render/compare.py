"""Compare Retina Metal output and, optionally, isolated AppKit click latency.

Use release binaries built from the same sources (reference without the
renderer patch). Probe is a separate test-only prepare.py --probe binary.
By default both click series use the standalone UI. Pass --host to run
the second series through the actual supervisor and its private pipes.
"""
import argparse
import json
import math
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent


def isolated(work):
    return dict(HOME=str(work), CFFIXED_USER_HOME=str(work), TMPDIR=str(work),
                PATH="/usr/bin:/bin", LANG="en_US.UTF-8")


def render(exe, work, page, replay):
    env = dict(isolated(work), MIMOTRIP_PREVIEW_PAGE=str(page),
               MIMOTRIP_REPLAY="1" if replay else "0")
    png = work / f"{exe.name}-{page}.png"
    result = subprocess.run([exe, "--headless-render", png, "--frames", "2"], cwd=work,
                            env=env, text=True, capture_output=True, timeout=35, check=True)
    log = result.stdout + result.stderr
    if "viewport 1160x748@2x" not in log:
        raise ValueError(log)
    if not replay:
        return png, {}
    costs = re.findall(r"MIMO_REPLAY_US (\d+) (\d+) (\d+) (\d+)", log)
    if not costs:
        raise ValueError(log)
    return png, dict(zip(("p50", "p95", "p99", "max"), map(int, costs[-1])))


def percentiles(samples):
    times = sorted(samples)
    return {f"p{q}": times[math.ceil(q * len(times) / 100) - 1] for q in [50, 95, 99, 100]}


def interact(exe, work, stock):
    env = dict(isolated(work), MIMOTRIP_RENDERER="stock" if stock else "compact")
    with subprocess.Popen([exe], cwd=work, env=env, text=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, start_new_session=True) as process:
        try:
            _, err = process.communicate(timeout=50)
        except subprocess.TimeoutExpired:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGKILL)
            _, err = process.communicate(timeout=5)
            raise RuntimeError("Probe timeout: " + err[-500:])
    pairs = re.findall(r"MIMO_PIXEL (\d+) ([0-9.]+)", err)
    if process.returncode or [int(i) for i, _ in pairs] != list(range(105)):
        raise ValueError(err[-500:])
    times = [float(t) for _, t in pairs[5:]]
    # The five sidebar destinations in events.h, one group per cycle.
    pages = ("nodes", "subscriptions", "traffic", "map", "overview")
    result = {"samples": len(times), "milliseconds": percentiles(times),
              "page_ms": {name: percentiles(times[i::len(pages)]) for i, name in enumerate(pages)}}
    stages = re.findall(r"MIMO_STAGE (\w+) (\d+) (\d+) (\d+) (\d+)", err)
    if stages:
        fields = ("rss", "internal", "external", "reusable")
        result["ui_bytes"] = {name: dict(zip(fields, map(int, values)))
                              for name, *values in stages}
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", required=True, type=Path)
    parser.add_argument("--exe", required=True, type=Path)
    parser.add_argument("--probe", type=Path)
    parser.add_argument("--host", type=Path)
    args = parser.parse_args()
    if args.host and not args.probe:
        parser.error("--host requires --probe")
    report = dict(pixels=[2320, 1496], pages=[])
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        a = shutil.copy(args.reference, work / "Reference")
        b = shutil.copy(args.exe, work / "Release")
        tool = work / "pixels"
        subprocess.run(["xcrun", "clang", "-O2", HERE / "pixels.c", "-o", tool,
                        "-framework", "CoreGraphics", "-framework", "CoreFoundation",
                        "-framework", "ImageIO"], check=True)
        for page in range(12):
            first, _ = render(a, work, page, False)
            second, timings = render(b, work, page, True)
            changed, maximum, mae = subprocess.check_output(
                [tool, first, second, str(page)], text=True).split()
            report["pages"].append(dict(page=page, changed=int(changed),
                                        max_delta=int(maximum), mae=float(mae), render_us=timings))
        if args.probe:
            exe = shutil.copy(args.probe, work / "Bench")
            report["clicks"] = {"standalone_stock": interact(exe, work, True)}
            if args.host:
                (work / "split").mkdir()
                shutil.copy(args.probe, work / "split/MimoTrip-ui")
                exe = shutil.copy(args.host, work / "split/MimoTrip")
            key = "split_compact" if args.host else "standalone_compact"
            report["clicks"][key] = interact(exe, work, False)
    print(json.dumps(report, indent=2))
    if any(p["changed"] for p in report["pages"]):
        raise SystemExit("Images differ, check the affected pages.")


if __name__ == "__main__":
    main()
