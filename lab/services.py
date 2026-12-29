"""MimoTrip offline fixtures. No Internet destinations, app data or project binaries."""
import argparse
import base64
import contextlib
import hashlib
import http.client
import http.server
import json
import os
import socket
import socketserver
import tempfile
import threading
import time
from pathlib import Path

LOCAL = "127.0.0.1"
ID = "00000000-0000-4000-a000-000000000001"
URI = f"vless://{ID}@127.0.0.1:19802?encryption=none&type=tcp&security=none#Lab"
SERVER = dict(server=LOCAL,server_port=19802,method="aes-256-gcm",password="fixture-only",remarks="Lab")
BLOB = b"MimoTrip non-executable test fixture\n" * 16384
HASH = hashlib.sha256(BLOB).hexdigest()
GENERATED = {
    "/sub/base64": base64.b64encode(URI.encode()),
    "/sub/clash": ("proxies:\n  - name: Lab\n    type: vless\n    server: 127.0.0.1\n    port: 19802\n    uuid: "+ID+"\n").encode(),
    "/sub/sip008": json.dumps(dict(version=1,servers=[SERVER])).encode(),
    "/sub/singbox": json.dumps(dict(outbounds=[dict(type="vless",tag="Lab",server=LOCAL,server_port=19802,uuid=ID)])).encode(),
    "/sub/xray": json.dumps(dict(outbounds=[dict(protocol="vless",settings=dict(address=LOCAL,port=19802,id=ID,encryption="none"))])).encode(),
    "/sub/oversize": ((URI+"\n")*5001).encode(),
    "/sub/garbage":b"\xff\x80",
    "/sub/invalid":b"vmess://not-a-node",
    "/sub/empty":b"",
}

class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*_): pass
    def reply(self,status,data=b"",headers=None,extra=0):
        self.send_response(status)
        for key,value in (headers or {}).items(): self.send_header(key,str(value))
        self.send_header("Content-Length",str(len(data)+extra))
        self.end_headers()
        try: self.wfile.write(data)
        except (BrokenPipeError,ConnectionResetError,ConnectionAbortedError): pass

    def do_GET(self):
        p = self.path
        if p in GENERATED:
            return self.reply(200, GENERATED[p], {
                "Subscription-Userinfo":"upload=1048576; download=2097152; total=10485760; expire=2051222400",
                "Profile-Update-Interval":"12"})
        if p in ("/301","/302","/404","/500"):
            return self.reply(int(p[1:]),headers={"Location":"/sub/base64"})
        if p == "/timeout":
            time.sleep(2)
            return self.reply(204)
        if p == "/truncated":
            return self.reply(200,b"fragment",extra=8192)
        if p == "/204": return self.reply(204)
        if p == "/echo": return self.reply(200,json.dumps({"peer":self.client_address[0]}).encode())
        if p == "/slow":
            time.sleep(0.1)
            return self.reply(200,b"delayed")
        if p in ("/update/latest","/update/mandatory","/update/current"):
            body = {"tag_name":"v0.1.0" if p.endswith("current") else "v0.2.0",
                    "mandatory":p.endswith("mandatory"),"assets":[
                        {"name":name,"browser_download_url":"/assets/"+name,"digest":"sha256:"+HASH,"size":len(BLOB)}
                        for name in ("geoip.dat","geosite.dat","core.fixture")]}
            return self.reply(200,json.dumps(body).encode(),{"Content-Type":"application/json"})
        if p in ("/assets/geoip.dat","/assets/geosite.dat","/assets/core.fixture","/cut","/bad"):
            h = self.headers.get("Range")
            if h:
                if not h.startswith("bytes=") or not h.endswith("-") or not h[6:-1].isdigit() or len(h)>15:
                    return self.reply(416)
                start=int(h[6:-1])
                if start >= len(BLOB): return self.reply(416)
                return self.reply(206,BLOB[start:],{"Content-Range":f"bytes {start}-{len(BLOB)-1}/{len(BLOB)}"})
            if p == "/cut":
                return self.reply(200,BLOB[:4096],extra=len(BLOB)-4096)
            if p == "/bad": return self.reply(200,BLOB[:-1]+b"X")
            return self.reply(200,BLOB,{"Accept-Ranges":"bytes"})
        self.reply(404)

class TCP(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(3)
        try:
            while data := self.request.recv(65536):
                self.request.sendall(data)
        except (TimeoutError,ConnectionError): pass

class UDP(socketserver.BaseRequestHandler):
    def handle(self):
        data, sock = self.request
        sock.sendto(data,self.client_address)

@contextlib.contextmanager
def serve():
    with contextlib.ExitStack() as context:
        ports = {}
        for label,kind,handler in [("http",http.server.ThreadingHTTPServer,Handler),("tcp",socketserver.ThreadingTCPServer,TCP),("udp",socketserver.UDPServer,UDP)]:
            server=context.enter_context(kind((LOCAL,0),handler))
            server.daemon_threads = True
            thread=threading.Thread(target=server.serve_forever,kwargs={"poll_interval":0.05},daemon=True)
            thread.start()
            context.callback(server.shutdown)
            ports[label]=server.server_address[1]
        yield ports

def verified_install(path,body):
    # Digest is independently pinned, never trusted from the download response.
    if hashlib.sha256(body).hexdigest() != HASH: raise ValueError("digest")
    tmp=path.with_suffix(".staged")
    tmp.write_bytes(body)
    try: os.replace(tmp,path)
    finally: tmp.unlink(missing_ok=True)

def selftest(ports):
    def get(path,headers=None,timeout=3):
        c=http.client.HTTPConnection(LOCAL,ports["http"],timeout=timeout)
        try:
            c.request("GET",path,headers=headers or {})
            r=c.getresponse()
            return r.status,r.headers,r.read()
        finally: c.close()
    assert get("/204")[0] == 204
    assert json.loads(get("/echo")[2])["peer"] == LOCAL
    for p in GENERATED: assert get(p)[2] == GENERATED[p]
    for status in (301,302,404,500): assert get("/"+str(status))[0]==status
    try: get("/timeout",timeout=0.15)
    except TimeoutError: pass
    else: raise AssertionError("deadline")
    start=time.monotonic()
    assert get("/slow")[2]==b"delayed" and time.monotonic()-start>=0.09
    try: get("/truncated")
    except http.client.IncompleteRead: pass
    else: raise AssertionError("bad length")
    payload=os.urandom(1024)
    with socket.create_connection((LOCAL,ports["tcp"]),timeout=2) as s:
        s.sendall(payload)
        with s.makefile("rb") as f: assert f.read(len(payload))==payload
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as s:
        s.settimeout(2);s.connect((LOCAL,ports["udp"]));s.send(payload)
        assert s.recv(1400)==payload
    print("PASS HTTP 204/peer + TCP/UDP echo, subscription fixtures, 301/302/404/500/timeout/slow/truncation")
    for scenario in ("latest","mandatory","current"):
        release=json.loads(get("/update/"+scenario)[2])
        assert release["mandatory"]==(scenario=="mandatory")
        assert (release["tag_name"]=="v0.1.0")==(scenario=="current")
        for asset in release["assets"]:
            body=get(asset["browser_download_url"])[2]
            assert hashlib.sha256(body).hexdigest()==HASH
    with tempfile.TemporaryDirectory(prefix="mimotrip-fixture-") as directory:
        original=Path(directory)/"test.dat"
        original.write_bytes(b"old")
        try: get("/cut")
        except http.client.IncompleteRead as e: partial=e.partial
        else: raise AssertionError("expected interrupted download")
        offset=len(partial)
        status,headers,tail=get("/cut",{"Range":f"bytes={offset}-"})
        assert status==206 and headers['Content-Range']==f"bytes {offset}-{len(BLOB)-1}/{len(BLOB)}"
        assert get("/cut",{"Range":"bytes=9999999-"})[0]==416
        try: verified_install(original,get("/bad")[2])
        except ValueError: pass
        else: raise AssertionError("should reject corrupt file")
        assert original.read_bytes()==b"old"
        with original.open("rb") as locked:
            if os.name=="nt":
                try: verified_install(original,BLOB)
                except PermissionError: pass
                else: raise AssertionError("expected Windows sharing violation")
                assert locked.read()==b"old"
                print("PASS Windows open-file replacement rejected, original retained")
            else:
                verified_install(original,BLOB)
                assert locked.read()==b"old"
        verified_install(original,partial+tail)
        assert original.read_bytes()==BLOB
    print("PASS fixture metadata, interrupted transfer/resume 206, 416, corrupt SHA-256 rejected, atomic data replacement")

if __name__=="__main__":
    args=argparse.ArgumentParser()
    args.add_argument("--serve",action="store_true")
    args.add_argument("--cargo",action="store_true")
    opt=args.parse_args()
    with serve() as endpoints:
        print(json.dumps(endpoints),flush=True)
        if opt.serve:
            try: threading.Event().wait()
            except KeyboardInterrupt: pass
        else:
            selftest(endpoints)
            if opt.cargo:
                import subprocess
                subprocess.run(["cargo","test","--locked","--release","--lib","lab_subscription","--","--ignored","--nocapture"],
                    env={**os.environ,"MIMO_LAB_PORT":str(endpoints["http"])},check=True,cwd=Path(__file__).resolve().parents[1])
