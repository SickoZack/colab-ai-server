import glob
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request

API_KEY = os.environ.get("COLAB_API_KEY", "")  # per-user key, sent by the app at launch
if len(API_KEY) < 24:
    raise RuntimeError("Chiave del server mancante: aggiorna l'app e riavvia il server.")
PORT = "11435"


def _disk_io(metrics):
    """Disk activity since the previous sample (state kept in /tmp so one-shot scripts work too)."""
    try:
        import json as _j, re as _r, time as _t
        rd = wr = busy = 0
        with open("/proc/diskstats", encoding="utf-8") as f:
            for ln in f:
                p = ln.split()
                if len(p) > 12 and _r.match(r"^(sd[a-z]+|vd[a-z]+|xvd[a-z]+|nvme\d+n\d+)$", p[2]):
                    rd += int(p[5]); wr += int(p[9]); busy = max(busy, int(p[12]))
        now = _t.time()
        prev = None
        try:
            with open("/tmp/.colab_io_prev", encoding="utf-8") as f:
                prev = _j.load(f)
        except Exception:
            pass
        with open("/tmp/.colab_io_prev", "w", encoding="utf-8") as f:
            _j.dump({"t": now, "rd": rd, "wr": wr, "busy": busy}, f)
        if prev and 0.3 < now - prev["t"] < 120:
            dt = now - prev["t"]
            metrics["disk_read_mbs"] = round(max(0, rd - prev["rd"]) * 512 / dt / 1e6, 1)
            metrics["disk_write_mbs"] = round(max(0, wr - prev["wr"]) * 512 / dt / 1e6, 1)
            metrics["disk_busy_pct"] = round(min(100.0, max(0, busy - prev["busy"]) / (dt * 10.0)), 1)
    except Exception:
        pass


def collect_hw_metrics() -> dict:
    metrics: dict = {}
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits"],
            text=True,
            timeout=3,
        ).splitlines()[0]
        gpu_u, v_used, v_tot, gpu_t = [int(float(x.strip())) for x in out.split(",")]
        metrics.update({"gpu_util": gpu_u, "vram_used_mb": v_used, "vram_total_mb": v_tot, "gpu_temp_c": gpu_t})
    except Exception:
        pass
    try:
        def _cpu_times():
            with open("/proc/stat", encoding="utf-8") as f:
                vals = [int(x) for x in f.readline().split()[1:8]]
            idle = vals[3] + (vals[4] if len(vals) > 4 else 0)
            return sum(vals), idle

        t1, i1 = _cpu_times()
        time.sleep(0.12)
        t2, i2 = _cpu_times()
        dt = max(1, t2 - t1)
        metrics["cpu_pct"] = round(100.0 * (dt - (i2 - i1)) / dt, 1)
    except Exception:
        pass
    try:
        mem = {}
        with open("/proc/meminfo", encoding="utf-8") as f:
            for ln in f:
                k, v = ln.split(":", 1)
                if k in ("MemTotal", "MemAvailable"):
                    mem[k] = int(v.strip().split()[0])
        if "MemTotal" in mem and "MemAvailable" in mem:
            metrics["ram_total_gb"] = round(mem["MemTotal"] / (1024 * 1024), 1)
            metrics["ram_used_gb"] = round((mem["MemTotal"] - mem["MemAvailable"]) / (1024 * 1024), 1)
    except Exception:
        pass
    try:
        du = shutil.disk_usage("/content")
        d_tot = du.total / (1024 ** 3)
        d_used = du.used / (1024 ** 3)
        metrics["disk_total_gb"] = round(d_tot, 1)
        metrics["disk_used_gb"] = round(d_used, 1)
        metrics["disk_pct"] = round(100.0 * d_used / max(0.1, d_tot), 1)
        _disk_io(metrics)
    except Exception:
        pass
    return metrics


def start_metrics_streamer(interval_s: float = 1.5) -> threading.Event:
    stop_evt = threading.Event()

    def _loop() -> None:
        while not stop_evt.is_set():
            try:
                hw = collect_hw_metrics()
                if hw:
                    print("METRICS_JSON=" + json.dumps(hw), flush=True)
            except Exception:
                pass
            stop_evt.wait(interval_s)

    threading.Thread(target=_loop, daemon=True).start()
    return stop_evt


def log(msg: str) -> None:
    print(msg, flush=True)


_HF_DL_CODE = (
    "import os, sys, threading, time\n"
    "os.environ.pop('HF_HUB_DISABLE_PROGRESS_BARS', None)\n"
    "from huggingface_hub import hf_hub_download\n"
    "repo_id, filename, local_dir = sys.argv[1], sys.argv[2], sys.argv[3]\n"
    "stop = threading.Event()\n"
    "seen = [False]\n"
    "lock = threading.Lock()\n"
    "state = [0.0, -1]\n"
    "try:\n"
    "    from huggingface_hub.utils import tqdm as _hf_tqdm\n"
    "    class _P(_hf_tqdm):\n"
    "        def __init__(self, *a, **k):\n"
    "            k['disable'] = True\n"
    "            super().__init__(*a, **k)\n"
    "        def update(self, n=1):\n"
    "            r = super().update(n)\n"
    "            tot = getattr(self, 'total', 0) or 0\n"
    "            if tot >= 52428800:\n"
    "                now = time.time()\n"
    "                pct = min(99, int((self.n or 0) * 100 / tot))\n"
    "                with lock:\n"
    "                    seen[0] = True\n"
    "                    if pct > state[1] and now - state[0] >= 4.0:\n"
    "                        state[0], state[1] = now, pct\n"
    "                        print(f'PROG\\t{(self.n or 0) / 1073741824:.1f}\\t{tot / 1073741824:.1f}', flush=True)\n"
    "            return r\n"
    "except Exception:\n"
    "    _P = None\n"
    "def _watch():\n"
    "    cache = os.path.join(local_dir, '.cache', 'huggingface', 'download')\n"
    "    last_b = 0\n"
    "    while not stop.wait(4.0):\n"
    "        if seen[0]:\n"
    "            continue\n"
    "        best = 0\n"
    "        if os.path.isdir(cache):\n"
    "            for rd, _, fls in os.walk(cache):\n"
    "                for fn in fls:\n"
    "                    if fn.endswith('.incomplete'):\n"
    "                        try:\n"
    "                            best = max(best, os.path.getsize(os.path.join(rd, fn)))\n"
    "                        except OSError:\n"
    "                            pass\n"
    "        if best >= last_b + 52428800:\n"
    "            last_b = best\n"
    "            print(f'PROG\\t{best / 1073741824:.1f}\\t?', flush=True)\n"
    "t = threading.Thread(target=_watch, daemon=True)\n"
    "t.start()\n"
    "try:\n"
    "    try:\n"
    "        p = hf_hub_download(repo_id=repo_id, filename=filename, local_dir=local_dir, tqdm_class=_P) if _P else hf_hub_download(repo_id=repo_id, filename=filename, local_dir=local_dir)\n"
    "    except TypeError:\n"
    "        p = hf_hub_download(repo_id=repo_id, filename=filename, local_dir=local_dir)\n"
    "    print(f'DONE\\t{p}', flush=True)\n"
    "finally:\n"
    "    stop.set()\n"
)


def hf_download(repo_id: str, filename: str, local_dir: str) -> str:
    """Downloads in a FRESH interpreter: the Jupyter kernel is persistent and may hold an older
    huggingface_hub already imported, which breaks `import` after `pip install -U` (ImportError)."""
    env = {**os.environ, "HF_XET_HIGH_PERFORMANCE": "1"}
    env.pop("HF_HUB_DISABLE_PROGRESS_BARS", None)
    last_err = ""
    for attempt in range(1, 4):
        proc = subprocess.Popen(
            [sys.executable, "-c", _HF_DL_CODE, repo_id, filename, local_dir],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, errors="replace", env=env,
        )
        err_chunks: list[str] = []
        def _drain_err() -> None:
            if proc.stderr:
                err_chunks.append(proc.stderr.read())
        err_t = threading.Thread(target=_drain_err, daemon=True)
        err_t.start()
        out_path = ""
        out_lines: list[str] = []
        if proc.stdout:
            for raw_ln in proc.stdout:
                ln = raw_ln.strip()
                if not ln:
                    continue
                if ln.startswith("PROG\t"):
                    parts = ln.split("\t")
                    if len(parts) >= 3:
                        done_gb, tot_gb = parts[1], parts[2]
                        log(f"Scarico il modello: {done_gb} GB" if tot_gb == "?" else f"Scarico il modello: {done_gb} di {tot_gb} GB")
                elif ln.startswith("DONE\t"):
                    out_path = ln.split("\t", 1)[1].strip()
                else:
                    out_lines.append(ln)
        rc = proc.wait()
        err_t.join(timeout=2.0)
        err_out = "".join(err_chunks)
        if rc == 0 and out_path and os.path.exists(out_path):
            log(f"✓ Pronto {os.path.basename(out_path)} ({os.path.getsize(out_path) / (1024 ** 3):.2f} GiB)")
            return out_path
        last_err = (err_out or "\n".join(out_lines))[-1200:]
        if attempt < 3:
            time.sleep(3 * attempt)
    raise RuntimeError(f"Download {filename} da {repo_id} fallito:\n{last_err}")



def try_prebuilt_llama(official_dir: str) -> str | None:
    """T4 (sm_75) / A100 (sm_80): the official llama.cpp release has no native kernels for them, only PTX that
    the driver JIT-compiles on every new VM (~6.5 min on a T4). Uses our build from the private HF repo instead.
    Returns the directory to use, or None to keep the official build (any problem = safe fallback)."""
    repo = os.environ.get("PREBUILT_LLAMA_REPO", "")
    if not repo or not official_dir.endswith("llama-b13045"):  # the repo is public: no token needed
        return None
    try:
        cc = run_checked(["nvidia-smi", "--query-gpu=compute_cap", "--format=csv,noheader"]).splitlines()[0].strip()
    except Exception:
        return None
    if cc not in ("7.5", "8.0"):
        return None
    dst = "/content/llama-b13045-native"
    try:
        if not os.path.exists(f"{dst}/llama-server"):
            log("Scarico llama.cpp con kernel nativi per questa GPU (evita ~6 min di compilazione CUDA)...")
            tgz = hf_download(repo, f"llama-b13045-sm{cc.replace('.', '')}.tar.gz", "/content/prebuilt")
            os.makedirs(dst, exist_ok=True)
            subprocess.run(["tar", "-xzf", tgz, "-C", dst, "--strip-components=1"], check=True)
            os.chmod(f"{dst}/llama-server", 0o755)
        env = {**os.environ, "LD_LIBRARY_PATH": f"{dst}:/usr/local/cuda/lib64:" + os.environ.get("LD_LIBRARY_PATH", "")}
        if "not found" in subprocess.check_output(["ldd", f"{dst}/llama-server"], env=env, text=True):
            raise RuntimeError("librerie mancanti")
        subprocess.run([f"{dst}/llama-server", "--version"], env=env, capture_output=True, timeout=60, check=True)
        return dst
    except Exception as exc:
        log(f"llama.cpp nativo non utilizzabile ({str(exc)[:120]}): uso la build ufficiale.")
        return None


def llama_objects(llama_bin: str, env: dict, model_path: str) -> str:
    """Why llama.cpp cannot read this model: "" = it can, "arch" = an architecture it does not know, "type 143" = numbers
    written in a way it does not know. It says so right after reading the GGUF header (< 1 s), before any weight is
    loaded: start it on the CPU and stop it as soon as it is past that point. (`-lv 4`: the new ones do not write those
    lines by themselves, and every start waited here for a minute)"""
    proc = subprocess.Popen([llama_bin, "-m", model_path, "-ngl", "0", "-c", "256", "-lv", "4", "--host", "127.0.0.1", "--port", "11499"],
                            env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
                            errors="replace", start_new_session=True)
    why = [""]
    done = threading.Event()

    def read() -> None:
        for line in proc.stdout:  # type: ignore[union-attr]
            if "unknown model architecture" in line:
                why[0] = "arch"
                break
            odd = re.search(r"invalid ggml type (\d+)", line)
            if odd:
                why[0] = f"type {odd[1]}"
                break
            # past the architecture check (NOT "common_params_print_info", printed before the model is read)
            if "print_info: arch" in line or "load_tensors" in line:
                break
        done.set()

    threading.Thread(target=read, daemon=True).start()
    try:
        # a hard limit: llama.cpp may go silent while it reads the weights (seen: 17 min with no line)
        done.wait(60)
    finally:
        try:
            os.killpg(proc.pid, 9)
        except Exception:
            proc.kill()
        proc.wait()
    return why[0]


# Architectures that work only with the llama.cpp branch of their authors, until the official one takes them in:
# source, exact revision, name of our ready-made builds. When a release has one, delete its line here.
ARCH_BUILDS = {
    # NVIDIA Nemotron Labs Dory 2.0 (github.com/ggml-org/llama.cpp/pull/32766), revision given by its model card
    "dory2": ("https://github.com/shan18/llama.cpp.git", "c7a2009584dce855eb7dece379010e89f1ceb521", "llama-dory2-c7a20095"),
}


# PrismML (Bonsai) writes the weights with one or two bits in ways of its own, numbered from 100 on: only its llama.cpp reads
# them (MIT). The release is the one of 24 December 2026.
PRISM = "prism-b12397-30256a2"


def install_prism_llama() -> tuple[str, str]:
    dst = f"/content/llama-{PRISM}"
    if not os.path.exists(f"{dst}/llama-server"):
        url = f"https://github.com/PrismML-Eng/llama.cpp/releases/download/{PRISM}/llama-{PRISM}-bin-linux-cuda-12.8-x64.tar.gz"
        # it comes without the CUDA libraries: the ones of the official release are of the same version
        cudart = "https://github.com/ggml-org/llama.cpp/releases/download/b13045/cudart-llama-b13045-bin-ubuntu-cuda-12.8-x64.tar.gz"
        log("Scarico la llama.cpp di PrismML, l'unica che legge questo formato (235 MB)...")
        subprocess.run(["bash", "-lc", f"""
set -euo pipefail
mkdir -p "{dst}"
curl -fsSL --retry 3 -o /tmp/prism.tar.gz '{url}'
tar -xzf /tmp/prism.tar.gz -C "{dst}" --strip-components=1
find "{dst}" -mindepth 2 -name '*.so*' -exec mv -f {{}} "{dst}/" \\;
find "{dst}" -mindepth 2 -name 'llama-server' -exec mv -f {{}} "{dst}/" \\;
if ls /content/llama-b13045/libcudart.so* >/dev/null 2>&1; then
  cp -an /content/llama-b13045/libcu*.so* /content/llama-b13045/libnv*.so* "{dst}/" 2>/dev/null || true
else
  curl -fsSL --retry 3 -o /tmp/cudart.tar.gz '{cudart}'
  tar -xzf /tmp/cudart.tar.gz -C "{dst}" --strip-components=1
  find "{dst}" -mindepth 2 -name '*.so*' -exec mv -f {{}} "{dst}/" \\;
fi
chmod +x "{dst}/llama-server"
rm -f /tmp/prism.tar.gz /tmp/cudart.tar.gz
"""], check=True)
    return dst, PRISM


def cuda_lib_env(d: str) -> dict:
    env = {**os.environ, "LD_LIBRARY_PATH": f"{d}:/usr/local/cuda/lib64:" + os.environ.get("LD_LIBRARY_PATH", "")}
    env.setdefault("CUDA_CACHE_MAXSIZE", str(4 * 1024 ** 3))
    return env


def llama_runs(d: str) -> bool:
    if not os.path.exists(f"{d}/llama-server"):
        return False
    try:
        env = cuda_lib_env(d)
        if "not found" in subprocess.check_output(["ldd", f"{d}/llama-server"], env=env, text=True):
            return False
        return subprocess.run([f"{d}/llama-server", "--version"], env=env, capture_output=True, timeout=60).returncode == 0
    except Exception:
        return False


def install_arch_llama(arch: str) -> tuple[str, str]:
    """The llama.cpp of ARCH_BUILDS for this GPU: our ready-made build when there is one, else built here."""
    url, rev, name = ARCH_BUILDS[arch]
    cc = run_checked(["nvidia-smi", "--query-gpu=compute_cap", "--format=csv,noheader"]).splitlines()[0].strip()
    sm = cc.replace(".", "")
    dst, tag = f"/content/{name}-sm{sm}", f"{name} (sm{sm})"
    if llama_runs(dst):
        return dst, tag
    shutil.rmtree(dst, ignore_errors=True)
    repo = os.environ.get("PREBUILT_LLAMA_REPO", "")
    if repo:
        try:  # a missing file is normal: asked first, so it is not retried as a failed download
            req = urllib.request.Request(f"https://huggingface.co/{repo}/resolve/main/{name}-sm{sm}.tar.gz", method="HEAD")
            urllib.request.urlopen(req, timeout=20).close()
            log(f"Scarico la llama.cpp già pronta per «{arch}»...")
            tgz = hf_download(repo, f"{name}-sm{sm}.tar.gz", "/content/prebuilt")
            os.makedirs(dst, exist_ok=True)
            subprocess.run(["tar", "-xzf", tgz, "-C", dst, "--strip-components=1"], check=True)
            if llama_runs(dst):
                return dst, tag
            log("La versione pronta non parte su questa GPU: la compilo qui.")
        except Exception as exc:
            log(f"Nessuna llama.cpp già pronta per questa GPU ({str(exc)[:80]}): la compilo qui.")
        shutil.rmtree(dst, ignore_errors=True)
    build_arch_llama(arch, url, rev, cc, dst)
    if not llama_runs(dst):
        raise RuntimeError(f"la llama.cpp per «{arch}» è stata compilata ma non parte")
    return dst, tag


def build_arch_llama(arch: str, url: str, rev: str, cc: str, dst: str) -> None:
    src, logf = f"/content/src-{arch}", "/content/llama_build.log"
    jobs = os.cpu_count() or 2
    log(f"Compilo la llama.cpp per «{arch}» su questa macchina ({jobs} processori). Serve solo la prima volta su ogni GPU "
        "nuova e può richiedere parecchi minuti: lascia l'app aperta.")
    script = f"""
set -euo pipefail
export PATH="/usr/local/cuda/bin:$PATH"
command -v nvcc >/dev/null || {{ echo "nvcc non trovato"; exit 1; }}
command -v cmake >/dev/null || pip install -q cmake
rm -rf "{src}"; git init -q "{src}"; cd "{src}"
git fetch -q --depth 1 "{url}" {rev}
git checkout -q --detach FETCH_HEAD
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release -DGGML_CUDA=ON -DGGML_CUDA_GRAPHS=ON -DGGML_NATIVE=OFF \\
  -DCMAKE_CUDA_ARCHITECTURES={cc.replace('.', '')} -DLLAMA_BUILD_SERVER=ON -DLLAMA_BUILD_TESTS=OFF \\
  -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_APP=OFF -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF
cmake --build build --target llama-server --parallel {jobs}
rm -rf "{dst}.tmp"; mkdir -p "{dst}.tmp"
cp -a build/bin/. "{dst}.tmp/"
mv "{dst}.tmp" "{dst}"
cd /; rm -rf "{src}"
"""
    t0, last = time.time(), 0.0
    with open(logf, "w", encoding="utf-8") as f:
        proc = subprocess.Popen(["bash", "-c", script], stdin=subprocess.DEVNULL, stdout=f, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        while proc.poll() is None:
            time.sleep(2)
            if time.time() - last >= 30:
                last = time.time()
                with open(logf, encoding="utf-8", errors="replace") as f:
                    pct = re.findall(r"^\[ *(\d+)%\]", f.read(), re.M)
                log(f"Compilazione: {pct[-1] if pct else 0}% ({int(last - t0) // 60} min {int(last - t0) % 60:02d} s)")
    finally:  # stopped by the user: no compiler left running
        if proc.poll() is None:
            try:
                os.killpg(proc.pid, 9)
            except OSError:
                pass
            try:
                proc.wait(timeout=5)
            except Exception:
                pass
    if proc.returncode != 0:
        try:
            with open(logf, "rb") as f:
                f.seek(0, os.SEEK_END)
                sz = f.tell()
                if sz > 131072:
                    f.seek(sz - 131072)
                lines = f.read().decode("utf-8", errors="replace").strip().splitlines()
        except OSError:
            lines = []
        bad = [ln for ln in lines if re.search(r"error|non trovato|fatal|killed", ln, re.I) and not re.match(r"(g?make|ninja)\b", ln)] or lines
        raise RuntimeError(f"compilazione della llama.cpp per «{arch}» non riuscita: {' | '.join(bad[:3])[:500]}")
    log(f"✓ Compilata in {int(time.time() - t0) // 60} min {int(time.time() - t0) % 60:02d} s.")


def install_latest_llama() -> tuple[str, str]:
    """Newest official llama.cpp release with a Linux CUDA 12.8 build, for models newer than the pinned build."""
    req = urllib.request.Request("https://api.github.com/repos/ggml-org/llama.cpp/releases?per_page=15",
                                 headers={"Accept": "application/vnd.github+json", "User-Agent": "colab-ai-server"})
    with urllib.request.urlopen(req, timeout=30) as r:
        releases = json.loads(r.read().decode("utf-8"))
    for rel in releases:
        tag = rel.get("tag_name", "")
        names = {a.get("name"): a.get("browser_download_url") for a in rel.get("assets", [])}
        main = names.get(f"llama-{tag}-bin-ubuntu-cuda-12.8-x64.tar.gz")
        cudart = names.get(f"cudart-llama-{tag}-bin-ubuntu-cuda-12.8-x64.tar.gz")
        if not (main and cudart):
            continue
        dst = f"/content/llama-{tag}"
        if not os.path.exists(f"{dst}/llama-server"):
            log(f"Scarico llama.cpp {tag} (l'ultima versione, per questa architettura nuova)...")
            subprocess.run(["bash", "-lc", f"""
set -euo pipefail
mkdir -p "{dst}"
curl -fsSL -o /tmp/ln.tar.gz '{main}'
curl -fsSL -o /tmp/cn.tar.gz '{cudart}'
tar -xzf /tmp/ln.tar.gz -C "{dst}" --strip-components=1
tar -xzf /tmp/cn.tar.gz -C "{dst}" --strip-components=1
find "{dst}" -mindepth 2 -name '*.so*' -exec mv -f {{}} "{dst}/" \\;
find "{dst}" -mindepth 2 -name 'llama-server' -exec mv -f {{}} "{dst}/" \\;
chmod +x "{dst}/llama-server"
rm -f /tmp/ln.tar.gz /tmp/cn.tar.gz
"""], check=True)
        return dst, tag
    raise RuntimeError("nessuna versione recente di llama.cpp con build Linux CUDA trovata")


def run_checked(cmd: list[str]) -> str:
    return subprocess.check_output(cmd, text=True).strip()


def force_kill_pattern(pat: str, wait_s: float = 1.5) -> None:
    subprocess.run(["pkill", "-f", pat], check=False)
    deadline = time.time() + wait_s
    while time.time() < deadline:
        if subprocess.run(["pgrep", "-f", pat], capture_output=True).returncode != 0:
            return
        time.sleep(0.25)
    subprocess.run(["pkill", "-9", "-f", pat], check=False)
    time.sleep(0.6)


def parallel_slots_for(vram_mb: int) -> int:
    """How many devices may generate at once. Each extra slot only costs speed while it is really used:
    measured on a T4 (small MoE): 1 chat 19.8 tok/s, 2 together ~11.4 each, 3 together ~9.5 each. Slower GPUs
    get fewer slots so every user keeps a usable speed; the shared KV pool keeps the full context per chat."""
    override = os.environ.get("LLM_PARALLEL", "")
    if override.isdigit() and int(override) > 0:
        return int(override)
    if vram_mb < 20000:   # T4
        return 2
    if vram_mb < 30000:   # L4
        return 3
    return 4              # A100 / H100 / G4


PARALLEL_SLOTS = 1  # set in main() from the GPU's VRAM


def _lru_evict_models(min_free_gb: float, keep_basenames: set[str] | None = None) -> None:
    """Frees oldest cached weights in /content/models and /content/ComfyUI/models (LRU by mtime)
    whenever free disk space drops below `min_free_gb`."""
    keep = {k.lower() for k in (keep_basenames or set())}
    try:
        free_gb = shutil.disk_usage("/content").free / (1024 ** 3)
        if free_gb >= min_free_gb:
            return
        candidates = []
        for root_dir in ("/content/models", "/content/ComfyUI/models"):
            if not os.path.isdir(root_dir):
                continue
            for r, _, files in os.walk(root_dir):
                for fn in files:
                    if fn.lower().endswith((".gguf", ".safetensors", ".ckpt", ".bin")):
                        if fn.lower() in keep:
                            continue
                        fp = os.path.join(r, fn)
                        try:
                            st = os.stat(fp)
                            if st.st_size >= 50 * 1024 * 1024:
                                candidates.append((st.st_mtime, st.st_size, fp))
                        except OSError:
                            pass
        candidates.sort(key=lambda x: x[0])  # oldest first (LRU)
        freed = 0
        for _, sz, fp in candidates:
            if shutil.disk_usage("/content").free / (1024 ** 3) >= min_free_gb:
                break
            try:
                os.remove(fp)
                freed += sz
            except OSError:
                pass
        if freed > 0:
            new_free = shutil.disk_usage("/content").free / (1024 ** 3)
            log(f"Pulizia LRU disco: liberati {freed / (1024**3):.1f} GB (ora {new_free:.1f} GB liberi).")
    except Exception:
        pass


# ---------------------------------------------------------------------------------------------------------
# FreeToken (github.com/FlashML-org/FreeToken, Apache-2.0): MoE engine that keeps the experts in the machine RAM
# and an LRU cache of the most used ones on the GPU. Optional engine ("FreeToken" in the model settings); same
# port, key and OpenAI API as llama-server, so the app, the tunnel and the chat work unchanged.
# ---------------------------------------------------------------------------------------------------------
FT_VENV = "/content/ftenv"
FT_PATTERN = "ftenv/bin/ft"  # matches the running `ft serve` process (python /content/ftenv/bin/ft serve ...)
FT_MANIFEST = "https://github.com/FlashML-org/FreeToken/releases/download/nightly/engine-linux_x86_64.json"
FT_FLASHINFER = "0.6.18.post1"  # the version FreeToken's install.sh pins


def ensure_freetoken() -> str:
    """Installs FreeToken (runtime + prebuilt kernels, CUDA 13) in its own venv, once per machine."""
    ft = f"{FT_VENV}/bin/ft"
    if os.path.exists(ft):
        return ft
    t0 = time.time()
    log("Installo FreeToken su questa macchina (solo la prima volta: qualche minuto)...")
    subprocess.run([sys.executable, "-m", "pip", "install", "-q", "uv"], check=True, capture_output=True, timeout=300)
    with urllib.request.urlopen(FT_MANIFEST, timeout=30) as r:
        man = json.loads(r.read().decode("utf-8"))
    uv = [sys.executable, "-m", "uv"]
    subprocess.run([*uv, "venv", FT_VENV, "--python", "3.12", "--clear"], check=True, capture_output=True, timeout=600)
    res = subprocess.run(
        [*uv, "pip", "install", "--python", FT_VENV,
         "--index-strategy", "unsafe-best-match",
         "--extra-index-url", "https://download.pytorch.org/whl/cu130",
         "--extra-index-url", "https://flashinfer.ai/whl",
         "--extra-index-url", "https://flashinfer.ai/whl/cu130",
         f"freetoken[accel] @ {man['runtime']['url']}",
         f"flashinfer-python=={FT_FLASHINFER}", f"flashinfer-cubin=={FT_FLASHINFER}", f"flashinfer-jit-cache=={FT_FLASHINFER}",
         man["kernel_cache"]["url"]],
        capture_output=True, text=True, timeout=1800,
    )
    if res.returncode != 0 or not os.path.exists(ft):
        raise RuntimeError("installazione FreeToken fallita: " + (res.stderr or res.stdout)[-600:])
    log(f"FreeToken {man.get('version', '')} installato in {int(time.time() - t0)}s.")
    return ft


def try_launch_freetoken(ft: str, model_path: str, alias: str, ctx: int, slots: int, mm_path: str, vision_off: bool) -> tuple[bool, str]:
    """Starts `ft serve` on PORT; ok once /health answers and a first answer is generated."""
    force_kill_pattern("llama-server", wait_s=2.0)
    force_kill_pattern(FT_PATTERN, wait_s=3.0)
    cmd = [ft, "serve", "--model", model_path, "--served-model-name", alias,
           "--host", "127.0.0.1", "--port", PORT, "--api-key", API_KEY,
           "--max-running-requests", str(max(1, slots)),
           # the context you asked for is reserved in the KV cache BEFORE the expert cache takes the rest
           "--max-seq-len-override", str(ctx), "--kv-reserve-tokens", str(ctx)]
    if vision_off:
        cmd.append("--text-model-only")
    elif mm_path:
        cmd.extend(["--mmproj", mm_path])
    env = os.environ.copy()
    env.pop("FREETOKEN_API_KEY", None)
    with open("/content/llama.log", "w", encoding="utf-8") as lf:
        proc = subprocess.Popen(cmd, env=env, stdin=subprocess.DEVNULL, stdout=lf, stderr=subprocess.STDOUT, start_new_session=True)
    log(f"Avvio FreeToken: contesto={ctx} token, esperti MoE nella RAM con cache sulla GPU...")
    t0 = time.time()
    healthy = False
    while time.time() - t0 < 1500:  # first start compiles kernels (NVRTC) and loads the experts into RAM
        if proc.poll() is not None:
            break
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=2) as resp:
                if resp.status == 200:
                    healthy = True
                    break
        except Exception:
            pass
        waited = int(time.time() - t0)
        if waited and waited % 30 < 3:
            log(f"FreeToken in caricamento... ({waited}s)")
        time.sleep(3)
    if healthy:
        try:
            body = json.dumps({"model": alias, "messages": [{"role": "user", "content": "Say OK"}], "max_tokens": 4, "temperature": 0.0}).encode()
            req = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/chat/completions", data=body,
                                         headers={"Authorization": f"Bearer {API_KEY}", "Content-Type": "application/json"})
            with urllib.request.urlopen(req, timeout=600) as r:
                if r.status == 200 and '"choices"' in r.read().decode("utf-8", "replace"):
                    # the heartbeat watchdog restarts this same command if the engine dies
                    with open("/content/llama_cmd.json", "w", encoding="utf-8") as cf:
                        json.dump({"cmd": cmd, "ld_library_path": ""}, cf)
                    log(f"FreeToken pronto in {int(time.time() - t0)}s.")
                    return True, ""
        except Exception as exc:  # noqa: BLE001
            healthy = False
            err = str(exc)
        else:
            err = "nessuna risposta al primo test"
    else:
        err = "non risponde" if proc.poll() is None else f"terminato (codice {proc.returncode})"
    try:
        with open("/content/llama.log", encoding="utf-8", errors="replace") as f:
            full = f.read()
        tail = full[-1500:]
        # llama.cpp writes the same file next: keep FreeToken's own log for later
        with open("/content/freetoken_error.log", "w", encoding="utf-8") as ef:
            ef.write(full[-200000:])
    except OSError:
        tail = ""
    force_kill_pattern(FT_PATTERN, wait_s=3.0)
    return False, f"{err}\n{tail}"


def ft_error_line(text: str) -> str:
    """The line of a FreeToken log that says what went wrong (the exception, not the traceback footer)."""
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    for ln in reversed(lines):
        if re.search(r"(Error|Exception|error:|out of memory|not supported|unsupported)", ln) and not ln.startswith("File "):
            return ln
    return lines[-1] if lines else text


# ---------------------------------------------------------------------------------------------------------
# Strata (github.com/Niko1221/Strata, MIT): engine that splits big MoE models between GPU, RAM and disk. Optional
# engine ("Strata" in the model settings); same port, key and OpenAI API as llama-server, so the app, the tunnel and
# the chat work unchanged. Its own installer (checksums + signed feed) keeps everything it writes in ST_HOME.
# ---------------------------------------------------------------------------------------------------------
ST_HOME = "/content/strata"
ST_PATTERN = "/content/strata/"  # every Strata process (supervisor, server, engine) runs from this folder
# The installer tried with this app, run only if it is exactly that one. It takes the newest engine by itself, and checks
# the signed list of the release.
ST_INSTALL = "https://github.com/Niko1221/Strata/releases/download/v0.2.41/install.sh"
ST_INSTALL_SHA256 = "78dcd25f3263436f9af8b0cd19734859097610f586d0557b7b489f56e74a61dc"
# There is no list here of what Strata can start: it is asked (strata_by_name, then the files themselves). It says no by
# itself to what it does not know, in two seconds: the start then goes on with llama.cpp.
# NemoChonk: Strata reads only the files its authors prepared, never the GGUF. Best first, GiB (same table as hub.rs)
ST_NEMO = (("Ultra", 47.22), ("Compact", 35.53))
# Qwen4-35B files Strata knows by name, with the GB of the first one: any other version starts as the closest of these
ST_QWEN4 = (("GSQ-RCO-IQ2_S", 13.4), ("UD-IQ3_XXS", 17.2), ("UD-IQ4_XS", 20.5), ("UD-Q4_K_M", 23.7),
            ("UD-Q4_K_XL", 24.7), ("UD-Q5_K_XL", 27.8), ("UD-Q6_K_XL", 30.5), ("UD-Q8_K_XL", 40.5))
ST_MEMORY = (r"out of memory|not enough (free |graphics |gpu |video )?memory|cudaErrorMemoryAllocation|"
             r"cannot allocate memory|allocation failed|too full for this start|requests at once do not fit")


# Does an engine know the model of this start? Told to the app with the end of the start, that shows it in the settings.
ENGINES_SAID: dict = {}
try:
    ENGINE_HINTS: dict = json.loads(os.environ.get("ENGINE_HINTS") or "{}")  # and what it had said the last time
except ValueError:
    ENGINE_HINTS = {}


def strata_env() -> dict:
    """The whole environment of Strata: its files stay in ST_HOME and the app's tokens never reach it."""
    keep = ("PATH", "HOME", "USER", "LANG", "LC_ALL", "TMPDIR", "LD_LIBRARY_PATH", "CUDA_VISIBLE_DEVICES",
            "NVIDIA_VISIBLE_DEVICES", "NVIDIA_DRIVER_CAPABILITIES")
    env = {k: os.environ[k] for k in keep if os.environ.get(k)}
    env.update(XDG_DATA_HOME=f"{ST_HOME}/share", XDG_STATE_HOME=f"{ST_HOME}/state", XDG_CONFIG_HOME=f"{ST_HOME}/config",
               XDG_CACHE_HOME=f"{ST_HOME}/cache", STRATA_BIN_DIR=f"{ST_HOME}/bin", PYTHONUNBUFFERED="1")
    return env


def ensure_strata() -> str:
    """Installs Strata's launcher once per machine; the engine for the GPU comes with the first model."""
    st = f"{ST_HOME}/bin/strata"
    if os.path.exists(st):
        return st
    t0 = time.time()
    log("Installo Strata su questa macchina (solo la prima volta)...")
    os.makedirs(ST_HOME, exist_ok=True)
    script = f"{ST_HOME}/install.sh"
    with urllib.request.urlopen(ST_INSTALL, timeout=60) as r:
        code = r.read()
    if hashlib.sha256(code).hexdigest() != ST_INSTALL_SHA256:
        raise RuntimeError("installazione Strata fallita: l'installatore non è quello verificato, non lo eseguo")
    with open(script, "wb") as f:
        f.write(code)
    res = subprocess.run(["sh", script], env=strata_env(), stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=1800)
    if res.returncode != 0 or not os.path.exists(st):
        raise RuntimeError("installazione Strata fallita: " + strata_error_line(res.stdout + "\n" + res.stderr))
    log(f"Strata installato in {int(time.time() - t0)}s.")
    return st


def strata_nemo_build(name: str, vram_mb: int, host_ram_gb: float) -> tuple[str, float, bool]:
    """Which of Strata's NemoChonk files: (build, GiB, does it fit GPU + RAM). The best one that fits; for an
    abliterated / uncensored model the same two files in the abliterated version."""
    budget = custom_weight_budget_gib(vram_mb / 1024.0) + ram_offload_budget_gib(host_ram_gb)
    build, gib = next(((b, g) for b, g in ST_NEMO if g <= budget), ST_NEMO[-1])
    free = re.search(r"ablit|uncensor|decensor|heretic|chips", name, re.I)
    return (f"CHiPS-{build}" if free else build), gib, gib <= budget


def strata_room(wanted: str, need_gib: float) -> float:
    """What Strata downloads and prepares is as big as the model: it stays for the next start of the same one
    (`wanted`) and goes when another needs the room. Gives back the GiB still needed for `wanted`."""
    shutil.rmtree(f"{ST_HOME}/in", ignore_errors=True)  # links: they would keep the space of deleted files
    mark = f"{ST_HOME}/daemon.txt"
    try:
        with open(mark, encoding="utf-8") as f:
            have = f.read()
    except OSError:
        have = ""
    here = sum(os.path.getsize(os.path.join(d, fn)) for d, _, files in os.walk(f"{ST_HOME}/data") for fn in files
               if os.path.isfile(os.path.join(d, fn))) / 1024 ** 3
    if wanted and have == wanted:
        need_gib = max(12.0, need_gib - here)
    elif here > 1 and shutil.disk_usage("/content").free / 1024 ** 3 < need_gib:
        shutil.rmtree(ST_HOME, ignore_errors=True)
        log(f"Tolti i file di Strata di un altro modello ({here:.0f} GB) per fare posto.")
    if wanted:
        os.makedirs(ST_HOME, exist_ok=True)
        with open(mark, "w", encoding="utf-8") as f:
            f.write(wanted)
    return need_gib


def strata_folder(alias: str, model_path: str, mmproj: str) -> str:
    """The parts of the model and its picture reader together in one folder, as Strata wants them. Links, not copies:
    gives back the first part."""
    d = f"{ST_HOME}/in/{re.sub(r'[^A-Za-z0-9._-]+', '-', alias)}"
    shutil.rmtree(d, ignore_errors=True)
    os.makedirs(d)
    names = {p: os.path.basename(p) for p in gguf_parts(model_path)}
    if mmproj:
        mm = os.path.basename(mmproj)
        names[mmproj] = mm if mm.startswith("mmproj-") else f"mmproj-{mm}"
    for src, name in names.items():
        real = os.path.realpath(src)
        try:
            os.link(real, f"{d}/{name}")
        except OSError:
            os.symlink(real, f"{d}/{name}")
    return f"{d}/{os.path.basename(model_path)}"


# Asked to the Strata that is installed: which of its models are these files? Every family has a module with its versions
# and the names of their files.
ST_ASK = """
import importlib, json, pkgutil, sys
import strata_control
mine, best = sys.argv[1:], None
for m in pkgutil.iter_modules(strata_control.__path__):
    if not m.name.endswith("_family"):
        continue
    try:
        x = importlib.import_module("strata_control." + m.name)
        builds = list(getattr(x, "ALL_BUILDS", None) or getattr(x, "BUILDS", None) or getattr(x, "MODEL_FILES", None) or ())
    except Exception:
        continue
    for b in builds:
        names = set()
        try:
            names |= {str(n).rsplit("/", 1)[-1] for n in x.files_of(b)}
        except Exception:
            pass
        main = (getattr(x, "MODEL_FILES", None) or {}).get(b)
        names |= {str(main).rsplit("/", 1)[-1]} if isinstance(main, str) else set()
        n = len(names & set(mine)) if mine[0] in names else 0
        if n and (best is None or n > best[2]):
            best = [x.FAMILY, b, n]
print("LIST=" + json.dumps(best))
"""


def strata_ask(names: list[str]) -> list | None:
    """[family, version] of the model with these files in the list of the installed Strata, or None."""
    py = sorted(glob.glob(f"{ST_HOME}/share/strata/terminal/*/python/bin/python3"))
    if not py:
        return None
    r = subprocess.run([py[-1], "-c", ST_ASK, *names], cwd=py[-1].split("/python/bin/")[0], env=strata_env(), capture_output=True, text=True, timeout=180)
    m = re.search(r"^LIST=(\[.*\])$", r.stdout or "", re.M)
    return json.loads(m.group(1))[:2] if m else None


def strata_by_name(files: list[str]) -> list[list[str]]:
    """A model of Strata's own list is asked for by its name, and its files are looked for in Strata's folder: the ones
    already here are put there (links, not copies), and it downloads what is missing (its draft). The list is the one of
    the Strata installed, that grows with every release: nothing to write here for a new model."""
    ensure_strata()
    known = strata_ask([os.path.basename(f) for f in files])
    if not known:
        return []
    d = f"{ST_HOME}/data/models/{known[0]}"
    os.makedirs(d, exist_ok=True)
    for src in files:
        at = f"{d}/{os.path.basename(src)}"
        if os.path.islink(at):
            os.remove(at)
        if not os.path.exists(at):
            os.symlink(os.path.realpath(src), at)
    log(f"Strata conosce questo modello ({known[1]}): uso i file già scaricati.")
    return [["--family", known[0], "--model", known[1]]]


def strata_sources(arch: str, model_path: str, label: str) -> list[list[str]]:
    """How to name the user's own files to Strata: by themselves (it knows the published versions), then, for a
    Qwen4-35B it has never seen, as a custom build of the closest version."""
    out = [["--model-path", model_path]]
    if arch == "qwen4exp" and model_path.endswith("-00001-of-00002.gguf"):
        try:
            blocks = int(read_gguf_meta(model_path).get("qwen4exp.block_count") or 0)
        except Exception:  # noqa: BLE001
            blocks = 0
        if blocks in (40, 41):  # 41 = with the draft layer in the file
            gb = os.path.getsize(model_path) / 1e9
            near = min(ST_QWEN4, key=lambda b: abs(b[1] - gb))[0]
            out.append(["--family", "qwen4-35b-a3b", "--model", near, "--custom-label", label, "--model-path", model_path])
    return out


def strata_progress(line: str) -> str:
    """What a line printed by `strata launch` says, in Italian ("" = nothing worth showing)."""
    n = lambda x: x.replace(".", ",")
    m = re.search(r"engine.*?(\d+)%", line, re.I)
    if m:
        return f"scarico il motore per questa GPU ({m[1]}%)"
    m = re.search(r"([\d.]+) of ([\d.]+) GB", line)
    if m and line.lstrip().startswith("Checking"):
        return f"controllo i file scaricati ({n(m[1])} di {n(m[2])} GB)"
    if m:
        what = "il lettore di immagini" if "picture reader" in line else "il modello"
        return f"scarico {what}: {n(m[1])} di {n(m[2])} GB"
    m = re.search(r"Loading the model\D*(\d+) s", line)
    if m:
        return f"carico il modello in memoria ({m[1]}s)"
    for pat, text in ((r"needs its own engine|Getting the one for", "scarico il motore per questa GPU"),
                      (r"files are complete|checking ", "controllo che i file del modello siano completi"),
                      (r"picture reader", "scarico il lettore di immagini"),
                      (r"draft layer", "preparo la parte che anticipa le parole"),
                      (r"^(Preparing|Packing|Indexing|Converting) |prepared files", "preparo i file del modello (solo la prima volta)"),
                      (r"Starting the engine", "accendo il motore e carico il modello in memoria")):
        if re.search(pat, line):
            return text
    return ""


def strata_error_line(text: str) -> str:
    """The line of Strata's output that says what went wrong."""
    lines = [ln.strip() for ln in text.splitlines() if ln.strip()]
    for pat in (r"^strata( installer)?: ", r"^\[X\]", r"(Error|error:|out of memory|cannot|could not|not supported)"):
        for ln in reversed(lines):
            if re.search(pat, ln):
                return re.sub(r"^(strata( installer)?: |\[X\] *)", "", ln)
    return lines[-1] if lines else "nessun messaggio"


def _strata_logs(since: float, limit: int = 6000) -> str:
    """The end of what the server and the engine wrote in their own logs after `since`."""
    out = []
    for d, _, files in os.walk(f"{ST_HOME}/state"):
        for fn in files:
            p = os.path.join(d, fn)
            try:
                if fn.endswith(".log") and os.path.getmtime(p) >= since:
                    with open(p, encoding="utf-8", errors="replace") as f:
                        out.append(f"--- {fn}\n{f.read()[-limit:]}")
            except OSError:
                pass
    return "\n".join(out)


def strata_running(asked_ctx: int) -> tuple[int, int]:
    """(context, requests at the same time) as the running server says."""
    try:
        req = urllib.request.Request(f"http://127.0.0.1:{PORT}/props", headers={"Authorization": f"Bearer {API_KEY}"})
        with urllib.request.urlopen(req, timeout=20) as r:
            props = json.load(r)
        return int((props.get("default_generation_settings") or {}).get("n_ctx") or asked_ctx), max(1, int(props.get("total_slots") or 1))
    except Exception:  # noqa: BLE001
        return asked_ctx, 1


# What does not fit the RAM is read from the disk at every token: five times slower (DeepSeek-V4.1 on an A100: 2 tokens a
# second instead of 9, for one GB). These give memory back, the least painful first.
ST_LIGHTER = ({}, {"slots": 1}, {"slots": 1, "draft": False})
ST_NO_ROOM = r"do not all fit the RAM"


def strata_said(since: float) -> str:
    """What the engine has written since then: it says at once how it shares out the memory."""
    logs = [p for p in glob.glob(f"{ST_HOME}/state/strata/launch/*.engine.log") if os.path.getmtime(p) >= since]
    if not logs:
        return ""
    with open(max(logs, key=os.path.getmtime), encoding="utf-8", errors="replace") as f:
        return f.read().split("engine started")[-1]


def try_launch_strata(st: str, source: list[str], alias: str, ctx: int, slots: int, vision: str, draft: bool, wait_s: float, picky: bool = False, own_gb: float = 0.0) -> tuple[bool, str]:
    """`strata launch` on PORT (it downloads what is missing, starts and returns); ok once a first answer is generated.
    `slots` = requests at the same time, 0 = as many as Strata finds right for this GPU. `picky`: a model that does not
    all fit the memory is not waited for, there is a lighter way to try. `own_gb`: the files of the model that are here
    already; if it begins to download them again it is stopped."""
    for pat in ("llama-server", FT_PATTERN, ST_PATTERN):
        force_kill_pattern(pat, wait_s=3.0)
    env = strata_env()
    # the name the app knows this model by: the other devices read it from /v1/models
    conf = f"{ST_HOME}/config/strata"
    os.makedirs(conf, exist_ok=True)
    with open(f"{conf}/run-defaults.json", "w", encoding="utf-8") as f:
        json.dump({"aliases": [alias]}, f)
    cmd = [st, "launch", *source, "--context", str(ctx), "--vision", vision, "--access", "local", "--port", PORT,
           "--api-key", API_KEY, "--data-dir", f"{ST_HOME}/data", "--yes", "--no-tui", "--restart"]
    if slots:
        cmd += ["--parallel", str(slots)]
    if not draft:
        cmd += ["--mtp", "off"]
    log(f"Avvio Strata: contesto={ctx} token...")
    t0 = last_said = time.time()
    said = ""
    with open("/content/llama.log", "w", encoding="utf-8") as lf:
        proc = subprocess.Popen(cmd, env=env, stdin=subprocess.DEVNULL, stdout=lf, stderr=subprocess.STDOUT, start_new_session=True)
    try:
        with open("/content/llama.log", encoding="utf-8", errors="replace") as out:
            while proc.poll() is None and time.time() - t0 < wait_s:
                chunk = out.read(65536)
                now = next((s for s in map(strata_progress, reversed(re.split(r"[\r\n]+", chunk))) if s), said) if chunk else said
                # a new phase is said at once, the numbers of the same one every now and then
                pause = 60 if now == said else 12 if now.split(" ")[:3] == said.split(" ")[:3] else 0
                if now and time.time() - last_said >= pause:
                    log(f"Strata: {now}...")
                    said, last_said = now, time.time()
                again = re.search(r"scarico il modello: ([\d,]+) di ([\d,]+) GB", now) if own_gb else None
                if again and float(again[2].replace(",", ".")) - float(again[1].replace(",", ".")) > own_gb / 2:
                    force_kill_pattern(ST_PATTERN, wait_s=5.0)
                    return False, "strata: not these files"
                if picky and re.search(ST_NO_ROOM, strata_said(t0)):
                    force_kill_pattern(ST_PATTERN, wait_s=5.0)
                    return False, "strata: no room"
                time.sleep(2)
    finally:
        if proc.poll() is None:
            try:
                os.killpg(proc.pid, 9)
            except OSError:
                pass
            try:
                proc.wait(timeout=5)
            except Exception:
                pass
    err = ""
    if proc.poll() is None:
        err = f"strata: troppo lento, fermato dopo {int(wait_s / 60)} minuti"
    elif proc.returncode == 0:
        # it can end well without a server (no engine for this GPU): only an answer counts
        try:
            body = json.dumps({"model": alias, "messages": [{"role": "user", "content": "Say OK"}], "max_tokens": 4, "temperature": 0.0}).encode()
            req = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/chat/completions", data=body,
                                         headers={"Authorization": f"Bearer {API_KEY}", "Content-Type": "application/json"})
            with urllib.request.urlopen(req, timeout=600) as r:
                if r.status == 200 and '"choices"' in r.read().decode("utf-8", "replace"):
                    # the heartbeat watchdog starts this same command again if the server dies
                    with open("/content/llama_cmd.json", "w", encoding="utf-8") as cf:
                        json.dump({"cmd": ["env", "-i", *(f"{k}={v}" for k, v in env.items()), *cmd], "ld_library_path": ""}, cf)
                    log(f"Strata pronto in {int(time.time() - t0)}s.")
                    return True, ""
            err = "strata: nessuna risposta al primo test"
        except Exception as exc:  # noqa: BLE001
            err = f"strata: il primo test non è riuscito ({exc})"
    try:
        with open("/content/llama.log", encoding="utf-8", errors="replace") as f:
            tail = f.read()[-20000:]
    except OSError:
        tail = ""
    text = f"{_strata_logs(t0)}\n{tail}\n{err}".replace(API_KEY, "***")
    try:
        # llama.cpp writes llama.log next: keep Strata's messages for later
        with open("/content/strata_error.log", "w", encoding="utf-8") as ef:
            ef.write(text)
    except OSError:
        pass
    force_kill_pattern(ST_PATTERN, wait_s=5.0)
    return False, text


def run_strata(sources: list[list[str]], alias: str, ctxs: list[int], slots: int, vision: str, manual: bool, draft: bool, own_gb: float = 0.0) -> tuple[int, int] | None:
    """Starts Strata with the first of `sources` it accepts and the first of `ctxs` that fits (`manual`: only the one
    chosen by hand). Gives back (context, requests at the same time), or None: the caller goes on with llama.cpp."""
    t_end = time.time() + 3000
    sources, ctxs = list(sources), list(ctxs[:1] if manual else ctxs)
    # what was chosen by hand stays; and the last time on this GPU says from where to begin
    lighter = [x for x in ST_LIGHTER if not ("slots" in x and slots) and not ("draft" in x and not draft)]
    lighter = lighter[min(ENGINE_HINTS.get("strata_light", 0), len(lighter) - 1):]
    try:
        st = ensure_strata()
        while time.time() < t_end:
            light = lighter[0]
            ok, err = try_launch_strata(st, sources[0], alias, ctxs[0], light.get("slots", slots), vision, light.get("draft", draft), max(300.0, t_end - time.time()), len(lighter) > 1, own_gb if len(sources) > 1 else 0.0)
            if err == "strata: not these files":
                log("Strata vuole riscaricare il modello da capo: gli do i file che ci sono già in un altro modo.")
                shutil.rmtree(f"{ST_HOME}/data/models/{sources.pop(0)[1]}", ignore_errors=True)
                continue
            if err == "strata: no room":
                lighter.pop(0)
                log("Per poco il modello non entra tutto in memoria, e leggerlo dal disco lo renderebbe molto lento: riprovo " +
                    ("senza il modello aiutante." if "draft" in lighter[0] else "con una conversazione alla volta."))
                continue
            if ok:
                ENGINES_SAID["strata_light"] = ST_LIGHTER.index(light)
                ctx, n = strata_running(ctxs[0])
                ENGINES_SAID["strata"] = True
                log(f"Avviato con successo con Strata a contesto={ctx} token{f' · {n} conversazioni in parallelo' if n > 1 else ''}!")
                return ctx, n
            why = strata_error_line(err)[:300]
            if len(sources) > 1 and "cannot be used as they are" in err:
                sources.pop(0)
                log("Strata non conosce questa versione del modello: riprovo trattandola come la più simile fra le sue.")
            elif vision != "off" and re.search(r"picture reader|mmproj|vision encoder", why, re.I):
                vision = "off"
                log(f"Strata: problema con il lettore di immagini ({why}): riprovo con solo testo.")
            elif len(ctxs) > 1 and re.search(ST_MEMORY, err, re.I):
                log(f"Strata non parte a contesto={ctxs.pop(0)} ({why}): riprovo con {ctxs[0]}.")
            else:
                if "cannot be used as they are" in err:
                    ENGINES_SAID["strata"] = False
                log(f"Strata non partito: {why} (log completo in /content/strata_error.log)")
                if manual and re.search(ST_MEMORY, err, re.I):
                    log("Contesto scelto a mano: non lo riduco. Abbassalo nelle impostazioni del modello o attiva «Se il contesto scelto non entra, riducilo da solo».")
                break
    except Exception as exc:  # noqa: BLE001
        log(f"Strata non disponibile su questa macchina ({str(exc)[:300]})")
    return None


def gguf_parts(model_path: str) -> list[str]:
    """The files of a GGUF model: itself, or all its split parts (…-00001-of-00003.gguf …) that are there."""
    m = re.search(r"-\d{5}-of-(\d{5})\.gguf$", model_path)
    if not m:
        return [model_path]
    parts = [f"{model_path[: m.start()]}-{i:05d}-of-{m.group(1)}.gguf" for i in range(1, int(m.group(1)) + 1)]
    return [p for p in parts if os.path.exists(p)]


def gguf_look(head: bytes) -> dict:
    """What a GGUF says of itself at its beginning, as far as `head` goes: {"tensors": how many, "names": the ones read,
    "cut": there is more, key: number or text}. Empty = it is not a GGUF."""
    import struct
    if head[:4] != b"GGUF":
        return {}
    size = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
    form = {0: "<B", 1: "<b", 2: "<H", 3: "<h", 4: "<I", 5: "<i", 6: "<f", 7: "<?", 10: "<Q", 11: "<q", 12: "<d"}
    at = 24
    out: dict = {"names": [], "cut": True}

    def num(f):
        nonlocal at
        v = struct.unpack_from(f, head, at)[0]
        at += struct.calcsize(f)
        return v

    def text():
        nonlocal at
        n = num("<Q")
        if at + n > len(head):
            raise struct.error("cut")
        at += n
        return head[at - n:at].decode("utf-8", "replace")

    try:
        out["tensors"], n_kv = struct.unpack_from("<QQ", head, 8)
        for _ in range(n_kv):
            key, t = text(), num("<I")
            if t == 8:
                out[key] = text()
            elif t == 9:
                et, n = num("<I"), num("<Q")
                if et == 8:
                    for _ in range(n):
                        text()
                else:
                    at += size[et] * n
            else:
                out[key] = num(form[t])
        for _ in range(out["tensors"]):
            name, dims = text(), num("<I")
            at += 8 * dims + 12
            out["names"].append(name)
        out["cut"] = False
    except (struct.error, KeyError, IndexError):
        pass
    return out


def repo_look(repo_id: str, file: str, names: bool = False) -> dict:
    """`gguf_look` of a file that is still in its repository: only its beginning is read (`names`: until all its tensors)."""
    head = {"Authorization": f"Bearer {os.environ['HF_TOKEN']}"} if os.environ.get("HF_TOKEN") else {}
    look: dict = {}
    for size in (1 << 20, 16 << 20, 96 << 20):
        try:
            url = f"https://huggingface.co/{repo_id}/resolve/main/{urllib.parse.quote(file)}"
            with urllib.request.urlopen(urllib.request.Request(url, headers={**head, "Range": f"bytes=0-{size - 1}"}), timeout=60) as r:
                look = gguf_look(r.read(size))
        except Exception:  # noqa: BLE001
            return look
        if not (names and look.get("cut")):
            break
    return look


def is_piece(look: dict) -> bool:
    """A file that is not a model by itself, whatever its name: a part of one, or something that goes with it."""
    return bool(look) and (int(look.get("split.no") or 0) > 0 or look.get("general.architecture", "") in ("", "clip", "imatrix", "adapter", "controlvector"))


def other_files(repo_id: str, files: list, versions: list) -> list[tuple[str, int, dict]]:
    """The GGUF files of the repository that are no version of the model: (file, bytes, what each says of itself)."""
    from concurrent.futures import ThreadPoolExecutor
    taken = {f for q in versions for f in q["files"]}
    rest = [(str(f.get("path")), int(f.get("size") or 0)) for f in files]
    rest = [(p, n) for p, n in rest if p.lower().endswith(".gguf") and p not in taken and not re.search(r"-\d{5}-of-\d{5}\.gguf$", p, re.I) and "mmproj" not in p.lower()]
    rest = sorted(rest, key=lambda x: x[1])[:24]
    with ThreadPoolExecutor(8) as pool:
        return [(p, n, look) for (p, n), look in zip(rest, pool.map(lambda x: repo_look(repo_id, x[0]), rest))]


def next_part(others: list, model_file: str) -> tuple[str, int, dict] | None:
    """The part that comes after the ones of this version, kept once for all of them beside them (the Engram tables of
    DeepSeek-V4.1 say "I am number 6 of 6"). More than one that can be it: the smallest."""
    m = re.search(r"-of-(\d{5})\.gguf$", model_file)
    mine = int(m.group(1)) if m else 1
    found = [o for o in others if int(o[2].get("split.no") or 0) >= mine]
    return min(found, key=lambda o: o[1]) if found else None


def part_with(repo_id: str, others: list, tensor: str) -> tuple[str, int, dict] | None:
    """The file that holds a tensor the engine has not found in the model."""
    for p, n, look in others:
        if look.get("cut"):
            look = repo_look(repo_id, p, names=True)
        if tensor in look.get("names", []):
            return p, n, look
    return None


def gguf_has(paths: list[str], tensor: str) -> bool:
    """Is this tensor in one of the files? Their names are at the beginning, before the weights."""
    needle = tensor.encode()
    for p in paths:
        try:
            with open(p, "rb") as f:
                overlap = b""
                read_total = 0
                while read_total < 64 * 1024 * 1024:
                    chunk = f.read(1024 * 1024)
                    if not chunk:
                        break
                    read_total += len(chunk)
                    if needle in (overlap + chunk):
                        return True
                    overlap = chunk[-len(needle):] if len(needle) < len(chunk) else chunk
        except OSError:
            continue
    return False


def repo_files(repo_id: str) -> list:
    """The files of a repository with their size; empty when Hugging Face does not answer."""
    head = {"Authorization": f"Bearer {os.environ['HF_TOKEN']}"} if os.environ.get("HF_TOKEN") else {}
    try:
        req = urllib.request.Request(f"https://huggingface.co/api/models/{repo_id}/tree/main?recursive=true", headers=head)
        with urllib.request.urlopen(req, timeout=30) as r:
            return [f for f in json.load(r) if isinstance(f, dict)]
    except Exception:  # noqa: BLE001
        return []


def gguf_total_gib(model_path: str) -> float:
    """Size of a GGUF model with all its split parts."""
    return sum(os.path.getsize(p) for p in gguf_parts(model_path) if os.path.exists(p)) / 1024 ** 3


def cpu_moe_steps(model_path: str) -> list[int]:
    """How many MoE layers to keep in RAM, in increasing order, when llama.cpp's own --fit can't be used
    (it refuses to run when other tensors are already placed by hand, e.g. Qwen4's Engram on the CPU)."""
    try:
        meta = read_gguf_meta(model_path)
        arch = meta.get("general.architecture", "")
        blocks = int(meta.get(f"{arch}.block_count") or 0)
    except Exception:
        blocks = 0
    if blocks <= 0:
        return []
    try:
        vram_gib = int(subprocess.run(["nvidia-smi", "--query-gpu=memory.total", "--format=csv,noheader,nounits"],
                                      capture_output=True, text=True, timeout=20).stdout.split()[0]) / 1024
    except Exception:
        vram_gib = 15.0
    size = gguf_total_gib(model_path)
    experts = size * 0.9
    room = vram_gib * 0.7 - size * 0.1  # what is left on the GPU for experts after the rest and the context
    first = max(1, min(blocks, int((size * 0.9 - max(0.0, room)) / max(experts, 0.1) * blocks + 0.999)))
    step = max(2, blocks // 8)
    out = list(range(first, blocks, step)) + [blocks]
    return out


def failure_reason(tail: str) -> str:
    """The line of llama-server's log that says why it stopped (not the last one: that is often a warning,
    a stack address or a generic "exiting due to model loading error")."""
    skip = ("exiting due to", "warnings.warn", "resource_tracker", "unused tensor", "llama-server(+", ".so(", "[0x")
    lines = [ln.strip() for ln in tail.splitlines() if ln.strip() and not any(k in ln for k in skip)]
    for keys in (("out of memory", "failed to allocate", "unable to allocate"), ("unknown model architecture", "unsupported", "not supported", "invalid argument"),
                 ("error", "failed", "assert", "exception", "fallito")):
        for ln in lines:
            if any(k in ln.lower() for k in keys):
                return re.sub(r"^[\d.]+ [A-Z] ", "", ln)[:240]
    return lines[-1][:240] if lines else "nessun messaggio da llama-server"


def split_size_gib(model_path: str) -> float:
    """Size of a GGUF, all its parts together."""
    try:
        stem = re.sub(r"-\d{5}-of-\d{5}\.gguf$", "", os.path.basename(model_path))
        d = os.path.dirname(model_path)
        return sum(os.path.getsize(os.path.join(d, f)) for f in os.listdir(d) if f.startswith(stem) and f.endswith(".gguf")) / 1024 ** 3
    except OSError:
        return 0.0


def total_ram_gib() -> float:
    try:
        with open("/proc/meminfo", encoding="utf-8") as f:
            return int(next(ln for ln in f if ln.startswith("MemTotal:")).split()[1]) / 1024 ** 2
    except (OSError, StopIteration, ValueError):
        return 0.0


def prompt_cache_mib(ram_gib: float, model_gib: float) -> int:
    """RAM where llama-server keeps the conversations that are not on the GPU at the moment (a long one takes 2-4 GB).
    Its default is 8 GiB, too little for a few long chats: they get thrown away and read again from the start.
    Counted as if the whole model stayed in RAM too (some do, in part). 0 = keep the default: never less than it."""
    mib = int((ram_gib - model_gib - 6.0) * 0.7 * 1024)
    return min(mib, 24576) if mib > 8192 else 0


def steady_args(model_path: str, extra_args: list[str]) -> list[str]:
    """The makers choose the temperature for the whole model. With three bits or less for each number the small mistakes
    become words that do not belong there (seen: Chinese in an Italian answer): fewer unlikely words. What the user
    chooses in the app comes with each request and still wins."""
    bits = re.findall(r"(?i)(?:^|[-_.])T?I?Q(\d+)(?=[-_.]|$)", os.path.basename(model_path))
    if not bits or int(bits[-1]) > 3:
        return []
    try:
        own = extra_args[extra_args.index("--temp") + 1] if "--temp" in extra_args else read_gguf_meta(model_path).get("general.sampling.temp")
        own = float(own) if own is not None else 0.8
    except Exception:
        own = 0.8
    return ["--temp", str(round(min(own, 0.7), 2)), "--min-p", "0.05"]


def try_launch_llama(
    model_path: str,
    ldd_env: dict[str, str],
    ctx: int,
    cache_k: str,
    cache_v: str,
    batch: int,
    ubatch: int,
    alias: str = "model",
    extra_args: list[str] | None = None,
    llama_bin: str = "/content/llama/llama-server",
    parallel: int = 1,
    auto_fit: bool = False,
) -> tuple[bool, str]:
    force_kill_pattern("llama-server", wait_s=2.0)

    cmd = [
        llama_bin,
        "-m",
        model_path,
        "--alias",
        alias,
        "--host",
        "127.0.0.1",
        "--port",
        PORT,
    ]
    hand_placed = any(a in ("-ot", "--override-tensor", "--n-cpu-moe", "-ncmoe") for a in (extra_args or []))
    if auto_fit and hand_placed and not any(a in ("--n-cpu-moe", "-ncmoe") for a in (extra_args or [])):
        # --fit aborts when tensors are already placed by hand: put whole MoE layers in RAM ourselves, from the
        # estimate up, until the model loads (an out-of-memory error comes within seconds)
        steps = cpu_moe_steps(model_path)
        last = (False, "nessuna stima possibile")
        for n in steps:
            log(f"Esperti MoE di {n} strati nella RAM (il resto sulla GPU)...")
            last = try_launch_llama(model_path, ldd_env, ctx, cache_k, cache_v, batch, ubatch, alias,
                                    [*(extra_args or []), "--n-cpu-moe", str(n),
                                     *([] if any(a == "--load-mode" for a in (extra_args or [])) else ["--load-mode", "none"])],
                                    llama_bin, parallel, auto_fit=False)
            if last[0]:
                return last
            low = last[1].lower()
            if not any(k in low for k in ("out of memory", "failed to allocate", "unable to allocate")):
                break
        return last
    if auto_fit and not hand_placed:
        # Unlock llama.cpp's native VRAM/RAM auto-fitter (requires omitting explicit -ngl 99)
        cmd.extend(["--fit", "on", "--fit-target", "512"])
        if not any(a == "--load-mode" for a in (extra_args or [])):
            # Experts placed in RAM: read them into normal memory instead of mmap. With mmap a model as big as the
            # RAM (50 GB on a 51 GB T4) is read from disk over and over while loading (measured: > 8 min).
            cmd.extend(["--load-mode", "none"])
    else:
        cmd.extend(["-ngl", "99"])
    cmd.extend([
        "-np",
        str(parallel),
        "-b",
        str(batch),
        "-ub",
        str(ubatch),
        "-fa",
        "on",
        "-ctk",
        cache_k,
        "-ctv",
        cache_v,
        "-c",
        str(ctx),
        "--jinja",
        "--api-key",
        API_KEY,
    ])
    if parallel > 1:
        # One shared KV pool: every conversation can still grow to the full context, several devices can
        # generate at the same time instead of queueing behind each other.
        cmd.append("--kv-unified")
    if extra_args:
        cmd.extend(extra_args)
    cmd.extend(steady_args(model_path, extra_args or []))
    cram = prompt_cache_mib(total_ram_gib(), split_size_gib(model_path))
    if cram:
        cmd.extend(["--cache-ram", str(cram)])

    with open("/content/llama.log", "w", encoding="utf-8") as llama_log_f:
        llama_proc = subprocess.Popen(
            cmd,
            env=ldd_env,
            stdin=subprocess.DEVNULL,
            stdout=llama_log_f,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

    log(f"Caricamento in VRAM: contesto={ctx} token, kv={cache_k}/{cache_v}...")
    healthy = False
    # Big models are read from the VM disk (~200 MB/s): 3 min base + ~6 s per GB of the file (all split parts),
    # so a 50 GB model is not killed halfway through loading and retried with a smaller context.
    model_gb = split_size_gib(model_path)
    wait_steps = int(min(1500, 180 + model_gb * 6) / 2)
    for i in range(wait_steps):
        if llama_proc.poll() is not None:
            with open("/content/llama.log", encoding="utf-8", errors="replace") as f:
                tail = f.read()[-6000:]
            return False, tail
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{PORT}/health", timeout=2) as resp:
                if resp.status == 200:
                    healthy = True
                    break
        except Exception:
            pass
        if i % 5 == 0 and i > 0:
            log(f"Attendere caricamento in VRAM... ({i * 2}s)")
        time.sleep(2)

    if not healthy:
        force_kill_pattern("llama-server", wait_s=2.0)
        return False, "Timeout attesa /health"

    # Real inference smoke test: verify llama-server actually generates tokens without CUDA OOM / segfault!
    try:
        smoke_payload = json.dumps(
            {
                "model": alias,
                "messages": [{"role": "user", "content": "Say OK"}],
                "max_tokens": 4,
                "temperature": 0.0,
                "stream": False,
            }
        ).encode("utf-8")
        smoke_req = urllib.request.Request(
            f"http://127.0.0.1:{PORT}/v1/chat/completions",
            data=smoke_payload,
            headers={
                "Authorization": f"Bearer {API_KEY}",
                "Content-Type": "application/json",
            },
            method="POST",
        )
        # Run the request in a thread so a slow first inference (CUDA kernel JIT, minutes on a cold T4) is
        # reported as progress instead of being killed after a fixed 45 s and retried forever.
        smoke_res: dict = {}

        def _smoke() -> None:
            try:
                with urllib.request.urlopen(smoke_req, timeout=600) as sresp:
                    smoke_res["status"] = sresp.status
                    smoke_res["body"] = sresp.read().decode("utf-8", errors="replace")
            except Exception as exc:  # noqa: BLE001
                smoke_res["error"] = exc

        th = threading.Thread(target=_smoke, daemon=True)
        t_smoke = time.time()
        th.start()
        warned = False
        while th.is_alive() and time.time() - t_smoke < 600:
            th.join(timeout=10)
            if llama_proc.poll() is not None:
                raise RuntimeError("llama-server terminato durante il primo test di inferenza")
            waited = time.time() - t_smoke
            if th.is_alive() and waited >= 20:
                if not warned:
                    log("Prima esecuzione su questa GPU: compilazione dei kernel CUDA (1–3 min, solo la prima volta)...")
                    warned = True
                elif int(waited) % 30 < 10:
                    log(f"Compilazione kernel CUDA in corso... ({int(waited)}s)")
        if th.is_alive():
            raise RuntimeError("timeout (10 min) del primo test di inferenza")
        if "error" in smoke_res:
            raise smoke_res["error"]
        if smoke_res.get("status") != 200 or '"choices"' not in smoke_res.get("body", ""):
            raise RuntimeError(f"Smoke test HTTP {smoke_res.get('status')}: {smoke_res.get('body', '')[:200]}")
        if warned:
            log(f"Kernel CUDA pronti in {int(time.time() - t_smoke)}s (in cache per i prossimi avvii).")
        if llama_proc.poll() is not None:
            raise RuntimeError("llama-server terminato subito dopo il test di inferenza")
        try:
            with open("/content/llama_cmd.json", "w", encoding="utf-8") as cf:
                json.dump({"cmd": cmd, "ld_library_path": ldd_env.get("LD_LIBRARY_PATH", "")}, cf)
        except Exception:
            pass
        return True, ""
    except Exception as smoke_exc:
        with open("/content/llama.log", encoding="utf-8", errors="replace") as f:
            tail = f.read()[-6000:]
        force_kill_pattern("llama-server", wait_s=2.0)
        return False, f"Smoke test inferenza fallito ({smoke_exc})\n{tail}"


def _wait_cf_dns_authoritative(tunnel_url: str, max_wait: float = 25.0) -> bool:
    """Wait until Cloudflare's authoritative NS publishes the quick-tunnel A record (RD=0).
    Avoids querying recursive resolvers too early and poisoning them with a 60s NXDOMAIN cache."""
    try:
        import random
        import socket
        import struct

        host = tunnel_url.replace("https://", "").replace("http://", "").split("/", 1)[0].strip()
        if not host:
            return False
        ns_ips = []
        for ns_name in ("kevin.ns.cloudflare.com", "dana.ns.cloudflare.com"):
            try:
                ns_ips.append(socket.gethostbyname(ns_name))
            except Exception:
                pass
        if not ns_ips:
            time.sleep(10.0)
            return False
        qname = b"".join(bytes([len(p)]) + p.encode("ascii") for p in host.split(".")) + b"\x00"
        deadline = time.time() + max_wait
        udp_any_reply = False
        while time.time() < deadline:
            for ip in ns_ips:
                try:
                    tid = random.randint(0, 65535)
                    pkt = struct.pack("!HHHHHH", tid, 0x0000, 1, 0, 0, 0) + qname + struct.pack("!HH", 1, 1)
                    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
                    s.settimeout(2.5)
                    try:
                        s.sendto(pkt, (ip, 53))
                        resp, _ = s.recvfrom(512)
                    finally:
                        s.close()
                    if len(resp) >= 12 and struct.unpack("!H", resp[:2])[0] == tid:
                        udp_any_reply = True
                        rcode = resp[3] & 0x0F
                        ancount = struct.unpack("!H", resp[6:8])[0]
                        if rcode == 0 and ancount > 0:
                            time.sleep(1.5)
                            return True
                except Exception:
                    pass
            if not udp_any_reply:
                time.sleep(10.0)
                return False
            time.sleep(1.5)
    except Exception:
        time.sleep(10.0)
    return False


_ACTIVE_STOP_METRICS: threading.Event | None = None


def main() -> None:
    try:
        _main()
    finally:
        if _ACTIVE_STOP_METRICS is not None:
            _ACTIVE_STOP_METRICS.set()


def _main() -> None:
    ts_start_bg(log)  # Tailscale (if on) joins while the model loads
    try:
        smi = run_checked(["nvidia-smi", "--query-gpu=name,memory.total", "--format=csv,noheader"]).splitlines()[0]
    except Exception as exc:
        raise RuntimeError("Nessuna GPU rilevata sulla VM Colab.") from exc

    gpu_name, vram_str = [x.strip() for x in smi.split(",")]
    vram_mb = int(vram_str.split()[0])
    host_ram_gb = 12.7
    try:
        with open("/proc/meminfo", encoding="utf-8") as mf:
            for ln in mf:
                if ln.startswith("MemTotal:"):
                    host_ram_gb = int(ln.split()[1]) / (1024 * 1024)
                    break
    except Exception:
        pass
    log(f"GPU rilevata: {gpu_name} ({vram_mb} MB VRAM · {host_ram_gb:.1f} GB RAM)")
    global PARALLEL_SLOTS
    PARALLEL_SLOTS = parallel_slots_for(vram_mb)
    global _ACTIVE_STOP_METRICS
    _stop_metrics = start_metrics_streamer(1.0)
    _ACTIVE_STOP_METRICS = _stop_metrics

    for pat in ("ComfyUI/main.py", "gradio_qwen_ui.py", "llama-server", FT_PATTERN, ST_PATTERN, "cloudflared"):
        force_kill_pattern(pat, wait_s=2.0)
    for stale_file in ("/content/comfy_runtime.json", "/content/comfy_cmd.json", "/content/llama_cmd.json", "/content/cf.log"):
        try:
            if os.path.exists(stale_file):
                os.remove(stale_file)
        except OSError:
            pass
    time.sleep(1.0)

    llm_model = (os.environ.get("LLM_MODEL") or os.environ.get("COLAB_LLM_MODE") or "qwen4").strip().lower()
    try:
        MS = json.loads(os.environ.get("MODEL_SETTINGS", "") or "{}")  # manual settings saved in the app (like LM Studio)
    except Exception:
        MS = {}
    if MS.get("slots"):
        PARALLEL_SLOTS = max(1, int(MS["slots"]))
    # "Use the RAM too" (model settings): MoE experts that don't fit the GPU go to the machine RAM
    # Motore: "gpu" (llama.cpp, all on the GPU) · "ram" (llama.cpp, experts that don't fit go to the RAM) ·
    # "freetoken" · "strata" · nothing = Automatico, which the app resolves for this GPU in AUTO_ENGINE
    engine = str(MS.get("engine") or "").lower()
    if not engine and not MS.get("useRam") and not MS.get("cpuMoe"):
        engine = str(os.environ.get("AUTO_ENGINE") or "").lower()
    use_ram = (bool(MS.get("useRam")) or engine in ("ram", "freetoken", "strata")) and not MS.get("cpuMoe") and engine != "gpu"
    if engine == "gpu":
        log("Motore: llama.cpp tutto sulla GPU.")
    if engine in ("gpu", "ram"):
        engine = ""  # both are llama.cpp; use_ram tells them apart
    if engine == "freetoken":
        log("Motore scelto: FreeToken (esperti MoE nella RAM, i più usati in cache sulla GPU). Se non parte, torno a llama.cpp.")
    elif engine == "strata":
        log("Motore scelto: Strata (esperti MoE divisi fra GPU, RAM e disco). Se non parte, torno a llama.cpp.")
    elif use_ram:
        log(f"Uso anche la RAM della macchina: fino a ~{ram_offload_budget_gib(host_ram_gb):.0f} GB di esperti MoE in RAM (più lento, ma entrano modelli e contesti più grandi).")
    if MS:
        log("Impostazioni manuali: " + ", ".join(f"{k}={v}" for k, v in MS.items() if k not in ("id", "updatedAt", "deleted")))
    extra_args: list[str] = []
    engram_gib = 0.0  # Engram of a downloaded model kept in RAM (custom models only)
    spec_args: list[str] = []
    files_to_download: list[str] = []
    draft_filename: str = ""
    mmproj_filename: str = ""
    st_arch = "qwen4exp"  # architecture of the model, for Strata
    st_nemo = ("", 0.0, False)  # its own NemoChonk files: (build, GiB, do they fit)

    if llm_model == "qwen4":
        model_alias = "qwen4-35b-a3b"
        repo_id = "unsloth/Qwen4-35B-A3B-GGUF"
        mmproj_filename = "mmproj-F16.gguf" if vram_mb < 20000 else "mmproj-BF16.gguf"
        llama_dir = "/content/llama-b13045"
        llama_label = "llama.cpp b13045 (CUDA 12.8 · Qwen4 MoE + Engram + MTP)"
        llama_url = "https://github.com/ggml-org/llama.cpp/releases/download/b13045/llama-b13045-bin-ubuntu-cuda-12.8-x64.tar.gz"
        cudart_url = "https://github.com/ggml-org/llama.cpp/releases/download/b13045/cudart-llama-b13045-bin-ubuntu-cuda-12.8-x64.tar.gz"
        extra_args = ["--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.0", "--reasoning-preserve"]
        spec_args = ["--spec-type", "draft-mtp", "--spec-draft-n-max", "2"]
        engram_offload_args = ["-ot", "per_layer_token_embd=CPU"]
        if host_ram_gb < 30.0:
            # Solo su T4 Standard (12.7 GB RAM) usa lazy mmap da disco per evitare OOM;
            # su A100 (83 GB), L4 (53 GB) e T4 High-RAM (51 GB) precarica sequenzialmente in RAM per zero lag al 1° prompt.
            engram_offload_args = ["--load-mode", "mmap", "--lazy-mode", "on", *engram_offload_args]
        if vram_mb >= 70000:
            files_to_download = [
                "UD-Q8_K_XL/Qwen4-35B-A3B-UD-Q8_K_XL-00001-of-00002.gguf",
                "UD-Q8_K_XL/Qwen4-35B-A3B-UD-Q8_K_XL-00002-of-00002.gguf",
            ]
            candidates = [
                (524288, "q8_0", "q8_0", 2048, 512),
                (262144, "q8_0", "q8_0", 2048, 512),
                (131072, "q8_0", "q8_0", 2048, 512),
            ]
        elif vram_mb >= 38000:
            files_to_download = [
                "UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf",
                "UD-Q4_K_XL/Qwen4-35B-A3B-UD-Q4_K_XL-00002-of-00002.gguf",
            ]
            extra_args.extend(engram_offload_args)
            candidates = [
                (524288, "q8_0", "q8_0", 2048, 512),
                (262144, "q8_0", "q8_0", 2048, 512),
                (196608, "q8_0", "q8_0", 2048, 512),
                (131072, "q8_0", "q8_0", 2048, 512),
                (65536, "q8_0", "q4_0", 2048, 512),
            ]
        elif vram_mb >= 20000:
            files_to_download = [
                "UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf",
                "UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf",
            ]
            extra_args.extend(engram_offload_args)
            candidates = [
                (196608, "q8_0", "q4_0", 1024, 512),
                (131072, "q8_0", "q4_0", 1024, 512),
                (98304, "q8_0", "q4_0", 1024, 512),
                (65536, "q8_0", "q4_0", 1024, 512),
                (32768, "q8_0", "q4_0", 1024, 512),
            ]
        elif vram_mb >= 14000:
            files_to_download = [
                "UD-IQ2_XS/Qwen4-35B-A3B-UD-IQ2_XS-00001-of-00002.gguf",
                "UD-IQ2_XS/Qwen4-35B-A3B-UD-IQ2_XS-00002-of-00002.gguf",
            ]
            extra_args.extend(engram_offload_args)
            candidates = [
                (131072, "q8_0", "q4_0", 1024, 512),
                (98304, "q8_0", "q4_0", 1024, 512),
                (65536, "q8_0", "q4_0", 1024, 512),
                (32768, "q8_0", "q4_0", 1024, 512),
                (16384, "q4_0", "q4_0", 512, 256),
            ]
        else:
            raise RuntimeError(f"VRAM insufficiente ({vram_mb} MB).")
        filename = files_to_download[0]
    elif llm_model.startswith("custom_"):
        spec = json.loads(os.environ.get("CUSTOM_LLM") or "{}")
        if not spec.get("repo"):
            raise RuntimeError("Modello personale non trovato nell'app: aggiungilo di nuovo da Esplora modelli.")
        model_alias = spec.get("alias") or llm_model
        repo_id = spec["repo"]
        engram_map = spec.get("engram") or {}
        st_arch = str(spec.get("arch") or ("nemochonk" if "nemochonk" in repo_id.lower() else ""))
        if engine == "strata" and st_arch == "nemochonk":
            st_nemo = strata_nemo_build(f"{repo_id} {spec.get('name', '')}", vram_mb, host_ram_gb)
            if not st_nemo[2]:
                log(f"NemoChonk per Strata ({st_nemo[1]:.0f} GB) non entra in GPU e RAM di questa macchina: uso llama.cpp.")
                engine = ""
        quant = custom_pick_quant(spec.get("quants") or [], vram_mb, host_ram_gb if use_ram else 0.0, engine == "freetoken", engram_map)
        if engine == "freetoken" and not quant:
            quant = custom_pick_quant(spec.get("quants") or [], vram_mb, host_ram_gb, False, spec.get("engram") or {})
        if MS.get("quant"):
            forced = next((q for q in (spec.get("quants") or []) if q.get("name") == MS["quant"]), None)
            if forced:
                quant = forced
                log(f"Quantizzazione scelta da te: {forced['name']} ({forced['size'] / 1024 ** 3:.1f} GB)")
        if engine == "freetoken" and quant and quant["size"] * 0.9 / 1024 ** 3 > ram_offload_budget_gib(host_ram_gb):
            # FreeToken keeps every expert in RAM: when they don't fit, llama.cpp + RAM keeps only the overflow there
            log(f"FreeToken: gli esperti di {quant['name']} (~{quant['size'] * 0.9 / 1024 ** 3:.0f} GB) non entrano nella RAM di questa macchina "
                f"(~{ram_offload_budget_gib(host_ram_gb):.0f} GB liberi): uso llama.cpp con la RAM, che tiene in RAM solo gli esperti che non entrano nella GPU.")
            engine = ""
        # a file that is not a whole model can look like one from outside, and even be the biggest that fits: it is asked
        while quant and not MS.get("quant") and len(spec["quants"]) > 1 and not re.search(r"-00001-of-\d{5}\.gguf$", quant["files"][0]) and is_piece(repo_look(repo_id, quant["files"][0])):
            log(f"{os.path.basename(quant['files'][0])} non è un modello intero, è un pezzo che va con gli altri: scelgo un'altra versione.")
            spec["quants"] = [q for q in spec["quants"] if q is not quant]
            quant = custom_pick_quant(spec["quants"], vram_mb, host_ram_gb if use_ram else 0.0, engine == "freetoken", engram_map) or min(spec["quants"], key=lambda q: q["size"])
        if not quant and engine == "strata" and st_nemo[2] and spec.get("quants"):
            quant = min(spec["quants"], key=lambda q: q["size"])  # only if Strata, which has its own files, does not start
        if not quant:
            if use_ram:
                raise RuntimeError(f"{spec.get('name', repo_id)} non entra nemmeno usando la RAM ({vram_mb} MB VRAM · {host_ram_gb:.0f} GB RAM): scegli una GPU più grande.")
            raise RuntimeError(f"{spec.get('name', repo_id)} non entra in questa GPU ({vram_mb} MB VRAM): scegline una più grande.")
        files_to_download = list(quant["files"])
        filename = files_to_download[0]
        custom_quant = quant
        engram_gib = float((spec.get("engram") or {}).get(quant["name"], 0.0))
        if engram_gib > 0.05:
            # like the built-in Qwen4: the Engram embeddings live in the machine RAM, the GPU keeps the rest
            log(f"Engram (~{engram_gib:.1f} GB) nella RAM della macchina, il resto del modello sulla GPU.")
            eg = ["-ot", "per_layer_token_embd=CPU"]
            if host_ram_gb < 30.0:
                eg = ["--load-mode", "mmap", "--lazy-mode", "on", *eg]  # T4 Standard: read it from disk, not RAM
            extra_args.extend(eg)
        mmproj_filename = spec.get("mmproj") or ""
        llama_dir = "/content/llama-b13045"
        llama_label = f"llama.cpp b13045 (CUDA 12.8 · {spec.get('name', repo_id)} {quant['name']})"
        llama_url = "https://github.com/ggml-org/llama.cpp/releases/download/b13045/llama-b13045-bin-ubuntu-cuda-12.8-x64.tar.gz"
        cudart_url = "https://github.com/ggml-org/llama.cpp/releases/download/b13045/cudart-llama-b13045-bin-ubuntu-cuda-12.8-x64.tar.gz"
        # placeholder: the real list is computed from the GGUF header once the file is on disk
        candidates = [(32768, "q8_0", "q8_0", 1024, 512)]
        if not (engine == "strata" and st_nemo[2]):
            log(f"Quantizzazione scelta per {vram_mb} MB di VRAM: {quant['name']} ({quant['size'] / 1024 ** 3:.1f} GB)")
    else:
        raise RuntimeError(f"Modello sconosciuto: {llm_model}. Aggiungilo da Esplora modelli.")
    if engine == "strata" and st_nemo[2]:
        log("Preparo anche llama.cpp, di riserva, e cloudflared...")  # the GGUF below is only for that case
    else:
        log(f"Modello selezionato: {filename} (target contesto max: {candidates[0][0]} token)")
        log(f"Verifica {llama_label} e cloudflared...")
    install_script = f"""
set -euo pipefail
mkdir -p "{llama_dir}" /content/models
if [ ! -x "{llama_dir}/llama-server" ]; then
  curl -fsSL -o /tmp/l.tar.gz '{llama_url}'
  curl -fsSL -o /tmp/c.tar.gz '{cudart_url}'
  tar -xzf /tmp/l.tar.gz -C "{llama_dir}" --strip-components=1
  tar -xzf /tmp/c.tar.gz -C "{llama_dir}" --strip-components=1
  find "{llama_dir}" -mindepth 2 -name '*.so*' -exec mv -f {{}} "{llama_dir}/" \\;
  find "{llama_dir}" -mindepth 2 -name 'llama-server' -exec mv -f {{}} "{llama_dir}/" \\;
  chmod +x "{llama_dir}/llama-server"
  rm -f /tmp/l.tar.gz /tmp/c.tar.gz
fi
if [ ! -x /usr/local/bin/cloudflared ]; then
  curl -fsSL -o /usr/local/bin/cloudflared 'https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64'
  chmod +x /usr/local/bin/cloudflared
fi
"""
    native_dir = try_prebuilt_llama(llama_dir)
    if native_dir:
        llama_dir = native_dir
        llama_label += " · kernel nativi"
    else:
        if not os.path.exists(f"{llama_dir}/llama-server"):
            log(f"Scarico {llama_label}...")
        subprocess.run(["bash", "-lc", install_script], check=True)
    if not os.path.exists("/usr/local/bin/cloudflared"):
        subprocess.run(["bash", "-lc", install_script.split("fi\n", 1)[1]], check=True)  # cloudflared part only

    ld_path = f"{llama_dir}:/usr/local/cuda/lib64:" + os.environ.get("LD_LIBRARY_PATH", "")
    ldd_env = os.environ.copy()
    ldd_env["LD_LIBRARY_PATH"] = ld_path
    # The first inference on a GPU JIT-compiles CUDA kernels (T4: ~2.5 min at 100% CPU, GPU idle). The result is
    # cached in ~/.nv/ComputeCache, whose default 256 MB cap is too small for llama.cpp: raise it so every later
    # launch (other context sizes, other models) starts in seconds instead of recompiling.
    ldd_env.setdefault("CUDA_CACHE_MAXSIZE", str(4 * 1024 ** 3))
    cuda_so = f"{llama_dir}/libggml-cuda.so"
    ldd_target = cuda_so if os.path.exists(cuda_so) else f"{llama_dir}/llama-server"
    ldd_out = subprocess.check_output(["ldd", ldd_target], env=ldd_env, text=True)
    if "not found" in ldd_out:
        log("Installazione librerie CUDA 12 mancanti via pip...")
        subprocess.run(["pip", "install", "--no-cache-dir", "-q", "nvidia-cuda-runtime-cu12", "nvidia-cublas-cu12"], check=True)
        subprocess.run(
            [
                sys.executable,
                "-c",
                f"import pathlib, shutil, site; [shutil.copy2(f, {llama_dir!r}) for sp in site.getsitepackages() for f in pathlib.Path(sp, 'nvidia').rglob('*.so.12*')]",
            ],
            check=True,
        )
        ldd_out = subprocess.check_output(["ldd", ldd_target], env=ldd_env, text=True)
        if "not found" in ldd_out:
            raise RuntimeError(f"Dipendenze CUDA mancanti:\n{ldd_out}")

    subprocess.run(["pip", "install", "--no-cache-dir", "-q", "-U", "huggingface_hub"], check=True)

    if MS.get("quantFiles") and not llm_model.startswith("custom_"):
        qf = [str(f) for f in MS["quantFiles"] if str(f).endswith(".gguf")]
        if qf:
            files_to_download = qf + ([draft_filename] if draft_filename else [])
            filename = qf[0]
            log(f"Versione scelta da te: {os.path.basename(filename)}")
    if not files_to_download:
        files_to_download = [filename]
    keep_names = {os.path.basename(f) for f in files_to_download}
    if MS.get("customMmproj"):
        mmproj_filename = str(MS["customMmproj"]).strip()
    if mmproj_filename:
        keep_names.add(os.path.basename(mmproj_filename.split("|")[-1]))
    others = other_files(repo_id, repo_files(repo_id), spec.get("quants") or []) if llm_model.startswith("custom_") else []
    beside = next_part(others, filename)
    min_free_gb = 62.0 if llm_model == "qwen4" else 35.0
    if llm_model.startswith("custom_"):
        min_free_gb = max(min_free_gb, custom_quant["size"] / 1024 ** 3 + 12.0)
    if engine == "strata":
        # besides the model, the files it prepares from it (about as big); NemoChonk comes ready
        if st_nemo[2]:
            min_free_gb = st_nemo[1] + 14.0
        elif llm_model == "qwen4":
            min_free_gb = 104.0 if vram_mb >= 70000 else 62.0
        else:
            min_free_gb = max(min_free_gb, 2 * custom_quant["size"] / 1024 ** 3 + 12.0)
    if beside:
        keep_names.add(os.path.basename(beside[0]))
    if llm_model.startswith("custom_") and not st_nemo[2]:
        # what it cannot do without; the room for what an engine prepares is asked for only as far as the disk goes
        whole, must = shutil.disk_usage("/content").total / 1024 ** 3, (custom_quant["size"] + (beside[1] if beside else 0)) / 1024 ** 3
        if must + 8.0 > whole:
            raise RuntimeError(f"Questo modello non entra nel disco della macchina: occupa {must:.0f} GB, il disco è di {whole:.0f} GB. Scegli una GPU con un disco più grande (A100) o una versione più piccola.")
        min_free_gb = min(min_free_gb + (beside[1] / 1024 ** 3 if beside else 0), max(must + 8.0, whole * 0.93))
    min_free_gb = strata_room(f"{llm_model} {st_nemo[0]} {filename}" if engine == "strata" else "", min_free_gb)
    free_gb = shutil.disk_usage("/content").free / (1024 ** 3)
    if free_gb < min_free_gb:
        freed_bytes = 0
        for old_llama in ("/content/llama", "/content/llama-b12870", "/content/llama-prism", "/content/llama-prism-b12335", "/content/llama-b13045"):
            if old_llama != llama_dir and os.path.isdir(old_llama):
                try:
                    for rd, _, fls in os.walk(old_llama):
                        for fn in fls:
                            freed_bytes += os.path.getsize(os.path.join(rd, fn))
                    shutil.rmtree(old_llama, ignore_errors=True)
                except OSError:
                    pass
        for d in (
            "/content/ComfyUI/models/diffusion_models",
            "/content/ComfyUI/models/text_encoders",
            "/content/ComfyUI/models/vae",
            "/content/ComfyUI/models/clip_vision",
            "/content/models",
        ):
            if not os.path.isdir(d):
                continue
            for root_d, _, files in os.walk(d):
                for fn in files:
                    if fn in keep_names:
                        continue
                    if fn.lower().endswith((".safetensors", ".gguf", ".gguf_file")):
                        fp = os.path.join(root_d, fn)
                        try:
                            freed_bytes += os.path.getsize(fp)
                            os.remove(fp)
                        except OSError:
                            pass
        if freed_bytes > 0:
            log(f"Spazio disco liberato per LLM ({free_gb:.1f} GB liberi → +{freed_bytes / (1024**3):.1f} GB)")

    keep_names = {os.path.basename(f) for f in [*files_to_download, *([beside[0]] if beside else [])]}
    if mmproj_filename:
        keep_names.add(os.path.basename(mmproj_filename.split("|")[-1]))
    _lru_evict_models(min_free_gb=26.0, keep_basenames=keep_names)
    served = None  # (context, conversations at the same time) once an engine other than llama.cpp answers
    manual_ctx = bool(MS.get("ctx")) and not MS.get("fallback")  # context chosen by hand: exactly that one
    if engine == "strata" and st_nemo[2]:
        want = int(MS.get("ctx") or 0)
        steps = [c for c in (524288 if vram_mb >= 70000 else 262144, 131072, 65536, 32768) if not want or c < want]
        log(f"NemoChonk con Strata: uso la versione preparata dai suoi autori ({st_nemo[0]}, {st_nemo[1]:.0f} GB), non il file GGUF.")
        vis = MS.get("vision") if MS.get("vision") in ("off", "cpu", "gpu") else "on"
        served = run_strata([["--family", "nemochonk", "--model", st_nemo[0]]], model_alias, [want, *steps] if want else steps, 0, vis, manual_ctx, MS.get("spec") != "off")
        if served:
            publish_server(llm_model, gpu_name, f"NemoChonk-Nano-95B-A7B-{st_nemo[0]}.strata", *served, False, _stop_metrics)
            return
        log("Torno a llama.cpp con gli esperti in RAM...")
        engine = ""
        strata_room("", 35.0 + custom_quant["size"] / 1024 ** 3)
    log(f"Download/verifica modello {', '.join(files_to_download)}...")

    downloaded_paths = []
    for f_part in files_to_download:
        downloaded_paths.append(hf_download(repo_id, f_part, "/content/models"))
    model_path = downloaded_paths[0]
    # Qwen4 repos that keep the last part once for all versions (ngram/…): llama.cpp looks for it by the part's name
    m_split = re.search(r"-00001-of-(\d{5})\.gguf$", os.path.basename(model_path))
    shared = [p for p in downloaded_paths[1:] if "ngram" in os.path.basename(p).lower()]
    if m_split and shared:
        last = os.path.join(os.path.dirname(model_path), os.path.basename(model_path).replace("-00001-of-", f"-{m_split.group(1)}-of-"))
        if not os.path.exists(last):
            if os.path.islink(last):
                os.remove(last)  # link to a file freed from the disk
            os.symlink(shared[0], last)
    more_parts: list[str] = []

    def add_part(part: tuple[str, int, dict]) -> None:
        """A part of the model that is in a file of its own: downloaded, and given to llama.cpp with the others."""
        nonlocal extra_args
        gib = part[1] / 1024 ** 3
        log(f"Una parte di questo modello sta in un file a sé ({os.path.basename(part[0])}, {gib:.0f} GB): scarico anche quello...")
        more_parts.append(hf_download(repo_id, part[0], "/content/models"))
        # too big for the RAM that is left: read a row at a time from the disk, that needs the files mapped
        room = ram_offload_budget_gib(host_ram_gb) - max(0.0, custom_quant["size"] / 1024 ** 3 - vram_mb / 1024.0)
        if gib > max(2.0, room) and "--load-mode" not in extra_args:
            extra_args = [*extra_args, "--load-mode", "mmap", "--lazy-mode", "on"]
        extra_args = [*extra_args, "--shard", more_parts[-1]]

    if beside and not any(gguf_has(gguf_parts(model_path), n) for n in beside[2].get("names", [])[:1]):
        add_part(beside)
    if draft_filename and len(downloaded_paths) > 1 and os.path.basename(downloaded_paths[-1]) == os.path.basename(draft_filename):
        spec_args = [
            "-md", downloaded_paths[-1],
            "-ngld", "99",
            "--spec-type", "draft-dspark",
            "--spec-draft-n-max", "2",
        ]
    mmproj_args: list[str] = []
    if mmproj_filename:
        try:
            mm_repo, mm_file = repo_id, mmproj_filename
            if "|" in mmproj_filename:
                mm_repo, mm_file = [x.strip() for x in mmproj_filename.split("|", 1)]
            else:
                mm_parts = [p for p in mmproj_filename.split("/") if p]
                if len(mm_parts) >= 3 and f"{mm_parts[0]}/{mm_parts[1]}" != repo_id and any(k in mm_parts[1].lower() for k in ("gguf", "vl", "vision", "mmproj")):
                    mm_repo = f"{mm_parts[0]}/{mm_parts[1]}"
                    mm_file = "/".join(mm_parts[2:])
            log(f"Download/verifica vision encoder {mm_file} ({mm_repo})...")
            mmproj_path = hf_download(mm_repo, mm_file, "/content/models")
            mmproj_args = ["--mmproj", mmproj_path]
            if vram_mb < 30000:
                # Su T4 (15 GB) e L4 (22.5 GB) lascia il proiettore vision su CPU per risparmiare ~0.9 GB di VRAM preziosa!
                mmproj_args.append("--no-mmproj-offload")
        except Exception as mm_exc:
            log(f"Avviso: vision encoder {mmproj_filename} non scaricato ({mm_exc}), continuo in modalità solo testo.")
    # Keep the small download metadata (.cache/huggingface/download/*.metadata): without it every start downloads
    # the whole model again (50 GB ≈ 4-5 min). Only leftover partial downloads are removed.
    for root_c, _, files_c in os.walk("/content/models/.cache"):
        for fn_c in files_c:
            if fn_c.endswith((".incomplete", ".lock")):
                try:
                    os.remove(os.path.join(root_c, fn_c))
                except OSError:
                    pass
    log(f"Modello pronto: {model_path}")
    if llm_model.startswith("custom_"):
        try:
            meta = read_gguf_meta(model_path)
        except Exception as meta_exc:
            meta = {}
            log(f"Intestazione GGUF non leggibile ({meta_exc}): uso stime prudenti.")
        loops_args = use_loops(meta, MS.get("loops"))
        extra_args = [*extra_args, *loops_args]
        mm_gib = 0.0
        if mmproj_args:
            try:
                mm_gib = os.path.getsize(mmproj_args[1]) / 1024 ** 3
            except OSError:
                mm_gib = 1.0
        w_gib = custom_quant["size"] / 1024 ** 3 - engram_gib  # the Engram is in RAM, not next to the context
        if use_ram:
            # experts beyond the GPU go to RAM: the context is computed for the part that stays on the GPU
            w_gib = min(w_gib, max(1.0, custom_weight_budget_gib(vram_mb / 1024.0)))
        candidates, ctx_info = custom_ctx_candidates(meta, w_gib, mm_gib, vram_mb)
        log(f"Impostazioni calcolate: {ctx_info}")
        # A model newer than the pinned llama.cpp (unknown architecture): use the newest official release instead
        try:
            why_not = llama_objects(f"{llama_dir}/llama-server", ldd_env, model_path)
        except Exception as arch_exc:  # noqa: BLE001
            why_not = ""
            log(f"Controllo architettura saltato ({str(arch_exc)[:120]})")
        if why_not:
            arch_name = meta.get("general.architecture", "?") if isinstance(meta, dict) else "?"
            what = f"L'architettura «{arch_name}»" if why_not == "arch" else f"Il formato dei pesi di questo file ({quant['name']})"
            if why_not != "arch" and int(why_not.split()[1]) >= 100:
                log(f"{what} è quello di PrismML (Bonsai): uso il loro motore.")
                new_dir, new_tag = install_prism_llama()
            elif arch_name in ARCH_BUILDS:
                log(f"L'architettura «{arch_name}» non è ancora nella llama.cpp ufficiale: uso quella dei suoi autori.")
                new_dir, new_tag = install_arch_llama(arch_name)
            else:
                log(f"{what} è più nuovo della llama.cpp di base: passo all'ultima versione di llama.cpp.")
                new_dir, new_tag = install_latest_llama()
            new_env = cuda_lib_env(new_dir)
            if "not found" in subprocess.check_output(["ldd", f"{new_dir}/llama-server"], env=new_env, text=True):
                raise RuntimeError(f"llama.cpp {new_tag}: librerie CUDA mancanti")
            if llama_objects(f"{new_dir}/llama-server", new_env, model_path):
                raise RuntimeError(f"{what} non si legge nemmeno con llama.cpp {new_tag}: questo modello non si può ancora avviare. Prova un altro file dello stesso modello.")
            llama_dir, ldd_env = new_dir, new_env
            llama_label = f"llama.cpp {new_tag} ({spec.get('name', repo_id)} {quant['name']})"
            log(f"✓ llama.cpp {new_tag} legge questo modello.")
            if why_not != "arch" and "T4" in gpu_name:
                log("Su una T4 il primo avvio con questo motore prepara i calcoli per la GPU: può restare fermo qualche minuto, è normale.")

    try:
        hint = {} if MS else json.loads(os.environ.get("LAUNCH_HINT", "") or "{}")
    except Exception:
        hint = {}
    if MS:
        # Manual mode: exactly what was asked, no silent step-down (context is only reduced if "fallback" is on).
        def _i(k):
            try:
                return int(MS.get(k) or 0)
            except Exception:
                return 0
        base = candidates[0] if candidates else (65536, "q8_0", "q8_0", 1024, 512)
        ck, cv = MS.get("kvK") or base[1], MS.get("kvV") or base[2]
        b_sz, ub_sz = _i("batch") or base[3], _i("ubatch") or base[4]
        if _i("ctx"):
            want = _i("ctx")
            candidates = [(want, ck, cv, b_sz, ub_sz)]
            if MS.get("fallback"):
                candidates += [(c[0], ck, cv, b_sz, ub_sz) for c in candidates_orig_below(want, base, ck, cv, b_sz, ub_sz)]
        elif MS.get("kvK") or MS.get("kvV") or _i("batch") or _i("ubatch"):
            candidates = [(c[0], ck, cv, b_sz, ub_sz) for c in candidates]
        if MS.get("spec") == "off":
            spec_args = []
        if _i("cpuMoe"):
            extra_args = [*extra_args, "--n-cpu-moe", str(_i("cpuMoe"))]
        lazy = ["--load-mode", "mmap", "--lazy-mode", "on"]
        if MS.get("engram") == "ram" and not more_parts:
            for a in lazy:
                if a in extra_args:
                    extra_args.remove(a)
        elif MS.get("engram") == "disk" and "-ot" in extra_args and "--lazy-mode" not in extra_args:
            i = extra_args.index("-ot")
            extra_args = extra_args[:i] + lazy + extra_args[i:]
        gpu_mm = [a for a in mmproj_args if a != "--no-mmproj-offload"]
        vis = MS.get("vision", "auto")
        if vis == "off":
            mmproj_args = []
        elif vis == "cpu" and gpu_mm:
            mmproj_args = gpu_mm + ["--no-mmproj-offload"]
        elif vis == "gpu":
            mmproj_args = gpu_mm
    if hint.get("ctx"):
        # Start from the context that worked last time: a context step down is never needed again on the same GPU.
        hc = [c for c in candidates if c[0] == hint["ctx"]]
        if hc:
            candidates = hc + [c for c in candidates if c[0] < hint["ctx"]]
            log(f"Riuso la configurazione che ha funzionato l'ultima volta su questa GPU (contesto {hint['ctx']}, {hint.get('slots', 1)} slot).")
    chosen_ctx = None
    chosen_slots = 1
    chosen_mm_cpu = False
    last_err = ""
    llama_bin = f"{llama_dir}/llama-server"
    # same cap as the app's estimate: a 1M KV cache leaves the experts no GPU memory (measured on the L4)
    ctx_cap = 524288 if vram_mb >= 70000 else 262144
    if engine == "strata":
        if not st_arch:
            try:
                st_arch = str(read_gguf_meta(model_path).get("general.architecture") or "")
            except Exception:  # noqa: BLE001
                st_arch = ""
        if st_arch == "nemochonk":
            log("Strata non può usare questo file di NemoChonk.")  # its own ones did not start (above)
        else:
            mm = mmproj_args[1] if len(mmproj_args) > 1 else ""
            vis = "off" if not mm else MS.get("vision") if MS.get("vision") in ("cpu", "gpu") else "on"
            try:
                ctxs = sorted({c[0] if MS.get("ctx") else min(c[0], ctx_cap) for c in candidates}, reverse=True)
                label = re.sub(r"(-\d{5}-of-\d{5})?\.gguf$", "", os.path.basename(filename))
                try:
                    ours = [*gguf_parts(model_path), *more_parts, *([mm] if mm else [])]
                    named = strata_by_name(ours)
                except Exception as exc:  # noqa: BLE001
                    named = []
                    log(f"Elenco di Strata non leggibile ({str(exc)[:160]}): provo con i file.")
                sources = [*named, *strata_sources(st_arch, strata_folder(model_alias, model_path, mm), label)]
                served = run_strata(sources, model_alias, ctxs, int(MS.get("slots") or 0), vis, manual_ctx, MS.get("spec") != "off", sum(map(os.path.getsize, gguf_parts(model_path))) / 1e9 if named else 0.0)
            except OSError as exc:
                log(f"Strata: non riesco a preparare i file ({exc}).")
        if served:
            chosen_ctx, chosen_slots = served
        else:
            log("Torno a llama.cpp con gli esperti in RAM...")
    if engine == "freetoken":
        try:
            ft_bin = ensure_freetoken()
            # Ask the installed FreeToken which GGUF architectures it reads (its own table, always current)
            try:
                gguf_arch = read_gguf_meta(model_path).get("general.architecture", "")
            except Exception:
                gguf_arch = ""
            if gguf_arch:
                known = subprocess.run(
                    [f"{FT_VENV}/bin/python", "-c", "from freetoken.models.gguf.config import GGUF_ARCH_TO_REGISTRY as R; print(' '.join(R))"],
                    capture_output=True, text=True, timeout=180,
                ).stdout.split()
                if known:
                    ENGINES_SAID["freetoken"] = gguf_arch in known
                if known and gguf_arch not in known:
                    raise RuntimeError(f"FreeToken non supporta ancora l'architettura «{gguf_arch}» di questo modello")
            mm_path = mmproj_args[1] if len(mmproj_args) > 1 and mmproj_args[0] == "--mmproj" else ""
            vision_off = MS.get("vision") == "off"
            ft_ctxs = [c[0] for c in candidates]
            ft_ctx = ft_ctxs[0] if ft_ctxs else 32768
            if not MS.get("ctx"):
                ft_ctx = min(ft_ctx, ctx_cap)
            for _attempt in range(5):
                ok_ft, ft_err = try_launch_freetoken(ft_bin, model_path, model_alias, ft_ctx, PARALLEL_SLOTS, mm_path, vision_off)
                if ok_ft:
                    served = chosen_ctx, chosen_slots = ft_ctx, PARALLEL_SLOTS
                    log(f"Avviato con successo con FreeToken a contesto={ft_ctx} token!")
                    break
                log(f"FreeToken non partito a contesto={ft_ctx}: {ft_error_line(ft_err)[:300]} (log completo in /content/freetoken_error.log)")
                if manual_ctx:
                    log("Contesto scelto a mano: non lo riduco. Abbassalo nelle impostazioni del modello o attiva «Se il contesto scelto non entra, riducilo da solo».")
                    break
                # "cache budget too small: … needs N B > budget M B": the context's KV cache takes the GPU memory the
                # expert cache needs. Work out the context that leaves ~40% of the budget to the experts.
                m = re.search(r"needs (\d+) B > budget (\d+) B", ft_err)
                if m:
                    need, budget = int(m.group(1)), int(m.group(2))
                    per_tok = need / max(1, ft_ctx)
                    nxt = min(int(budget * 0.6 / per_tok), int(ft_ctx * 0.8)) // 4096 * 4096
                elif any(k in ft_err.lower() for k in ("out of memory", "oom", "not enough", "insufficient")):
                    nxt = next((c for c in ft_ctxs if c < ft_ctx), 0)
                else:
                    break  # not a memory problem: a smaller context would not help
                if nxt < 8192:
                    break
                log(f"Il contesto da {ft_ctx} token non lascia memoria agli esperti sulla GPU: riprovo FreeToken con {nxt} token.")
                ft_ctx = nxt
        except Exception as ft_exc:  # noqa: BLE001
            log(f"FreeToken non disponibile su questa macchina ({str(ft_exc)[:300]})")
        if not served:
            log("Torno a llama.cpp con gli esperti in RAM...")
    mmproj_gpu_only = [a for a in mmproj_args if a != "--no-mmproj-offload"]
    combo_attempts: list[tuple[list[str], list[str]]] = []
    # The vision encoder is tried on the GPU first (T4: a scanned page takes ~2 s instead of ~13 s on the CPU);
    # the CPU placement is retried at the SAME context inside the loop below before anything is reduced.
    if mmproj_args and spec_args:
        combo_attempts.append((mmproj_gpu_only, spec_args))
        combo_attempts.extend([(mmproj_gpu_only, []), ([], spec_args), ([], [])])
    elif mmproj_args:
        combo_attempts.append((mmproj_gpu_only, []))
        combo_attempts.append(([], []))
    elif spec_args:
        combo_attempts.extend([([], spec_args), ([], [])])
    else:
        combo_attempts.append(([], []))

    if MS and MS.get("vision", "auto") in ("off", "cpu", "gpu"):
        combo_attempts = [(mmproj_args, spec_args)]

    newest: tuple[str, dict] | None = None

    def start_llama(*a, **k) -> tuple[bool, str]:
        """`try_launch_llama`, and what can be put right by itself is: a part of the model (or its picture reader) that this
        llama.cpp is too old for, a piece that another file of the repository has."""
        nonlocal newest
        if newest:
            a, k["llama_bin"] = (a[0], newest[1], *a[2:]), newest[0]
        ok, err = try_launch_llama(*a, **k)
        new = None if ok or newest or not llm_model.startswith("custom_") else re.search(r"unknown (projector type|model architecture|pre-tokenizer type)[^\n]{0,60}|invalid ggml type", err or "")
        if new:
            try:
                log(f"Una parte di questo modello è più nuova della llama.cpp di base ({new.group(0).strip()}): passo all'ultima versione di llama.cpp.")
                new_dir, new_tag = install_latest_llama()
                newest = (f"{new_dir}/llama-server", cuda_lib_env(new_dir))
                ok, err2 = try_launch_llama(a[0], newest[1], *a[2:], **{**k, "llama_bin": newest[0]})
                if ok or re.search(r"tensor '[^']+' not found", err2):
                    a, k["llama_bin"], err = (a[0], newest[1], *a[2:]), newest[0], err2
                    log(f"✓ llama.cpp {new_tag} la legge.")
                else:
                    newest = None  # it did not help: the base one, that has the kernels made for this GPU
            except Exception as exc:  # noqa: BLE001
                newest = None
                log(f"Ultima versione di llama.cpp non disponibile ({str(exc)[:160]}).")
        lacks = re.search(r"tensor '([^']+)' not found", err or "")
        if ok or not lacks or not llm_model.startswith("custom_"):
            return ok, err
        part = part_with(repo_id, [o for o in others if not any(os.path.basename(o[0]) == os.path.basename(p) for p in more_parts)], lacks.group(1))
        if not part:
            return ok, err
        before = list(extra_args)
        add_part(part)
        k["extra_args"] = [*k["extra_args"], *extra_args[len(before):]]
        return try_launch_llama(*a, **k)

    if served:
        combo_attempts = []  # FreeToken or Strata is serving: llama.cpp is not started
    for active_mmproj, active_spec in combo_attempts:
        for ctx, ck, cv, b_sz, ub_sz in candidates:
            # Several parallel slots first (multi-device chat); if that config fails, retry the SAME context with
            # a single slot before ever stepping the context down: context always wins over parallelism.
            # Same context, decreasing extras: vision on GPU -> vision on CPU (low-VRAM GPUs) -> one slot only
            variants: list[tuple[int, list[str]]] = [(PARALLEL_SLOTS, active_mmproj)]
            if active_mmproj and mmproj_args != active_mmproj:
                variants.append((PARALLEL_SLOTS, mmproj_args))
            if PARALLEL_SLOTS > 1:
                variants.append((1, mmproj_args if active_mmproj else []))
            if MS:
                variants = [v for v in variants if v[0] == PARALLEL_SLOTS]  # manual: exactly the slots asked for
            if hint and ctx == hint.get("ctx") and active_mmproj:
                # Same GPU + model worked last time with this variant: try it first, skip the failed loads.
                want = (int(hint.get("slots", PARALLEL_SLOTS)), bool(hint.get("mm_cpu")))
                variants.sort(key=lambda v: 0 if (v[0], "--no-mmproj-offload" in v[1]) == want else 1)
            for slots, mm in variants:
                run_extra = [*extra_args, *mm, *active_spec]
                ok, err_tail = start_llama(
                    model_path,
                    ldd_env,
                    ctx,
                    ck,
                    cv,
                    b_sz,
                    ub_sz,
                    alias=model_alias,
                    extra_args=run_extra,
                    llama_bin=llama_bin,
                    parallel=slots,
                    auto_fit=use_ram,  # llama.cpp places on the GPU what fits at this context, the rest in RAM
                )
                if ok:
                    chosen_slots = slots
                    chosen_mm_cpu = "--no-mmproj-offload" in mm
                    break
                log(f"Variante (slot={slots}, vision {'CPU' if '--no-mmproj-offload' in mm else 'GPU'}) non avviabile, provo la successiva allo stesso contesto...")
            if ok:
                chosen_ctx = ctx
                spec_tag = " + speculative ON" if active_spec else ""
                vis_tag = (" + vision ON (CPU)" if chosen_mm_cpu else " + vision ON (GPU)") if active_mmproj else ""
                par_tag = f" · {chosen_slots} conversazioni in parallelo" if chosen_slots > 1 else ""
                log(f"Avviato con successo a contesto={ctx} token (kv={ck}/{cv}{vis_tag}{spec_tag}{par_tag})!")
                break
            last_err = err_tail
            brief_err = failure_reason(err_tail)
            low_err = err_tail.lower()
            is_oom = any(k in low_err for k in ("out of memory", "cuda_error_out_of_memory", "failed to allocate", "not enough", "vram"))
            if not is_oom and any(k in low_err for k in ("invalid argument", "unknown argument", "error while handling argument", "failed to load", "mtmd", "mmproj", "spec-type", "draft")):
                log(f"Config non supportata ({brief_err}), passo subito alla configurazione alternativa...")
                break
            log(f"Profilo ctx={ctx} ({ck}/{cv}) fallito ({brief_err}), provo lo step successivo...")
        if chosen_ctx is not None:
            break
        if active_spec or active_mmproj:
            log("Riprovo configurazione alternativa (senza speculative o senza vision encoder)...")

    if chosen_ctx is None:
        # Final automatic rescue: unlock llama.cpp's native `--fit on` (omitting `-ngl 99`) so models/MoEs
        # slightly larger than VRAM (e.g. Qwen4-35B on T4) split layers/experts surgically between GPU & RAM!
        log("Attivo auto-fit nativo llama.cpp (--fit on) per adattare automaticamente layer/expert alla VRAM...")
        fit_extra: list[str] = []
        _idx = 0
        while _idx < len(extra_args):
            if extra_args[_idx] == "--n-cpu-moe":
                _idx += 2
                continue
            fit_extra.append(extra_args[_idx])
            _idx += 1
        fit_mm = mmproj_args if mmproj_args else []
        for fit_ctx in (65536, 32768, 16384, 8192):
            ok, err_tail = start_llama(
                model_path,
                ldd_env,
                fit_ctx,
                "q8_0",
                "q4_0",
                1024,
                512,
                alias=model_alias,
                extra_args=[*fit_extra, *fit_mm],
                llama_bin=llama_bin,
                parallel=1,
                auto_fit=True,
            )
            if ok:
                chosen_ctx = fit_ctx
                chosen_slots = 1
                chosen_mm_cpu = "--no-mmproj-offload" in fit_mm
                log(f"Avviato con successo tramite --fit on a contesto={fit_ctx} token (offload GPU/RAM automatico)!")
                break
            last_err = err_tail
            if fit_mm:
                # Retry once without mmproj if vision pushed it over
                ok2, err_tail2 = start_llama(
                    model_path,
                    ldd_env,
                    fit_ctx,
                    "q8_0",
                    "q4_0",
                    1024,
                    512,
                    alias=model_alias,
                    extra_args=fit_extra,
                    llama_bin=llama_bin,
                    parallel=1,
                    auto_fit=True,
                )
                if ok2:
                    chosen_ctx = fit_ctx
                    chosen_slots = 1
                    chosen_mm_cpu = False
                    log(f"Avviato con successo tramite --fit on a contesto={fit_ctx} token (solo testo)!")
                    break
                last_err = err_tail2

    if use_ram and chosen_ctx is not None:
        say_speed()
    if chosen_ctx is None:
        log("Ultime righe di llama-server:\n" + "\n".join(last_err.strip().splitlines()[-8:]))
        raise RuntimeError(f"Il modello non parte: {failure_reason(last_err)}")
    publish_server(llm_model, gpu_name, filename, chosen_ctx, chosen_slots, chosen_mm_cpu, _stop_metrics)


def engine_reads() -> int:
    """The bytes the engine at work has read from the disk until now."""
    n = 0
    for pat in ("llama-server", FT_PATTERN, ST_PATTERN):
        for pid in (subprocess.run(["pgrep", "-f", pat], capture_output=True, text=True).stdout or "").split():
            try:
                with open(f"/proc/{pid}/io", encoding="utf-8") as f:
                    n += int(re.search(r"^read_bytes: (\d+)", f.read(), re.M).group(1))
            except (OSError, AttributeError, ValueError):
                pass
    return n


def say_speed() -> None:
    """For a model that is not all on the GPU: how fast it writes, and if it is because it does not fit the memory. The same
    question for every engine and every model: does it go on reading the disk while it writes?"""
    body = json.dumps({"messages": [{"role": "user", "content": "Count from 1 to 30."}], "max_tokens": 48, "temperature": 0.0, "stream": True}).encode()
    try:
        req = urllib.request.Request(f"http://127.0.0.1:{PORT}/v1/chat/completions", data=body, headers={"Authorization": f"Bearer {API_KEY}", "Content-Type": "application/json"})
        had, t0 = engine_reads(), time.time()
        n, first = 0, 0.0
        with urllib.request.urlopen(req, timeout=90) as r:
            for line in r:  # one piece of the answer in each: the time to read the question is another thing
                if re.search(rb'"(reasoning_)?content": ?"[^"]', line):
                    n, first = n + 1, first or time.time()
        took = max(0.1, time.time() - (first or t0))
        mbs = (engine_reads() - had) / max(0.1, time.time() - t0) / 1e6
    except Exception:  # noqa: BLE001
        return
    if n < 8:
        return
    log(f"Velocità di prova: circa {n / took:.1f} token al secondo (dopo le prime risposte sale).")
    if mbs > 60:
        log("Il modello non entra tutto nella memoria di questa macchina: una parte la rilegge dal disco mentre scrive, e per questo va piano. "
            "Per andare più veloce: una versione più piccola, un contesto più corto o una GPU con più memoria.")


def publish_server(llm_model: str, gpu_name: str, filename: str, chosen_ctx: int, chosen_slots: int, chosen_mm_cpu: bool, _stop_metrics) -> None:
    """The engine answers on PORT: opens the ways to reach it (Tailscale, Cloudflare) and tells the app."""
    mem_line = run_checked(
        ["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"]
    ).splitlines()[0]
    vram_used_mb, vram_total_mb = [int(x.strip()) for x in mem_line.split(",")]
    log(f"VRAM occupata: {vram_used_mb} / {vram_total_mb} MiB")
    if vram_used_mb < 1000:
        raise RuntimeError("Il modello non risulta caricato in VRAM (possibile fallback CPU).")

    ts_u = ts_ensure(PORT, log, wait=(45 if os.environ.get("TS_AUTHKEY") else 120))  # optional private link (Tailscale)
    tunnel_url = None
    if os.path.exists("/content/cf.log"):
        chk_cf = subprocess.run(["pgrep", "-f", f"cloudflared.*{PORT}"], capture_output=True)
        if chk_cf.returncode == 0:
            with open("/content/cf.log", encoding="utf-8", errors="replace") as f:
                matches = re.findall(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com", f.read())
            if matches:
                cand_url = matches[-1]
                try:
                    with urllib.request.urlopen(f"{cand_url}/health", timeout=6) as r:
                        if r.status == 200:
                            tunnel_url = cand_url
                except Exception:
                    log(f"Vecchio tunnel Cloudflare ({cand_url}) non più raggiungibile: ne apro uno nuovo...")

    if not tunnel_url:
        last_cf_err = ""
        for cf_attempt in range(1, (2 if ts_u else 6)):
            subprocess.run(["pkill", "-f", "cloudflared"], check=False)
            time.sleep(0.5)
            with open("/content/cf.log", "w", encoding="utf-8") as cf_log_f:
                cf_proc = subprocess.Popen(
                    ["cloudflared", "tunnel", "--protocol", "http2", "--no-autoupdate", "--url", f"http://127.0.0.1:{PORT}"],
                    stdin=subprocess.DEVNULL,
                    stdout=cf_log_f,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
            for _ in range(60):
                time.sleep(1)
                with open("/content/cf.log", encoding="utf-8", errors="replace") as f:
                    txt = f.read()
                if cf_proc.poll() is not None:
                    last_cf_err = txt[-2000:]
                    break
                if not tunnel_url:
                    matches = re.findall(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com", txt)
                    if matches:
                        tunnel_url = matches[-1]
                if tunnel_url and "Registered tunnel connection" in txt:
                    break
            if tunnel_url:
                if not ts_u:  # with Tailscale up, Cloudflare is only the fallback: no DNS wait
                    log("Attesa propagazione DNS autoritativo Cloudflare...")
                    _wait_cf_dns_authoritative(tunnel_url, max_wait=25.0)
                break
            if cf_attempt < (1 if ts_u else 5):
                # 429 = Cloudflare limits new quick tunnels from this VM: retrying fast only extends the block
                wait_s = min(120, 30 * cf_attempt) if "429" in last_cf_err else cf_attempt * 5
                log(f"Cloudflare Tunnel {'limita i nuovi tunnel (429)' if '429' in last_cf_err else 'errore'} (tentativo {cf_attempt}/5), riprovo tra {wait_s}s...")
                time.sleep(wait_s)

    if not tunnel_url and ts_u:
        log("Cloudflare non disponibile: la GPU è raggiungibile solo via Tailscale.")
    elif not tunnel_url:
        if "429" in last_cf_err:
            try:
                with open("/content/cf_backoff.json", "w", encoding="utf-8") as bf:
                    json.dump({"n": 3, "until": time.time() + 120}, bf)
            except Exception:
                pass
            raise RuntimeError("Cloudflare sta limitando i nuovi tunnel da questa VM (HTTP 429). Il modello resta caricato: l'app riapre il tunnel da sola appena il blocco finisce.")
        raise RuntimeError(last_cf_err or "Impossibile ottenere URL Cloudflare.")

    _stop_metrics.set()
    hw = collect_hw_metrics()
    payload = {
        "mode": llm_model,
        "url": tunnel_url or "",
        "ts_url": ts_u,
        "gpu": gpu_name,
        "vram_used_mb": vram_used_mb,
        "vram_total_mb": vram_total_mb,
        "ctx": chosen_ctx,
        "model_file": filename,
        "slots": chosen_slots,
        "mm_cpu": chosen_mm_cpu,
        "engines": ENGINES_SAID,
    }
    for k in ("gpu_util", "gpu_temp_c", "cpu_pct", "ram_used_gb", "ram_total_gb", "disk_used_gb", "disk_total_gb", "disk_pct", "disk_read_mbs", "disk_write_mbs", "disk_busy_pct"):
        if k in hw:
            payload[k] = hw[k]
    log("READY_JSON=" + json.dumps(payload))


# ---------------------------------------------------------------------------------------------------------
# Models added by the user from the app's model browser (CUSTOM_LLM): no hand tuning, everything is derived
# from the GGUF sizes and header, then the usual fallback loop steps down if memory runs out.
# ---------------------------------------------------------------------------------------------------------
def custom_weight_budget_gib(vram_gib: float) -> float:
    return vram_gib * 0.8 - 1.0  # same formula as hub.rs (app side)


def ram_offload_budget_gib(host_ram_gb: float) -> float:
    return max(0.0, host_ram_gb - 7.0)  # same formula as hub.rs (app side): ~7 GB for the system and engine buffers


def custom_pick_quant(quants: list, vram_mb: int, host_ram_gb: float = 0.0, all_experts_in_ram: bool = False, engram: dict | None = None):
    budget = (custom_weight_budget_gib(vram_mb / 1024.0) + (ram_offload_budget_gib(host_ram_gb) if host_ram_gb else 0.0)) * 1024 ** 3
    engram = engram or {}
    # FreeToken keeps every expert (~90% of a MoE file) in RAM: the file must fit there too (same rule as hub.rs)
    def unq(n):
        u = n.upper()
        return u in ("F16", "BF16", "F32") or u.endswith(("-F16", "-BF16", "-F32"))
    has_q = any(not unq(q["name"]) for q in quants)
    # Engram (per-layer token embeddings) stays in the machine RAM: only the rest counts against the GPU (estimate from the app)
    # with "use the RAM too" the budget already counts the RAM, where the Engram takes its room like the experts (hub.rs, pick_quant_ram)
    on_gpu = lambda q: q["size"] - (0.0 if host_ram_gb else float(engram.get(q["name"], 0.0))) * 1024 ** 3
    ok = [q for q in quants if 0 < q["size"] and on_gpu(q) <= budget and (not has_q or not unq(q["name"]))
          and (not all_experts_in_ram or q["size"] <= ram_offload_budget_gib(host_ram_gb) / 0.9 * 1024 ** 3)]
    def score(q):  # legacy Q4_0/Q4_1/Q5_0/Q5_1 lose to K/IQ quants of similar size (same rule as hub.rs)
        u = q["name"].upper()
        legacy = any(u == l or u.endswith("-" + l) for l in ("Q4_0", "Q4_1", "Q5_0", "Q5_1"))
        return q["size"] * 0.85 if legacy else q["size"]
    return max(reversed(ok), key=score) if ok else None  # same size: the last one, like hub.rs


def read_gguf_meta(path: str) -> dict:
    """Scalar (and small integer array) metadata from a GGUF header, without loading the tensors. Of the texts,
    only the ones used here (same list as `parse` in gguf.rs)."""
    import struct
    sizes = {0: 1, 1: 1, 2: 2, 3: 2, 4: 4, 5: 4, 6: 4, 7: 1, 10: 8, 11: 8, 12: 8}
    fmt = {0: "<B", 1: "<b", 2: "<H", 3: "<h", 4: "<I", 5: "<i", 6: "<f", 7: "<?", 10: "<Q", 11: "<q", 12: "<d"}
    out: dict = {}
    with open(path, "rb") as f:
        if f.read(4) != b"GGUF":
            return out
        struct.unpack("<I", f.read(4))
        struct.unpack("<Q", f.read(8))
        n_kv = struct.unpack("<Q", f.read(8))[0]

        def rstr():
            n = struct.unpack("<Q", f.read(8))[0]
            return f.read(n).decode("utf-8", "replace")

        for _ in range(n_kv):
            key = rstr()
            t = struct.unpack("<I", f.read(4))[0]
            if t == 8:
                v = rstr()
                if key == "general.architecture" or key.endswith((".name", ".layer_pattern", ".recurrent_kv_cache_mode")):
                    out[key] = v
            elif t == 9:
                at = struct.unpack("<I", f.read(4))[0]
                n = struct.unpack("<Q", f.read(8))[0]
                if at == 8:
                    for _ in range(n):
                        rstr()
                elif at in sizes:
                    raw = f.read(sizes[at] * n)
                    if n <= 4096 and at != 6:
                        out[key] = list(struct.unpack("<" + fmt[at][1] * n, raw))
                else:
                    return out
            elif t in sizes:
                out[key] = struct.unpack(fmt[t], f.read(sizes[t]))[0]
            else:
                return out
    return out


def candidates_orig_below(want, base, ck, cv, b, ub):
    """Smaller contexts tried after the requested one when the user allowed the fallback."""
    return [(c, ck, cv, b, ub) for c in (int(want * 0.75), int(want * 0.5), int(want * 0.25)) if c >= 4096]


# Every how many layers one sees the whole context, for the architectures whose file does not say it
# (llama.cpp b13045, load_swa_pattern in src/models). Same table as gguf.rs.
SWA_EVERY = {"afmoe": 4, "cohere2": 4, "cohere2moe": 4, "ergo": 4, "exaone-moe": 4, "exaone4": 4, "gemma-embedding": 6,
             "gemma-embedding2": 6, "gemma2": 2, "gemma3": 6, "gemma3n": 5, "gpt-oss": 2, "laguna": 4, "limite": 4, "llama4": 4,
             "mellum": 4, "muse-glimmer": 4, "olmo2": 4, "plamo3": 8, "quark": 4, "ricursive": 5, "smallthinker": 4}
SWA_DENSE_FIRST = ("cohere2moe", "laguna", "smallthinker")  # the full layer opens each group instead of closing it


def use_loops(meta: dict, wanted) -> list[str]:
    """Models that repeat their middle part (Dory 2.0): how many times, when chosen by hand. Changes `meta` too, so
    the context is computed for that choice. Without a choice the model's own value stays."""
    key = f"{meta.get('general.architecture', '')}.num_loops"
    try:
        n = int(wanted or 0)
    except (TypeError, ValueError):
        n = 0
    if not n or not meta.get(key):
        return []
    top = int(meta.get(key.replace("num_loops", "loop_conditioning.max_loops")) or meta[key])
    meta[key] = max(1, min(n, top))
    log(f"Cicli per ogni parola: {meta[key]}.")
    return ["--override-kv", f"{key}=int:{meta[key]}"]


def kv_shape(meta: dict) -> dict:
    """What the conversation cache needs: elements per token of context, and per cell of the window for the layers
    that only see a window. Layer by layer, as llama.cpp allocates it (same rule as kv_shape in gguf.rs): layers
    without attention or that reuse another layer's cache need nothing, looped layers one cache per pass."""
    arch = meta.get("general.architecture", "")
    raw = lambda k: meta.get(f"{arch}.{k}")

    def top(k, d=None):
        v = raw(k)
        if isinstance(v, list):
            v = max(v) if v else None
        return d if v is None else v

    n = int(top("block_count", 32))
    heads = max(1, top("attention.head_count", 32))
    k_len = top("attention.key_length") or top("embedding_length", 4096) / heads
    v_len = top("attention.value_length") or k_len
    swa_len = top("attention.key_length_swa", k_len) + top("attention.value_length_swa", v_len)
    rec, every = raw("attention.recurrent_layers"), int(top("full_attention_interval", 0))

    marks = raw("layer_pattern")  # Dory 2.0: one letter per layer, "*" = attention

    def attention(i):  # hybrid models: only some layers have attention
        if isinstance(marks, str):
            return marks[i:i + 1] == "*"
        if isinstance(rec, list):
            return i < len(rec) and not rec[i]
        if every > 1:
            return (i + 1) % every == 0 or (i + 1 == n and n % every != 0)
        return True

    hkv, one = raw("attention.head_count_kv"), top("attention.head_count_kv", heads)

    def heads_of(i):
        if isinstance(hkv, list):
            return hkv[i] if i < len(hkv) else 0
        return one if attention(i) else 0

    own = 20 if arch == "gemma3n" else n - int(top("attention.shared_kv_layers", 0))  # the others read their cache
    window = int(top("attention.sliding_window", {"gemma2": 4096, "llama4": 8192}.get(arch, 0)))
    pattern, period = raw("attention.sliding_window_pattern"), int(top("attention.sliding_window_pattern", SWA_EVERY.get(arch, 1)))

    def local(i):
        if not window or arch == "phi3":
            return False
        if isinstance(pattern, list):
            return i < len(pattern) and bool(pattern[i])
        return period > 1 and i % period != (0 if arch in SWA_DENSE_FIRST else period - 1)

    loop, passes = range(int(top("loop.start", 0)), int(top("loop.end", 0))), max(1, int(top("loop.count", 1)))
    if raw("num_loops"):
        first = int(top("input_layer_count", 0))
        loop = range(first, first + int(top("recurrent_layer_count", 0)))
        passes = 1 if raw("recurrent_kv_cache_mode") == "last_loop" else int(top("num_loops"))
    elems = swa = 0
    for i in range(min(n, own)):
        h = heads_of(i) * (passes if i in loop else 1)
        if local(i):
            swa += h * swa_len
        else:
            elems += h * (k_len + v_len)
    return {"elems": elems, "swa": swa, "window": window, "attn_layers": sum(1 for i in range(n) if heads_of(i) > 0)}


def custom_ctx_candidates(meta: dict, weights_gib: float, extra_gib: float, vram_mb: int) -> tuple[list, str]:
    """Largest context the KV cache can hold next to the weights, then smaller steps for the fallback loop."""
    arch = meta.get("general.architecture", "")
    g = lambda k, d=None: meta.get(f"{arch}.{k}", d)
    n_layer = int(g("block_count", 32) or 32)
    kv = kv_shape(meta)
    kv_elems = max(1, int(kv["elems"]))
    idx_len = int(g("attention.indexer.key_length", 0) or 0)
    if idx_len:
        kv_elems += int(kv["attn_layers"]) * idx_len * 2  # sparse-attention indexer keys (f16), counted in q8 units
    train_ctx = int(g("context_length", 32768) or 32768)
    # window layers: llama.cpp keeps the window of each conversation, plus one batch
    cells = -(-(kv["window"] * parallel_slots_for(vram_mb) + 512) // 256) * 256
    fixed_gib = kv["swa"] * cells * 1.0625 / 1024 ** 3
    vram_gib = vram_mb / 1024.0
    free_gib = vram_gib - weights_gib - extra_gib - (1.0 + 0.06 * weights_gib) - fixed_gib  # compute buffers + CUDA context
    max_ctx = int(free_gib * 1024 ** 3 / (kv_elems * 1.0625)) if free_gib > 0 else 0  # q8_0 K and V
    cap = min(train_ctx, 524288 if vram_mb >= 70000 else 262144)
    top = max(4096, min(cap, max_ctx) // 1024 * 1024)
    b, ub = (2048, 512) if vram_mb >= 38000 else (1024, 512)
    steps = []
    for frac in (1.0, 0.75, 0.5, 0.25):
        c = max(4096, int(top * frac) // 1024 * 1024)
        if c not in [x[0] for x in steps]:
            steps.append((c, "q8_0", "q8_0", b, ub))
    steps += [(max(4096, top // 4 // 1024 * 1024), "q8_0", "q4_0", b, ub), (8192, "q4_0", "q4_0", 512, 256), (4096, "q4_0", "q4_0", 512, 256)]
    seen, cands = set(), []
    for c in steps:
        if c[:3] not in seen:
            seen.add(c[:3]); cands.append(c)
    info = (f"{arch}: {n_layer} strati{' (attenzione a finestra)' if fixed_gib else ''}, KV {kv_elems * 1.0625 / 1024:.0f} KB/token (q8), "
            f"contesto di addestramento {train_ctx}, stimato {top}")
    return cands, info


def _launcher_state(status: str, model: str, msg: str = "") -> None:
    try:
        with open("/content/launcher_state.json", "w", encoding="utf-8") as f:
            json.dump({"status": status, "model": model, "pid": os.getpid(), "msg": msg[-1500:], "ts": time.time()}, f)
    except Exception:
        pass


if __name__ == "__main__":
    _llm_for_state = (os.environ.get("LLM_MODEL") or os.environ.get("COLAB_LLM_MODE") or "qwen4").strip().lower()
    _launcher_state("running", _llm_for_state)
    try:
        main()
        _launcher_state("ready", _llm_for_state)
    except BaseException as _exc:
        _launcher_state("error", _llm_for_state, f"{type(_exc).__name__}: {_exc}")
        raise
