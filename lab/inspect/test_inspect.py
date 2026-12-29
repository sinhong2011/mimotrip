"""Two independent temporary trust domains. All connected sockets use 127.0.0.1."""
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import queue
import runpy
import socket
import ssl
import subprocess
import sys
import tempfile
import threading
import unittest

TOOL = Path(__file__).resolve().parents[2] / "tools/mimo-inspect.py"
api = runpy.run_path(str(TOOL))
LOCAL = "127.0.0.1"
COMMAND = ([os.environ["MIMO_INSPECT_EXE"]] if os.environ.get("MIMO_INSPECT_EXE")
           else [sys.executable, "-I", "-B", "-u", str(TOOL)])


class Origin(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.hits.append(self.path)
        body = b"before SAMPLE_BODY" if self.path != "/big" else b"x" * (api["MAX_BODY"] + 1)
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=UTF-8")
        self.send_header("Set-Cookie", "key=SAMPLE_COOKIE")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        with contextlib.suppress(OSError):
            self.wfile.write(body)


class Inspect(unittest.TestCase):
    def setUp(self):
        stage = tempfile.TemporaryDirectory()
        self.addCleanup(stage.cleanup)
        self.folder = Path(stage.name)
        context, self.ca = api["identity"](LOCAL, self.folder)
        self.origin = http.server.HTTPServer((LOCAL, 0), Origin)
        self.origin.hits = []
        self.origin.socket = context.wrap_socket(self.origin.socket, server_side=True)
        self.addCleanup(self.origin.server_close)
        threading.Thread(target=self.origin.serve_forever, daemon=True).start()
        self.addCleanup(self.origin.shutdown)
        self.dest = self.origin.server_port
        with socket.socket() as port:
            port.bind((LOCAL, 0))
            self.port = port.getsockname()[1]

    def event(self, kind):
        line = self.messages.get(timeout=15 if kind == "ready" else 6)
        self.assertTrue(line, "no event")
        self.assertNotIn(b"SAMPLE_", line)
        value = json.loads(line)
        self.assertEqual(value["event"], kind)
        return value

    @contextlib.contextmanager
    def proxy(self, *args, trust=True):
        cmd = [*COMMAND, "--opt-in",
               "--listen-port", str(self.port), "--target-port", str(self.dest), *args]
        if trust:
            cmd += ["--upstream-ca", str(self.ca)]
        self.messages = queue.Queue()
        with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE,
                              creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0)) as child:
            self.child = child
            def read():
                for line in child.stdout:
                    self.messages.put(line)
                self.messages.put(b"")
            worker = threading.Thread(target=read, daemon=True)
            worker.start()
            try:
                ready = self.event("ready")
                self.assertEqual(ready["port"], self.port)
                self.signer = Path(ready["ca"])
                self.assertNotEqual(self.ca.read_bytes(), self.signer.read_bytes())
                self.assertEqual(list(self.signer.parent.iterdir()), [self.signer])
                yield
            finally:
                child.stdin.close()
                try:
                    child.wait(timeout=6)
                except subprocess.TimeoutExpired:
                    child.kill()
                    raise
                worker.join(timeout=2)
                self.assertEqual(child.stderr.read(), b"")
                self.assertEqual(child.returncode, 0)
            self.assertFalse(self.signer.exists())

    def request(self, path, headers=None, trust=True):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        if trust:
            ctx.load_verify_locations(str(self.signer))
        c = http.client.HTTPSConnection(LOCAL, self.port, context=ctx, timeout=5)
        self.addCleanup(c.close)
        c.set_tunnel(LOCAL, self.dest)
        c.request("GET", path, headers=headers or {})
        return c

    def test_rewrite_real_tls_and_har_privacy(self):
        report = self.folder / "record.har"
        with self.proxy("--path", "/old", "--rewrite-path", "/new", "--replace-from", "before",
                        "--replace-to", "after", "--output", str(report)):
            with self.request("/old?dummy=SAMPLE_QUERY").getresponse() as response:
                self.assertEqual(response.status, 200)
                self.assertIsNone(response.getheader("Set-Cookie"))
                self.assertEqual(response.read(), b"after SAMPLE_BODY")
            self.assertEqual(self.origin.hits, ["/new?dummy=SAMPLE_QUERY"])
            row = self.event("flow")
            self.assertEqual((row["path"], row["rewritten"], row["responseType"]), ("/old", True, "text/plain"))
            self.assertEqual(row["bytes"], 17)
            with self.request("/old/SAMPLE_PRIVATE").getresponse() as response:
                self.assertEqual(response.read(), b"before SAMPLE_BODY")
            self.assertEqual(self.event("flow")["path"], "[redacted]")
        self.assertNotIn(b"SAMPLE_", report.read_bytes())
        self.assertEqual(len(json.loads(report.read_bytes())["log"]["entries"]), 2)

    def test_pause_abort_resume_and_map_local(self):
        mock = self.folder / "reply.txt"
        mock.write_bytes(b"SAMPLE_FIXTURE")
        with self.proxy("--path", "/mock", "--mock-file", str(mock), "--breakpoint"):
            for number, command, status in [(1, "abort", 403), (2, "resume", 200)]:
                c = self.request("/mock")
                self.assertEqual(self.event("break")["id"], number)
                self.child.stdin.write(f"{command} {number}\n".encode())
                self.child.stdin.flush()
                with c.getresponse() as response:
                    self.assertEqual(response.status, status)
                    self.assertEqual(response.read(), b"SAMPLE_FIXTURE" if status == 200 else b"")
                self.assertEqual(self.event("flow")["status"], status)
            self.assertEqual(self.origin.hits, [])

    def test_fixed_limit_and_json_summary(self):
        report = self.folder / "summary.json"
        with self.proxy("--limit", "1", "--output", str(report)):
            with self.request("/SAMPLE_PATH?x=SAMPLE_QUERY").getresponse() as response:
                self.assertEqual(response.status, 200)
                response.read()
            self.assertEqual(self.event("flow")["path"], "[redacted]")
            self.assertEqual(self.child.wait(timeout=6), 0)
        self.assertNotIn(b"SAMPLE_", report.read_bytes())
        self.assertEqual(len(json.loads(report.read_bytes())), 1)

    def test_reject_other_hosts_credentials_large_body_and_untrusted_certs(self):
        with self.proxy():
            with socket.create_connection((LOCAL, self.port), timeout=3) as client:
                client.sendall(b"CONNECT example.invalid:443 HTTP/1.1\r\nHost: example.invalid:443\r\n\r\n")
                self.assertIn(b" 403 ", client.recv(512))
            with self.assertRaises(ssl.SSLCertVerificationError):
                self.request("/", trust=False)
            for headers in ({"Host": "example.invalid"}, {"Authorization": "Bearer SAMPLE_AUTH"},
                            {"Cookie": "secret=SAMPLE_COOKIE"}):
                with self.request("/", headers=headers).getresponse() as response:
                    self.assertEqual(response.status, 403)
            self.assertEqual(self.origin.hits, [])
            with self.request("/big").getresponse() as response:
                self.assertEqual(response.status, 502)
            self.assertEqual(self.event("flow")["status"], 502)
        with self.proxy(trust=False):
            with self.request("/").getresponse() as response:
                self.assertEqual(response.status, 502)
            self.assertEqual(self.event("flow")["status"], 502)
        self.assertEqual(self.origin.hits, ["/big"])

    def test_opt_in_and_exact_path_required(self):
        for args in [[], ["--opt-in", "--rewrite-path", "/sample"],
                     ["--opt-in", "--host", "*.invalid"], ["--opt-in", "--path", "/x/../y"],
                     ["--opt-in", "--host", "127.0.0.1@SAMPLE_HOST"]]:
            result = subprocess.run([*COMMAND, "--listen-port",
                                     str(self.port), *args], input=b"", capture_output=True, timeout=15)
            self.assertEqual(result.returncode, 2)
            self.assertNotIn(b"SAMPLE_", result.stdout)
            self.assertEqual(result.stderr, b"")


if __name__ == "__main__":
    unittest.main(verbosity=2)
