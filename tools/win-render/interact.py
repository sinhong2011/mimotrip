"""Measure command-to-painted-sidebar latency for a blank compact window.

Only the test thread joins the private, non-interactive desktop. No desktop
switch, system input, screenshots or external network requests. Sample one
pixel on the owned window's selection strip. The DWM and monitor can add
further delay. Requires 64-bit Windows Python and pywin32.
"""
import ctypes as ct
import json
import math
from pathlib import Path
import runpy
import time

ROOT = Path(__file__).resolve().parents[2]
probe = runpy.run_path(str(ROOT / "tools/tray-memory.py"))
con, gui, check = (probe[name] for name in ("con", "gui", "check"))
user = ct.WinDLL("user32", use_last_error=True)
user.GetThreadDesktop.restype = ct.c_void_p
ptr = ct.c_void_p
pixel = ct.windll.gdi32.GetPixel
pixel.argtypes = (ptr, ct.c_int, ct.c_int)
pixel.restype = ct.c_uint32


def main():
    user.SetThreadDpiAwarenessContext(ptr(-4))
    prior = user.GetThreadDesktop(ct.windll.kernel32.GetCurrentThreadId())
    check(prior, "no existing desktop")
    with probe["isolated"](ROOT / "dist/MimoTrip.exe", True, None) as (app, _):
        app.ready()
        time.sleep(1)
        app.verify(True)
        check(user.SetThreadDesktop(ptr(int(app.desktop))), "cannot attach to private desktop")
        try:
            results = measure(app)
        finally:
            check(user.SetThreadDesktop(ptr(prior)), "failed to restore the test thread")
        app.quit()
    print(json.dumps(results, indent=2))


def measure(app):
    scale = probe["dpi"](app.hwnd) / 96
    check(gui.GetClientRect(app.hwnd)[3] >= 690 * scale, "unexpected test window size")
    dc = gui.GetDC(app.hwnd)
    check(dc, "missing test window context")
    try:
        def colour(y):
            value = pixel(ptr(dc), int(19 * scale), int(y * scale))
            check(value != 0xffffffff, "the isolated window does not support pixel sampling")
            return value

        selected = colour(98)
        check(selected != colour(141), "no compact presenter selection strip")
        times = []
        # Overview, nodes, subscriptions, traffic, map. No actions inside pages.
        for i, y in enumerate([141, 183, 274, 316, 98] * 21):
            app.verify(True)
            check(colour(y) != selected, "unexpected initial selection")
            xy = int(78 * scale) | (int(y * scale) << 16)
            app.post(app.hwnd, "ui", con.WM_MOUSEMOVE, 0, xy)
            time.sleep(.035)
            app.post(app.hwnd, "ui", con.WM_LBUTTONDOWN, con.MK_LBUTTON, xy)
            time.sleep(.035)
            start = time.perf_counter()
            app.post(app.hwnd, "ui", con.WM_LBUTTONUP, 0, xy)
            while colour(y) != selected:
                check(time.perf_counter() - start < 2, f"page {y} did not paint at iteration {i}")
                time.sleep(.001)
            elapsed = 1000 * (time.perf_counter() - start)
            if i >= 5:
                times.append(elapsed)
            time.sleep(.08)
        times.sort()
        return dict(samples=len(times), dpi=round(96 * scale),
                    milliseconds={f"p{p}": round(times[math.ceil(len(times)*p/100)-1], 3)
                                  for p in (50, 95, 99, 100)},
                    end_ws_mib={role: round(probe["snapshot"](h)[0]/2**20, 3)
                                for role, h in app.handles.items()})
    finally:
        gui.ReleaseDC(app.hwnd, dc)


if __name__ == "__main__":
    main()
