"""drive.py <port> [old]: a pretend Google Drive that keeps files in memory, for the tests with two devices (devices.sh). With
"old" it begins with the loose files that the versions until 1.1.2 left in its first page. With "meanwhile" (meanwhile.js),
after a chat named "arm <x>" has come, another device sends the chat "late-<x>" right after the next time the file is read."""
import json
import re
import sys
import threading
import time
import uuid
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

files, lock, calls, armed = {}, threading.Lock(), {"n": 0}, {"next": "", "done": set()}
CHATS = "colab-ai-chats.json"
FOLDER = "application/vnd.google-apps.folder"


def now():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def make(meta, data=b"{}"):
    f = {"id": uuid.uuid4().hex, "mimeType": "application/json", "parents": ["ROOT"], "appProperties": {}, **meta, "createdTime": now(), "modifiedTime": now(), "data": data}
    files[f["id"]] = f
    return f


def arm(f):
    if "meanwhile" in sys.argv and f["name"] == CHATS:
        for c in json.loads(f["data"]).get("chats", []):
            x = c.get("title", "").removeprefix("arm ")
            if x != c.get("title", "") and x not in armed["done"]:
                armed["done"].add(x)
                armed["next"] = x


def gone(f):
    return bool(f.get("trashed")) or any(p in files and gone(files[p]) for p in f["parents"])


def cut(q, word):
    """Splits at a word that is neither inside brackets nor inside quotes."""
    out, deep, quoted, start, i = [], 0, False, 0, 0
    while i < len(q):
        c = q[i]
        quoted ^= c == "'"
        if not quoted:
            deep += c in "({"
            deep -= c in ")}"
            if not deep and q.startswith(word, i):
                out.append(q[start:i])
                i += len(word)
                start = i
                continue
        i += 1
    return out + [q[start:]]


def fits(q, f):
    q = q.strip()
    for word, some in ((" or ", any), (" and ", all)):
        l = cut(q, word)
        if len(l) > 1:
            return some(fits(x, f) for x in l)
    if q.startswith("("):
        return fits(q[1:-1], f)
    if q.replace(" ", "") == "trashed=false":
        return not gone(f)
    m = re.fullmatch(r"(name|mimeType)\s*=\s*'([^']*)'", q)
    if m:
        return f[m[1]] == m[2]
    m = re.fullmatch(r"name contains '([^']*)'", q)
    if m:
        return f["name"].startswith(m[1])
    m = re.fullmatch(r"'([^']*)' in parents", q)
    if m:
        return ("ROOT" if m[1] == "root" else m[1]) in f["parents"]
    m = re.fullmatch(r"appProperties has \{ key='([^']*)' and value='([^']*)' \}", q)
    return bool(m) and f["appProperties"].get(m[1]) == m[2]


def where(f):
    p = files.get(f["parents"][0])
    return (where(p) + "/" if p else "") + f["name"]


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
                return self.reply({"calls": calls["n"], "names": [f["name"] for f in files.values()], "tree": sorted(where(f) for f in files.values() if not gone(f)), "ids": {f["name"]: f["id"] for f in files.values()}})
            if self.headers.get("Authorization") != "Bearer test":
                return self.reply({"error": "who are you"}, 401)
            if self.command == "GET" and fid == "files":
                found = [f for f in files.values() if fits(q.get("q", "trashed=false"), f)]
                newest = q.get("orderBy", "modifiedTime desc").startswith("modified")
                found.sort(key=lambda f: f["modifiedTime" if newest else "createdTime"], reverse=newest)
                return self.reply({"files": [{k: v for k, v in f.items() if k != "data"} for f in found]})
            if self.command == "POST":
                parts = body.split(b"\r\n\r\n", 2)  # a name and its content, or a folder (only a name)
                meta = json.loads(parts[1].split(b"\r\n--")[0] if len(parts) == 3 else body)
                if any(p != "ROOT" and p not in files for p in meta.get("parents", [])):
                    return self.reply({"error": "not found"}, 404)
                f = make(meta, parts[2].rsplit(b"\r\n--", 1)[0] if len(parts) == 3 else b"{}")
                arm(f)
                return self.reply({"id": f["id"], "modifiedTime": f["modifiedTime"], "trashed": gone(f)})
            f = files.get(fid)
            if not f:
                return self.reply({"error": "not found"}, 404)
            if self.command == "PATCH" and u.path.startswith("/upload/"):
                f["data"], f["modifiedTime"] = body, now()
                arm(f)
                return self.reply({"id": fid, "modifiedTime": f["modifiedTime"]})
            if self.command == "PATCH":  # its place, its name: what is in it stays, and so does its date
                away = q.get("removeParents", "").split(",")
                f["parents"] = [p for p in f["parents"] if p not in away] + [p for p in q.get("addParents", "").split(",") if p]
                f.update(json.loads(body or b"{}"))
                return self.reply({"id": fid})
            if self.command == "DELETE":
                del files[fid]
                return self.reply(b"", 204)
            self.reply(f["data"])
            if armed["next"] and f["name"] == CHATS:
                x, armed["next"], all_ = armed["next"], "", json.loads(f["data"])
                all_["chats"].append({"id": f"late-{x}", "title": f"late {x}", "updatedAt": int(time.time() * 1000), "messages": [{"id": f"u-{x}", "role": "user", "content": "from another device"}]})
                time.sleep(0.02)
                f["data"], f["modifiedTime"] = json.dumps(all_).encode(), now()

    do_GET = do_POST = do_PATCH = do_DELETE = go


if "old" in sys.argv:
    chat = {"id": "c-old", "title": "Before", "updatedAt": 1766000000000, "messages": [{"id": "u-1", "role": "user", "content": "written with an older version"}]}
    make({"name": "colab-ai-chats.json"}, json.dumps({"version": 1, "chats": [chat], "deleted": {}, "prefs": []}).encode())
    make({"name": "daemon-live-0123456789ab"})
    old = make({"name": "Daemon - Galleria", "mimeType": FOLDER})
    make({"name": "fox.png", "mimeType": "image/png", "parents": [old["id"]]}, b"picture")
    make({"name": "holiday.txt", "mimeType": "text/plain"}, b"of the user")
ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Drive).serve_forever()
