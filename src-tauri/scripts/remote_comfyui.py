import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request

API_KEY = os.environ.get("COLAB_API_KEY", "")  # per-user key, sent by the app at launch
if len(API_KEY) < 24:
    raise RuntimeError("Chiave del server mancante: aggiorna l'app e riavvia il server.")
COMFY_PORT = 8188
UI_PORT = 7860

# The server of images and videos lives in media_caps.py, media_tools.py and gradio_ui.py: the app injects them, one after the
# other, as GRADIO_UI_CODE before this script (see SCRIPT_REMOTE_COMFYUI in lib.rs); local runs read the files.
try:
    GRADIO_UI_CODE  # noqa: B018 - injected by the app
except NameError:
    GRADIO_UI_CODE = "".join(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), f), encoding="utf-8").read() for f in ("media_caps.py", "media_tools.py", "gradio_ui.py"))
# Our small ComfyUI node pack (colab_nodes.py), injected the same way
try:
    COLAB_NODES_CODE  # noqa: B018 - injected by the app
except NameError:
    COLAB_NODES_CODE = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "colab_nodes.py"), encoding="utf-8").read()

VIDEO_ARCHS = ("wan_t2v", "wan_i2v", "wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15", "diffusers_video")


def install_colab_nodes() -> None:
    d = "/content/ComfyUI/custom_nodes/colab_nodes"
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, "__init__.py"), "w", encoding="utf-8") as f:
        f.write(COLAB_NODES_CODE)


def hf_has_model_index(repo: str) -> bool | None:
    """True/False when Hugging Face answers, None when it can't be checked (offline, private repo...)."""
    try:
        req = urllib.request.Request(f"https://huggingface.co/api/models/{repo}/tree/main", headers={"User-Agent": "colab-ai-server"})
        tok = os.environ.get("HF_TOKEN", "")
        if tok:
            req.add_header("Authorization", f"Bearer {tok}")
        with urllib.request.urlopen(req, timeout=20) as r:
            return any(f.get("path") == "model_index.json" for f in json.load(r))
    except Exception:
        return None


# ------------------------------------------------------------------ weight files: format from the content
# Repos often mix formats (GGUF, ComfyUI safetensors, Diffusers shards, torchao, bitsandbytes, MLX…) and the
# file name alone can lie. These checks read the first bytes of a file (remote via HTTP Range, or local) and
# say what it really is and whether ComfyUI can load it.
def _meta_text(hdr: dict) -> str:
    """What the metadata say in words. Pictures and hashes written as text are left out: in a long thumbnail the letters of
    any short name come by chance (sdxl-turbo was taken for an MLX file because of three of them)."""
    out = []
    for k, v in (hdr.get("__metadata__") or {}).items():
        v = v if isinstance(v, str) else json.dumps(v)
        out.append(k + " " + " ".join(w for w in v.split() if len(w) <= 300 or w[:1] in "{["))
    return " ".join(out).lower()


def _st_problem(hdr: dict) -> str | None:
    meta = _meta_text(hdr)
    keys = [k for k in hdr if k != "__metadata__"]
    ends = lambda *suf: any(k.endswith(suf) for k in keys)
    if re.search(r"(?<![a-z0-9])(mflux|mlx)(?![a-z0-9])", meta) or (ends(".scales") and ends(".biases")):
        return "formato MLX per Mac Apple: sulle GPU Colab non si può usare"
    if "torchao" in meta or "affinequantized" in meta or "float8tensor" in meta:
        return "formato torchao (solo per la libreria Diffusers): ComfyUI non lo carica"
    if ends(".absmax", ".quant_map", ".nested_absmax", ".SCB", ".weight_format") or any("bitsandbytes" in k for k in keys):
        return "formato bitsandbytes (NF4/INT8): ComfyUI non lo carica"
    if ends("._weight_scale"):
        return "formato FP8 per la libreria Diffusers: ComfyUI non lo carica"
    if ends(".qweight", ".qzeros", ".g_idx"):
        return "formato AWQ/GPTQ: ComfyUI non lo carica"
    if keys and sum(1 for k in keys if "lora_" in k or ".lora." in k or "lora_unet" in k) * 2 >= len(keys):
        return "è una LoRA, non un modello completo: usala dalla sezione LoRA"
    return None


def weight_kind(head: bytes, total: int | None, name: str = "") -> tuple[str, str | None, int]:
    """(kind, problem, header_len). kind: gguf | safetensors | pickle | short (read more bytes) | other."""
    if head[:4] == b"GGUF":
        return "gguf", None, 0
    if len(head) >= 8:
        n = int.from_bytes(head[:8], "little")
        if 2 <= n <= 200_000_000 and head[8:9] == b"{":
            if len(head) < 8 + n:
                return "short", None, n
            try:
                hdr = json.loads(head[8:8 + n])
            except Exception:
                hdr = None
            if isinstance(hdr, dict):
                prob = _st_problem(hdr)
                if total is not None and prob is None:
                    end = max((int((v.get("data_offsets") or [0, 0])[1]) for k, v in hdr.items() if k != "__metadata__" and isinstance(v, dict)), default=0)
                    if 8 + n + end > total:
                        prob = "file incompleto (download interrotto)"
                return "safetensors", prob, n
    if head[:2] == b"PK" or head[:2] == b"\x80\x02":
        return "pickle", None, 0
    low = head[:64].lstrip().lower()
    if low.startswith(b"<") or low.startswith(b"{\"error") or b"<html" in low:
        return "other", "pagina web al posto del file (link scaduto o accesso negato)", 0
    return "other", f"formato del file non riconosciuto ({os.path.basename(name)})", 0


def _range_get(url: str, end: int, headers: dict) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "colab-ai-server", "Range": f"bytes=0-{end}", **headers})
    with urllib.request.urlopen(req, timeout=25) as r:
        return r.read(end + 1)


def remote_weight_check(repo: str, filename: str) -> tuple[str, str | None]:
    """Format of a Hugging Face file from its first bytes. ("unknown", None) when it can't be read."""
    import urllib.parse as _up
    url = f"https://huggingface.co/{repo}/resolve/main/{_up.quote(filename)}"
    tok = os.environ.get("HF_TOKEN", "").strip()
    hd = {"Authorization": f"Bearer {tok}"} if tok else {}
    try:
        head = _range_get(url, 262143, hd)
        kind, prob, n = weight_kind(head, None, filename)
        if kind == "short" and n <= 64_000_000:
            head = _range_get(url, 8 + n - 1, hd)
            kind, prob, n = weight_kind(head, None, filename)
        return kind, prob
    except urllib.error.HTTPError as e:
        if e.code in (401, 403):
            return "denied", (f"Questo modello è protetto: apri huggingface.co/{repo}, accetta la licenza con lo stesso account "
                              "del tuo token Hugging Face (inserito nell'app), poi riavvia.")
        return "unknown", None
    except Exception:
        return "unknown", None


def local_weight_check(path: str) -> tuple[str, str | None]:
    try:
        total = os.path.getsize(path)
        with open(path, "rb") as f:
            head = f.read(262144)
            kind, prob, n = weight_kind(head, total, path)
            if kind == "short":
                f.seek(0)
                head = f.read(8 + n)
                kind, prob, n = weight_kind(head, total, path)
        return kind, prob
    except Exception as e:
        return "other", f"file illeggibile: {e}"


_PREC = {"fp8", "fp16", "fp32", "bf16", "f16", "f32", "f8", "e4m3fn", "e5m2", "e4m3", "e4m3fnuz", "scaled", "int8", "int4", "nf4",
         "fp4", "nvfp4", "mxfp4", "gguf", "comfy", "comfyui", "mixed", "quant", "quantized", "gptq", "awq", "bnb", "torchao", "convrot", "fp8mixed", "w4a8", "w6a8", "w4a4", "mxfp8"}


def family_key(file: str) -> str:
    """Same model, different precision (mirror of family_key in media_meta.rs)."""
    parts = str(file or "").split("/")
    base = parts[-1]
    stem = (base.rsplit(".", 1)[0] if "." in base else base).lower()
    if (stem.startswith("diffusion_pytorch_model") or stem == "model") and len(parts) >= 2:
        stem = parts[-2].lower()
    is_q = lambda t: len(t.lstrip("i")) >= 2 and t.lstrip("i")[0] == "q" and t.lstrip("i")[1:].isdigit()
    out, after_q = [], False
    for t in [x for x in re.split(r"[-_ ]", stem) if x]:
        if t in _PREC or is_q(t):
            after_q = is_q(t)
            continue
        if after_q and t in ("k", "m", "s", "l", "xs", "xxs", "nl", "0", "1"):
            continue
        after_q = False
        out.append(t)
    return "-".join(out)


def unique_local_name(repo: str, remote: str) -> str:
    """Local file name that can't collide with another model's file (many repos use the same names,
    e.g. diffusion_pytorch_model.safetensors in several folders)."""
    base = os.path.basename(remote)
    if "/" not in remote and base.lower() not in ("model.safetensors", "diffusion_pytorch_model.safetensors", "model.gguf"):
        return base
    slug = re.sub(r"[^A-Za-z0-9._-]+", "_", f"{repo.split('/')[-1]}__{remote.replace('/', '__')}")
    return slug[-180:]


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


def patch_comfyui_gguf_qwen3vl() -> None:
    loader_path = "/content/ComfyUI/custom_nodes/ComfyUI-GGUF/loader.py"
    with open(loader_path, "r", encoding="utf-8") as f:
        txt = f.read().replace("\r\n", "\n")
    txt = txt.replace(
        'pattern = r"[-_]?(?:ud-)?i?q[0-9]_[a-z0-9_\\-]{1,8}$"',
        'pattern = r"[-_]?(?:ud-|ad-)?i?q[0-9]_[a-z0-9_\\-]{1,8}$"',
    )
    if "def gguf_qwen3vl_mmproj_loader(" not in txt:
        helper = '''
def gguf_qwen3vl_mmproj_loader(path):
    tenc_fname = os.path.basename(path)
    tenc = strip_quant_suffix(os.path.splitext(tenc_fname)[0].lower())
    root = os.path.dirname(path)
    target = []
    for fname in os.listdir(root):
        name, ext = os.path.splitext(fname)
        if ext.lower() == ".gguf" and "mmproj" in name.lower() and tenc in name.lower():
            target.append(fname)
    if not target:
        logging.error(f"Error: Can't find qwen3vl mmproj for '{tenc_fname}'")
        return {}
    vsd, _ = gguf_sd_loader(os.path.join(root, target[0]), is_text_model=True)
    if "v.patch_embd.weight.1" in vsd:
        w1 = dequantize_tensor(vsd.pop("v.patch_embd.weight"), dtype=torch.float32)
        w2 = dequantize_tensor(vsd.pop("v.patch_embd.weight.1"), dtype=torch.float32)
        vsd["v.patch_embd.weight"] = torch.stack([w1, w2], dim=2)
    qwen3vl_map = {
        "v.patch_embd.": "model.visual.patch_embed.proj.",
        "v.position_embd.": "model.visual.pos_embed.",
        "v.post_ln.": "model.visual.merger.norm.",
        "mm.0.": "model.visual.merger.linear_fc1.",
        "mm.2.": "model.visual.merger.linear_fc2.",
        "v.deepstack.8.": "model.visual.deepstack_merger_list.0.",
        "v.deepstack.16.": "model.visual.deepstack_merger_list.1.",
        "v.deepstack.24.": "model.visual.deepstack_merger_list.2.",
        ".fc1.": ".linear_fc1.",
        ".fc2.": ".linear_fc2.",
        "v.blk.": "model.visual.blocks.",
        ".attn_out.": ".attn.proj.",
        ".attn_qkv.": ".attn.qkv.",
        ".ln1.": ".norm1.",
        ".ln2.": ".norm2.",
        ".ffn_up.": ".mlp.linear_fc1.",
        ".ffn_down.": ".mlp.linear_fc2.",
    }
    return sd_map_replace(vsd, qwen3vl_map)

'''
        marker = "def gguf_tokenizer_loader("
        if marker not in txt:
            raise RuntimeError("Impossibile applicare patch qwen3vl su ComfyUI-GGUF/loader.py")
        txt = txt.replace(marker, helper + marker, 1)
    if 'arch == "qwen3vl"' not in txt:
        target_hook = '        if arch == "qwen2vl":\n            vsd = gguf_mmproj_loader(path)\n            sd.update(vsd)'
        repl_hook = target_hook + '\n        if arch == "qwen3vl":\n            sd.update(gguf_qwen3vl_mmproj_loader(path))'
        if target_hook not in txt:
            raise RuntimeError("Hook arch qwen2vl non trovato in ComfyUI-GGUF/loader.py")
        txt = txt.replace(target_hook, repl_hook, 1)
    with open(loader_path, "w", encoding="utf-8") as f:
        f.write(txt)
    log("Patch Qwen3-VL mmproj applicata a ComfyUI-GGUF.")


def run_checked(cmd: list[str]) -> str:
    return subprocess.check_output(cmd, text=True).strip()


def _download_civitai(url: str, dst_path: str, token: str) -> None:
    """CivitAI model download. The token travels in a header (never in a URL, so it cannot end up in logs).
    CivitAI answers with a redirect to a signed CDN URL that supports ranges: it is resolved once and then
    fetched with 16 parallel connections by aria2c (curl alone uses a single, much slower connection)."""
    if os.path.exists(dst_path) and os.path.getsize(dst_path) > 500_000_000:
        return
    if not token:
        raise RuntimeError("Token CivitAI richiesto per scaricare questo modello. Inseriscilo nell'app.")
    tmp_path = dst_path + ".part"
    auth_hdr = f"Authorization: Bearer {token}"
    t0 = time.time()
    done = False
    if shutil.which("aria2c"):
        final_url = ""
        try:
            final_url = subprocess.run(
                ["curl", "-s", "-o", "/dev/null", "-w", "%{redirect_url}", "--max-time", "30", "-H", auth_hdr, url],
                capture_output=True, text=True, check=False,
            ).stdout.strip()
        except Exception:
            final_url = ""
        if final_url.startswith("http"):
            rc = subprocess.run(
                [
                    "aria2c", "-x", "16", "-s", "16", "-k", "8M", "--max-tries=5", "--retry-wait=2",
                    "--file-allocation=none", "--allow-overwrite=true", "--auto-file-renaming=false",
                    "--console-log-level=error", "--summary-interval=0", "--quiet=true",
                    "-d", os.path.dirname(tmp_path), "-o", os.path.basename(tmp_path),
                    final_url,
                ],
                check=False,
            ).returncode
            done = rc == 0 and os.path.exists(tmp_path)
            if not done:
                log("Download veloce CivitAI non riuscito: riprovo con una sola connessione...")
    if not done:
        r = subprocess.run(["curl", "-sfL", "--retry", "3", "--retry-delay", "2", "-H", auth_hdr, "-o", tmp_path, url], check=False)
        if r.returncode != 0:
            if os.path.exists(tmp_path):
                try:
                    os.remove(tmp_path)
                except OSError:
                    pass
            raise RuntimeError(f"Download CivitAI fallito (curl codice {r.returncode}): controlla il token CivitAI.")
    with open(tmp_path, "rb") as tf:
        head = tf.read(64).lstrip()
    if head.startswith((b"<!DOCTYPE", b"<html", b"<HTML")) or os.path.getsize(tmp_path) < 500_000_000:
        try:
            os.remove(tmp_path)
        except OSError:
            pass
        raise RuntimeError("Download CivitAI fallito o token non valido (ricevuta pagina HTML invece del modello).")
    os.replace(tmp_path, dst_path)
    dt = max(time.time() - t0, 0.1)
    gb = os.path.getsize(dst_path) / (1024 ** 3)
    log(f"✓ Scaricato {os.path.basename(dst_path)} da CivitAI ({gb:.2f} GiB in {dt:.0f} s, {gb * 1024 / dt:.0f} MB/s)")


# Image/video models come from "I miei modelli": one checkpoint file or the universal pipeline
MODEL_FAMILIES = (
    "checkpoint",
    "custom_media",
)


def _resolve_model_family(environ=None) -> str:
    env = os.environ if environ is None else environ
    configured = env.get("COLAB_IMAGE_MODEL") or env.get("IMAGE_MODEL") or "custom_media"
    family = configured.strip().lower()
    return family if family in MODEL_FAMILIES else "custom_media"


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
    model_family = _resolve_model_family()
    civitai_token = os.environ.get("CIVITAI_TOKEN", "").strip()

    try:
        smi = run_checked(["nvidia-smi", "--query-gpu=name,memory.total", "--format=csv,noheader"]).splitlines()[0]
    except Exception as exc:
        raise RuntimeError("Nessuna GPU rilevata sulla VM Colab.") from exc

    gpu_name, vram_str = [x.strip() for x in smi.split(",")]
    vram_mb = int(vram_str.split()[0])
    global _ACTIVE_STOP_METRICS
    _stop_metrics = threading.Event()
    _ACTIVE_STOP_METRICS = _stop_metrics

    def _metrics_loop() -> None:
        while not _stop_metrics.is_set():
            try:
                hw = collect_hw_metrics()
                if hw:
                    print("METRICS_JSON=" + json.dumps(hw), flush=True)
            except Exception:
                pass
            _stop_metrics.wait(1.0)

    threading.Thread(target=_metrics_loop, daemon=True).start()
    for pat in ("llama-server", "ftenv/bin/ft", "/content/strata/", "ComfyUI/main.py", "gradio_qwen_ui.py", "cloudflared"):
        subprocess.run(["pkill", "-f", pat], check=False)
    # The previous model's runtime config / tunnel log must never be mistaken for the new model's
    for stale_file in ("/content/comfy_runtime.json", "/content/cf.log", "/content/gradio_qwen_ui.py"):
        try:
            if os.path.exists(stale_file):
                os.remove(stale_file)
        except OSError:
            pass
    time.sleep(1.5)
    free_gb = shutil.disk_usage("/content").free / (1024 ** 3)
    ram_total_gb = 12.7
    try:
        with open("/proc/meminfo", encoding="utf-8") as mf:
            for ln in mf:
                if ln.startswith("MemTotal:"):
                    ram_total_gb = int(ln.split(":", 1)[1].strip().split()[0]) / (1024 * 1024)
                    break
    except Exception:
        pass
    log(f"GPU rilevata: {gpu_name} ({vram_mb} MB VRAM · RAM: {ram_total_gb:.1f} GB) · Disco libero: {free_gb:.1f} GB · Modello: {model_family}")

    clip_loader = "CLIPLoaderGGUF"
    clip_l_name = ""
    clip_vision_name = ""
    base_precision = "bf16"
    quantization = "disabled"
    load_device = "main_device"
    fuse_lora = True
    gpu_memory_preservation = 6.0
    vae_local = ""
    unet_weight_dtype = "default"
    unet_low_local = ""
    lora_high_local = ""
    lora_low_local = ""
    unet_local = ""
    unet_loader = "UNETLoader"
    clip_name = ""
    audio_vae_local = ""
    upscaler_local = ""
    ckpt_spec: dict = {}
    ckpt_local = ""
    custom_spec: dict = {}
    custom_backend = "comfyui"
    custom_arch = ""
    custom_kind = "image"
    custom_packaging = "checkpoint"
    custom_clip_type = ""
    custom_clip3_name = ""
    custom_companions: list[dict] = []
    custom_dl_tasks: list[tuple[str, str, str, str]] = []  # (source, repo_or_url, remote, dst_subpath)
    vae_tiling = None

    try:
        user_settings = json.loads(os.environ.get("MODEL_SETTINGS", "") or "{}")
        if not isinstance(user_settings, dict):
            user_settings = {}
    except Exception:
        user_settings = {}

    if "vaeTiling" in user_settings and isinstance(user_settings["vaeTiling"], bool):
        vae_tiling = user_settings["vaeTiling"]

    def _split_repo_file(spec_str: str) -> tuple[str, str]:
        s = (spec_str or "").strip()
        if not s:
            return "", ""
        if "|" in s:
            r, f = s.split("|", 1)
            return r.strip(), f.strip()
        parts = [p for p in s.split("/") if p]
        if len(parts) >= 3:
            return f"{parts[0]}/{parts[1]}", "/".join(parts[2:])
        return "", ""

    if model_family == "custom_media":
        try:
            custom_spec = json.loads(os.environ.get("CUSTOM_MEDIA_SPEC", "") or "{}")
        except Exception:
            custom_spec = {}
        if not custom_spec.get("repo"):
            raise RuntimeError("Specifica modello mancante: riaggiungi il modello dalla scheda Modelli.")
        custom_arch = str(user_settings.get("arch") or custom_spec.get("arch") or "sdxl")
        custom_kind = "video" if custom_arch in VIDEO_ARCHS or custom_spec.get("kind") == "video" else "image"
        custom_backend = str(user_settings.get("backend") or custom_spec.get("backend") or ("diffusers" if custom_arch.startswith("diffusers_") else "comfyui"))
        if custom_arch.startswith("diffusers_"):
            custom_backend = "diffusers"
        custom_packaging = str(custom_spec.get("packaging") or ("diffusers" if custom_backend == "diffusers" else "checkpoint"))
        if custom_backend == "diffusers" and custom_spec.get("source", "hf") != "civitai" and hf_has_model_index(custom_spec["repo"]) is False:
            # a GGUF / safetensors bundle is not a Diffusers pipeline ("404 model_index.json" at the first prompt)
            raise RuntimeError(
                "Questo modello non è nel formato Diffusers (manca model_index.json), quindi non può partire così. "
                "Aggiorna l'app: lo riconosce da sola. Altrimenti rimuovilo e aggiungilo di nuovo dalla scheda Modelli scegliendo l'architettura giusta."
            )
        variants = custom_spec.get("variants") or []
        # files quantized for other runtimes (torchao, bitsandbytes, MLX, AWQ, GPTQ): ComfyUI can't load them
        def _unloadable(f):
            l = str(f or "").lower()
            if any(k in l for k in ("torchao", "-bnb", "_bnb", "bnb-", "bnb_", "bitsandbytes", "mlx")):
                return True
            # "…_w4a8_gptq" and the like are ComfyUI's own formats
            if any(k in l for k in ("awq", "gptq")) and not any(k in l for k in ("w4a8", "w4a4", "w6a8", "convrot", "nvfp4")):
                return True
            m_sh = re.search(r"-\d+-of-(\d+)", l)
            if m_sh and int(m_sh.group(1)) > 1:
                return True  # one piece of a model split in several files
            # NVFP4 / FP4 need a Blackwell GPU (G4)
            return vram_mb < 90000 and any(k in l for k in ("nvfp4", "mxfp4", "-fp4", "_fp4"))
        vram_gib = vram_mb / 1024.0
        wanted_file = str(user_settings.get("file") or user_settings.get("quant") or "")
        chosen_v = None
        if wanted_file and variants:
            chosen_v = next((v for v in variants if (v.get("file") == wanted_file or v.get("name") == wanted_file) and not _unloadable(v.get("file"))), None)
        if chosen_v is None and variants:
            # Pick best compatible variant for this GPU's actual VRAM
            usable = [v for v in variants if not v.get("incompatibleQuant") and not _unloadable(v.get("file"))]
            if not usable:
                usable = variants
            fam0 = family_key(custom_spec.get("file") or "")
            if fam0 and any(family_key(v.get("file")) == fam0 for v in usable):
                usable = [v for v in usable if family_key(v.get("file")) == fam0]
            # Prefer perGpu pick from Rust if available
            per_gpu = custom_spec.get("perGpu") or []
            gpu_tag = "G4" if vram_mb >= 85000 else ("H100" if vram_mb >= 70000 else ("A100" if vram_mb >= 35000 else ("L4" if vram_mb >= 20000 else "T4")))
            pg = next((g for g in per_gpu if str(g.get("gpu", "")).upper() == gpu_tag and g.get("fits")), None)
            if pg and pg.get("file"):
                chosen_v = next((v for v in usable if v.get("file") == pg["file"]), None)
            if chosen_v is None:
                chosen_v = next((v for v in usable if v.get("file") == custom_spec.get("file") and not _unloadable(v.get("file"))), None)
            if chosen_v is None:
                # largest GGUF that leaves room for the encoders, else the first usable file
                fit = [v for v in usable if str(v.get("file", "")).lower().endswith(".gguf") and 0 < int(v.get("size") or 0) < vram_gib * 0.62 * 1024 ** 3]
                chosen_v = max(fit, key=lambda v: int(v.get("size") or 0)) if fit else usable[0]

        # Read the first bytes of the chosen file on Hugging Face: if it is not something ComfyUI can load
        # (whatever its name says), take the next best file of the same model, without asking.
        if variants and custom_backend == "comfyui" and custom_spec.get("source", "hf") != "civitai" and not (chosen_v or {}).get("civitaiUrl"):
            usable_all = [v for v in variants if not v.get("incompatibleQuant") and not _unloadable(v.get("file"))]
            # a repo can hold several different models: stay inside the one the user picked
            fam = family_key((chosen_v or {}).get("file") or custom_spec.get("file") or "")
            if fam and any(family_key(v.get("file")) == fam for v in usable_all):
                usable_all = [v for v in usable_all if family_key(v.get("file")) == fam]
            def _rank(v):
                f = str(v.get("file", "")).lower()
                sz = int(v.get("size") or 0) / 1024 ** 3
                fits = sz == 0 or sz < vram_gib * (0.62 if f.endswith(".gguf") else 0.9)
                return (0 if fits else 1, -sz if fits else sz)
            cands = ([chosen_v] if chosen_v else []) + sorted([v for v in usable_all if v is not chosen_v], key=_rank)
            picked = None
            skipped = []
            for v in cands[:8]:
                vf = str(v.get("file") or "")
                kind, prob = remote_weight_check(custom_spec["repo"], vf)
                if kind == "denied":
                    raise RuntimeError(prob)
                if prob:
                    skipped.append(f"{vf}: {prob}")
                    log(f"Salto {vf}: {prob}")
                    continue
                if kind == "gguf":
                    v["packaging"] = "gguf"
                elif kind in ("safetensors", "pickle") and v.get("packaging") == "gguf":
                    v["packaging"] = "unet"
                picked = v
                break
            if picked is None and skipped:
                raise RuntimeError("Nessun file di questo modello si può usare con ComfyUI:\n- " + "\n- ".join(skipped[:6]))
            if picked is not None and picked is not chosen_v:
                log(f"Uso invece {picked.get('file')} (funziona con ComfyUI).")
                chosen_v = picked

        main_file = (chosen_v.get("file") if chosen_v else None) or custom_spec.get("file") or ""
        main_size = int(chosen_v.get("size", 0) if chosen_v else 0)
        main_dtype = str(chosen_v.get("dtype", "unknown") if chosen_v else "unknown")
        if chosen_v and chosen_v.get("packaging"):
            custom_packaging = str(chosen_v["packaging"])
        # the format is the file's own: a .safetensors next to GGUF files in the same repo is not GGUF
        if custom_packaging == "gguf" and main_file and not main_file.lower().endswith(".gguf"):
            custom_packaging = "unet"
        main_civitai_url = (chosen_v.get("civitaiUrl") if chosen_v else None) or custom_spec.get("civitaiUrl") or ""
        main_src = "civitai" if (custom_spec.get("source") == "civitai" or main_civitai_url) else "hf"

        if custom_backend == "comfyui":
            if not main_file:
                raise RuntimeError("Nessun file pesi selezionato per questo modello.")
            # unique local name: two models (or two folders of one repo) often share a file name
            base_fn = os.path.basename(main_file) if main_src == "civitai" else unique_local_name(custom_spec["repo"], main_file)
            if custom_packaging == "checkpoint":
                ckpt_local = base_fn
                unet_local = base_fn
                unet_loader = "CheckpointLoaderSimple"
                custom_dl_tasks.append((main_src, main_civitai_url if main_src == "civitai" else custom_spec["repo"], main_file, f"checkpoints/{base_fn}"))
            else:
                unet_local = base_fn
                unet_loader = "UnetLoaderGGUF" if base_fn.lower().endswith(".gguf") else "UNETLoader"
                custom_dl_tasks.append((main_src, main_civitai_url if main_src == "civitai" else custom_spec["repo"], main_file, f"diffusion_models/{base_fn}"))
                if chosen_v and chosen_v.get("lowNoiseFile"):
                    lnf = str(chosen_v["lowNoiseFile"])
                    unet_low_local = os.path.basename(lnf) if chosen_v.get("lowNoiseCivitaiUrl") else unique_local_name(custom_spec["repo"], lnf)
                    low_url = str(chosen_v.get("lowNoiseCivitaiUrl") or "")
                    if low_url:
                        # CivitAI keeps HIGH and LOW as separate versions: download LOW from its own link
                        custom_dl_tasks.append(("civitai", low_url, lnf, f"diffusion_models/{unet_low_local}"))
                    else:
                        custom_dl_tasks.append(("hf", custom_spec["repo"], lnf, f"diffusion_models/{unet_low_local}"))

            # Precision / FP8 casting
            prec = str(user_settings.get("precision") or "auto")
            raw_gib = main_size / (1024 ** 3) if main_size else 0.0
            auto_fp8 = (unet_loader == "UNETLoader") and main_dtype in ("bf16", "fp16", "fp32", "unknown") and raw_gib > 0 and (raw_gib + 3.5 > vram_gib * 0.90)
            if prec in ("fp8", "fp8_e4m3fn") and unet_loader == "UNETLoader":
                unet_weight_dtype = "fp8_e4m3fn"
            elif prec in ("bf16", "fp16", "default"):
                unet_weight_dtype = "default"
            elif auto_fp8:
                unet_weight_dtype = "fp8_e4m3fn"

            # Companions (T4 uses GGUF/compact encoders if available)
            comp_list = (custom_spec.get("companionsT4") if vram_mb < 20000 and custom_spec.get("companionsT4") else custom_spec.get("companions")) or []
            custom_companions = [dict(c) for c in comp_list]

            # Manual encoder / VAE overrides from MODEL_SETTINGS or custom_spec
            enc_ov = str(user_settings.get("customEncoder") or custom_spec.get("customEncoder") or "").strip()
            vae_ov = str(user_settings.get("customVae") or custom_spec.get("customVae") or "").strip()
            if enc_ov:
                er, ef = _split_repo_file(enc_ov)
                if er and ef:
                    replaced = False
                    for c in custom_companions:
                        if c.get("role") in ("clip", "clip2"):
                            c["repo"], c["file"] = er, ef
                            if ef.lower().endswith(".gguf"):
                                c["loader"] = "DualCLIPLoaderGGUF" if "Dual" in str(c.get("loader", "")) else "CLIPLoaderGGUF"
                            replaced = True
                            break
                    if not replaced:
                        custom_companions.append({"role": "clip", "repo": er, "file": ef, "loader": "CLIPLoaderGGUF" if ef.lower().endswith(".gguf") else "CLIPLoader", "clipType": custom_arch})
            if vae_ov:
                vr, vf = _split_repo_file(vae_ov)
                if vr and vf:
                    custom_companions = [c for c in custom_companions if c.get("role") != "vae"]
                    custom_companions.append({"role": "vae", "repo": vr, "file": vf, "loader": "VAELoader"})

            clip_loader = ""
            for c in custom_companions:
                role = str(c.get("role") or "")
                crepo, cfile = str(c.get("repo") or ""), str(c.get("file") or "")
                if not crepo or not cfile:
                    continue
                cfn = os.path.basename(cfile)
                if cfn.lower() in ("model.safetensors", "diffusion_pytorch_model.safetensors"):
                    cfn = unique_local_name(crepo, cfile)  # the same generic name in many repos
                if role == "clip":
                    clip_name = cfn
                    clip_loader = str(c.get("loader") or clip_loader or "CLIPLoader")
                    custom_clip_type = str(c.get("clipType") or custom_clip_type)
                    custom_dl_tasks.append(("hf", crepo, cfile, f"text_encoders/{cfn}"))
                elif role == "clip2":
                    clip_l_name = clip_name or cfn
                    clip_name = cfn
                    clip_loader = str(c.get("loader") or clip_loader or "DualCLIPLoader")
                    custom_clip_type = str(c.get("clipType") or custom_clip_type)
                    custom_dl_tasks.append(("hf", crepo, cfile, f"text_encoders/{cfn}"))
                elif role == "clip3":
                    custom_clip3_name = cfn
                    clip_loader = "TripleCLIPLoader"
                    custom_clip_type = str(c.get("clipType") or custom_clip_type)
                    custom_dl_tasks.append(("hf", crepo, cfile, f"text_encoders/{cfn}"))
                elif role == "vae":
                    vae_local = cfn
                    custom_dl_tasks.append(("hf", crepo, cfile, f"vae/{cfn}"))
                elif role == "audio_vae":
                    audio_vae_local = cfn
                    custom_dl_tasks.append(("hf", crepo, cfile, f"vae/{cfn}"))
                elif role == "clip_vision":
                    clip_vision_name = cfn
                    custom_dl_tasks.append(("hf", crepo, cfile, f"clip_vision/{cfn}"))

        log(f"Modello universale: {custom_spec.get('name', custom_spec['repo'])} · arch={custom_arch} · motore={custom_backend} · pkg={custom_packaging} · file={main_file} · dtype={unet_weight_dtype}")
    elif model_family == "checkpoint":
        # An image model the user added from the model browser: ONE .safetensors checkpoint (SD 1.5 / SDXL ...)
        # that already contains the text encoders and the VAE.
        try:
            ckpt_spec = json.loads(os.environ.get("CHECKPOINT_SPEC", "") or "{}")
        except Exception:
            ckpt_spec = {}
        if not ckpt_spec.get("repo") or not ckpt_spec.get("file"):
            raise RuntimeError("Modello immagini senza file: riaggiungilo dalla scheda Modelli.")
        ckpt_local = os.path.basename(ckpt_spec["file"])
        unet_local = ckpt_local
        unet_loader = "CheckpointLoaderSimple"
        log(f"Checkpoint: {ckpt_spec.get('name', ckpt_local)} ({ckpt_spec.get('arch', 'sdxl').upper()}) · {ckpt_spec['repo']}/{ckpt_spec['file']}")
    else:
        raise RuntimeError(f"Famiglia modello sconosciuta: {model_family}")

    # Apply user precision override for built-in models as well
    if model_family != "custom_media" and user_settings:
        prec_ov = str(user_settings.get("precision") or "")
        if prec_ov in ("fp8", "fp8_e4m3fn") and unet_loader == "UNETLoader":
            unet_weight_dtype = "fp8_e4m3fn"
        elif prec_ov in ("bf16", "fp16", "default") and unet_loader == "UNETLoader":
            unet_weight_dtype = "default"

    if model_family == "custom_media" and custom_backend == "diffusers":
        log("Preparazione motore universale Diffusers + cloudflared...")
        subprocess.run(
            [
                "bash",
                "-lc",
                """
set -euo pipefail
if [ ! -x /usr/local/bin/cloudflared ]; then
  curl -fsSL -o /usr/local/bin/cloudflared 'https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64' && chmod +x /usr/local/bin/cloudflared
fi
""",
            ],
            check=True,
        )
        diff_marker = "/content/.diffusers_deps_ok_v1"
        if not os.path.exists(diff_marker):
            log("Installazione dipendenze Diffusers (diffusers, accelerate, transformers, imageio)...")
            subprocess.run(
                [
                    "pip", "install", "--no-cache-dir", "--no-input", "-q",
                    "diffusers>=0.33.1", "accelerate>=1.6.0", "transformers>=4.49.0",
                    "safetensors", "sentencepiece", "protobuf", "huggingface_hub",
                    "imageio[ffmpeg]", "gradio==6.33.0",
                ],
                check=True,
            )
            with open(diff_marker, "w", encoding="utf-8") as f:
                f.write("ok\n")
        else:
            log("Dipendenze Diffusers già pronte in cache.")

        mem_line = run_checked(["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"]).splitlines()[0]
        vram_used_mb, vram_total_mb = [int(x.strip()) for x in mem_line.split(",")]
        runtime_cfg = {
            "model_family": "custom_media",
            "backend": "diffusers",
            "gpu": gpu_name,
            "vram_used_mb": vram_used_mb,
            "vram_total_mb": vram_total_mb,
            "repo": custom_spec["repo"],
            "arch": custom_arch,
            "kind": custom_kind,
            "display_name": custom_spec.get("name") or custom_spec["repo"],
            "custom_id": custom_spec.get("id", ""),
            "vae_tiling": True if vae_tiling is None else bool(vae_tiling),
            "cpu_offload": str(user_settings.get("cpuOffload") or "auto"),
            "precision": str(user_settings.get("precision") or "auto"),
            "defaults": custom_spec.get("defaults") or {},
            "user_defaults": user_settings,
            "api_key": API_KEY,
            "unet_name": custom_spec["repo"],
        }
        with open("/content/comfy_runtime.json", "w", encoding="utf-8") as f:
            json.dump(runtime_cfg, f, indent=2)
        with open("/content/gradio_qwen_ui.py", "w", encoding="utf-8") as f:
            f.write(GRADIO_UI_CODE)
        for _stale in ("/content/llama_cmd.json", "/content/comfy_cmd.json"):
            try:
                if os.path.exists(_stale):
                    os.remove(_stale)
            except OSError:
                pass
        subprocess.run(["pkill", "-f", "llama-server|ftenv/bin/ft|/content/strata/"], check=False)
        subprocess.run(["pkill", "-f", "ComfyUI/main.py"], check=False)
        subprocess.run(["pkill", "-f", "gradio_qwen_ui.py"], check=False)
        subprocess.run(["pkill", "-f", "cloudflared"], check=False)
        time.sleep(1)
        log("Avvio interfaccia Web UI (motore Diffusers)...")
        with open("/content/gradio_ui.log", "w", encoding="utf-8") as ui_log:
            ui_proc = subprocess.Popen(
                [sys.executable, "/content/gradio_qwen_ui.py"],
                stdin=subprocess.DEVNULL,
                stdout=ui_log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        ui_ready = False
        for _ in range(60):
            if ui_proc.poll() is not None:
                with open("/content/gradio_ui.log", encoding="utf-8", errors="replace") as f:
                    raise RuntimeError("Interfaccia Diffusers terminata:\n" + f.read()[-2000:])
            try:
                with urllib.request.urlopen(f"http://127.0.0.1:{UI_PORT}/", timeout=2) as resp:
                    if resp.status == 200:
                        ui_ready = True
                        break
            except Exception:
                pass
            time.sleep(1)
        if not ui_ready:
            raise RuntimeError("Timeout avvio interfaccia Diffusers.")

        ts_u = ts_ensure(UI_PORT, log, wait=(45 if os.environ.get("TS_AUTHKEY") else 120))  # optional private link (Tailscale)
        tunnel_url = None
        last_cf_err = ""
        for cf_attempt in range(1, (2 if ts_u else 6)):
            subprocess.run(["pkill", "-f", "cloudflared"], check=False)
            time.sleep(0.5)
            with open("/content/cf.log", "w", encoding="utf-8") as cf_log:
                cf_proc = subprocess.Popen(
                    ["cloudflared", "tunnel", "--protocol", "http2", "--no-autoupdate", "--url", f"http://127.0.0.1:{UI_PORT}"],
                    stdin=subprocess.DEVNULL,
                    stdout=cf_log,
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
        if tunnel_url:
            if not ts_u:  # with Tailscale up, Cloudflare is only the fallback: no DNS wait
                log("Attesa propagazione DNS autoritativo Cloudflare...")
                _wait_cf_dns_authoritative(tunnel_url, max_wait=25.0)
        _stop_metrics.set()
        hw = collect_hw_metrics()
        payload = {
            "mode": custom_spec.get("id") or "comfyui",
            "url": tunnel_url or "",
            "ts_url": ts_u,
            "gpu": gpu_name,
            "vram_used_mb": vram_used_mb,
            "vram_total_mb": vram_total_mb,
            "ctx": 0,
            "model_file": f"diffusers:{custom_spec['repo']}",
        }
        for k in ("gpu_util", "gpu_temp_c", "cpu_pct", "ram_used_gb", "ram_total_gb", "disk_used_gb", "disk_total_gb", "disk_pct", "disk_read_mbs", "disk_write_mbs", "disk_busy_pct"):
            if k in hw:
                payload[k] = hw[k]
        log("READY_JSON=" + json.dumps(payload))
        return

    log("Installazione rapida ComfyUI, nodi e aria2/cloudflared...")
    subprocess.run(
        [
            "bash",
            "-lc",
            f"""
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive
if ! command -v aria2c >/dev/null 2>&1; then
  (apt-get update -qq && apt-get install -y -qq aria2 >/dev/null 2>&1) &
fi
if [ ! -d /content/ComfyUI ]; then
  git clone --depth 1 --single-branch https://github.com/comfyanonymous/ComfyUI.git /content/ComfyUI &
fi
if [ ! -x /usr/local/bin/cloudflared ]; then
  curl -fsSL -o /usr/local/bin/cloudflared 'https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-amd64' && chmod +x /usr/local/bin/cloudflared &
fi
wait
if [ ! -d /content/ComfyUI/custom_nodes/ComfyUI-GGUF ]; then
  git clone --depth 1 --single-branch https://github.com/city96/ComfyUI-GGUF.git /content/ComfyUI/custom_nodes/ComfyUI-GGUF &
fi
wait
""",
        ],
        check=True,
    )

    deps_marker = "/content/.comfy_deps_ok_v2"
    if not os.path.exists(deps_marker):
        log("Installazione dipendenze Python in un unico passaggio...")
        extra_pkgs = ["huggingface_hub", "gguf", "protobuf", "gradio"]
        subprocess.run(
            ["pip", "install", "--no-cache-dir", "--no-input", "-q", "-r", "/content/ComfyUI/requirements.txt", *extra_pkgs],
            check=True,
        )
        with open(deps_marker, "w", encoding="utf-8") as f:
            f.write("ok\n")
    else:
        log("Dipendenze Python già pronte in cache.")

    # The web UI is written and tested against this exact Gradio release (theme/css in launch())
    gradio_pin = "6.33.0"
    gv = subprocess.run([sys.executable, "-c", "import gradio; print(gradio.__version__)"], capture_output=True, text=True)
    if gv.stdout.strip() != gradio_pin:
        log(f"Aggiornamento interfaccia web (Gradio {gv.stdout.strip() or 'assente'} → {gradio_pin})...")
        subprocess.run(["pip", "install", "--no-cache-dir", "--no-input", "-q", f"gradio=={gradio_pin}"], check=True)

    patch_comfyui_gguf_qwen3vl()
    install_colab_nodes()

    import urllib.parse
    from concurrent.futures import ThreadPoolExecutor

    models_dir = "/content/ComfyUI/models"
    os.makedirs(f"{models_dir}/checkpoints", exist_ok=True)
    os.makedirs(f"{models_dir}/diffusion_models", exist_ok=True)
    os.makedirs(f"{models_dir}/text_encoders", exist_ok=True)
    os.makedirs(f"{models_dir}/vae", exist_ok=True)
    os.makedirs(f"{models_dir}/loras", exist_ok=True)
    os.makedirs(f"{models_dir}/clip_vision", exist_ok=True)
    for d in ("latent_upscale_models", "upscale_models", "frame_interpolation"):  # files fetched only when they are needed
        os.makedirs(f"{models_dir}/{d}", exist_ok=True)

    has_aria2 = shutil.which("aria2c") is not None

    def _hf_fetch(repo_id: str, filename: str, dst_path: str) -> None:
        if os.path.exists(dst_path) and os.path.getsize(dst_path) > 1024:
            return
        url = f"https://huggingface.co/{repo_id}/resolve/main/{urllib.parse.quote(filename)}"
        dst_dir = os.path.dirname(dst_path)
        dst_name = os.path.basename(dst_path)
        part_name = f".{dst_name}.{os.getpid()}.{threading.get_ident()}.part"
        part_path = os.path.join(dst_dir, part_name)
        if has_aria2:
            cmd = [
                "aria2c",
                "-x", "16",
                "-s", "16",
                "-k", "8M",
                "--file-allocation=none",
                "--allow-overwrite=true",
                "--auto-file-renaming=false",
                "--console-log-level=error",
                "--summary-interval=0",
                "-d", dst_dir,
                "-o", part_name,
            ]
            hf_tok_env = os.environ.get("HF_TOKEN", "").strip()
            if hf_tok_env:
                cmd.extend(["--header", f"Authorization: Bearer {hf_tok_env}"])
            cmd.append(url)
            t0 = time.time()
            rc = subprocess.run(cmd, check=False).returncode
            if rc == 0 and os.path.exists(part_path) and os.path.getsize(part_path) > 1024:
                os.replace(part_path, dst_path)
                size = os.path.getsize(dst_path)
                dt = max(0.1, time.time() - t0)
                log(f"✓ Scaricato {dst_name} ({size/(1024**3):.2f} GiB in {dt:.0f} s, {size/dt/1e6:.0f} MB/s)")
                return
            for p in (part_path, part_path + ".aria2"):
                if os.path.exists(p):
                    try:
                        os.remove(p)
                    except OSError:
                        pass
        cache_dir = tempfile.mkdtemp(dir="/content", prefix="hf_cache_")
        try:
            dl = hf_download(repo_id, filename, cache_dir)
            shutil.move(dl, dst_path)
        finally:
            shutil.rmtree(cache_dir, ignore_errors=True)
        log(f"✓ Scaricato {dst_name}")

    def _fetch_parallel(tasks: list[tuple[str, str, str]]) -> None:
        if not tasks:
            return
        with ThreadPoolExecutor(max_workers=min(4, len(tasks))) as ex:
            futs = [ex.submit(_hf_fetch, r, fn, dst) for r, fn, dst in tasks]
            for fut in futs:
                fut.result()

    cur_free_gb = shutil.disk_usage("/content").free / (1024 ** 3)
    if cur_free_gb < 45.0:
        shutil.rmtree("/content/strata", ignore_errors=True)  # Strata's copy of a chat model: it comes back when needed
        keep_names = {
            x
            for x in (
                unet_local,
                unet_low_local,
                clip_name,
                clip_l_name,
                clip_vision_name,
                vae_local,
                audio_vae_local,
                lora_high_local,
                lora_low_local,
                locals().get("ckpt_local"),
                locals().get("upscaler_local"),
            )
            if x
        }
        if model_family == "custom_media":
            for _, _, _, sub in custom_dl_tasks:
                keep_names.add(os.path.basename(sub))
        # LRU eviction: collect candidate model files sorted oldest-mtime first and delete until >= 45 GB free
        candidates: list[tuple[float, int, str]] = []
        for d in (
            "/content/models",
            f"{models_dir}/diffusion_models",
            f"{models_dir}/checkpoints",
            f"{models_dir}/text_encoders",
            f"{models_dir}/vae",
            f"{models_dir}/clip_vision",
            f"{models_dir}/loras",
        ):
            if not os.path.isdir(d):
                continue
            for root_d, _, files in os.walk(d):
                for fn in files:
                    if fn in keep_names:
                        continue
                    if fn.lower().endswith((".safetensors", ".gguf", ".ckpt", ".bin")):
                        fp = os.path.join(root_d, fn)
                        try:
                            st = os.stat(fp)
                            candidates.append((st.st_mtime, st.st_size, fp))
                        except OSError:
                            pass
        candidates.sort(key=lambda x: x[0])
        freed_bytes = 0
        for _, sz, fp in candidates:
            if shutil.disk_usage("/content").free / (1024 ** 3) >= 45.0:
                break
            try:
                os.remove(fp)
                freed_bytes += sz
            except OSError:
                pass
        if freed_bytes > 0:
            new_free_gb = shutil.disk_usage("/content").free / (1024 ** 3)
            log(f"Pulizia LRU disco prima del download: {cur_free_gb:.1f} GB → {new_free_gb:.1f} GB (+{freed_bytes / (1024**3):.1f} GB)")

    if model_family == "custom_media":
        log(f"Download parallelo modello universale ({len(custom_dl_tasks)} file)...")
        def _dl_one(item: tuple[str, str, str, str]) -> None:
            src, repo_or_url, remote_fn, sub = item
            dst = f"{models_dir}/{sub}"
            if src == "civitai":
                _download_civitai(repo_or_url, dst, civitai_token)
            else:
                _hf_fetch(repo_or_url, remote_fn, dst)
        with ThreadPoolExecutor(max_workers=min(4, max(1, len(custom_dl_tasks)))) as ex:
            futs = [ex.submit(_dl_one, t) for t in custom_dl_tasks]
            for fut in futs:
                fut.result()
        # every downloaded file is checked from its content: an interrupted download is fetched again,
        # and the loader follows what the main file really is (GGUF or safetensors)
        for t in custom_dl_tasks:
            dst = f"{models_dir}/{t[3]}"
            kind, prob = local_weight_check(dst)
            if prob:
                log(f"{os.path.basename(dst)}: {prob}. Lo scarico di nuovo...")
                try:
                    os.remove(dst)
                except OSError:
                    pass
                _dl_one(t)
                kind, prob = local_weight_check(dst)
                if prob:
                    raise RuntimeError(f"{os.path.basename(t[2])}: {prob}")
            if t[3].startswith("diffusion_models/") and os.path.basename(dst) in (unet_local, unet_low_local):
                if kind == "gguf" and unet_loader != "UnetLoaderGGUF":
                    log(f"{os.path.basename(dst)} è un GGUF: uso il caricatore GGUF.")
                    unet_loader = "UnetLoaderGGUF"
                elif kind in ("safetensors", "pickle") and unet_loader == "UnetLoaderGGUF":
                    log(f"{os.path.basename(dst)} non è un GGUF: uso il caricatore normale.")
                    unet_loader = "UNETLoader"
    elif model_family == "checkpoint":
        log(f"Download checkpoint {ckpt_local}...")
        _hf_fetch(ckpt_spec["repo"], ckpt_spec["file"], f"{models_dir}/checkpoints/{ckpt_local}")

    for _stale in ("/content/llama_cmd.json", "/content/comfy_cmd.json"):
        try:
            if os.path.exists(_stale):
                os.remove(_stale)
        except OSError:
            pass
    subprocess.run(["pkill", "-f", "llama-server|ftenv/bin/ft|/content/strata/"], check=False)
    subprocess.run(["pkill", "-f", "ComfyUI/main.py"], check=False)
    subprocess.run(["pkill", "-f", "gradio_qwen_ui.py"], check=False)
    subprocess.run(["pkill", "-f", "cloudflared"], check=False)
    time.sleep(1)

    log("Avvio motore ComfyUI su GPU...")
    comfy_cmd = [sys.executable, "/content/ComfyUI/main.py", "--listen", "127.0.0.1", "--port", str(COMFY_PORT)]
    if vram_mb < 20000:
        # Su T4 (16 GB VRAM / 12.7 GB RAM host) evita cache RAM aggressiva e mantiene margine VRAM
        comfy_cmd.extend(["--cache-none", "--vram-headroom", "0.8"])
    elif vram_mb < 38000 and model_family == "custom_media":
        # Su L4 (24 GB VRAM) mantiene margine per i modelli grandi (encoder + KV cache)
        comfy_cmd.extend(["--vram-headroom", "0.6"])

    # Honor explicit user memory overrides from MODEL_SETTINGS
    if user_settings.get("cacheNone") and "--cache-none" not in comfy_cmd:
        comfy_cmd.append("--cache-none")
    offload_ov = str(user_settings.get("cpuOffload") or "")
    if offload_ov == "cpu" and "--lowvram" not in comfy_cmd:
        comfy_cmd.append("--lowvram")
    elif offload_ov == "gpu" and vram_mb >= 35000 and "--highvram" not in comfy_cmd:
        comfy_cmd.append("--highvram")
    comfy_env = {**os.environ, "PYTORCH_CUDA_ALLOC_CONF": "expandable_segments:True"}
    try:
        with open("/content/comfy_cmd.json", "w", encoding="utf-8") as cf:
            json.dump({"cmd": comfy_cmd}, cf)
    except Exception:
        pass
    with open("/content/comfyui.log", "w", encoding="utf-8") as comfy_log:
        comfy_proc = subprocess.Popen(
            comfy_cmd,
            env=comfy_env,
            stdin=subprocess.DEVNULL,
            stdout=comfy_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

    if model_family == "checkpoint":
        probe_node = "CheckpointLoaderSimple"
    elif model_family == "custom_media":
        probe_node = "UnetLoaderGGUF" if unet_loader == "UnetLoaderGGUF" else ("CheckpointLoaderSimple" if unet_loader == "CheckpointLoaderSimple" else "UNETLoader")
    obj_info = None
    for i in range(90):
        if comfy_proc.poll() is not None:
            with open("/content/comfyui.log", encoding="utf-8", errors="replace") as f:
                raise RuntimeError("ComfyUI terminato:\n" + f.read()[-2500:])
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{COMFY_PORT}/object_info/{probe_node}", timeout=3) as resp:
                if resp.status == 200:
                    data = json.loads(resp.read().decode("utf-8"))
                    if probe_node in data:
                        obj_info = data
                        break
                    # Server is up but custom node failed to import!
                    with open("/content/comfyui.log", encoding="utf-8", errors="replace") as f:
                        raise RuntimeError(f"Nodo '{probe_node}' non caricato in ComfyUI:\n" + f.read()[-2500:])
        except RuntimeError:
            raise
        except Exception:
            pass
        if i % 5 == 0 and i > 0:
            log(f"Attendere avvio ComfyUI... ({i * 2}s)")
        time.sleep(2)

    if obj_info is None:
        raise RuntimeError("Timeout avvio ComfyUI. Controlla /content/comfyui.log")

    # Detect exact autogrow key for reference images in TextEncodeQwenImage21
    image_input_key = "images.image_1"
    mem_line = run_checked(
        ["nvidia-smi", "--query-gpu=memory.used,memory.total", "--format=csv,noheader,nounits"]
    ).splitlines()[0]
    vram_used_mb, vram_total_mb = [int(x.strip()) for x in mem_line.split(",")]

    runtime_cfg = {
        "model_family": model_family,
        "gpu": gpu_name,
        "vram_used_mb": vram_used_mb,
        "vram_total_mb": vram_total_mb,
        "unet_loader": unet_loader,
        "unet_weight_dtype": unet_weight_dtype,
        "unet_name": unet_local,
        "unet_low_name": unet_low_local,
        "lora_high": lora_high_local,
        "lora_low": lora_low_local,
        "clip_loader": clip_loader,
        "clip_name": clip_name,
        "clip_l_name": clip_l_name,
        "clip_vision_name": clip_vision_name,
        "base_precision": base_precision,
        "quantization": quantization,
        "load_device": load_device,
        "fuse_lora": fuse_lora,
        "gpu_memory_preservation": gpu_memory_preservation,
        "civitai_token": civitai_token,
        "vae_name": vae_local,
        "audio_vae_name": audio_vae_local,
        "latent_upscaler_name": upscaler_local,
        "image_input_key": image_input_key,
        "api_key": API_KEY,
        "checkpoint_name": ckpt_local,
        "arch": custom_arch if model_family == "custom_media" else ckpt_spec.get("arch", ""),
        "kind": custom_kind if model_family == "custom_media" else "",
        "backend": custom_backend if model_family == "custom_media" else "comfyui",
        "packaging": custom_packaging if model_family == "custom_media" else "",
        "clip_type": custom_clip_type,
        "clip_3_name": custom_clip3_name,
        "vae_tiling": vae_tiling,
        "defaults": custom_spec.get("defaults") or {},
        "repo": custom_spec.get("repo") or "",
        "side_repos": sorted({str(c.get("repo") or "") for c in (custom_spec.get("companions") or []) if isinstance(c, dict)} - {""}),
        "user_defaults": user_settings,
        "display_name": (custom_spec.get("name") or "") if model_family == "custom_media" else ckpt_spec.get("name", ""),
        "custom_id": (custom_spec.get("id") or "") if model_family == "custom_media" else ckpt_spec.get("id", ""),
    }
    with open("/content/comfy_runtime.json", "w", encoding="utf-8") as f:
        json.dump(runtime_cfg, f, indent=2)

    with open("/content/gradio_qwen_ui.py", "w", encoding="utf-8") as f:
        f.write(GRADIO_UI_CODE)

    log("Avvio interfaccia grafica Web UI (Gradio)...")
    with open("/content/gradio_ui.log", "w", encoding="utf-8") as ui_log:
        ui_proc = subprocess.Popen(
            [sys.executable, "/content/gradio_qwen_ui.py"],
            stdin=subprocess.DEVNULL,
            stdout=ui_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )

    ui_ready = False
    for _ in range(45):
        if ui_proc.poll() is not None:
            with open("/content/gradio_ui.log", encoding="utf-8", errors="replace") as f:
                raise RuntimeError("Interfaccia Gradio terminata:\n" + f.read()[-2000:])
        try:
            with urllib.request.urlopen(f"http://127.0.0.1:{UI_PORT}/", timeout=2) as resp:
                if resp.status == 200:
                    ui_ready = True
                    break
        except Exception:
            pass
        time.sleep(1)

    if not ui_ready:
        raise RuntimeError("Timeout avvio interfaccia Gradio.")

    ts_u = ts_ensure(UI_PORT, log, wait=(45 if os.environ.get("TS_AUTHKEY") else 120))  # optional private link (Tailscale)
    tunnel_url = None
    last_cf_err = ""
    for cf_attempt in range(1, (2 if ts_u else 6)):
        subprocess.run(["pkill", "-f", "cloudflared"], check=False)
        time.sleep(0.5)
        with open("/content/cf.log", "w", encoding="utf-8") as cf_log:
            cf_proc = subprocess.Popen(
                ["cloudflared", "tunnel", "--protocol", "http2", "--no-autoupdate", "--url", f"http://127.0.0.1:{UI_PORT}"],
                stdin=subprocess.DEVNULL,
                stdout=cf_log,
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

    if tunnel_url:
        if not ts_u:  # with Tailscale up, Cloudflare is only the fallback: no DNS wait
            log("Attesa propagazione DNS autoritativo Cloudflare...")
            _wait_cf_dns_authoritative(tunnel_url, max_wait=25.0)

    _stop_metrics.set()
    hw = collect_hw_metrics()
    out_mode = "comfyui"
    if model_family == "checkpoint":
        out_mode = ckpt_spec.get("id") or "comfyui"  # the app recognises the running model by its own id
    elif model_family == "custom_media":
        out_mode = custom_spec.get("id") or "comfyui"
    payload = {
        "mode": out_mode,
        "url": tunnel_url or "",
        "ts_url": ts_u,
        "gpu": gpu_name,
        "vram_used_mb": vram_used_mb,
        "vram_total_mb": vram_total_mb,
        "ctx": 0,
        "model_file": unet_local if model_family in ("checkpoint", "custom_media") and not clip_name else f"{unet_local} + {clip_name}",
    }
    for k in ("gpu_util", "gpu_temp_c", "cpu_pct", "ram_used_gb", "ram_total_gb", "disk_used_gb", "disk_total_gb", "disk_pct", "disk_read_mbs", "disk_write_mbs", "disk_busy_pct"):
        if k in hw:
            payload[k] = hw[k]
    log("READY_JSON=" + json.dumps(payload))


def _launcher_state(status: str, model: str, msg: str = "") -> None:
    try:
        with open("/content/launcher_state.json", "w", encoding="utf-8") as f:
            json.dump({"status": status, "model": model, "pid": os.getpid(), "msg": msg[-1500:], "ts": time.time()}, f)
    except Exception:
        pass


if __name__ == "__main__":
    _fam_for_state = _resolve_model_family()
    _launcher_state("running", _fam_for_state)
    try:
        main()
        _launcher_state("ready", _fam_for_state)
    except BaseException as _exc:
        _launcher_state("error", _fam_for_state, f"{type(_exc).__name__}: {_exc}")
        raise
