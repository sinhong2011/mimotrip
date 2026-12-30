"""Compare all MimoTrip pages in two Win32 renderers, with optional warm-frame timing.

Requires 64-bit Windows Python, Pillow, NumPy and pywin32. No node or proxy needed.
MIMOTRIP_REPLAY measures rendering from prepared Blood commands. Offscreen
timings exclude UI layout, IPC, Win32 blit and compositor latency.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

import win32api
import win32con
import win32process

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]


def render(exe, folder, mode, page, clear, replay):
    png = folder / f"{mode}-{page}.png"
    env = dict(os.environ, MIMOTRIP_PREVIEW_PAGE=str(page), MIMOTRIP_RENDERER=mode,
               BLOOD_UI_CLEARTYPE=str(int(clear)), MIMOTRIP_REPLAY=str(int(replay)),
               LOCALAPPDATA=str(folder), APPDATA=str(folder), USERPROFILE=str(folder))
    for name in list(env):
        if name.startswith("MIMOTRIP_") and name not in {"MIMOTRIP_PREVIEW_PAGE", "MIMOTRIP_RENDERER", "MIMOTRIP_REPLAY"}:
            del env[name]
    # Only inspect the new headless test child. The import shim d3d12.dll
    # is always linked. Creating a D3D12 device also loads D3D12Core.dll.
    # A stock build (or silent fallback) must not pass GPU-vs-GPU.
    with subprocess.Popen([str(exe), "--headless-render", str(png), "--frames", "2"],
                          cwd=folder, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as p:
        modules = {}
        deadline = time.monotonic() + 60
        try:
            handle = win32api.OpenProcess(win32con.PROCESS_QUERY_INFORMATION |
                                          win32con.PROCESS_VM_READ, False, p.pid)
            try:
                while p.poll() is None:
                    if time.monotonic() > deadline:
                        raise TimeoutError("render timed out")
                    try:
                        for m in win32process.EnumProcessModules(handle):
                            if m not in modules:
                                modules[m] = Path(win32process.GetModuleFileNameEx(handle, m)).name.lower()
                    except win32api.error:
                        pass  # The loader may be busy. Require evidence below.
                    time.sleep(.02)
            finally:
                handle.Close()
            stdout, stderr = p.communicate()
            if p.returncode or "dwrite.dll" not in modules.values():
                raise RuntimeError("could not verify the headless presenter")
            if ("d3d12core.dll" in modules.values()) != (mode == "gpu"):
                raise RuntimeError("unexpected rendering backend")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait()
    with Image.open(png) as im:
        rgb = np.array(im.convert("RGB"), dtype=np.int16)
    if rgb.shape != (1496, 2320, 3) or np.std(rgb) < 8:
        raise ValueError("unexpected empty frame or changed viewport")
    stats = {}
    if replay:
        m = re.search(rb"MIMO_REPLAY_US (\d+) (\d+) (\d+) (\d+)", stdout + stderr)
        if not m:
            raise ValueError("missing frame timings from compact build")
        stats = dict(zip(("p50", "p95", "p99", "max"), map(int, m.groups())))
    return rgb, stats


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--exe", type=Path, default=ROOT / "dist/MimoTrip-ui.exe")
    cli.add_argument("--cleartype", action="store_true")
    cli.add_argument("--replay", action="store_true", help="time 120 draws after five warm-up draws")
    cli.add_argument("--pages", nargs="+", type=int, choices=range(12), default=range(12))
    args = cli.parse_args()
    results = []
    with tempfile.TemporaryDirectory() as path:
        for page in args.pages:
            folder = Path(path)
            a, _ = render(args.exe.resolve(), folder, "gpu", page, args.cleartype, False)
            b, timings = render(args.exe.resolve(), folder, "compact", page, args.cleartype, args.replay)
            delta = np.abs(a - b)
            # Memory usage and the startup timestamp vary between processes.
            # Coordinates belong to the fixed 2320x1496 preview, in pixels.
            if page == 0:
                delta[730:760, 2100:2244, :] = 0
                delta[819:849, 1936:2070, :] = 0
            elif page == 11:
                delta[551:576, 506:645, :] = 0
            maximum = np.max(delta, axis=2)
            results.append({"page": page, "mae": round(float(delta.mean()), 6),
                            "max_delta": int(maximum.max()),
                            "pixels_over_8": int((maximum > 8).sum()), "render_us": timings})
    print(json.dumps(results, indent=2))
    if any(row["mae"] > .1 or row["pixels_over_8"] > 100 for row in results):
        raise SystemExit("Visual difference exceeds tolerance, inspect affected pages.")


if __name__ == "__main__":
    main()
