"""Do not run on a host. Use run.sh to create the two network namespaces."""
import fcntl
import json
import os
from pathlib import Path
import re
import socket
import struct
import subprocess
import time


def names():
    return {name for _, name in socket.if_nameindex()}


def ipv4(name):
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        try:
            info = fcntl.ioctl(sock, 0x8915, struct.pack("256s", name.encode()))
            return socket.inet_ntoa(info[20:24])
        except OSError:
            return ""


def snapshot():
    return names(), Path("/proc/net/route").read_bytes(), Path("/etc/resolv.conf").read_bytes()


def mixed():
    try:
        with socket.create_connection(("127.0.0.1", 59123), timeout=0.4) as sock:
            sock.sendall(bytes([5, 1, 0]))
            return sock.recv(2) == bytes([5, 0])
    except OSError:
        return False


def main():
    # Refuse before spawning either core unless the expected isolation is present.
    namespace = os.readlink("/proc/self/ns/net")
    effective = int(re.search(r"CapEff:\s*([0-9a-f]+)", Path("/proc/self/status").read_text())[1], 16)
    if not (Path("/.dockerenv").is_file() and names() == {"lo"}
            and namespace != os.environ["HOST_NETNS"] and effective == 1 << 12
            and Path("/dev/net/tun").is_char_device()):
        raise SystemExit("Expected an isolated NET_ADMIN-only test container")
    engine = os.environ["CORE"]
    args = {
        "sing-box": ["sing-box", "run", "-c", "stdin"],
        "mihomo": ["mihomo", "-d", "/tmp", "-f", "-"],
    }[engine]
    cfg = json.loads(Path("/lab/plans.json").read_bytes())[engine]
    if engine == "sing-box":
        assert cfg["inbounds"][0]["listen"] == "127.0.0.1"
        assert cfg["route"]["final"] == "direct"
        assert cfg["outbounds"] == [{"type": "direct", "tag": "direct"}]
    else:
        assert cfg["bind-address"] == "127.0.0.1" and not cfg["allow-lan"]
        assert not cfg["proxies"] and cfg["rules"] == ["MATCH,DIRECT"]
    before = snapshot()
    print("starting", engine, namespace, "interfaces", sorted(names()), "NET_ADMIN only", flush=True)
    p = subprocess.Popen(args, stdin=subprocess.PIPE)
    try:
        p.stdin.write(json.dumps(cfg).encode())
        p.stdin.close()
        for _ in range(90):
            if p.poll() is not None:
                break
            new = names() - before[0]
            if len(new) == 1 and ipv4(next(iter(new))) == "198.18.203.1" and mixed():
                break
            time.sleep(0.075)
        time.sleep(0.3)
        found = {n: ipv4(n) for n in names() - before[0]}
        print("up", engine, "interfaces", found, "mixed", mixed(), flush=True)
        assert p.poll() is None and list(found.values()) == ["198.18.203.1"] and mixed()
    finally:
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(timeout=6)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait()
                raise
        for _ in range(60):
            if names() == before[0]:
                break
            time.sleep(0.05)
        after = snapshot()
        print("down", engine, "exit", p.returncode, "interfaces", sorted(after[0]), "mixed", mixed(),
              "route_restored", after[1] == before[1], "resolv_unchanged", after[2] == before[2], flush=True)
    assert p.returncode == 0 and after == before and not mixed()
    print("PASS", engine, flush=True)


if __name__ == "__main__":
    main()
