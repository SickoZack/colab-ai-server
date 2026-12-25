"""bot_home.py <program> <bot_order>: one bot on two devices. A server without a window where it lives, and a phone with the app
closed that writes to it, with a pretend model and a pretend Drive between them. Only with the debug programs
(`cargo build` and `cargo build --example bot_order`). Every device has a data folder and a home of its own in /tmp."""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).parent
PROGRAM, ORDER = (str(Path(p).resolve()) for p in sys.argv[1:3])
T = Path(tempfile.mkdtemp())
MODEL = 21000 + os.getpid() % 9000
DRIVE = MODEL + 1
HOME, PHONE = "aaaaaaaaaaaa", "bbbbbbbbbbbb"
bad = 0


def ok(name, v, more=""):
    global bad
    bad += not v
    print(("ok " if v else "NO ") + name + ("" if v else f" → {str(more)[:1500]}"), flush=True)


def folder(name, device, *prefs):
    d = T / name
    d.mkdir()
    api = {"id": "apiProviders", "updatedAt": 5, "providers": [{"id": "t", "name": "Test", "base": f"http://127.0.0.1:{MODEL}", "key": "", "models": ["boss", "alpha"], "ctxManual": 60000}]}
    (d / "prefs.json").write_text(json.dumps([api, *prefs]))
    (d / "device_id.txt").write_text(device)
    return d


def drive(path, token=True):
    r = urllib.request.Request(f"http://127.0.0.1:{DRIVE}{path}", headers={"Authorization": "Bearer test"} if token else {})
    return json.load(urllib.request.urlopen(r))


def file_of(name):
    from urllib.parse import quote
    l = drive("/drive/v3/files?q=" + quote(f"name='{name}'"))["files"]
    return drive(f"/drive/v3/files/{l[0]['id']}?alt=media") if l else None


def till(f, secs=20):
    end = time.time() + secs
    while time.time() < end:
        try:
            v = f()
            if v:
                return v
        except (OSError, KeyError, TypeError, ValueError, StopIteration):
            pass
        time.sleep(0.25)
    return None


env = {**os.environ, "HOME": str(T / "home"), "COLAB_AB_DRIVE": f"http://127.0.0.1:{DRIVE}", "LANG": "en_US.UTF-8"}
env.pop("XDG_DATA_HOME", None)
(T / "home").mkdir()
tools = [subprocess.Popen([sys.executable, str(HERE / "server.py"), str(MODEL), "2"]), subprocess.Popen([sys.executable, str(HERE / "drive.py"), str(DRIVE)], stderr=subprocess.DEVNULL)]
server, phone = folder("server", HOME), folder("phone", PHONE, {"id": "bot", "updatedAt": int(time.time() * 1000) - 60000, "on": True, "home": PHONE, "brain": "t|boss", "quiet": False, "wake": 0})


def order(o, wait=70):
    r = subprocess.run([ORDER, str(phone), json.dumps(o)], env=env, capture_output=True, text=True, timeout=wait)
    return json.loads(r.stdout.strip().splitlines()[-1]) if r.stdout.strip() else {"error": r.stderr[-800:]}


def start():
    log = open(T / "server.txt", "a")
    return subprocess.Popen([PROGRAM, "--server"], env={**env, "DAEMON_DATA": str(server)}, stdout=log, stderr=log, stdin=subprocess.DEVNULL)


chat = lambda d: [(m["role"], m["content"], m.get("by")) for m in json.loads((d / "bot_chat.json").read_text())["messages"]]
home = None
try:
    till(lambda: drive("/state", False))
    a = order({"do": "look"})
    ok("the phone leaves the settings of the bot for the others", a.get("on") is True and a.get("away") is False and file_of("daemon-bot"), a)
    home = start()
    ok("the server starts without a window, and the bot moves there", till(lambda: next(p for p in file_of("daemon-bot")["prefs"] if p["id"] == "bot")["home"] == HOME), (T / "server.txt").read_text())
    ok("it says that it is there", till(lambda: file_of(f"daemon-live-{HOME}")["home"] is True), drive("/state", False))
    a = order({"do": "look"})
    ok("the phone knows where the bot lives now", a.get("away") is True, a)

    t = time.time()
    a = order({"do": "reply", "text": "hello"})
    ok("what is written on the phone is answered by the server", a["said"] and a["said"][0]["line"] == "Done by boss." and chat(phone)[-1] == ("assistant", "Done by boss.", HOME), [a, chat(phone)])
    print(f"   ({time.time() - t:.1f} s from one to the other and back)")
    ok("the same chat on both", chat(phone) == chat(server) and len(chat(server)) == 2, [chat(phone), chat(server)])

    a = order({"do": "reply", "text": 'calls [["bot_task", {"action": "add", "kind": "work", "title": "Later", "what": "hello", "in_minutes": 1}], ["run_shell", {"command": "echo $((6*7)) > b.txt; cat b.txt"}]]'})
    ok("it gives itself a job, and uses the programs of the server", "Later" in a["said"][0]["text"] and "42" in a["said"][0]["text"] and (server / "workspace/Bot/b.txt").read_text() == "42\n", a)
    ok("the phone has the job too", any(p.get("title") == "Later" for p in json.loads((phone / "prefs.json").read_text())), "")

    # a question: the phone sees it and says yes
    (T / "home/.ssh").mkdir()
    (T / "home/.ssh/config").write_text("Host prova")
    asks = subprocess.Popen([ORDER, str(phone), json.dumps({"do": "reply", "text": 'calls [["read_file", {"path": "~/.ssh/config"}]]'})], env=env, stdout=subprocess.PIPE, text=True)
    step = till(lambda: next(s for c in file_of(f"daemon-live-{HOME}")["chats"] for s in c["state"]["toolSteps"] if s["kind"] == "approval" and not s["done"]), 30)
    ok("what needs a yes is asked, and everybody can see it", bool(step), file_of(f"daemon-live-{HOME}"))
    if step:
        order({"do": "yes", "id": step["detail"].split("\u0001")[0], "yes": True, "device": HOME, "chat": "bot-main"})
    a = json.loads(asks.communicate(timeout=60)[0].strip().splitlines()[-1])
    ok("a yes from the phone, and the server goes on", "Host prova" in a["said"][0]["text"], a)

    # the home goes off all at once: the phone answers by itself
    home.kill()
    home.wait()
    t = time.time()
    a = order({"do": "reply", "text": "calls []"})
    ok("the server is off: the phone answers by itself", a["said"] and a["said"][0]["line"] == "RESULTS[]" and chat(phone)[-1][2] == PHONE, [a, chat(phone)[-2:]])
    print(f"   (after {time.time() - t:.0f} s)")
    ok("its order is not left there", not any(n.startswith("daemon-do-") for n in drive("/state", False)["names"]), drive("/state", False))
    n = len(chat(phone))
    home = start()
    ok("back on, the server has what was said without it", till(lambda: len(chat(server)) >= n and chat(server)[: n] == chat(phone)[: n]), [chat(server)[-3:], chat(phone)[-3:]])
    ok("the job that was due meanwhile is done", till(lambda: any(m.get("title") == "Later" and m["content"] == "Done by boss." for m in json.loads((server / "bot_chat.json").read_text())["messages"]), 45), chat(server)[-3:])
    a = till(lambda: (lambda r: r if r.get("said") else None)(order({"do": "look"})), 20)
    ok("and the phone tells it, once", a and [s["title"] for s in a["said"]] == ["Later"] and not order({"do": "look"})["said"], a)
    log = (T / "server.txt").read_text() + "".join((d / "logs/app.log").read_text() for d in (server, phone) if (d / "logs/app.log").exists())
    ok("nothing went wrong inside", "panicked" not in log, log[-1500:])
except Exception as e:  # noqa: BLE001
    ok(f"error: {type(e).__name__} {e}", False, (T / "server.txt").read_text()[-1500:] if (T / "server.txt").exists() else "")
finally:
    for p in [home, *tools]:
        if p and p.poll() is None:
            p.kill()
    if os.environ.get("KEEP"):
        print(T)
    else:
        shutil.rmtree(T, ignore_errors=True)
sys.exit(bool(bad))
