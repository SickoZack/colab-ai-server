"""drive.py <port>: a pretend Google Drive that keeps files in memory, for the tests with two devices (devices.sh)."""
import json
import re
import sys
import threading
import time
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

files, lock, calls = {}, threading.Lock(), {"n": 0}


def now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


class Drive(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, body, code=200):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def go(self):
        time.sleep(0.12)  # the way to Google and back
        u = urlparse(self.path)
        q = {k: v[0] for k, v in parse_qs(u.query).items()}
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        fid = u.path.rsplit("/", 1)[1]
        with lock:
            calls["n"] += 1
            if u.path == "/state":  # for the tests
                return self.reply({"calls": calls["n"], "names": [f["name"] for f in files.values()]})
            if self.headers.get("Authorization") != "Bearer test":
                return self.reply({"error": "who are you"}, 401)
            if self.command == "GET" and fid == "files":
                same, starts = re.findall(r"name\s*=\s*'([^']*)'", q["q"]), re.findall(r"name contains '([^']*)'", q["q"])
                found = [f for f in files.values() if f["name"] in same or any(f["name"].startswith(s) for s in starts)]
                found.sort(key=lambda f: f["modifiedTime"], reverse=True)
                return self.reply({"files": [{k: f[k] for k in ("id", "name", "modifiedTime")} for f in found]})
            if self.command == "POST":
                parts = body.split(b"\r\n\r\n", 2)  # a name and its content, or a folder (only a name)
                meta = json.loads(parts[1].split(b"\r\n--")[0] if len(parts) == 3 else body)
                f = {"id": uuid.uuid4().hex, "name": meta["name"], "modifiedTime": now(), "data": parts[2].rsplit(b"\r\n--", 1)[0] if len(parts) == 3 else b"{}"}
                files[f["id"]] = f
                return self.reply({"id": f["id"]})
            f = files.get(fid)
            if not f:
                return self.reply({"error": "not found"}, 404)
            if self.command == "PATCH":
                f["data"], f["modifiedTime"] = body, now()
                return self.reply({"id": fid})
            if self.command == "DELETE":
                del files[fid]
                return self.reply(b"", 204)
            return self.reply(f["data"])

    do_GET = do_POST = do_PATCH = do_DELETE = go


ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Drive).serve_forever()
