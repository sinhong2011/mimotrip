"""Compare three external clients using one disposable, local VLESS/TCP server."""
import os
from pathlib import Path
import runpy
import secrets
import socket
import sys
import tempfile
import time
import uuid


lab = runpy.run_path(str(Path(__file__).resolve().parents[1] / 'singbox' / 'probe.py'))
HOST, check, running = lab['HOST'], lab['check'], lab['running']
SING = ['run', '-c', 'stdin']
XRAY = ['run', '-format=json', '-config=stdin:']


def clients(binaries, directory, port, server, identifier, destination):
    xray, sing, mihomo = binaries
    # A positive control proves that the server itself permits the decoy port.
    baseline = lab['client_config'](port, server, identifier)
    yield 'control', xray, XRAY, baseline

    config = lab['client_config'](port, server, identifier)
    config['routing']['rules'][0]['port'] = str(destination)
    yield 'xray', xray, XRAY, config

    yield 'sing-box', sing, SING, {
        'log': {'disabled': True},
        'inbounds': [{'type': 'mixed', 'listen': HOST, 'listen_port': port}],
        'outbounds': [{'type': 'vless', 'tag': 'relay', 'server': HOST,
                       'server_port': server, 'uuid': identifier, 'network': 'tcp'}],
        'route': {'rules': [
            {'action': 'route', 'network': 'tcp', 'ip_cidr': [HOST + '/32'],
             'port': destination, 'outbound': 'relay'},
            {'action': 'reject'},
        ]},
    }

    # JSON is a YAML subset. Passing it on stdin avoids a credential in argv.
    yield 'mihomo', mihomo, ['-d', directory, '-f', '/dev/stdin'], {
        'mixed-port': port, 'bind-address': HOST, 'allow-lan': False,
        'mode': 'rule', 'log-level': 'silent', 'ipv6': False,
        'dns': {'enable': False}, 'tun': {'enable': False},
        'proxies': [{'type': 'vless', 'name': 'relay', 'network': 'tcp', 'tls': False,
                     'server': HOST, 'port': server, 'uuid': identifier}],
        'rules': [
            f'AND,((IP-CIDR,{HOST}/32,no-resolve),(DST-PORT,{destination})),relay',
            'MATCH,REJECT',
        ],
    }


def echo(client, destination, endpoint, protocol):
    data = secrets.token_bytes(32768)
    with socket.create_connection((HOST, client), timeout=4) as sock:
        lab['connect'](sock, destination, protocol)
        sock.sendall(data)
        peer, address = endpoint.accept()
        with peer:
            check(address[0] == HOST, 'unexpected echo source')
            peer.settimeout(4)
            received = lab['read_exact'](peer, len(data))
            check(received == data, 'uplink mismatch')
            peer.sendall(received)
            check(lab['read_exact'](sock, len(data)) == data, 'downlink mismatch')


def wait_ready(client, destination, endpoint):
    # The mixed socket can accept before an engine's routing table is active.
    # Require a real round trip before starting the measured acceptance cases.
    deadline = time.monotonic() + 5
    endpoint.settimeout(0.35)
    try:
        while True:
            try:
                echo(client, destination, endpoint, 'SOCKS5')
                return
            except OSError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.05)
    finally:
        endpoint.settimeout(4)


def rejected(client, decoy):
    with socket.create_connection((HOST, client), timeout=4) as sock:
        try:
            lab['connect'](sock, decoy.getsockname()[1], 'SOCKS5')
            sock.sendall(b'blocked')
            check(not sock.recv(1), 'blocked route returned data')
        except (ConnectionResetError, BrokenPipeError):
            pass
        except RuntimeError as err:
            if str(err) not in ('SOCKS5 CONNECT failed', 'truncated response'):
                raise
    decoy.settimeout(0.25)
    try:
        unexpected, _ = decoy.accept()
    except socket.timeout:
        return
    unexpected.close()
    raise RuntimeError('blocked route reached the decoy')


def children():
    pid = os.getpid()
    return set(Path(f'/proc/{pid}/task/{pid}/children').read_text().split())


def rss(pid):
    for line in Path(f'/proc/{pid}/status').read_text().splitlines():
        if line.startswith('VmRSS:'):
            return int(line.split()[1])
    raise RuntimeError('missing client RSS')


def verify(binaries, directory):
    identifier = str(uuid.uuid4())
    with lab['listener']() as endpoint, lab['listener']() as decoy, lab['listener']() as unused:
        # The client asks for a port that never hosts an echo service. Only the
        # sing-box server rewrites this port, so a direct connection cannot pass.
        destination = unused.getsockname()[1]
        with lab['listener']() as a, lab['listener']() as b:
            server, port = a.getsockname()[1], b.getsockname()[1]
        config = lab['server_config'](server, destination, identifier)
        routes = config['route']['rules']
        routes.insert(0, dict(routes[0], port=decoy.getsockname()[1]))
        routes[1]['override_port'] = endpoint.getsockname()[1]
        with running(binaries[1], SING, config, server):
            fixed = children()
            check(len(fixed) == 1, 'expected only one server')
            for name, binary, args, cfg in clients(binaries, directory, port, server, identifier, destination):
                started = time.monotonic()
                with running(binary, args, cfg, port):
                    wait_ready(port, destination, endpoint)
                    ready_ms = 1000 * (time.monotonic() - started)
                    active = children()
                    check(fixed < active and len(active) == 2, 'expected one client and one server')
                    pid, = active - fixed
                    if name == 'control':
                        echo(port, decoy.getsockname()[1], decoy, 'SOCKS5')
                        outcome = 'decoy reachable through VLESS'
                    else:
                        echo(port, destination, endpoint, 'SOCKS5')
                        rejected(port, decoy)
                        echo(port, destination, endpoint, 'HTTP CONNECT')
                        outcome = 'SOCKS5 / REJECT / HTTP CONNECT'
                    usage = rss(pid)
                check(children() == fixed, 'client not reaped')
                with socket.socket() as available:
                    available.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
                    available.bind((HOST, port))
                    available.listen(1)
                print(f'PASS {name}: {outcome}, port={port} released, '
                      f'ready_ms={ready_ms:.1f}, client_rss_kib={usage}', flush=True)
        check(not children(), 'server not reaped')


if __name__ == '__main__':
    if len(sys.argv) != 4:
        sys.exit('Usage: python3 verify.py XRAY SING_BOX MIHOMO')
    check(sys.platform == 'linux' and {n for _, n in socket.if_nameindex()} == {'lo'},
          'requires a private Linux network namespace with only loopback')
    with tempfile.TemporaryDirectory() as directory:
        verify([Path(p).resolve(strict=True) for p in sys.argv[1:]], directory)
