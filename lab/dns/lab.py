"""Loopback DNS integration lab. No recursive resolution or host configuration."""
import argparse
import asyncio as aio
import base64
import json
import os
import socket
import ssl
import tempfile
from collections import deque
from contextlib import AsyncExitStack, suppress
from datetime import datetime, timedelta, timezone
from ipaddress import ip_address
from pathlib import Path

import dns.edns
import dns.exception
import dns.flags
import dns.message
import dns.name
import dns.rcode
import dns.rdataclass
import dns.rdatatype
import dns.rrset
from aioquic.asyncio.protocol import QuicConnectionProtocol
from aioquic.asyncio.server import QuicServer
from aioquic.quic.configuration import QuicConfiguration
from aioquic.quic.connection import QuicConnection
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.x509.oid import NameOID

IP = "127.0.0.1"
LIMIT = 4096
TEST = dns.name.from_text("test.")
PROTOCOLS = ("udp", "tcp", "dot", "doh", "doq")


def fixture(folder):
    """Create a private one-hour trust anchor for these processes only."""
    key = ec.generate_private_key(ec.SECP256R1())
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, IP)])
    now = datetime.now(timezone.utc)
    cert = (x509.CertificateBuilder()
            .subject_name(name).issuer_name(name).public_key(key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - timedelta(minutes=1))
            .not_valid_after(now + timedelta(hours=1))
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ip_address(IP))]), False)
            .sign(key, hashes.SHA256()))
    pem = folder / "lab.pem"
    pem.write_bytes(cert.public_bytes(serialization.Encoding.PEM))
    private = folder / "key.pem"
    private.write_bytes(key.private_bytes(serialization.Encoding.PEM,
                                          serialization.PrivateFormat.PKCS8,
                                          serialization.NoEncryption()))
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(pem, private)
    quic = QuicConfiguration(is_client=False, alpn_protocols=["doq"], idle_timeout=5)
    quic.load_cert_chain(str(pem), str(private))
    private.unlink()
    return tls, quic, pem


def sized(wire):
    return len(wire).to_bytes(2) + wire


async def read_sized(reader, limit=LIMIT):
    size = int.from_bytes(await reader.readexactly(2))
    if not 12 <= size <= limit:
        raise ValueError("bad DNS frame")
    return await reader.readexactly(size)


async def read_http(reader):
    header = (await reader.readuntil(b"\r\n\r\n")).decode("ascii").split("\r\n")
    fields = {}
    for line in header[1:-2]:
        key, value = line.split(":", 1)
        fields[key.lower()] = value.strip()
    if "transfer-encoding" in fields:
        raise ValueError("unsupported HTTP encoding")
    size = int(fields.get("content-length", 0))
    if not 0 <= size <= LIMIT:
        raise ValueError("oversized HTTP body")
    return header[0], fields, await reader.readexactly(size)


class Datagram(aio.DatagramProtocol):
    def __init__(self, group):
        self.group = group

    def connection_made(self, transport):
        self.transport = transport

    def datagram_received(self, wire, addr):
        if addr[0] == IP and len(wire) <= LIMIT:
            with suppress(ValueError, dns.exception.DNSException):
                self.transport.sendto(self.group.answer("udp", wire), addr)


class Group:
    def __init__(self, label, v4, v6):
        self.label = label
        self.rr = {"A": v4, "AAAA": v6}
        self.ports = {}
        self.log = deque(maxlen=256)

    def answer(self, protocol, wire):
        q = dns.message.from_wire(wire)
        if len(q.question) != 1 or q.flags & dns.flags.QR or q.opcode() != 0:
            raise ValueError("expected one query")
        if protocol == "doq" and q.id != 0:
            raise ValueError("DoQ requires zero DNS ID")
        r = dns.message.make_response(q, recursion_available=False)
        question = q.question[0]
        kind = dns.rdatatype.to_text(question.rdtype)
        if question.rdclass != dns.rdataclass.IN or not question.name.is_subdomain(TEST):
            r.set_rcode(dns.rcode.REFUSED)
        else:
            ecs = [f"{x.address}/{x.srclen}" for x in q.options if isinstance(x, dns.edns.ECSOption)]
            self.log.append((protocol, str(question.name), kind, ecs))
            r.flags |= dns.flags.AA
            if kind in self.rr:
                r.answer.append(dns.rrset.from_text(question.name, 15, "IN", kind, self.rr[kind]))
        return r.to_wire()

    async def stream(self, protocol, reader, writer):
        try:
            async with aio.timeout(5):
                if protocol == "doh":
                    line, fields, data = await read_http(reader)
                    method, path, _ = line.split()
                    if method == "GET" and path.startswith("/dns-query?dns="):
                        encoded = path.split("=", 1)[1]
                        data = base64.urlsafe_b64decode(encoded + "=" * (-len(encoded) % 4))
                    elif (method != "POST" or path != "/dns-query" or
                          fields.get("content-type") != "application/dns-message"):
                        writer.write(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
                        return
                    answer = self.answer(protocol, data)
                    writer.write(b"HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\n"
                                 b"Connection: close\r\nContent-Length: %d\r\n\r\n" % len(answer) + answer)
                else:
                    while not reader.at_eof():
                        data = await read_sized(reader)
                        if protocol == "doq" and await reader.read(1):
                            raise ValueError("more than one query per QUIC stream")
                        writer.write(sized(self.answer(protocol, data)))
                        if protocol == "doq":
                            writer.write_eof()
                            break
                        await writer.drain()
        except (OSError, ValueError, aio.IncompleteReadError, aio.LimitOverrunError, dns.exception.DNSException):
            pass
        finally:
            writer.close()

    async def open(self, stack, tls, quic):
        loop = aio.get_running_loop()
        for proto in ("tcp", "dot", "doh"):
            server = await aio.start_server(
                lambda r, w, p=proto: self.stream(p, r, w), IP, 0, limit=LIMIT,
                **({} if proto == "tcp" else {"ssl": tls, "ssl_handshake_timeout": 5}))
            await stack.enter_async_context(server)
            self.ports[proto] = server.sockets[0].getsockname()[1]
        udp, _ = await loop.create_datagram_endpoint(lambda: Datagram(self),
                                                    local_addr=(IP, self.ports["tcp"]))
        stack.callback(udp.close)
        self.ports["udp"] = self.ports["tcp"]
        transport, server = await loop.create_datagram_endpoint(
            lambda: QuicServer(configuration=quic, stream_handler=lambda r, w:
                               aio.create_task(self.stream("doq", r, w))), local_addr=(IP, 0))
        stack.callback(server.close)
        self.ports["doq"] = transport.get_extra_info("sockname")[1]


async def exchange(proto, port, wire, pem):
    """Use only numeric loopback endpoints. Trust this run's certificate exclusively."""
    loop = aio.get_running_loop()
    if proto == "udp":
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind((IP, 0))
            sock.setblocking(False)
            await loop.sock_connect(sock, (IP, port))
            await loop.sock_sendall(sock, wire)
            return await loop.sock_recv(sock, LIMIT)
    if proto == "doq":
        config = QuicConfiguration(is_client=True, alpn_protocols=["doq"], server_name=IP,
                                   cafile=str(pem), verify_mode=ssl.CERT_REQUIRED)
        transport, client = await loop.create_datagram_endpoint(
            lambda: QuicConnectionProtocol(QuicConnection(configuration=config)),
            local_addr=(IP, 0))
        try:
            client.connect((IP, port))
            await client.wait_connected()
            reader, writer = await client.create_stream()
            writer.write(sized(wire))
            writer.write_eof()
            data = await read_sized(reader)
            if await reader.read(1):
                raise ValueError("trailing bytes")
            return data
        finally:
            client.close()
            transport.close()
    tls = None if proto == "tcp" else ssl.create_default_context(cafile=pem)
    reader, writer = await aio.open_connection(IP, port, ssl=tls, local_addr=(IP, 0))
    try:
        if proto.startswith("doh"):
            if proto == "doh-get":
                line = b"GET /dns-query?dns=" + base64.urlsafe_b64encode(wire).rstrip(b"=")
                wire = b""
            else:
                line = b"POST /dns-query"
            writer.write(line + b" HTTP/1.1\r\nHost: 127.0.0.1:%d\r\n"
                         b"Content-Type: application/dns-message\r\nContent-Length: %d\r\n\r\n"
                         % (port, len(wire)) + wire)
            status, fields, data = await read_http(reader)
            if status != "HTTP/1.1 200 OK" or fields.get("content-type") != "application/dns-message":
                raise ValueError("bad DoH response")
            return data
        writer.write(sized(wire))
        return await read_sized(reader)
    finally:
        writer.close()
        await writer.wait_closed()


async def probe(proto, port, pem, host, kind="A", ecs=None):
    query = dns.message.make_query(host, kind, options=[ecs] if ecs else None)
    if proto == "doq":
        query.id = 0
    async with aio.timeout(4):
        data = await exchange(proto, port, query.to_wire(), pem)
    reply = dns.message.from_wire(data)
    if not query.is_response(reply):
        raise ValueError("query and response do not match")
    return reply


def expect(reply, addr):
    if reply.rcode() or len(reply.answer) != 1 or [r.address for r in reply.answer[0]] != [addr]:
        raise ValueError(f"Expected {addr}, received {reply}")


async def verify(group, pem):
    for proto in (*PROTOCOLS, "doh-get"):
        transport = proto.split("-")[0]
        port = group.ports[transport]
        host = "mimo.test."
        for kind, subnet in [("A", "192.0.2.0/24"), ("AAAA", "2001:db8:1234::/48")]:
            ip, length = subnet.split("/")
            ecs = dns.edns.ECSOption(ip, int(length))
            expect(await probe(proto, port, pem, host, kind, ecs), group.rr[kind])
            if group.log[-1] != (transport, host, kind, [subnet]):
                raise ValueError("ECS mismatch")
        expect(await probe(proto, port, pem, host), group.rr["A"])
        if group.log[-1] != (transport, host, "A", []):
            raise ValueError("unexpected ECS")
        if (await probe(proto, port, pem, "outside.invalid.")).rcode() != dns.rcode.REFUSED:
            raise ValueError("out-of-zone query accepted")
    print(f"PASS {group.label}: UDP TCP DoT DoH-POST DoH-GET DoQ x A/ECS4 AAAA/ECS6 no-ECS REFUSED")


async def xray_test(groups, exe):
    """Send wire queries through an isolated Xray DNS outbound into its built-in resolver."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
        sock.bind((IP, 0))
        port = sock.getsockname()[1]
    first, second = groups
    allowed = [dict(action="allow", network=p, ip=[IP + "/32"], port=g.ports[p])
               for p, g in zip(("udp", "tcp"), groups)]
    cfg = {
        "log": {"loglevel": "warning"},
        "inbounds": [{"tag": "query", "listen": IP, "port": port, "protocol": "dokodemo-door",
                      "settings": {"address": IP, "port": 53, "network": "udp"}}],
        "outbounds": [{"tag": "deny", "protocol": "blackhole"},
                      {"tag": "resolve", "protocol": "dns", "settings": {"nonIPQuery": "drop"}},
                      {"tag": "lab", "protocol": "freedom",
                       "settings": {"firewall": allowed + [{"action": "block"}]}}],
        "routing": {"rules": [
            {"type": "field", "inboundTag": ["query"], "outboundTag": "resolve"},
            *[{"type": "field", "network": r["network"], "ip": r["ip"],
               "port": r["port"], "outboundTag": "lab"} for r in allowed]]},
        "dns": {"disableCache": True, "disableFallback": True, "queryStrategy": "UseIPv4",
                "servers": [{"address": IP, "port": first.ports["udp"], "domains": ["domain:a.test"],
                             "clientIp": "192.0.2.0"},
                            {"address": f"tcp://{IP}:{second.ports['tcp']}", "domains": ["domain:b.test"]}]}
    }
    env = {k: v for k, v in os.environ.items()
           if k.upper().replace(".", "_") != "XRAY_LOCATION_CONFDIR"}
    process = await aio.create_subprocess_exec(
        str(exe.resolve(strict=True)), "run", "-format=json", "-config=stdin:", env=env,
        stdin=aio.subprocess.PIPE, stdout=aio.subprocess.PIPE, stderr=aio.subprocess.STDOUT)
    try:
        process.stdin.write(json.dumps(cfg).encode())
        await process.stdin.drain()
        process.stdin.close()
        async with aio.timeout(5):
            while line := await process.stdout.readline():
                if b"Xray " in line and b" started" in line:
                    break
            else:
                raise RuntimeError("Xray did not start. Check compatibility with the lab configuration.")
        for proto, group, ecs in [("udp", first, ["192.0.2.0/24"]), ("tcp", second, [])]:
            host = f"route.{group.label}.test."
            for g in groups:
                g.log.clear()
            expect(await probe("udp", port, None, host), group.rr["A"])
            if list(group.log) != [(proto, host, "A", ecs)] or any(
                    g.log for g in groups if g is not group):
                raise ValueError(f"Unexpected upstream selection or ECS on {host}")
            print(f"PASS Xray {host} -> {group.label}/{proto} ECS={ecs}")
    finally:
        with suppress(ProcessLookupError):
            if process.returncode is None:
                process.kill()
        await process.wait()


async def main(args):
    async with AsyncExitStack() as stack:
        folder = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        tls, quic, pem = fixture(folder)
        groups = [Group("a", "192.0.2.11", "2001:db8::11"),
                  Group("b", "198.51.100.22", "2001:db8::22")]
        for group in groups:
            await group.open(stack, tls, quic)
            await verify(group, pem)
        if args.xray:
            await xray_test(groups, args.xray)
        if args.serve:
            for g in groups:
                g.log.clear()
            print(json.dumps({"bind": IP, "cert": str(pem),
                              "groups": {g.label: g.ports for g in groups}}), flush=True)
            await aio.sleep(args.serve)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--xray", type=Path, help="trusted local Xray binary")
    parser.add_argument("--serve", type=int, nargs="?", const=3300, default=0, metavar="SECONDS",
                        help="keep listeners live for 1 to 3300 seconds (default 3300)")
    opts = parser.parse_args()
    if not 0 <= opts.serve <= 3300:
        parser.error("--serve must be 1 to 3300 seconds, or 0 to exit after tests")
    try:
        aio.run(main(opts))
    except KeyboardInterrupt:
        pass
