"""Offline fault tests. Usage: python tools/lifecycle.py MIMO_LITE XRAY

Pass trusted, built executables. Starts a fresh blackhole benchmark for each
case. No system proxy, saved profile, service, or external network is used.
"""
import ctypes
import os
from pathlib import Path
import queue
import re
import signal
import socket
import subprocess as sp
import sys
import threading
import time


WINDOWS = os.name == 'nt'
MAC = sys.platform == 'darwin'
now = time.monotonic


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


if WINDOWS:
    from ctypes import wintypes as wt

    kernel = ctypes.WinDLL('kernel32', use_last_error=True)
    kernel.OpenProcess.restype = wt.HANDLE

    class Owned:
        """Keep a stable handle to the exact process, even if its PID is recycled."""
        def __init__(self, pid, parent):
            raw = kernel.OpenProcess(0x100000 | 0x1000 | 1, False, pid)
            check(raw, 'cannot open test core')
            self.handle = wt.HANDLE(raw)
            # PROCESS_BASIC_INFORMATION's final pointer-sized field is the parent ID.
            info = (ctypes.c_size_t * 6)()
            status = ctypes.WinDLL('ntdll').NtQueryInformationProcess(
                self.handle, 0, ctypes.byref(info), ctypes.sizeof(info), None)
            if status or info[-1] != parent:
                self.close()
                raise RuntimeError('unexpected parent')

        def exited(self):
            return kernel.WaitForSingleObject(self.handle, 0) == 0

        def kill(self):
            if not self.exited():
                check(kernel.TerminateProcess(self.handle, 1), 'core termination failed')

        def close(self):
            kernel.CloseHandle(self.handle)
else:
    class Owned:
        def __init__(self, pid, parent):
            self.pid, self.sid = pid, parent
            check(os.getsid(pid) == parent and pid != parent, 'outside test session')

        def exited(self):
            try:
                return os.getsid(self.pid) != self.sid
            except ProcessLookupError:
                return True

        def kill(self):
            if not self.exited():
                try:
                    os.kill(self.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass

        def close(self):
            pass


def released(port):
    try:
        with socket.socket() as listener:
            listener.bind(('127.0.0.1', port))
            listener.listen(1)
            return True
    except OSError:
        return False


def trial(lite, core, fault):
    started = now()
    env = dict(os.environ, MIMOTRIP_XRAY=str(core))
    app = sp.Popen([str(lite), '--bench-local'], env=env, stdin=sp.DEVNULL,
                   stdout=sp.PIPE, start_new_session=not WINDOWS,
                   creationflags=sp.CREATE_NEW_PROCESS_GROUP if WINDOWS else 0)
    owned = []
    try:
        lines = queue.Queue()
        threading.Thread(target=lambda: lines.put(app.stdout.readline()), daemon=True).start()
        match = re.fullmatch(rb'pid=(\d+) xray_pid=(\d+) port=(\d+) seconds=10', lines.get(timeout=9).strip())
        check(match, 'benchmark failed before readiness')
        parent, child, port = map(int, match.groups())
        check(parent == app.pid and child != parent and child > 1, 'unexpected PIDs')
        ready = now()
        owned.append(Owned(child, parent))
        check(not released(port), 'reported port not occupied')
        if MAC:
            pids = sp.check_output(['/usr/bin/pgrep', '-P', str(parent)]).split()
            helpers = [int(p) for p in pids if int(p) != child and os.getpgid(int(p)) == child]
            check(len(helpers) == 1 and os.getpgid(child) == child, 'missing isolated supervisor')
            owned.append(Owned(helpers[0], parent))
            rss = sp.check_output(['/bin/ps', '-o', 'rss=', '-p', str(helpers[0])])
            print(f'supervisor_rss_kib={int(rss)}')
        event = now()
        if fault == 'kill-parent':
            app.kill()
        elif fault == 'kill-core':
            owned[0].kill()
        elif fault == 'kill-supervisor':
            owned[1].kill()
        elif fault == 'sigterm':
            app.terminate()
        elif fault == 'ctrl-break':
            # Target only this new console process group. Never broadcast CTRL_C.
            check(kernel.GenerateConsoleCtrlEvent(signal.CTRL_BREAK_EVENT, parent), 'CTRL_BREAK failed')
        status = app.wait(timeout=14 if fault == 'natural' else 4)
        if fault == 'natural':
            print(app.stdout.read().decode().strip())
        check((status == 0) == (fault in ('natural', 'sigterm', 'ctrl-break')), 'unexpected exit status')
        deadline = now() + 3
        while now() < deadline and not (all(p.exited() for p in owned) and released(port)):
            time.sleep(0.01)
        check(all(p.exited() for p in owned), 'orphaned process')
        check(released(port), 'port did not become reusable')
        print(f'{fault} OK pid={parent} xray={child} port={port} ready_ms={(ready-started)*1000:.1f}'
              f' event_to_release_ms={(now()-event)*1000:.1f}', flush=True)
    finally:
        if app.poll() is None:
            app.kill()
            app.wait(timeout=3)
        for process in owned:
            process.kill()
            process.close()
        app.stdout.close()


if __name__ == '__main__':
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    lite, core = (Path(v).resolve(strict=True) for v in sys.argv[1:])
    cases = ['kill-parent', 'kill-core']
    if MAC:
        cases.append('kill-supervisor')
    if not WINDOWS:
        cases.append('sigterm')
    elif kernel.GetConsoleCP():
        cases.append('ctrl-break')
    for case in cases + ['natural']:
        trial(lite, core, case)
