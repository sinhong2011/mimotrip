"""Windows 10/11 integration probe for a trusted local split build.

Run python tools/win-render/caption.py --exe <folder>/MimoTrip.exe with
64-bit Python and pywin32. Copies the two executables to a blank profile.
Only the test thread attaches to a private, never activated desktop. No
mouse injection, clipboard or network requests. --capture <file.png> saves
the fresh test window only (requires Pillow). --rust-lite copies a bundled
core into the test profile for discovery without starting a proxy.
"""
import argparse
import ctypes as ct
from pathlib import Path
import runpy
import time


def capture_window(app, probe, output):
    from PIL import Image
    gui, check = probe["gui"], probe["check"]
    app.verify(True)
    width, height = gui.GetClientRect(app.hwnd)[2:]
    check(width > 0 and height > 0, "no visible client area")
    gdi = ct.WinDLL("gdi32", use_last_error=True)
    handle = ct.c_void_p
    gdi.CreateCompatibleDC.restype = handle
    gdi.CreateCompatibleBitmap.restype = handle
    gdi.SelectObject.restype = handle
    dc = gui.GetDC(app.hwnd)
    check(dc, "no client device context")
    dest = handle(gdi.CreateCompatibleDC(handle(dc)))
    bitmap = handle(gdi.CreateCompatibleBitmap(handle(dc), width, height))
    previous = handle(gdi.SelectObject(dest, bitmap))
    try:
        check(dest and bitmap and previous, "bitmap allocation failed")
        check(gdi.BitBlt(dest, 0, 0, width, height, handle(dc), 0, 0,
                         probe["con"].SRCCOPY), "client copy failed")
        raw = ct.create_string_buffer(4 * width * height)
        check(gdi.GetBitmapBits(bitmap, len(raw), raw) == len(raw), "bitmap read failed")
        image = Image.frombytes("RGB", (width, height), raw.raw, "raw", "BGRX", 0, 1)
        app.verify(True)
        image.save(output, "PNG")
    finally:
        if previous:
            gdi.SelectObject(dest, previous)
        if bitmap:
            gdi.DeleteObject(bitmap)
        if dest:
            gdi.DeleteDC(dest)
        gui.ReleaseDC(app.hwnd, dc)


def exercise(app, probe, capture):
    gui, con, check, wait = (probe[key] for key in ("gui", "con", "check", "wait"))
    dpi = probe["dpi"](app.hwnd)
    scale = dpi / 96

    def size():
        app.verify(True)
        return tuple(v / scale for v in gui.GetClientRect(app.hwnd)[2:])

    def point(x, y):
        sx, sy = gui.ClientToScreen(app.hwnd, (round(x * scale), round(y * scale)))
        return (sx & 65535) | ((sy & 65535) << 16)

    def hit(x, y, expected):
        app.verify(True)
        value = gui.SendMessage(app.hwnd, con.WM_NCHITTEST, 0, point(x, y))
        check(value == expected, f"hit ({x}, {y}) returned {value}, expected {expected}")

    def caption(right, code):
        x = size()[0] - right
        hit(x, 30, code)
        for msg in (con.WM_NCLBUTTONDOWN, con.WM_NCLBUTTONUP):
            app.post(app.hwnd, "ui", msg, code, point(x, 30))

    def placed(command):
        wait(lambda: gui.GetWindowPlacement(app.hwnd)[1] == command, "caption action failed")
        # DefWindowProc can overpaint the top with a second, classic Windows
        # title bar on activation even when hit-testing is already correct.
        def painted():
            app.verify(True)
            dc = gui.GetDC(app.hwnd)
            try:
                return gui.GetPixel(dc, round(360 * scale), round(14 * scale)) == 0x1B1312
            finally:
                gui.ReleaseDC(app.hwnd, dc)
        wait(painted, "unified caption was not painted", 3)

    time.sleep(.5)
    placed(con.SW_SHOWNORMAL)
    if capture:
        capture_window(app, probe, capture)
    w, h = size()
    for x, y, code in [
        (1, 1, con.HTTOPLEFT), (w - 1, 1, con.HTTOPRIGHT),
        (1, h - 1, con.HTBOTTOMLEFT), (w - 1, h - 1, con.HTBOTTOMRIGHT),
        (1, h / 2, con.HTLEFT), (w - 1, h / 2, con.HTRIGHT),
        (w / 2, 1, con.HTTOP), (w / 2, h - 1, con.HTBOTTOM),
        (40, 30, con.HTSYSMENU), (100, 30, con.HTCAPTION),
        (240, 30, con.HTCAPTION), (w - 170, 30, con.HTCLIENT),
        (w - 260, 30, con.HTCLIENT), (w - 69, 20, con.HTMAXBUTTON),
    ]:
        hit(x, y, code)
    caption(69, con.HTMAXBUTTON)
    placed(con.SW_SHOWMAXIMIZED)
    caption(69, con.HTMAXBUTTON)
    placed(con.SW_SHOWNORMAL)
    caption(115, con.HTMINBUTTON)
    wait(lambda: gui.IsIconic(app.hwnd), "minimize failed")
    app.post(app.hwnd, "ui", con.WM_SYSCOMMAND, con.SC_RESTORE)
    placed(con.SW_SHOWNORMAL)
    app.post(app.hwnd, "ui", con.WM_NCLBUTTONDBLCLK, con.HTCAPTION, point(240, 30))
    placed(con.SW_SHOWMAXIMIZED)
    app.post(app.hwnd, "ui", con.WM_SYSCOMMAND, con.SC_RESTORE)
    placed(con.SW_SHOWNORMAL)
    gui.SetWindowPos(app.hwnd, 0, 0, 0, round(1010 * scale), round(696 * scale),
                     con.SWP_NOMOVE | con.SWP_NOZORDER | con.SWP_NOACTIVATE)
    time.sleep(.4)
    w, h = size()
    check(abs(w - 1010) < 1 and abs(h - 696) < 1, "incorrect resized client bounds")
    hit(w - 170, 30, con.HTCLIENT)
    app.hide("button")
    app.menu(probe["SHOW"])
    app.ready()
    time.sleep(.4)
    placed(con.SW_SHOWNORMAL)
    caption(23, con.HTCLOSE)
    wait(lambda: not app.pids(), "close left a worker or supervisor running")
    check(probe["proc"].GetExitCodeProcess(app.parent) == 0, "unexpected supervisor exit")
    print(f"Caption, resize, tray unload/restore and close passed at {dpi} DPI")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--scratch", type=Path)
    parser.add_argument("--capture", type=Path, help="save the isolated overview as a PNG")
    parser.add_argument("--rust-lite", action="store_true")
    args = parser.parse_args()
    if args.capture and args.capture.suffix.lower() != ".png":
        parser.error("--capture expects a .png path")
    probe = runpy.run_path(str(Path(__file__).resolve().parents[1] / "tray-memory.py"))
    user = ct.WinDLL("user32", use_last_error=True)
    user.GetThreadDesktop.restype = ct.c_void_p
    user.SetThreadDpiAwarenessContext(ct.c_void_p(-4))
    prior = user.GetThreadDesktop(ct.windll.kernel32.GetCurrentThreadId())
    check = probe["check"]
    check(prior, "cannot determine parent desktop")
    engine = "rust-lite" if args.rust_lite else None
    scratch = args.scratch.resolve() if args.scratch else None
    with probe["isolated"](args.exe.resolve(strict=True), True, engine, scratch) as (app, _):
        app.ready()
        check(user.SetThreadDesktop(ct.c_void_p(int(app.desktop))), "private desktop unavailable")
        try:
            exercise(app, probe, args.capture)
        finally:
            check(user.SetThreadDesktop(ct.c_void_p(prior)), "cannot restore the test thread")


if __name__ == "__main__":
    main()
