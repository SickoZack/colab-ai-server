# --- Tailscale: optional private link to this VM, alternative to the Cloudflare quick tunnel ---
# Injected in front of the launcher / heartbeat / discover scripts. Active only when the app sends
# TS_ENABLED=1 (the user switched Tailscale on in the Server tab).
#  * with TS_AUTHKEY: the VM joins the tailnet by itself;
#  * without a key: the VM prints TS_LOGIN_URL=... and the app opens that page, the user approves
#    the GPU with one click.
# State is in memory: the node disappears from the tailnet when the GPU is released.
# The auth key is never printed.
import json as _ts_json
import os as _ts_os
import re as _ts_re
import subprocess as _ts_sp
import tarfile as _ts_tar
import threading as _ts_thr
import time as _ts_time
import urllib.request as _ts_req

_TS_DIR = "/content/ts"
_TS_SOCK = _TS_DIR + "/tailscaled.sock"
_TS_CLI = _TS_DIR + "/tailscale"
_TS_DAEMON = _TS_DIR + "/tailscaled"
_TS_UP_LOG = _TS_DIR + "/up.log"
_TS_LOCK = _ts_thr.Lock()
_TS_LOGIN_RE = _ts_re.compile(r"https://login\.tailscale\.com/a/[A-Za-z0-9]+")


def _ts_on():
    return _ts_os.environ.get("TS_ENABLED", "") == "1"


def _ts_run(*args, timeout=20):
    return _ts_sp.run([_TS_CLI, "--socket", _TS_SOCK, *args], capture_output=True, text=True, timeout=timeout)


def _ts_alive(pattern):
    out = _ts_sp.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()
    for pid in out:
        try:
            with open(f"/proc/{pid}/stat", encoding="utf-8") as f:
                if f.read().rsplit(")", 1)[1].split()[0] != "Z":
                    return True
        except Exception:
            pass
    return False


def _ts_state():
    try:
        r = _ts_run("status", "--json", timeout=6)
        return _ts_json.loads(r.stdout or "{}").get("BackendState", "")
    except Exception:
        return ""


def ts_ip():
    """Tailscale IPv4 (100.x.y.z) of this VM when it is connected, else ''."""
    try:
        if not (_ts_os.path.exists(_TS_CLI) and _ts_alive("tailscaled")):
            return ""
        r = _ts_run("ip", "-4", timeout=6)
        ip = r.stdout.strip().splitlines()[0].strip() if r.returncode == 0 and r.stdout.strip() else ""
        return ip if ip.startswith("100.") else ""
    except Exception:
        return ""


def ts_url(port):
    ip = ts_ip()
    return f"http://{ip}:{port}" if ip else ""


def _ts_install(say):
    if _ts_os.path.exists(_TS_CLI) and _ts_os.path.exists(_TS_DAEMON):
        return True
    _ts_os.makedirs(_TS_DIR, exist_ok=True)
    say("Tailscale: scarico il client sulla GPU...")
    tgz = f"/tmp/tailscale_{_ts_os.getpid()}.tgz"
    try:
        with _ts_req.urlopen("https://pkgs.tailscale.com/stable/?mode=json", timeout=20) as r:
            tar_name = _ts_json.load(r)["Tarballs"]["amd64"]
        with _ts_req.urlopen("https://pkgs.tailscale.com/stable/" + tar_name, timeout=60) as r, open(tgz, "wb") as out:
            while True:
                chunk = r.read(256 * 1024)
                if not chunk:
                    break
                out.write(chunk)
        safe = {"filter": "data"} if hasattr(_ts_tar, "data_filter") else {}  # newer Python warns without it
        with _ts_tar.open(tgz) as t:
            for m in t.getmembers():
                base = m.name.rsplit("/", 1)[-1]
                if base in ("tailscale", "tailscaled") and m.isfile():
                    m.name = base
                    t.extract(m, _TS_DIR, **safe)
        for b in (_TS_CLI, _TS_DAEMON):
            _ts_os.chmod(b, 0o755)
        return True
    except Exception as e:
        say(f"Tailscale: download non riuscito ({e}).")
        return False
    finally:
        if _ts_os.path.exists(tgz):
            try:
                _ts_os.remove(tgz)
            except OSError:
                pass


def _ts_login_url():
    try:
        with open(_TS_UP_LOG, encoding="utf-8", errors="replace") as f:
            txt = f.read()
        m = _TS_LOGIN_RE.findall(txt)
        return m[-1] if m else ""
    except Exception:
        return ""


def ts_start(say=None):
    """Non-blocking: installs, starts the daemon and begins joining the tailnet.
    Without a key it prints TS_LOGIN_URL=... once for the app to open."""
    if not _ts_on():
        return
    say = say or (lambda m: print(m, flush=True))
    key = _ts_os.environ.get("TS_AUTHKEY", "").strip()
    with _TS_LOCK:
        try:
            if ts_ip() or not _ts_install(say):
                return
            if not _ts_alive("tailscaled"):
                with open(_TS_DIR + "/tailscaled.log", "w", encoding="utf-8") as lf:
                    # userspace networking: no TUN device needed; inbound tailnet connections are
                    # delivered to this VM's localhost ports. mem: state = ephemeral node.
                    _ts_sp.Popen(
                        [_TS_DAEMON, "--tun=userspace-networking", "--state=mem:", "--socket=" + _TS_SOCK],
                        stdin=_ts_sp.DEVNULL, stdout=lf, stderr=_ts_sp.STDOUT, start_new_session=True,
                    )
                for _ in range(30):
                    if _ts_os.path.exists(_TS_SOCK):
                        break
                    _ts_time.sleep(0.5)
            if _ts_alive("tailscale --socket " + _TS_SOCK + " up"):
                url = _ts_login_url()
                if url:
                    print("TS_LOGIN_URL=" + url, flush=True)
                return  # a login is already in progress
            host = (_ts_os.environ.get("TS_HOSTNAME", "") or "colab-gpu").strip()
            args = [_TS_CLI, "--socket", _TS_SOCK, "up", "--hostname=" + host, "--accept-dns=false"]
            if key:
                args.append("--authkey=" + key)
                say(f"Tailscale: collego la GPU alla tua rete come '{host}'...")
            else:
                say(f"Tailscale: per collegare '{host}' approva la GPU nella pagina Tailscale che si apre.")
            with open(_TS_UP_LOG, "w", encoding="utf-8") as lf:
                _ts_sp.Popen(args, stdin=_ts_sp.DEVNULL, stdout=lf, stderr=_ts_sp.STDOUT, start_new_session=True)
            if not key:
                for _ in range(30):
                    url = _ts_login_url()
                    if url:
                        print("TS_LOGIN_URL=" + url, flush=True)
                        break
                    _ts_time.sleep(0.5)
        except Exception as e:
            msg = str(e)
            if key:
                msg = msg.replace(key, "***")
            say(f"Tailscale: errore ({msg[:200]}). Uso Cloudflare.")


def ts_start_bg(say=None):
    """ts_start in a background thread (the launcher keeps loading the model meanwhile)."""
    if _ts_on():
        _ts_thr.Thread(target=ts_start, args=(say,), daemon=True).start()


def ts_ensure(port, log_fn=None, wait=0):
    """Returns http://100.x.y.z:port when the VM is on the tailnet ('' otherwise).
    Starts the join if needed and waits up to `wait` seconds for it (e.g. the user's approval)."""
    if not _ts_on():
        return ""
    say = log_fn or (lambda m: print(m, flush=True))
    u = ts_url(port)
    if u:
        return u
    ts_start(say)
    deadline = _ts_time.time() + max(0, wait)
    while True:
        u = ts_url(port)
        if u:
            say(f"Tailscale attivo: {u}")
            return u
        if _ts_time.time() >= deadline:
            break
        if not _ts_alive("tailscale --socket " + _TS_SOCK + " up") and _ts_state() not in ("Starting", "NeedsLogin"):
            break
        _ts_time.sleep(2)
    if wait and _ts_state() == "NeedsLogin":
        say("Tailscale: GPU non ancora approvata, per ora uso Cloudflare (si collega appena la approvi).")
    return ""
# --- end Tailscale ---

