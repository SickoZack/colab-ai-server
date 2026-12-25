# One command of the bot on its Linux machine (src/bot/machine.rs). The work folder of the phone arrives in a zip, and what the
# command has changed goes back in another one.
import base64, json, os, signal, subprocess, threading, zipfile

W, IN, OUT = "/content/bot", "/content/bot_in.zip", "/content/bot_out.zip"
SKIP = {"node_modules", ".git", "__pycache__", ".venv", "venv", ".cache"}
ALL, ONE = 40 << 20, 20 << 20


def b64(name, none):
    return base64.b64decode(os.environ.get(name) or base64.b64encode(none.encode())).decode()


def look():
    seen = {}
    for d, ds, fs in os.walk(W):
        ds[:] = [x for x in ds if x not in SKIP]
        for f in fs:
            p = os.path.join(d, f)
            try:
                s = os.lstat(p)
            except OSError:
                continue
            if not os.path.islink(p):
                seen[os.path.relpath(p, W)] = (s.st_size, s.st_mtime_ns)
    return seen


os.makedirs(W, exist_ok=True)
if os.path.exists(IN):
    with zipfile.ZipFile(IN) as z:
        z.extractall(W)
    os.remove(IN)
for rel in json.loads(b64("BOT_GONE", "[]")):
    try:
        os.remove(os.path.join(W, rel))
    except OSError:
        pass

before = look()
env = {k: v for k, v in os.environ.items() if not k.startswith("BOT_") and k != "COLAB_API_KEY"}
env.update(HOME="/root", PYTHONUNBUFFERED="1", DEBIAN_FRONTEND="noninteractive")
p = subprocess.Popen(["bash", "-c", b64("BOT_CMD", "true")], cwd=W, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, start_new_session=True, env=env)
late = []


def stop():
    late.append(1)
    try:
        os.killpg(p.pid, signal.SIGKILL)
    except OSError:
        pass


timer = threading.Timer(int(os.environ.get("BOT_SECS", "120")), stop)
timer.daemon = True
timer.start()
size = 0
for raw in iter(p.stdout.readline, b""):
    line = raw.decode("utf-8", "replace").rstrip("\n")
    size += len(line)
    if size < 200_000:
        print("OUT=" + json.dumps(line[:4000]), flush=True)
code = p.wait()
timer.cancel()

after = look()
new, big, total = [], [], 0
with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED) as z:
    for rel in sorted((r for r, v in after.items() if before.get(r) != v), key=lambda r: after[r][0]):
        n = after[rel][0]
        if n > ONE or total + n > ALL:
            big.append(rel)
            continue
        z.write(os.path.join(W, rel), rel)
        new.append(rel)
        total += n
print("END=" + json.dumps({"code": code, "late": bool(late), "new": new, "gone": [r for r in before if r not in after], "big": big}), flush=True)
