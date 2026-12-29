"""macOS-only C ABI smoke test. Use a host-compiled MimoGo dylib, never the VPN."""
from ctypes import CDLL, c_int, c_void_p, create_string_buffer
import json
import socket
import sys

IP = "127.0.0.1"


def listener():
    server = socket.socket()
    server.settimeout(4)
    server.bind((IP, 0))
    server.listen(1)
    return server


def configs(port):
    return [
        {"log": {"loglevel": "none"},
         "inbounds": [{"tag": "local", "protocol": "socks", "listen": IP, "port": port,
                       "settings": {"auth": "noauth", "udp": True, "ip": IP}}],
         "outbounds": [{"protocol": "blackhole", "tag": "deny"},
                       {"protocol": "freedom", "tag": "direct"}],
         "routing": {"domainStrategy": "AsIs", "rules": [
             {"type": "field", "ip": [IP + "/32"], "network": "tcp", "outboundTag": "direct"}]}},
        {"log": {"disabled": True},
         "inbounds": [{"type": "mixed", "tag": "local", "listen": IP, "listen_port": port}],
         "outbounds": [{"type": "direct", "tag": "direct"}],
         "route": {"rules": [{"network": "tcp", "ip_cidr": [IP + "/32"], "action": "route",
                              "outbound": "direct"}, {"action": "reject"}], "final": "direct"}},
        {"mode": "rule", "bind-address": IP, "allow-lan": False, "ipv6": True,
         "log-level": "silent", "dns": {"enable": False}, "proxies": [], "mixed-port": port,
         "profile": {"store-selected": False, "store-fake-ip": False},
         "rules": ["IP-CIDR,127.0.0.1/32,DIRECT,no-resolve", "MATCH,REJECT"]},
    ]


def exact(sock, count):
    data = bytearray()
    while len(data) < count:
        chunk = sock.recv(count - len(data))
        if not chunk:
            raise EOFError("socket closed")
        data += chunk
    return data


def transfer(port):
    with listener() as server, socket.create_connection((IP, port), timeout=4) as client:
        client.sendall(b"\x05\x01\x00")
        assert exact(client, 2) == b"\x05\x00"
        client.sendall(b"\x05\x01\x00\x01" + socket.inet_aton(IP) + server.getsockname()[1].to_bytes(2))
        reply = exact(client, 4)
        assert reply[:3] == b"\x05\x00\x00"
        exact(client, {1: 6, 4: 18}[reply[3]])
        client.sendall(b"MIMO")
        with server.accept()[0] as peer:
            peer.settimeout(4)
            assert exact(peer, 4) == b"MIMO"
            block = bytes(range(256)) * 256
            for _ in range(512):
                peer.sendall(block)
                assert exact(client, len(block)) == block


def main(path):
    lib = CDLL(path)
    lib.MimoGoStart.argtypes = [c_int, c_void_p, c_int, c_int]
    lib.MimoGoStart.restype = c_int
    lib.MimoGoStop.argtypes = []
    lib.MimoGoStop.restype = None
    for _ in range(2):
        for index, engine in enumerate(("xray", "sing-box", "mihomo"), start=1):
            with listener() as server:
                port = server.getsockname()[1]
            data = json.dumps(configs(port)[index - 1]).encode()
            buf = create_string_buffer(data)
            assert lib.MimoGoStart(index, buf, len(data), -1) == 0, engine
            try:
                assert lib.MimoGoStart(index, buf, len(data), -1) != 0
                transfer(port)
            finally:
                lib.MimoGoStop()
                lib.MimoGoStop()
            with socket.socket() as client:
                client.settimeout(1)
                assert client.connect_ex((IP, port)) != 0
            print("PASS", engine, "SOCKS5 32 MiB, duplicate start, stop, listener closed", flush=True)


if __name__ == "__main__":
    main(sys.argv[1])
