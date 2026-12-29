"""Opt-in HTTPS development proxy for one explicitly owned test origin."""
import argparse
from datetime import datetime, timedelta, timezone
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import socket
import ssl
import sys
import tempfile
import threading
from time import monotonic

try:
    import h11
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID
except ImportError:
    print('{"event":"error","code":"dependencies"}', flush=True)
    raise SystemExit(2)

LOCAL = "127.0.0.1"
MAX_BODY = 512 * 1024
MAX_HEADER = 16 * 1024
MEDIA = {"text/plain", "text/html", "text/css", "text/javascript", "application/json",
         "application/xml", "application/javascript", "application/octet-stream",
         "image/png", "image/jpeg", "image/webp", "image/svg+xml"}


def emit(event, **fields):
    print(json.dumps(dict(event=event, **fields), separators=(",", ":")), flush=True)


class Options(argparse.ArgumentParser):
    def error(self, message):
        raise ValueError()


def require(condition):
    if not condition:
        raise ValueError()


def safe_path(value):
    return (re.fullmatch(r"/[A-Za-z0-9_./~-]{0,255}", value)
            and "//" not in value and not {".", ".."}.intersection(value.split("/")))


def options():
    parser = Options(description=__doc__, allow_abbrev=False)
    parser.add_argument("--opt-in", required=True, action="store_true",
                        help="I own this test origin and client and use synthetic traffic only.")
    parser.add_argument("--listen-port", type=int, required=True)
    parser.add_argument("--host", default=LOCAL)
    parser.add_argument("--target-port", default=443, type=int)
    parser.add_argument("--limit", type=int, default=500)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--path")
    parser.add_argument("--rewrite-path")
    parser.add_argument("--replace-from")
    parser.add_argument("--replace-to")
    parser.add_argument("--breakpoint", action="store_true")
    parser.add_argument("--mock-file", type=Path)
    parser.add_argument("--upstream-ca", type=Path, help="Public test CA for loopback only")
    cfg = parser.parse_args()
    require(1024 <= cfg.listen_port <= 65535 and 1 <= cfg.target_port <= 65535)
    require(1 <= cfg.limit <= 2000)
    cfg.host = cfg.host.lower()
    if cfg.host in (LOCAL, "localhost"):
        require(cfg.target_port != cfg.listen_port)
    else:
        require(not cfg.upstream_ca and 0 < len(cfg.host) <= 253)
        labels = cfg.host.split(".")
        require(len(labels) >= 2 and labels[-1].isalpha() and all(
            re.fullmatch(r"[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?", label) for label in labels))
    cfg.authority = f"{cfg.host}:{cfg.target_port}"
    if cfg.path is not None:
        require(safe_path(cfg.path))
    if cfg.rewrite_path is not None:
        require(cfg.path and safe_path(cfg.rewrite_path))
    if cfg.replace_from is not None or cfg.replace_to is not None:
        require(cfg.path and cfg.replace_from and cfg.replace_to is not None)
        for word in [cfg.replace_from, cfg.replace_to]:
            require(len(word.encode()) <= 256 and all(c.isprintable() for c in word))
    require(not cfg.breakpoint or cfg.path)
    cfg.mock = None
    if cfg.mock_file:
        require(cfg.path and not cfg.rewrite_path and not cfg.replace_from)
        require(cfg.mock_file.is_file() and not cfg.mock_file.is_symlink())
        with cfg.mock_file.open("rb") as fixture:
            cfg.mock = fixture.read(MAX_BODY + 1)
        require(len(cfg.mock) <= MAX_BODY and b"\0" not in cfg.mock)
        cfg.mock.decode("utf-8")
    if cfg.output:
        require(cfg.output.suffix.lower() in (".json", ".har"))
    return cfg


def identity(host, folder):
    """Create exactly one server identity. The CA signing key never leaves memory."""
    now = datetime.now(timezone.utc)
    root_key = ec.generate_private_key(ec.SECP256R1())
    leaf_key = ec.generate_private_key(ec.SECP256R1())
    root = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "MimoTrip temporary development CA")])
    leaf = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "MimoTrip test origin")])
    ip = host == LOCAL
    san = x509.IPAddress(ipaddress.ip_address(host)) if ip else x509.DNSName(host)
    allowed = x509.IPAddress(ipaddress.ip_network(host + "/32")) if ip else san

    def build(name, key, ca):
        return (x509.CertificateBuilder().subject_name(name).issuer_name(root)
                .public_key(key.public_key()).serial_number(x509.random_serial_number())
                .not_valid_before(now - timedelta(minutes=1)).not_valid_after(now + timedelta(hours=2))
                .add_extension(x509.SubjectKeyIdentifier.from_public_key(key.public_key()), False)
                .add_extension(x509.AuthorityKeyIdentifier.from_issuer_public_key(root_key.public_key()), False)
                .add_extension(x509.BasicConstraints(ca, 0 if ca else None), True)
                .add_extension(x509.KeyUsage(not ca, False, False, False, False, ca, ca, False, False), True))

    issuer = (build(root, root_key, True).add_extension(x509.NameConstraints([allowed], None), True)
              .sign(root_key, hashes.SHA256()))
    cert = (build(leaf, leaf_key, False).add_extension(x509.SubjectAlternativeName([san]), False)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), False)
            .sign(root_key, hashes.SHA256()))
    pem = serialization.Encoding.PEM
    ca = folder / "ca.pem"
    ca.write_bytes(issuer.public_bytes(pem))
    chain = folder / "identity.pem"
    password = secrets.token_hex(32).encode()
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.set_alpn_protocols(["http/1.1"])
    ctx.sni_callback = lambda _, name, __: (
        None if (name == host or (ip and name is None)) else ssl.ALERT_DESCRIPTION_UNRECOGNIZED_NAME)
    try:
        chain.write_bytes(cert.public_bytes(pem) + leaf_key.private_bytes(
            pem, serialization.PrivateFormat.PKCS8, serialization.BestAvailableEncryption(password)))
        ctx.load_cert_chain(chain, password=password)
    finally:
        chain.unlink(missing_ok=True)
    return ctx, ca


def verified_context(cfg):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    if cfg.upstream_ca:
        ctx.load_verify_locations(cafile=str(cfg.upstream_ca))
    else:
        ctx.load_default_certs()
    ctx.set_alpn_protocols(["http/1.1"])
    return ctx


def media(headers):
    kind = headers.get(b"content-type", b"").split(b";", 1)[0].strip().lower().decode("ascii")
    return kind if kind in MEDIA else ("other" if kind else "")


def event(sock, conn, deadline):
    while True:
        value = conn.next_event()
        if value is not h11.NEED_DATA:
            return value
        left = deadline - monotonic()
        if left <= 0:
            raise TimeoutError()
        sock.settimeout(min(4, left))
        conn.receive_data(sock.recv(8192))


def request(sock, cfg, outer):
    conn = h11.Connection(h11.SERVER, max_incomplete_event_size=MAX_HEADER)
    deadline = monotonic() + 4
    req = event(sock, conn, deadline)
    require(isinstance(req, h11.Request))
    headers = dict(req.headers)
    authority = cfg.authority.encode("ascii")
    host = headers.get(b"host", b"").lower()
    require(host == authority or (cfg.target_port == 443 and host == cfg.host.encode())
            or (outer and req.http_version == b"1.0" and b"host" not in headers))
    require(not any(h in headers for h in (b"authorization", b"proxy-authorization", b"cookie",
                                           b"x-api-key", b"x-auth-token", b"upgrade", b"expect",
                                           b"transfer-encoding")))
    require(headers.get(b"content-length", b"0") == b"0")
    require(isinstance(conn.next_event(), h11.EndOfMessage) and not conn.trailing_data[0])
    if outer:
        require(req.method == b"CONNECT" and req.target.lower() == authority)
        return
    require(req.method in (b"GET", b"HEAD") and len(req.target) <= 4096)
    path, separator, query = req.target.partition(b"?")
    require(safe_path(path.decode("ascii")) and b"#" not in query)
    return req.method.decode("ascii"), path.decode("ascii"), separator + query, media(headers)


def elapsed(start):
    return round((monotonic() - start) * 1000)


def fetch(cfg, ctx, method, target, row):
    """Use a fresh direct TLS connection. No proxy discovery, redirects or forwarded credentials."""
    start = monotonic()
    upstream = LOCAL if cfg.host == "localhost" else cfg.host
    with socket.create_connection((upstream, cfg.target_port), timeout=4) as sock:
        row["connectMs"] = elapsed(start)
        start = monotonic()
        with ctx.wrap_socket(sock, server_hostname=cfg.host) as tls:
            row["tlsMs"] = elapsed(start)
            start = monotonic()
            conn = h11.Connection(h11.CLIENT, max_incomplete_event_size=MAX_HEADER)
            headers = [(b"host", cfg.authority.encode()), (b"accept-encoding", b"identity"),
                       (b"connection", b"close")]
            tls.sendall(conn.send(h11.Request(method=method, target=target, headers=headers))
                        + conn.send(h11.EndOfMessage()))
            reply = event(tls, conn, start + 6)
            require(isinstance(reply, h11.Response) and 200 <= reply.status_code <= 599)
            fields = dict(reply.headers)
            require(fields.get(b"content-encoding", b"identity").lower() == b"identity")
            body = bytearray()
            while True:
                part = event(tls, conn, start + 6)
                if isinstance(part, h11.EndOfMessage):
                    break
                require(isinstance(part, h11.Data) and len(body) + len(part.data) <= MAX_BODY)
                body.extend(part.data)
            row["serverMs"] = elapsed(start)
            return reply.status_code, media(fields), bytes(body)


def respond(sock, status, kind="", body=b""):
    # No upstream cookies, credentials, redirects or active response headers.
    mime = kind if kind in MEDIA else "application/octet-stream"
    head = (f"HTTP/1.1 {status} Test\r\nContent-Type: {mime}\r\nContent-Length: {len(body)}\r\n"
            "Connection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n"
            "Content-Security-Policy: default-src 'none'; sandbox\r\n\r\n")
    sock.settimeout(3)
    sock.sendall(head.encode() + body)


class Commands:
    def __init__(self):
        self.stop = threading.Event()
        self.decision = threading.Event()
        self.pending = None
        self.resume = False

    def listen(self):
        buf = bytearray()
        try:
            while data := os.read(0, 128):
                buf.extend(data)
                while b"\n" in buf:
                    line, _, buf = buf.partition(b"\n")
                    line = line.rstrip(b"\r")
                    if line == b"stop":
                        return
                    if self.pending and not self.decision.is_set():
                        suffix = f" {self.pending}".encode()
                        if line in (b"resume" + suffix, b"abort" + suffix):
                            self.resume = line.startswith(b"resume")
                            self.decision.set()
                if len(buf) > 64:
                    return
        except OSError:
            pass
        finally:
            self.stop.set()
            self.decision.set()

    def pause(self, row):
        self.resume = False
        self.decision.clear()
        self.pending = row["id"]
        emit("break", **{key: row[key] for key in ("id", "host", "method", "path")})
        approved = not self.stop.is_set() and self.decision.wait(20) and self.resume
        self.pending = None
        return approved and not self.stop.is_set()


def capture(sock, cfg, ctx, control, number):
    start = monotonic()
    try:
        method, path, query, kind = request(sock, cfg, False)
    except (ValueError, h11.ProtocolError):
        respond(sock, 403)
        return None
    match = path == cfg.path
    row = dict(id=number, host=cfg.host, method=method, path=path if match else "[redacted]",
               requestType=kind, responseType="", status=502, ms=0, bytes=0, rewritten=False,
               connectMs=0, tlsMs=0, serverMs=0)
    try:
        if control.stop.is_set() or (match and cfg.breakpoint and not control.pause(row)):
            status, kind, body = 403, "", b""
        elif match and cfg.mock is not None:
            status, kind, body = 200, "text/plain", cfg.mock if method == "GET" else b""
            row["rewritten"] = True
        else:
            new_path = cfg.rewrite_path if match and cfg.rewrite_path else path
            row["rewritten"] = new_path != path
            status, kind, body = fetch(cfg, ctx, method, new_path.encode() + query, row)
            if match and cfg.replace_from and kind == "text/plain" and status == 200:
                changed = body.decode("utf-8").replace(cfg.replace_from, cfg.replace_to, 1).encode()
                require(len(changed) <= MAX_BODY)
                row["rewritten"] |= changed != body
                body = changed
    except (OSError, ValueError, h11.ProtocolError):
        status, kind, body = 502, "", b""
    respond(sock, status, kind, body)
    row.update(status=status, responseType=kind, ms=elapsed(start), bytes=len(body))
    return row


def export(out, cfg, rows):
    if cfg.output.suffix.lower() == ".har":
        common = {"httpVersion": "HTTP/1.1", "cookies": [], "headers": [], "headersSize": -1}
        entries = []
        for stamp, r in rows:
            entries.append({
                "startedDateTime": stamp, "time": r["ms"], "cache": {},
                "request": {**common, "method": r["method"], "url": f"https://{cfg.authority}/",
                            "queryString": [], "bodySize": 0},
                "response": {**common, "status": r["status"], "statusText": "",
                             "bodySize": r["bytes"], "redirectURL": "",
                             "content": {"size": r["bytes"], "mimeType": r["responseType"]}},
                "timings": {"send": 0, "wait": r["ms"], "receive": 0},
            })
        report = {"log": {"version": "1.2", "creator": {"name": "MimoTrip", "version": "1"},
                          "entries": entries}}
    else:
        report = [row for _, row in rows]
    json.dump(report, out, separators=(",", ":"))
    out.flush()


def run(cfg):
    control = Commands()
    rows = []
    with tempfile.TemporaryDirectory(prefix="mimo-lab-") as folder, socket.socket() as listener:
        server, ca = identity(cfg.host, Path(folder))
        upstream = verified_context(cfg)
        if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        elif os.name == "posix":
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind((LOCAL, cfg.listen_port))
        listener.listen(8)
        listener.settimeout(0.2)
        out = cfg.output.open("x", encoding="utf-8") if cfg.output else None
        try:
            threading.Thread(target=control.listen, daemon=True).start()
            emit("ready", port=cfg.listen_port, ca=str(ca))
            while not control.stop.is_set() and len(rows) < cfg.limit:
                try:
                    client, _ = listener.accept()
                except TimeoutError:
                    continue
                try:
                    with client:
                        try:
                            request(client, cfg, True)
                        except (ValueError, h11.ProtocolError):
                            respond(client, 403)
                            continue
                        client.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                        with server.wrap_socket(client, server_side=True) as tls:
                            stamp = datetime.now(timezone.utc).isoformat()
                            row = capture(tls, cfg, upstream, control, len(rows) + 1)
                            if row:
                                rows.append((stamp, row))
                                emit("flow", **row)
                except (OSError, ValueError, h11.ProtocolError):
                    continue
        finally:
            if out:
                with out:
                    export(out, cfg, rows)


if __name__ == "__main__":
    try:
        run(options())
    except KeyboardInterrupt:
        pass
    except Exception:
        emit("error", code="setup")
        raise SystemExit(2)
