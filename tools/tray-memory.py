"""Windows x64 tray lifecycle and RAM probe. Requires Python 3.10+ and pywin32.

    python tools/tray-memory.py --quick --crash
    python tools/tray-memory.py --lifecycle --with-core
    python tools/tray-memory.py --sidebar
    python tools/tray-memory.py --quick --crash --engine sing-box
    python tools/tray-memory.py --with-core --cycles 5 --seconds 3.3 --trials 3
    python tools/tray-memory.py --compare target/windows26-old/MimoTrip.exe

Use trusted local MimoTrip builds only. Each run uses a fresh profile, a private
desktop (never activated), and a kill-on-close job. No clipboard, screenshots,
system proxy actions, or external traffic. --with-core keeps one SOCKS5 echo
connection on 127.0.0.1 across every UI unload, crash and restore.
--engine selects one native tray engine item and implies --with-core. Only
that executable is copied. A different process image or core PID fails the test.
Only the first hide uses the UI button. Other commands go to the native tray.
Restore latency ends at a visible Blood window, not at a confirmed first paint.
"""
import argparse
from contextlib import contextmanager, ExitStack
import ctypes as ct
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import socket
from statistics import median
import sys
import tempfile
from time import perf_counter as now, sleep
import uuid

if sys.platform == "win32":
    import win32api as api
    import win32con as con
    import win32event as event
    import win32gui as gui
    import win32job as jobs
    import win32process as proc
    import win32service as service

ROOT = Path(__file__).resolve().parents[1]
UI = "BloodUiWindowClass"
TRAY = "tray_icon_app"
# Locked muda 0.17.2 allocates IDs from 1000 in src/tray.rs construction order.
# IDs follow construction order, not on-screen order. The native separators
# are constructed after the named items including Hide, Subscriptions and Quit.
SHOW, RUN, DIRECT, HIDE, QUIT = 1000, 1001, 1012, 1018, 1020
ENGINES = {
    "xray": ("xray.exe", 1006),
    "sing-box": ("sing-box.exe", 1007),
    "mihomo": ("mihomo.exe", 1008),
    "rust-lite": ("xray-rust.exe", 1009),
}


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def wait(test, message, seconds=10):
    end = now() + seconds
    while now() < end:
        value = test()
        if value:
            return value
        sleep(.015)
    raise RuntimeError(message)


def alive(handle):
    return event.WaitForSingleObject(handle, 0) == event.WAIT_TIMEOUT


def digest(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
        return h.hexdigest()


@contextmanager
def temporary_profile(scratch):
    profile = tempfile.TemporaryDirectory(dir=scratch, prefix="tray-")
    try:
        yield Path(profile.name)
    finally:
        # The GPU driver can hold the shader cache briefly after process exit.
        end = now() + 4
        while True:
            try:
                profile.cleanup()
                break
            except PermissionError:
                if now() > end:
                    raise
                sleep(.1)


@contextmanager
def isolated(exe, split, engine, scratch=None, quiet=False):
    scratch = scratch or ROOT / "target"
    scratch.mkdir(exist_ok=True)
    with temporary_profile(scratch) as work, ExitStack() as stack:
        hashes = {}
        files = {"MimoTrip.exe": exe}
        if split:
            files["MimoTrip-ui.exe"] = exe.with_name("MimoTrip-ui.exe")
        if engine:
            core = "cores/" + ENGINES[engine][0]
            files[core] = exe.parent / core
        for name, source in files.items():
            dest = work / name
            dest.parent.mkdir(exist_ok=True)
            shutil.copyfile(source, dest)
            hashes[name] = digest(dest)
            check(hashes[name] == digest(source), "build changed during copy")
        env = {k: str(work / k) for k in ("APPDATA", "LOCALAPPDATA", "USERPROFILE", "TEMP", "TMP", "HOME")}
        for folder in env.values():
            Path(folder).mkdir()
        system = os.environ["SystemRoot"]
        env.update(SystemRoot=system, WINDIR=system, PATH=system + "\\System32;" + system)
        name = "MimoTest" + uuid.uuid4().hex
        desktop = service.CreateDesktop(name, 0, con.GENERIC_ALL, None)
        # PyHDESK closes the desktop on destruction. Let its last reference
        # own the close to avoid closing a reused handle between trials.
        job = jobs.CreateJobObject(None, "job" + name)
        stack.callback(job.Close)
        limits = jobs.QueryInformationJobObject(job, jobs.JobObjectExtendedLimitInformation)
        limits["BasicLimitInformation"]["LimitFlags"] |= jobs.JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        jobs.SetInformationJobObject(job, jobs.JobObjectExtendedLimitInformation, limits)
        startup = proc.STARTUPINFO()
        startup.lpDesktop = name
        startup.dwFlags = con.STARTF_USESHOWWINDOW
        startup.wShowWindow = con.SW_SHOWNOACTIVATE
        binary = str(work / "MimoTrip.exe")
        flags = con.CREATE_NO_WINDOW | con.CREATE_UNICODE_ENVIRONMENT | con.CREATE_SUSPENDED
        def launch(background=False):
            cmd = f'"{binary}"' + (" --tray" if background else "")
            parent, thread, pid, _ = proc.CreateProcess(binary, cmd, None, None, False,
                                                        flags, env, str(work), startup)
            stack.callback(parent.Close)
            try:
                jobs.AssignProcessToJobObject(job, parent)
                proc.ResumeThread(thread)
            except BaseException:
                proc.TerminateProcess(parent, 1)
                raise
            finally:
                thread.Close()
            return parent, pid

        parent, pid = launch(quiet)
        try:
            trial = Trial(work, desktop, job, parent, pid, split, stack, engine)
            trial.launch = launch
            yield trial, hashes
        finally:
            def active_count():
                return jobs.QueryInformationJobObject(job, jobs.JobObjectBasicAccountingInformation)["ActiveProcesses"]

            if active_count():
                jobs.TerminateJobObject(job, 1)
                wait(lambda: not active_count(), "test job cleanup timed out")


class Trial:
    def __init__(self, work, desktop, job, parent, pid, split, stack, engine):
        self.work, self.desktop, self.job, self.parent = work, desktop, job, parent
        self.pid, self.split, self.stack = pid, split, stack
        self.handles = {"parent": parent}
        self.engine = engine

    def pids(self):
        return set(jobs.QueryInformationJobObject(self.job, jobs.JobObjectBasicProcessIdList))

    def window(self, cls, visible=False):
        check(alive(self.parent), f"parent exited with {proc.GetExitCodeProcess(self.parent)}")
        matches = []
        allowed = self.pids() - {self.pid} if self.split and cls == UI else {self.pid}

        def visit(hwnd, _):
            pid = proc.GetWindowThreadProcessId(hwnd)[1]
            if pid in allowed and gui.GetClassName(hwnd) == cls and (not visible or gui.IsWindowVisible(hwnd)):
                matches.append((hwnd, pid))
            return True

        # EnumDesktopWindows on an empty private desktop can return FALSE
        # without setting a last-error value while the first window starts up.
        api.SetLastError(0)
        try:
            gui.EnumDesktopWindows(int(self.desktop), visit, None)
        except gui.error as ex:
            if ex.winerror or matches:
                raise
        check(len(matches) <= 1, "unexpected duplicate test window")
        return matches[0] if matches else None

    def child(self, pid, terminate=False):
        check(pid != self.pid and pid in self.pids(), "PID outside test job")
        access = con.PROCESS_QUERY_INFORMATION | con.PROCESS_VM_READ | con.SYNCHRONIZE
        handle = api.OpenProcess(access | (con.PROCESS_TERMINATE if terminate else 0), False, pid)
        self.stack.callback(handle.Close)
        check(jobs.IsProcessInJob(handle, self.job) and alive(handle), "unowned child")
        image = Path(proc.GetModuleFileNameEx(handle, 0))
        info = (ct.c_size_t * 6)()
        status = ct.windll.ntdll.NtQueryInformationProcess(
            ct.c_void_p(int(handle)), 0, ct.byref(info), ct.sizeof(info), None)
        check(status == 0, "cannot verify child parent")
        return handle, image, info[-1]

    def ready(self, crash=False):
        self.hwnd, self.ui_pid = wait(lambda: self.window(UI, True), "no visible UI on test desktop")
        visible_at = now()
        if self.split:
            handle, image, parent = self.child(self.ui_pid, crash)
            check(parent == self.pid and image.samefile(self.work / "MimoTrip-ui.exe"), "wrong UI child")
            self.handles["ui"] = handle
        self.tray, _ = wait(lambda: self.window(TRAY), "missing native tray window")
        return visible_at

    def post(self, hwnd, role, msg, w=0, l=0):
        handle = self.handles[role]
        check(alive(handle) and jobs.IsProcessInJob(handle, self.job)
              and proc.GetWindowThreadProcessId(hwnd)[1] == proc.GetProcessId(handle),
              "message target no longer belongs to this trial")
        gui.PostMessage(hwnd, msg, w, l)

    def menu(self, command):
        check(self.window(TRAY) == (self.tray, self.pid), "tray owner changed")
        self.post(self.tray, "parent", con.WM_COMMAND, command)

    def start_core(self):
        filename, select = ENGINES[self.engine]
        expected = self.work / "cores" / filename
        check(port_free(), "127.0.0.1:10818 unavailable, refusing to start direct mode")
        self.menu(DIRECT)
        sleep(.45)
        self.menu(select)
        sleep(.45)
        self.menu(RUN)
        known = {self.pid, self.ui_pid}
        wait(lambda: self.pids() - known, f"direct {self.engine} did not start")
        # Some Go executables take longer than a second on first run. Do not
        # race startup by calling bind() and do not talk to an unrelated owner.
        wait(lambda: listener_owner() in (self.pids() - known),
             f"direct {self.engine} did not own the loopback port")
        sleep(1)
        # Windows may create a hidden console host for the console-subsystem core.
        extra = {pid: self.child(pid) for pid in self.pids() - known}
        cores = [pid for pid, (_, image, parent) in extra.items()
                 if parent == self.pid and image.samefile(expected)]
        check(len(cores) == 1, f"expected exactly one owned {filename}")
        self.handles["core"], image, _ = extra.pop(cores[0])
        self.core_image = image.name
        check(len(extra) <= 1, "unexpected additional processes")
        for handle, image, parent in extra.values():
            check(parent == cores[0] and image.samefile(Path(os.environ["SystemRoot"]) / "System32/conhost.exe"),
                  "unexpected console host")
            self.handles["console"] = handle
        check(listener_owner() == cores[0], "wrong listener owner")
        self.echo = Echo(self.stack)

    def hide(self, how):
        child = self.handles.get("ui")
        if how == "crash":
            check(child and alive(child) and jobs.IsProcessInJob(child, self.job)
                  and proc.GetProcessId(child) == self.ui_pid != self.pid, "unsafe crash target")
            proc.TerminateProcess(child, 73)
        elif how == "button":
            scale = dpi(self.hwnd) / 96
            _, _, width, height = gui.GetClientRect(self.hwnd)
            top = gui.GetWindowRect(self.hwnd)[1]
            # Unified Windows builds use a compact tray icon before the three
            # caption buttons. Keep the legacy sidebar target for --compare.
            if gui.ClientToScreen(self.hwnd, (0, 0))[1] - top <= 16 * scale:
                x, y = width - round(170 * scale), round(30 * scale)
            else:
                x, y = int(68 * scale), height - int(110 * scale)
            for msg, key in [(con.WM_MOUSEMOVE, 0), (con.WM_LBUTTONDOWN, con.MK_LBUTTON),
                             (con.WM_LBUTTONUP, 0)]:
                self.post(self.hwnd, "ui" if child else "parent", msg, key, x | (y << 16))
                if msg != con.WM_LBUTTONUP:
                    sleep(.04)
        else:
            self.menu(HIDE)
        if self.split:
            wait(lambda: not alive(child), f"{how} did not unload UI")
            check(proc.GetExitCodeProcess(child) == (73 if how == "crash" else 0), "unexpected UI exit")
            del self.handles["ui"]
        else:
            wait(lambda: not gui.IsWindowVisible(self.hwnd), "monolith did not hide")
        self.verify(False)

    def verify(self, visible):
        check(all(alive(h) for h in self.handles.values()), "unexpected process exit")
        check(self.pids() == {proc.GetProcessId(h) for h in self.handles.values()}, "unexpected job members")
        check(self.window(TRAY) == (self.tray, self.pid), "tray did not survive")
        expected = (self.hwnd, self.ui_pid) if visible else None
        check(self.window(UI, True) == expected, "unexpected UI visibility")
        if "core" in self.handles:
            self.echo.roundtrip()

    def quit(self):
        self.menu(QUIT)
        wait(lambda: not self.pids(), "tray Quit left a process running")
        check(all(not alive(h) for h in self.handles.values()), "process survived Quit")
        check(proc.GetExitCodeProcess(self.parent) == 0, "parent exit failed")
        if "core" in self.handles:
            wait(port_free, "direct listener did not release its port")


def listener_owner():
    """Read ownership of only the test listener. No network traffic or bind."""
    size = ct.c_uint32(0)
    get_table = ct.windll.iphlpapi.GetExtendedTcpTable
    # TCP_TABLE_OWNER_PID_LISTENER, MIB_TCPTABLE_OWNER_PID.
    code = get_table(None, ct.byref(size), False, socket.AF_INET, 3, 0)
    check(code == 122, "could not size TCP listener table")
    table = (ct.c_uint32 * ((size.value + 3) // 4))()
    code = get_table(table, ct.byref(size), False, socket.AF_INET, 3, 0)
    if code == 122:
        return None  # Table grew, let the bounded poll retry.
    check(code == 0 and 1 + 6 * table[0] <= len(table), "invalid TCP listener table")
    for offset in range(1, 1 + 6 * table[0], 6):
        if table[offset + 1] == 0x0100007f and socket.ntohs(table[offset + 2] & 65535) == 10818:
            return table[offset + 5]
    return None


def port_free():
    # Probe availability by exclusive bind only. No connection to existing services.
    with socket.socket() as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        try:
            s.bind(("127.0.0.1", 10818))
        except OSError as exc:
            if exc.winerror in (10013, 10048):
                return False
            raise
    return True


def exact(sock, count):
    data = bytearray()
    while len(data) < count:
        block = sock.recv(count - len(data))
        check(block, "SOCKS5 connection closed")
        data.extend(block)
    return bytes(data)


class Echo:
    """One TCP stream. Neither side reconnects, even after a worker crash."""
    def __init__(self, stack):
        self.completed = 0
        host = "127.0.0.1"
        with socket.socket() as listener:
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
            listener.settimeout(3)
            listener.bind((host, 0))
            listener.listen(1)
            port = listener.getsockname()[1]
            client = self.client = stack.enter_context(socket.socket())
            client.settimeout(3)
            client.connect((host, 10818))
            client.sendall(b"\x05\x01\x00")
            check(exact(client, 2) == b"\x05\x00", "SOCKS5 handshake failed")
            client.sendall(b"\x05\x01\x00\x01" + socket.inet_aton(host) + port.to_bytes(2, "big"))
            reply = exact(client, 4)
            check(reply[:3] == b"\x05\x00\x00" and reply[3] in (1, 4), "SOCKS5 CONNECT failed")
            exact(client, 6 if reply[3] == 1 else 18)
            # Some direct outbounds wait for application data before dialing.
            hello = os.urandom(16)
            client.sendall(hello)
            peer, addr = listener.accept()
            self.peer = stack.enter_context(peer)
            peer.settimeout(3)
            check(addr[0] == host and exact(peer, len(hello)) == hello, "unexpected loopback peer")
        self.roundtrip()

    def roundtrip(self):
        token = os.urandom(32)
        self.client.sendall(token)
        check(exact(self.peer, len(token)) == token, "echo upload failed")
        self.peer.sendall(token)
        check(exact(self.client, len(token)) == token, "echo download failed")
        self.completed += 1


def dpi(hwnd):
    return ct.windll.user32.GetDpiForWindow(ct.c_void_p(hwnd))


class Memory(ct.Structure):
    # PROCESS_MEMORY_COUNTERS_EX2 on 64-bit Windows.
    _fields_ = [("cb", ct.c_uint32), ("faults", ct.c_uint32)] + [
        (k, ct.c_size_t) for k in "peak ws pp p np n page page_peak commit private_ws shared".split()]


def snapshot(handle):
    m = Memory()
    m.cb = ct.sizeof(m)
    ok = ct.windll.kernel32.K32GetProcessMemoryInfo(ct.c_void_p(int(handle)), ct.byref(m), m.cb)
    check(ok and m.private_ws, "PROCESS_MEMORY_COUNTERS_EX2 unavailable")
    return (m.ws, m.private_ws, m.commit)


def measure(app, visible, seconds):
    app.verify(visible)
    rows = []
    start = now()
    while now() - start < seconds:
        row = {role: snapshot(handle) for role, handle in app.handles.items()}
        row["sum"] = tuple(map(sum, zip(*row.values())))
        rows.append(row)
        sleep(.15)
    app.verify(visible)
    return {role: dict(zip(("ws", "private_ws", "commit"),
                           (round(median(col) / 2**20, 3) for col in zip(*(r[role] for r in rows)))))
            for role in rows[0]}


def run(exe, split, args):
    with isolated(exe, split, args.engine) as (app, hashes):
        app.ready(args.crash and split)
        sleep(args.warmup)
        if args.engine:
            app.start_core()
        result = dict(split=split, sha256=hashes, parent_pid=app.pid, initial_ui_pid=app.ui_pid,
                      dpi=dpi(app.hwnd), size_px=gui.GetClientRect(app.hwnd)[2:], cycles=[])
        if args.engine:
            result["engine"] = app.engine
            result["core_image"] = app.core_image
            result["core_pid"] = proc.GetProcessId(app.handles["core"])
            if "console" in app.handles:
                result["console_pid"] = proc.GetProcessId(app.handles["console"])
        result["open"] = measure(app, True, args.seconds)
        for i in range(args.cycles + int(split and args.crash)):
            how = "crash" if i == args.cycles else "button" if i == 0 else "menu"
            previous, start = app.ui_pid, now()
            app.hide(how)
            hide_ms = round(1000 * (now() - start), 2)
            sleep(.7 if not i or how == "crash" else .2)
            if not i:
                result["hidden"] = measure(app, False, args.seconds)
            start = now()
            app.menu(SHOW)
            ready = app.ready(args.crash and split)
            check((app.ui_pid != previous) == split, "unexpected UI PID after restore")
            result["cycles"].append(dict(how=how, before_pid=previous, after_pid=app.ui_pid,
                                         hide_ms=hide_ms, restore_ms=round(1000 * (ready - start), 2)))
            sleep(.7)
            app.verify(True)
            cycle = result["cycles"][-1]
            cycle["dpi"] = dpi(app.hwnd)
            cycle["size_px"] = gui.GetClientRect(app.hwnd)[2:]
            # A DIP may round to either neighboring pixel at fractional DPI.
            delta = max(abs(a - b) for a, b in zip(cycle["size_px"], result["size_px"]))
            check(cycle["dpi"] == result["dpi"] and delta <= 1, "restored UI dimensions changed")
            if not i:
                result["restored"] = measure(app, True, args.seconds)
        result["restore_median_ms"] = round(median(c["restore_ms"] for c in result["cycles"]
                                                  if c["how"] != "crash"), 2)
        result["final"] = measure(app, True, args.seconds)
        if args.engine:
            result["same_stream_echoes"] = app.echo.completed
        app.quit()
        result["quit"] = True
        return result


def sidebar(exe):
    """Drag the real divider, unload and reopen the UI, then reset it."""
    with isolated(exe, True, None) as (app, _):
        pref = app.work / "LOCALAPPDATA" / "MimoTrip" / "sidebar-width"

        def point(x, y):
            scale = dpi(app.hwnd) / 96
            return round(x * scale), round(y * scale)

        def send(msg, x, y, held=False):
            px, py = point(x, y)
            app.post(app.hwnd, "ui", msg, con.MK_LBUTTON if held else 0, px | (py << 16))
            sleep(.045)

        def at(width):
            # The divider crosses the custom titlebar. Check hit testing before
            # posting client events, which would otherwise bypass WM_NCHITTEST.
            x, y = gui.ClientToScreen(app.hwnd, point(width, 36))
            pos = x & 0xffff | (y & 0xffff) << 16
            return gui.SendMessage(app.hwnd, con.WM_NCHITTEST, 0, pos) == con.HTCLIENT

        def verify(width):
            wait(lambda: pref.is_file() and pref.read_text("ascii") == str(width),
                 f"expected sidebar preference {width}")
            wait(lambda: at(width), f"no divider at {width}")

        def drag(start, end, y):
            app.ready()
            sleep(.6)
            app.verify(True)
            wait(lambda: at(start), f"sidebar did not open at {start}")
            send(con.WM_MOUSEMOVE, start, y)
            send(con.WM_LBUTTONDOWN, start, y, True)
            send(con.WM_MOUSEMOVE, (start + end) / 2, y, True)
            send(con.WM_MOUSEMOVE, end, y, True)
            send(con.WM_LBUTTONUP, end, y)
            verify(end)

        drag(192, 240, 320)
        app.hide("menu")
        app.menu(SHOW)
        drag(240, 160, 36)
        app.quit()
        # A cold start exercises the on-disk preference, not just the host cache.
        parent, pid = app.launch()
        app = Trial(app.work, app.desktop, app.job, parent, pid, True, app.stack, None)
        app.ready()
        sleep(.6)
        app.verify(True)
        verify(160)
        send(con.WM_MOUSEMOVE, 160, 320)
        for _ in range(2):
            send(con.WM_LBUTTONDOWN, 160, 320, True)
            send(con.WM_LBUTTONUP, 160, 320)
        verify(192)
        print(f"PASS sidebar at {dpi(app.hwnd)} DPI: drag, restore, caption hit test, cold start, double-click")
        app.quit()


def lifecycle(exe, engine):
    """Exercise shutdown and reactivation independently of the timed trials."""
    with isolated(exe, True, None, quiet=True) as (app, _):
        app.tray, _ = wait(lambda: app.window(TRAY), "missing login tray")
        sleep(.7)
        app.verify(False)
        duplicate, _ = app.launch(True)
        wait(lambda: not alive(duplicate), "duplicate quiet host survived")
        sleep(.4)
        app.verify(False)
        app.menu(SHOW)
        app.ready()
        app.verify(True)
        app.quit()
        print("PASS login to tray, no UI or core until requested")
    for action in ("close", "hidden-quit", "host-crash"):
        with isolated(exe, True, engine) as (app, _):
            app.ready()
            sleep(1)
            if engine:
                app.start_core()
            app.verify(True)
            if action == "close":
                app.hide("menu")
                # A second launch must wake the same resident in this profile.
                duplicate, _ = app.launch()
                wait(lambda: not alive(duplicate), "second host did not exit")
                check(proc.GetExitCodeProcess(duplicate) == 0, "second launch failed")
                app.ready()
                sleep(.7)
                app.verify(True)
                app.post(app.hwnd, "ui", con.WM_CLOSE)
            elif action == "hidden-quit":
                app.hide("menu")
                if engine:
                    app.menu(RUN)
                    wait(lambda: not alive(app.handles["core"]), "hidden tray did not stop core")
                    wait(lambda: app.pids() == {app.pid}, "unexpected child after hidden stop")
                    wait(port_free, "hidden stop did not release port")
                    app.handles.pop("core")
                    app.handles.pop("console", None)
                    app.start_core()
                    app.verify(False)
                app.quit()
            else:
                check(jobs.IsProcessInJob(app.parent, app.job) and alive(app.parent)
                      and proc.GetProcessId(app.parent) == app.pid, "unsafe crash target")
                proc.TerminateProcess(app.parent, 74)
            wait(lambda: not app.pids(), f"{action} left a process running")
            expected = 74 if action == "host-crash" else 0
            check(proc.GetExitCodeProcess(app.parent) == expected, f"{action} unexpected exit")
            if engine:
                wait(port_free, f"{action} left its port bound")
            print(f"PASS {action}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("exe", nargs="?", type=Path, default=ROOT / "dist/MimoTrip.exe")
    parser.add_argument("--quick", action="store_true", help="default to two cycles and 0.6 s per sample window")
    parser.add_argument("--cycles", type=int)
    parser.add_argument("--seconds", type=float, help="per sample window (default 3.3)")
    parser.add_argument("--trials", type=int, default=1)
    parser.add_argument("--compare", type=Path, help="add a matched monolith baseline")
    parser.add_argument("--crash", action="store_true", help="also terminate only the test UI and restore")
    parser.add_argument("--sidebar", action="store_true", help="test sidebar drag and restore without a core")
    parser.add_argument("--lifecycle", action="store_true",
                        help="test relaunch, closing, hidden controls and forced host exit instead of timing")
    parser.add_argument("--with-core", action="store_true", help="run the direct echo test (defaults to Xray)")
    parser.add_argument("--engine", choices=ENGINES, help="select a direct core and enable --with-core")
    args = parser.parse_args()
    if sys.platform != "win32" or ct.sizeof(ct.c_void_p) != 8:
        parser.error("requires 64-bit Windows and 64-bit Python with pywin32")
    if args.with_core and not args.engine:
        args.engine = "xray"
    if args.engine and args.compare:
        parser.error("old builds require an imported node. Run --with-core separately")
    args.warmup = 1.2 if args.quick else 3
    if args.seconds is None:
        args.seconds = .6 if args.quick else 3.3
    if args.cycles is None:
        args.cycles = 2 if args.quick else 5
    if min(args.trials, args.cycles) < 1 or not math.isfinite(args.seconds) or args.seconds < .15:
        parser.error("need positive trials and cycles and at least 0.15 seconds")
    ct.windll.user32.SetThreadDpiAwarenessContext(ct.c_void_p(-4))
    if args.sidebar:
        if args.lifecycle or args.engine or args.compare:
            parser.error("run --sidebar separately")
        return sidebar(args.exe.resolve(strict=True))
    if args.lifecycle:
        return lifecycle(args.exe.resolve(strict=True), args.engine)
    builds = [(args.exe.resolve(strict=True), True)]
    if args.compare:
        builds.insert(0, (args.compare.resolve(strict=True), False))
    runs = []
    for _ in range(args.trials):
        for exe, split in builds:
            runs.append(run(exe, split, args))
        builds.reverse()
    check(len({(r["dpi"], r["size_px"]) for r in runs}) == 1, "inconsistent test window geometry")
    print(json.dumps(dict(units="MiB, per-phase medians. Summed WS may double count shared pages.",
                          sample_seconds=args.seconds, warmup_seconds=args.warmup, runs=runs), indent=2))


if __name__ == "__main__":
    main()
