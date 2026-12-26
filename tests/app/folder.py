"""folder.py <program>: what the app keeps on Drive is in one folder. Two devices without a window start on a pretend Drive where an
older version left its things loose: they are moved in, with the same number and the same content, once, and what is not of
the app stays where it is. Only with the debug program (`cargo build`)."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

HERE = Path(__file__).parent
PROGRAM = str(Path(sys.argv[1]).resolve())
T = Path(tempfile.mkdtemp())
DRIVE = 21000 + os.getpid() % 9000
bad = 0


def ok(name, v, more=""):
    global bad
    bad += not v
    print(("ok " if v else "NO ") + name + ("" if v else f" → {str(more)[:1500]}"), flush=True)


def state():
    return json.load(urllib.request.urlopen(f"http://127.0.0.1:{DRIVE}/state"))


def till(f, secs=25):
    end = time.time() + secs
    while time.time() < end:
        try:
            if f():
                return True
        except OSError:
            pass
        time.sleep(0.25)
    return False


def device(name, number, lang):
    d = T / name
    d.mkdir()
    (d / "device_id.txt").write_text(number)
    (d / "prefs.json").write_text(json.dumps([{"id": "lang", "lang": lang, "updatedAt": 5}, {"id": "bot", "updatedAt": 5, "on": True, "home": "aaaaaaaaaaaa", "quiet": False}]))
    env = {**os.environ, "HOME": str(T / "home"), "COLAB_AB_DRIVE": f"http://127.0.0.1:{DRIVE}", "DAEMON_DATA": str(d)}
    env.pop("XDG_DATA_HOME", None)
    return d, subprocess.Popen([PROGRAM, "--server"], env=env, stdout=open(T / f"{name}.txt", "w"), stderr=subprocess.STDOUT)


(T / "home").mkdir()
drive = subprocess.Popen([sys.executable, str(HERE / "drive.py"), str(DRIVE), "old"], stderr=subprocess.DEVNULL)
run = [drive]
try:
    till(lambda: state())
    before = state()["ids"]
    a, p = device("a", "aaaaaaaaaaaa", "it")
    run.append(p)
    want = {"Daemon", "Daemon/Dati", "Daemon/Dati/colab-ai-chats.json", "Daemon/Dati/daemon-live-0123456789ab", "Daemon/Galleria", "Daemon/Galleria/fox.png", "holiday.txt"}
    ok("the loose things are in one folder", till(lambda: want <= set(state()["tree"])), state()["tree"])
    s = state()
    ok("they are the same files, not copies", all(s["ids"][n] == before[n] for n in ("colab-ai-chats.json", "daemon-live-0123456789ab", "fox.png", "holiday.txt")) and s["ids"].get("Galleria") == before["Daemon - Galleria"], s["ids"])
    ok("what they hold is read as before", till(lambda: "written with an older version" in (a / "chats_store.json").read_text()), (T / "a.txt").read_text()[-600:])
    ok("the new files are made inside", till(lambda: {"Daemon/Dati/daemon-bot", "Daemon/Dati/daemon-live-aaaaaaaaaaaa"} <= set(state()["tree"])), state()["tree"])
    b, p = device("b", "bbbbbbbbbbbb", "en")
    run.append(p)
    ok("another device finds the chats there", till(lambda: "written with an older version" in (b / "chats_store.json").read_text()), (T / "b.txt").read_text()[-600:])
    time.sleep(4)
    t = state()["tree"]
    ok("and makes no folder of its own", sorted(x for x in t if x.count("/") < 2 and "daemon-" not in x) == ["Daemon", "Daemon/Dati", "Daemon/Galleria", "holiday.txt"], t)
finally:
    for p in reversed(run):
        p.kill()
        p.wait()
    shutil.rmtree(T, ignore_errors=True)
sys.exit(bool(bad))
