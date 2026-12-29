"""Apple Silicon RSS, footprint and UI lifetime probe. macOS 15+, Python 3.9+.

    python3 tools/tray-memory-mac.py --dist target/observed --cores dist/cores --trials 3 --crash --lifecycle

Use a test-only host with the stdin/stdout observer, the release Blood UI and a
logged-in graphical session. Each run gets a private home containing only the
specified core. No system proxy, real node, global input, or screen capture.
An existing local TCP connection must survive UI exit and relaunch. Restore
time ends when the probe reports a visible window, not when the monitor shows
the first frame. Summed RSS can count shared pages multiple times.
"""
import argparse
from contextlib import ExitStack
import ctypes as c
import hashlib
import json
import math
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import statistics
import subprocess as sp
import sys
import tempfile
from time import monotonic, sleep

ROOT = Path(__file__).resolve().parents[1]
ENGINES = {"xray": ("xray", b"1"), "sing-box": ("sing-box", b"2"),
           "mihomo": ("mihomo", b"3"), "rust-lite": ("xray-rust", b"4")}


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


class Usage(c.Structure):
    # <sys/resource.h> rusage_info_v0. Both memory fields are in bytes.
    _fields_ = [("uuid", c.c_ubyte * 16)] + [(key, c.c_uint64) for key in
        "user system idle interrupts pageins wired rss footprint started exited".split()]


def usage(pid):
    u = Usage()
    check(lib.proc_pid_rusage(pid, 0, c.byref(u)) == 0 and u.rss and u.footprint,
          "cannot read test process rusage")
    return u


def children(app):
    check(app.poll() is None, "test host exited")
    buf = (c.c_int * 16)()
    check(lib.proc_listchildpids(app.pid, buf, c.sizeof(buf)) >= 0, "child query failed")
    return [pid for pid in buf if pid]


def executable(pid):
    buf = c.create_string_buffer(4096)
    check(lib.proc_pidpath(pid, buf, len(buf)) > 0, f"cannot verify executable for {pid}")
    return Path(os.fsdecode(buf.value))


def opening_peak(app, image, seconds=.65):
    """Measure initial rendering including short-lived children, before core start.

    The only command pending here is the initial display. A helper may
    disappear between proc_listchildpids and proc_pid_rusage. Its samples
    must be added at the same instant as the UI, not to the final UI peak.
    """
    # Gatekeeper may keep a freshly copied executable suspended for
    # longer than a launch. Wait for its first MiB before starting the
    # observation clock, but retain samples during verification as well.
    start = monotonic()
    deadline = start + 10
    runs = dict(samples=0, with_children=0, max_ui_bytes=0, max_children_bytes=0,
                max_ui_family_bytes=0, max_family_and_host_bytes=0)
    main = None
    started = False
    while monotonic() < deadline:
        if main is None:
            for pid in children(app):
                if executable(pid).samefile(image):
                    main = pid
                    break
        if main is not None:
            u = Usage()
            if lib.proc_pid_rusage(main, 0, c.byref(u)) != 0 or not u.rss:
                sleep(.003)
                continue
            ui = u.rss
            if not started and ui >= 1_048_576:
                started = True
                deadline = monotonic() + seconds
                runs["initial_wait_ms"] = round((monotonic() - start) * 1000, 2)
            host = usage(app.pid).rss
            children_rss = 0
            queue = [main]
            seen = set(queue)
            while queue:
                group = (c.c_int * 32)()
                parent = queue.pop()
                result = lib.proc_listchildpids(parent, group, c.sizeof(group))
                check(result >= 0 or parent != main, "cannot enumerate presentation workers")
                check(not group[-1], "too many presentation workers")
                for pid in group:
                    if not pid or pid in seen:
                        continue
                    seen.add(pid)
                    child = Usage()
                    if lib.proc_pid_rusage(pid, 0, c.byref(child)) == 0 and child.rss:
                        children_rss += child.rss
                        queue.append(pid)
            total = ui + children_rss
            runs["samples"] += 1
            runs["with_children"] += int(children_rss > 0)
            for name, value in (("ui", ui), ("children", children_rss),
                                ("ui_family", total), ("family_and_host", total + host)):
                key = "max_" + name + "_bytes"
                runs[key] = max(runs[key], value)
        sleep(.003)
    check(started and runs["samples"] > 0, "UI did not start during opening probe")
    return runs


def images(app, profile, core, visible):
    host = profile / "MimoTrip"
    check(executable(app.pid).samefile(host), "wrong host")
    result = {"host": app.pid}
    for pid in children(app):
        path = executable(pid)
        if path.samefile(core):
            role = "core"
        elif path.samefile(profile / "MimoTrip-ui"):
            role = "ui"
        elif path.samefile(host):
            role = "menu"
        else:
            check(str(path) in ("/bin/sh", "/bin/bash", "/bin/zsh"), "unexpected child")
            role = "guard"
        check(role not in result, f"duplicate {role}")
        result[role] = pid
    expected = {"host", "guard", "core", "ui" if visible else "menu"}
    check(result.keys() == expected, f"unexpected processes {result}, wanted {expected}")
    check(os.getpgid(result["guard"]) == result["core"], "wrong supervisor group")
    return result


def births(pids):
    return {role: usage(pid).started for role, pid in pids.items()}


def exited(pid, started):
    u = Usage()
    return lib.proc_pid_rusage(pid, 0, c.byref(u)) != 0 or u.started != started


def wait_for_exit(pid, started):
    end = monotonic() + 3
    while monotonic() < end:
        if exited(pid, started):
            return
        sleep(.02)
    raise RuntimeError(f"test process {pid} still resident")


def status(app, visible, **expected):
    keys = "window visible active key width height nodes port live busy mode system tray engine tun".split()
    wanted = dict(window=visible, visible=visible, tray=1, port=10818, busy=0, **expected)
    deadline = monotonic() + 12
    state = {}
    while monotonic() < deadline:
        app.stdin.write(b"?")
        check(select.select([app.stdout], [], [], 6)[0], "host did not answer, use the test build")
        line = app.stdout.readline()
        check(line, f"host stopped ({app.poll()})")
        if not line.startswith(b"TRAY "):
            continue
        fields = line.split()[1:]
        check(len(fields) == len(keys), "unknown test protocol")
        state = dict(zip(keys, map(int, fields)))
        check(not (state["nodes"] or state["system"] or state["tun"]), "unexpected profile")
        if all(state[k] == v for k, v in wanted.items()):
            if not visible or (state["width"] > 0 and state["height"] > 0):
                return state
        sleep(.02)
    raise RuntimeError(f"unexpected window state {state}, wanted {wanted}")


def port_free():
    with socket.socket() as sock:
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        sock.bind(("127.0.0.1", 10818))


def exact(sock, n):
    buf = b""
    while len(buf) < n:
        data = sock.recv(n - len(buf))
        check(data, "unexpected SOCKS EOF")
        buf += data
    return buf


class Echo:
    def __init__(self, stack):
        self.completed = 0
        host = "127.0.0.1"
        with socket.socket() as listener:
            listener.settimeout(3)
            listener.bind((host, 0))
            listener.listen(1)
            client = self.client = stack.enter_context(socket.socket())
            client.settimeout(3)
            client.connect((host, 10818))
            client.sendall(b"\x05\x01\x00")
            check(exact(client, 2) == b"\x05\x00", "SOCKS handshake failed")
            request = b"\x05\x01\x00\x01" + socket.inet_aton(host) + listener.getsockname()[1].to_bytes(2, "big")
            client.sendall(request)
            reply = exact(client, 4)
            check(reply[:3] == b"\x05\x00\x00" and reply[3] in (1, 4), "SOCKS CONNECT failed")
            exact(client, 6 if reply[3] == 1 else 18)
            token = os.urandom(16)
            client.sendall(token)
            peer, addr = listener.accept()
            self.peer = stack.enter_context(peer)
            peer.settimeout(3)
            check(addr[0] == host and exact(peer, 16) == token, "unexpected loopback peer")
        self.roundtrip()

    def roundtrip(self):
        token = os.urandom(32)
        self.client.sendall(token)
        check(exact(self.peer, 32) == token, "echo upload failed")
        self.peer.sendall(token)
        check(exact(self.client, 32) == token, "echo download failed")
        self.completed += 1


def measure(pids, born, state, seconds):
    samples = []
    end = monotonic() + seconds
    while monotonic() < end:
        row = {}
        for role, pid in pids.items():
            u = usage(pid)
            check(u.started == born[role], "process changed during measurement")
            if role == "ui":
                # All transitory rendering workers must have exited by now.
                buf = (c.c_int * 16)()
                check(lib.proc_listchildpids(pid, buf, c.sizeof(buf)) >= 0 and not any(buf),
                      "unaccounted presentation worker during stable sampling")
            row[role] = (u.rss, u.footprint)
        row["sum"] = tuple(map(sum, zip(*row.values())))
        samples.append(row)
        sleep(.15)
    data = dict(samples=len(samples), pids=pids, active=bool(state["active"]), key=bool(state["key"]),
                visible=bool(state["visible"]), pixels=[state["width"], state["height"]])
    for role in samples[0]:
        columns = zip(*(row[role] for row in samples))
        data[role] = dict(zip(("rss_mib", "footprint_mib"),
                              (round(statistics.median(col) / 2**20, 3) for col in columns)))
    data["peak_sample"] = dict(zip(("rss_mib", "footprint_mib"),
        (round(max(col) / 2**20, 3) for col in zip(*(row["sum"] for row in samples)))))
    if "ui" in pids:
        # Compare integer bytes, without a binary/decimal conversion or
        # rounding a near miss down to the budget. Sum concurrent readings.
        data["max_rss_bytes"] = {key: max(row[key][0] for row in samples)
                                 for key in ("ui", "sum")}
    return data


def misses(result):
    if "opening" in result:
        rss = result["opening"]["max_ui_family_bytes"]
        if rss >= 50_000_000:
            yield f"{result['engine']} opening ui + children: {rss} bytes (need < 50000000)"
    for phase in ("open", "restored"):
        for key, limit in (("ui", 50_000_000), ("sum", 100_000_000)):
            rss = result[phase]["max_rss_bytes"][key]
            if rss >= limit:
                yield f"{result['engine']} {phase} {key}: {rss} bytes (need < {limit})"


def trial(args, profile, engine):
    name, choice = ENGINES[engine]
    (profile / "cores").mkdir(parents=True)
    exe = profile / "MimoTrip"
    image = profile / "cores" / name
    hashes = {}
    for src, dst in [(args.dist / exe.name, exe), (args.dist / "MimoTrip-ui", profile / "MimoTrip-ui"),
                     (args.cores / name, image)]:
        shutil.copy2(src, dst)
        hashes[dst.name] = digest(dst)
        check(hashes[dst.name] == digest(src), "changed test file")
    home = str(profile)
    env = dict(HOME=home, CFFIXED_USER_HOME=home, TMPDIR=home, PATH="/usr/bin:/bin", LANG="en_US.UTF-8")
    port_free()
    with ExitStack() as stack:
        app = stack.enter_context(sp.Popen([exe], env=env, cwd=profile, stdin=sp.PIPE, stdout=sp.PIPE,
                                           stderr=sp.DEVNULL, bufsize=0, start_new_session=True))
        try:
            opening = opening_peak(app, profile / "MimoTrip-ui") if args.opening else None
            status(app, visible=1, live=0)
            app.stdin.write(b"D" + choice)
            selected = int(choice)
            status(app, visible=1, mode=2, engine=selected, live=0)
            app.stdin.write(b"R")
            running = dict(mode=2, engine=selected, live=1)
            status(app, visible=1, **running)
            current = images(app, profile, image, True)
            born = births(current)
            echo = Echo(stack)
            data = dict(engine=engine, pids=current, core_sha256=hashes[name], sha256=hashes)

            if opening:
                data["opening"] = opening

            def transition(command, visible):
                nonlocal current, born
                old = "menu" if visible else "ui"
                prior = current[old]
                start = monotonic()
                if command == "crash":
                    # Only terminate the direct child in this isolated test profile.
                    check(images(app, profile, image, True) == current and births(current) == born,
                          "test UI identity changed before crash")
                    os.kill(prior, signal.SIGKILL)
                else:
                    app.stdin.write(command)
                status(app, visible, **running)
                elapsed = round((monotonic() - start) * 1000, 2)
                wait_for_exit(prior, born[old])
                new = images(app, profile, image, visible)
                new_born = births(new)
                for role in ("host", "core", "guard"):
                    check((current[role], born[role]) == (new[role], new_born[role]),
                          f"{role} restarted")
                check(prior not in new.values(), "previous worker still running")
                current, born = new, new_born
                return elapsed

            for phase, command in [("open", None), ("hidden", b"H"), ("restored", b"S")]:
                visible = phase != "hidden"
                if command:
                    data["restore_ms" if visible else "hide_ms"] = transition(command, visible)
                sleep(1.5)
                state = status(app, visible, **running)
                echo.roundtrip()
                data[phase] = measure(current, born, state, args.seconds)
                echo.roundtrip()
                check(images(app, profile, image, visible) == current, "test process changed")
                status(app, visible, **running)
            check(data["open"]["pixels"] == data["restored"]["pixels"], "window geometry changed")
            if args.crash:
                data["crash_to_menu_ms"] = transition("crash", False)
                echo.roundtrip()
                data["crash_restore_ms"] = transition(b"S", True)
                echo.roundtrip()
            transition(b"H", False)
            echo.roundtrip()
            data["same_stream_echoes"] = echo.completed
            if args.lifecycle:
                app.stdin.write(b"R")
                status(app, visible=0, mode=2, engine=selected, live=0)
                for role in ("core", "guard"):
                    wait_for_exit(current[role], born[role])
                port_free()
                check(children(app) == [current["menu"]], "hidden stop launched UI or left core alive")
                app.stdin.write(b"R")
                status(app, visible=0, **running)
                restarted = images(app, profile, image, False)
                check(restarted["menu"] == current["menu"] and restarted["core"] != current["core"],
                      "hidden restart failed")
                current, born = restarted, births(restarted)
                data["restarted_echoes"] = Echo(stack).completed
            app.stdin.write(b"Q")
            check(app.wait(timeout=8) == 0, "ungraceful exit")
            for role in ("menu", "guard", "core"):
                wait_for_exit(current[role], born[role])
            port_free()
            data["hidden_quit"] = True
            return data
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=4)
                except sp.TimeoutExpired:
                    app.kill()
                    app.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dist", type=Path, default=ROOT / "dist", help="test host and release UI")
    parser.add_argument("--cores", type=Path, help="directory of Apple Silicon cores, defaults to DIST/cores")
    parser.add_argument("--crash", action="store_true", help="force UI termination, verify menu and restore")
    parser.add_argument("--lifecycle", action="store_true", help="also stop and restart the core while hidden")
    parser.add_argument("--engine", choices=ENGINES, action="append")
    parser.add_argument("--seconds", type=float, default=3.3)
    parser.add_argument("--trials", type=int, default=1)
    parser.add_argument("--opening", action="store_true",
                        help="also sample the UI process tree for 650 ms before starting each core")
    parser.add_argument("--check-rss", action="store_true",
                        help="after all trials fail if any visible sample hits 50 MB UI or 100 MB total")
    args = parser.parse_args()
    if sys.platform != "darwin" or os.uname().machine != "arm64":
        parser.error("requires Apple Silicon macOS")
    if not (math.isfinite(args.seconds) and args.seconds >= .3 and args.trials >= 1):
        parser.error("need positive trials and at least 0.3 seconds")
    global lib
    lib = c.CDLL("/usr/lib/libproc.dylib")
    args.dist = args.dist.resolve()
    args.cores = (args.cores or args.dist / "cores").resolve()
    (ROOT / "target").mkdir(exist_ok=True)
    failures = []
    with tempfile.TemporaryDirectory(prefix="mac-tray-", dir=ROOT / "target") as temp:
        work = Path(temp)
        for i in range(args.trials):
            for j, engine in enumerate(args.engine or ENGINES):
                result = trial(args, work / f"profile-{i}-{j}", engine)
                print(json.dumps(result), flush=True)
                if args.check_rss:
                    failures.extend(misses(result))
    if failures:
        raise SystemExit("RSS checks failed:\n" + "\n".join(failures))


if __name__ == "__main__":
    main()
