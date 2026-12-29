"""One-shot VLESS interop test. Only the Docker image or two trusted local binaries."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import struct
import subprocess
import sys
import time
import uuid


HOST = '127.0.0.1'


def check(result, message):
    if not result:
        raise RuntimeError(message)


def listener():
    sock = socket.socket()
    sock.bind((HOST, 0))
    sock.settimeout(4)
    sock.listen(2)
    return sock


def server_config(port, target, identifier):
    return {
        'log': {'disabled': True},
        'inbounds': [{'type': 'vless', 'listen': HOST, 'listen_port': port,
                      'users': [{'uuid': identifier}]}],
        'outbounds': [{'type': 'direct', 'tag': 'echo'}],
        'route': {'rules': [
            {'network': 'tcp', 'ip_cidr': [HOST + '/32'], 'port': target,
             'action': 'route', 'outbound': 'echo'},
            {'action': 'reject'},
        ]},
    }


def client_config(port, server, identifier):
    return {
        'log': {'loglevel': 'none'},
        'inbounds': [{'protocol': 'socks', 'listen': HOST, 'port': port}],
        'outbounds': [
            {'protocol': 'blackhole', 'tag': 'deny'},
            {'protocol': 'vless', 'tag': 'server',
             'settings': {'address': HOST, 'port': server, 'id': identifier, 'encryption': 'none'},
             'streamSettings': {'network': 'tcp', 'security': 'none'}},
        ],
        'routing': {'domainStrategy': 'AsIs', 'rules': [
            {'type': 'field', 'network': 'tcp', 'ip': [HOST + '/32'], 'outboundTag': 'server'},
        ]},
    }


@contextmanager
def running(binary, arguments, config, port):
    # Avoid inheriting Xray config directories, proxies or user logging options.
    env = {k: v for k, v in os.environ.items() if k.upper() in ('SYSTEMROOT', 'WINDIR')}
    proc = subprocess.Popen([str(binary), *arguments], stdin=subprocess.PIPE, env=env,
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        with proc.stdin:
            proc.stdin.write(json.dumps(config).encode())
        deadline = time.monotonic() + 6
        while True:
            check(proc.poll() is None, f'{binary.name} exited during startup')
            try:
                with socket.create_connection((HOST, port), timeout=0.2):
                    break
            except OSError:
                check(time.monotonic() < deadline, f'{binary.name} startup timed out')
                time.sleep(0.025)
        yield
        check(proc.poll() is None, f'{binary.name} stopped unexpectedly')
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=2)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=2)


def read_exact(sock, size):
    payload = bytearray()
    while len(payload) < size:
        chunk = sock.recv(size - len(payload))
        check(chunk, 'truncated response')
        payload.extend(chunk)
    return payload


def connect(sock, target, protocol):
    if protocol == 'SOCKS5':
        sock.sendall(bytes([5, 1, 0]))
        check(read_exact(sock, 2) == bytes([5, 0]), 'SOCKS5 greeting failed')
        sock.sendall(bytes([5, 1, 0, 1]) + socket.inet_aton(HOST) + struct.pack('!H', target))
        check(read_exact(sock, 4) == bytes([5, 0, 0, 1]), 'SOCKS5 CONNECT failed')
        read_exact(sock, 6)
    else:
        endpoint = f'{HOST}:{target}'
        sock.sendall(f'CONNECT {endpoint} HTTP/1.1\r\nHost: {endpoint}\r\n\r\n'.encode())
        header = bytearray()
        while not header.endswith(b'\r\n\r\n'):
            check(len(header) < 4096, 'bad HTTP response')
            header.extend(read_exact(sock, 1))
        check(header.startswith(b'HTTP/1.1 200 '), 'HTTP CONNECT failed')


def probe(sing_box, xray):
    identifier = str(uuid.uuid4())
    with listener() as echo, listener() as blocked:
        target = echo.getsockname()[1]
        with listener() as a, listener() as b:
            server, client = a.getsockname()[1], b.getsockname()[1]
        server_cfg = server_config(server, target, identifier)
        client_cfg = client_config(client, server, identifier)
        with running(sing_box, ['run', '-c', 'stdin'], server_cfg, server), \
                running(xray, ['run', '-format=json', '-config=stdin:'], client_cfg, client):
            for protocol in ['SOCKS5', 'HTTP CONNECT']:
                with socket.create_connection((HOST, client), timeout=4) as sock:
                    connect(sock, target, protocol)
                    challenge = secrets.token_bytes(32768)
                    sock.sendall(challenge)
                    peer, origin = echo.accept()
                    with peer:
                        check(origin[0] == HOST, 'unexpected echo source')
                        peer.settimeout(4)
                        received = read_exact(peer, len(challenge))
                        check(received == challenge, 'uplink mismatch')
                        peer.sendall(received)
                        check(read_exact(sock, len(challenge)) == challenge, 'downlink mismatch')
                    print(f'PASS {protocol} via Xray -> VLESS/TCP -> sing-box, 32768 bytes each way')
            # The same authenticated client must be denied a different local port.
            with socket.create_connection((HOST, client), timeout=4) as sock:
                connect(sock, blocked.getsockname()[1], 'SOCKS5')
                sock.sendall(b'blocked')
                try:
                    check(not sock.recv(1), 'unexpected response from rejected route')
                except ConnectionResetError:
                    pass
            blocked.settimeout(0.25)
            try:
                unexpected, _ = blocked.accept()
            except socket.timeout:
                print('PASS sing-box rejected second loopback destination')
            else:
                unexpected.close()
                raise RuntimeError('sing-box route restriction failed')


if __name__ == '__main__':
    if sys.argv[1:] == ['--isolated']:
        check({name for _, name in socket.if_nameindex()} == {'lo'}, 'use docker run --network none')
        probe(Path('/usr/local/bin/sing-box'), Path('/usr/local/bin/xray'))
    elif len(sys.argv) == 3:
        probe(*(Path(arg).resolve(strict=True) for arg in sys.argv[1:]))
    else:
        sys.exit('Usage: python probe.py PATH_TO_SING_BOX PATH_TO_XRAY')
