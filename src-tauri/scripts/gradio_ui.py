import base64
import hashlib
import html
import json
import math
import mimetypes
import os
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

from fastapi import Header, HTTPException
import gradio as gr

COMFY_URL = os.environ.get("COMFY_URL", "http://127.0.0.1:8188")
with open(os.environ.get("COMFY_RUNTIME_JSON", "/content/comfy_runtime.json"), encoding="utf-8") as _cfg_f:
    CFG = json.load(_cfg_f)
CLIENT_ID = uuid.uuid4().hex
LORAS_DIR = os.environ.get("COMFY_LORAS_DIR", "/content/ComfyUI/models/loras")

RATIOS = {
    "1:1 Quadrato (1024x1024)": (1024, 1024),
    "Veloce su T4 (768x768)": (768, 768),
    "16:9 Orizzontale (1344x768)": (1344, 768),
    "9:16 Verticale (768x1344)": (768, 1344),
    "4:3 Classico (1152x896)": (1152, 896),
    "3:4 Ritratto (896x1152)": (896, 1152),
    "2K Quadrato HD (2048x2048)": (2048, 2048),
}

VIDEO_RATIOS = {
    "480p Orizzontale (832x480)": (832, 480),
    "480p Verticale (480x832)": (480, 832),
    "480p Quadrato (640x640)": (640, 640),
    "Compatto T4 (640x384)": (640, 384),
    "720p HD Orizzontale (1280x720)": (1280, 720),
    "720p HD Verticale (720x1280)": (720, 1280),
}




# ----------------------------------------------------------------------------------------------
# Prompt translation: Wan / Hunyuan text encoders follow English far better than Italian.
# Italian prompts are translated on the VM's CPU (Helsinki-NLP opus-mt-it-en, ~300 MB) before use.
# ----------------------------------------------------------------------------------------------
_TR: dict = {"tok": None, "model": None, "failed": False, "err": "", "lock": threading.Lock()}
_IT_WORDS = {
    "il", "lo", "la", "le", "gli", "un", "una", "uno", "che", "di", "del", "della", "dello", "dei", "delle",
    "nel", "nella", "nello", "sul", "sulla", "sullo", "con", "per", "mentre", "ragazza", "ragazzo", "uomo",
    "donna", "bambino", "cammina", "corre", "sorride", "salta", "balla", "guarda", "verso", "sopra", "sotto",
    "dietro", "davanti", "molto", "lentamente", "velocemente", "poi", "anche", "senza", "tra", "fra", "suo",
    "sua", "loro", "dove", "quando", "mentre", "cielo", "mare", "notte", "giorno", "casa", "gatto", "cane",
    "capelli", "occhi", "vento", "sole", "luce", "rosso", "rossa", "blu", "verde", "nera", "nero", "bianco",
    "bianca", "grande", "piccolo", "piccola", "vestito", "tavolo", "strada", "città", "nella", "alla", "allo",
}


def _needs_translation(text: str) -> bool:
    t = (text or "").lower()
    if re.search(r"[àèéìòù]", t):
        return True
    words = re.findall(r"[a-z']+", t)
    hits = sum(1 for w in words if w in _IT_WORDS)
    return hits >= 1 and hits * 10 >= len(words)


def _load_translator() -> bool:
    with _TR["lock"]:
        if _TR["model"] is not None:
            return True
        if _TR["failed"]:
            return False
        try:
            try:
                import sacremoses  # noqa: F401
                import sentencepiece  # noqa: F401
                import transformers  # noqa: F401
            except ImportError:
                subprocess.run([sys.executable, "-m", "pip", "install", "-q", "--no-input",
                                "sacremoses", "sentencepiece", "transformers"], check=True)
            from transformers import MarianMTModel, MarianTokenizer
            name = "Helsinki-NLP/opus-mt-it-en"
            _TR["tok"] = MarianTokenizer.from_pretrained(name)
            _TR["model"] = MarianMTModel.from_pretrained(name).eval()
            return True
        except Exception as exc:  # translation is a bonus: never block a generation because of it
            _TR["failed"] = True
            _TR["err"] = str(exc)[:200]
            return False


def _translate_it_en(text: str) -> str:
    if not _load_translator():
        return text
    import torch
    # "camera" in a video prompt means the film camera, but the MT model reads it as "room"
    text = re.sub(r"\bcamera\b(?!\s+(?:da|degli|d'|del|dei)\b)", "telecamera", text, flags=re.I)
    parts = [p for p in re.split(r"(?<=[.!?;\n])\s+", text.strip()) if p.strip()]
    out: list[str] = []
    with torch.no_grad():
        for i in range(0, len(parts), 8):
            enc = _TR["tok"](parts[i:i + 8], return_tensors="pt", padding=True, truncation=True, max_length=256)
            gen = _TR["model"].generate(**enc, max_new_tokens=256, num_beams=4)
            out += _TR["tok"].batch_decode(gen, skip_special_tokens=True)
    return " ".join(x.strip() for x in out)


_SEGMENT = re.compile(r"(\[\s*\d+\s*s\s*-\s*\d+\s*s\s*:)(.*?)(\])", re.S)


def _to_english(text: str) -> str:
    """Translates only when the text looks Italian; [0s-5s: ...] timestamps are preserved."""
    t = (text or "").strip()
    if not t or not _needs_translation(t):
        return t
    if _SEGMENT.search(t):
        return _SEGMENT.sub(lambda m: f"{m.group(1)} {_translate_it_en(m.group(2)).strip()}{m.group(3)}", t)
    return _translate_it_en(t)


_GEN_LOCK = threading.Lock()
_GEN_STATE: dict = {"active": False, "pct": 0, "stage": "Pronto", "eta_s": None}
OUT_DIR = os.environ.get("UI_OUT_DIR", "/tmp/colab_ui_out")
os.makedirs(OUT_DIR, exist_ok=True)
_HISTORY: list[str] = []  # newest first, survives page reloads (same Gradio process)
_HISTORY_MAX = 36

# Image library: generated images and start images are kept on the VM disk, so they can be reused as the
# start image of a video (or an edit) from any device and across model switches, without re-uploading.
LIB_DIR = os.environ.get("UI_LIB_DIR", "/content/colab_gallery")
try:
    os.makedirs(LIB_DIR, exist_ok=True)
except OSError:
    LIB_DIR = os.path.join(OUT_DIR, "library")
    os.makedirs(LIB_DIR, exist_ok=True)
_LIB_MAX = 200
_LIB_EXT = (".png", ".jpg", ".jpeg", ".webp")
_VID_EXT = (".mp4", ".webm", ".mov")
_LAST_START: dict = {"path": None}
_HIST_META: dict = {}  # result path -> {prompt, neg, seed, img}: lets a tap on the history reload the settings


def _save_to_library(src: str) -> str | None:
    """Copies an image into the library (de-duplicated by content). Returns the library path."""
    try:
        if not src or not src.lower().endswith(_LIB_EXT) or not os.path.isfile(src):
            return None
        with open(src, "rb") as f:
            h = hashlib.md5(f.read()).hexdigest()[:12]
        dst = os.path.join(LIB_DIR, f"{h}{os.path.splitext(src)[1].lower()}")
        if not os.path.exists(dst):
            shutil.copy2(src, dst)
        os.utime(dst, None)
        files = sorted((os.path.join(LIB_DIR, n) for n in os.listdir(LIB_DIR) if n.lower().endswith(_LIB_EXT)),
                       key=os.path.getmtime, reverse=True)
        for old in files[_LIB_MAX:]:
            try:
                os.remove(old)
            except OSError:
                pass
        return dst
    except Exception:
        return None


def _list_library() -> list[str]:
    try:
        files = [os.path.join(LIB_DIR, n) for n in os.listdir(LIB_DIR) if n.lower().endswith(_LIB_EXT)]
    except OSError:
        return []
    return sorted(files, key=os.path.getmtime, reverse=True)


def _set_gen_state(active: bool, pct: int, stage: str, eta_s: int | None = None) -> None:
    """Shared with /colab-stats: the desktop/Android app shows it in its own 'Generazione' bar."""
    with _GEN_LOCK:
        _GEN_STATE.update({
            "active": bool(active),
            "pct": max(0, min(100, int(pct))),
            "stage": str(stage),
            "eta_s": eta_s,
        })


def _fmt_dur(sec) -> str:
    if sec is None:
        return "—"
    sec = int(max(0, round(sec)))
    return f"{sec // 60}:{sec % 60:02d}"


_PHASES = (
    ("queue", "Coda"),
    ("load", "Modelli"),
    ("encode", "Prompt"),
    ("sample", "Generazione"),
    ("decode", "Decodifica"),
    ("save", "Salvataggio"),
)


class _PanelHTML(str):
    """The progress card HTML for Gradio, plus the same data as fields for the app's native screen."""
    info: dict = {}


def _panel(state: str, title: str, pct: float = 0, phase: str | None = None, detail: str = "",
           elapsed: float | None = None, eta: float | None = None) -> str:
    out = _PanelHTML(_panel_html(state, title, pct, phase, detail, elapsed, eta))
    out.info = {
        "state": state, "title": title, "pct": round(max(0.0, min(100.0, float(pct))), 1), "phase": phase,
        "detail": detail, "elapsed": None if elapsed is None else round(float(elapsed), 1),
        "eta": None if eta is None else round(float(eta), 1),
    }
    return out


def _panel_html(state: str, title: str, pct: float = 0, phase: str | None = None, detail: str = "",
                elapsed: float | None = None, eta: float | None = None) -> str:
    """Progress card. state: idle | run | busy (indeterminate) | done | error | stopped."""
    p = max(0.0, min(100.0, float(pct)))
    phase_keys = [k for k, _ in _PHASES]
    cur = phase_keys.index(phase) if phase in phase_keys else (len(_PHASES) if state == "done" else -1)
    chips = []
    for i, (k, label) in enumerate(_PHASES):
        cls = "done" if (i < cur or state == "done") else ("cur" if i == cur and state in ("run", "busy") else "todo")
        chips.append(f'<span class="pp-ph {cls}">{html.escape(label)}</span>')
    meta = []
    if elapsed is not None:
        meta.append(f"<span>⏱ {_fmt_dur(elapsed)}</span>")
    if detail:
        meta.append(f"<span class='pp-detail'>{html.escape(detail)}</span>")
    if eta is not None and state in ("run", "busy"):
        meta.append(f"<span>≈ {_fmt_dur(eta)} rimanenti</span>")
    icon = {"idle": "●", "run": "◉", "busy": "◉", "done": "✓", "error": "⚠", "stopped": "■"}.get(state, "●")
    pct_txt = f"{int(p)}%" if state not in ("idle", "error", "stopped") else ""
    return (
        f'<div class="pp pp-{state}">'
        f'<div class="pp-top"><span class="pp-title"><b class="pp-ico">{icon}</b>{html.escape(title)}</span>'
        f'<span class="pp-pct">{pct_txt}</span></div>'
        f'<div class="pp-bar"><div class="pp-fill" style="width:{p:.1f}%"></div></div>'
        f'<div class="pp-phases">{"".join(chips)}</div>'
        f'<div class="pp-meta">{"".join(meta)}</div>'
        f"</div>"
    )


# Cloudflare quick tunnels buffer Gradio's streaming (SSE) responses until the job ends, so the
# browser polls this snapshot instead (GET /ui-progress, see _LIVE_JS) to animate the progress card.
_LIVE = {"seq": 0, "html": "", "active": False, "info": {}}


def _publish(panel_html: str) -> str:
    with _GEN_LOCK:
        _LIVE["seq"] += 1
        _LIVE["html"] = panel_html
        _LIVE["info"] = dict(getattr(panel_html, "info", {}) or {})
        _LIVE["active"] = ("pp-run" in panel_html) or ("pp-busy" in panel_html)
    return panel_html


def _idle_panel() -> str:
    if _HISTORY:
        return _panel("idle", "Pronto · scrivi un prompt e premi Genera", detail=f"{len(_HISTORY)} risultati in cronologia")
    return _panel("idle", "Pronto · scrivi un prompt e premi Genera")


def _post_json(path: str, payload: dict) -> dict:
    req = urllib.request.Request(
        f"{COMFY_URL}{path}",
        data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json"},
    )
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw.strip() else {}
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", errors="replace")
        raise gr.Error(f"Errore ComfyUI HTTP {exc.code}: {body[:500]}") from exc


def _get_json(path: str) -> dict:
    with urllib.request.urlopen(f"{COMFY_URL}{path}", timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def _upload_image(image_path: str) -> str:
    boundary = uuid.uuid4().hex
    fname = os.path.basename(image_path)
    unique_fname = f"{uuid.uuid4().hex[:8]}_{fname}"
    mime_type = mimetypes.guess_type(fname)[0] or "image/png"
    data_bytes = None
    try:
        from PIL import Image
        import io as _io
        with Image.open(image_path) as im:
            if max(im.size) > 2048:
                im = im.convert("RGB")
                im.thumbnail((2048, 2048), Image.Resampling.LANCZOS)
                buf = _io.BytesIO()
                im.save(buf, format="PNG")
                data_bytes = buf.getvalue()
                mime_type = "image/png"
                if not unique_fname.lower().endswith(".png"):
                    unique_fname += ".png"
    except Exception:
        data_bytes = None
    if data_bytes is None:
        with open(image_path, "rb") as f:
            data_bytes = f.read()
    body = (
        f"--{boundary}\r\n"
        f'Content-Disposition: form-data; name="image"; filename="{unique_fname}"\r\n'
        f"Content-Type: {mime_type}\r\n\r\n"
    ).encode("utf-8") + data_bytes + f"\r\n--{boundary}--\r\n".encode("utf-8")
    req = urllib.request.Request(
        f"{COMFY_URL}/upload/image",
        data=body,
        headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
    )
    with urllib.request.urlopen(req, timeout=60) as resp:
        info = json.loads(resp.read().decode("utf-8"))
    return info["name"]


def _send_picture(path: str, limit: int = 3072) -> dict:
    """A picture for a graph, upright and with its real size: {"file", "w", "h"}."""
    from PIL import Image, ImageOps
    with Image.open(path) as im:
        im = ImageOps.exif_transpose(im)
        im = im.convert("RGB")
        if max(im.size) > limit:
            im.thumbnail((limit, limit), Image.Resampling.LANCZOS)
        tmp = os.path.join(OUT_DIR, f"send_{uuid.uuid4().hex[:8]}.png")
        im.save(tmp, compress_level=1)
        size = im.size
    try:
        return {"file": _send_file(tmp), "w": size[0], "h": size[1]}
    finally:
        os.remove(tmp)


def _send_file(path: str) -> str:
    """Any file into ComfyUI's input folder → the name it has there."""
    boundary, name = uuid.uuid4().hex, f"{uuid.uuid4().hex[:8]}_{os.path.basename(path)}"
    with open(path, "rb") as f:
        data = f.read()
    body = (f'--{boundary}\r\nContent-Disposition: form-data; name="image"; filename="{name}"\r\n'
            f"Content-Type: {mimetypes.guess_type(name)[0] or 'application/octet-stream'}\r\n\r\n").encode("utf-8") + data + f"\r\n--{boundary}--\r\n".encode("utf-8")
    req = urllib.request.Request(f"{COMFY_URL}/upload/image", data=body, headers={"Content-Type": f"multipart/form-data; boundary={boundary}"})
    with urllib.request.urlopen(req, timeout=120) as resp:
        return json.loads(resp.read().decode("utf-8"))["name"]


def _extra_path(what: str) -> str:
    return os.path.join(os.path.dirname(LORAS_DIR), EXTRA_FILES[what][0], extra_name(what))


def _extra_sources(what: str) -> list[str]:
    """Where a file of EXTRA_FILES can come from: its own site; for LTX first the repository of the loaded model, which often
    has it (the official one asks to accept a licence for 2.5)."""
    urls = [EXTRA_FILES[what][1]]
    if what.startswith("ltx"):
        tok = os.environ.get("HF_TOKEN", "").strip()
        for repo in dict.fromkeys([str(CFG.get("repo") or ""), *(CFG.get("side_repos") or [])]):
            if not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
                continue
            try:
                req = urllib.request.Request(f"https://huggingface.co/api/models/{repo}/tree/main?recursive=true", headers={"User-Agent": "colab-ai-server", **({"Authorization": f"Bearer {tok}"} if tok else {})})
                with urllib.request.urlopen(req, timeout=20) as r:
                    names = [f["path"] for f in json.load(r) if f.get("type") == "file"]
            except Exception:
                continue
            hit = next((n for n in names if re.search(r"spatial[-_]upscaler[-_]x2.*\.safetensors$", n.lower()) and ltx_version(os.path.basename(n)) == what[3:]), None)
            if hit:
                urls.insert(0, f"https://huggingface.co/{repo}/resolve/main/{urllib.parse.quote(hit)}")
                break
    return urls


def _get_extra(what: str) -> None:
    """One of EXTRA_FILES into the folder of ComfyUI."""
    dst = _extra_path(what)
    os.makedirs(os.path.dirname(dst), exist_ok=True)
    tmp, tok = dst + ".part", os.environ.get("HF_TOKEN", "").strip()
    for url in _extra_sources(what):
        cmd = ["curl", "-fsSL", "--retry", "3", "-o", tmp, *(["-H", f"Authorization: Bearer {tok}"] if tok and "://huggingface.co/" in url else []), url]
        try:
            subprocess.run(cmd, check=True, timeout=1500, capture_output=True)
            if os.path.getsize(tmp) > 1_000_000:
                os.replace(tmp, dst)
                return
        except (subprocess.SubprocessError, OSError):
            pass
        try:
            os.remove(tmp)
        except OSError:
            pass
    raise RuntimeError(f"non scaricato: {extra_name(what)}")  # never the command: it has the token


def _model_words() -> str:
    """Everything the names say about the loaded model (edit, kontext, turbo, 2.3...)."""
    return " ".join(str(CFG.get(k) or "") for k in ("repo", "unet_name", "checkpoint_name", "display_name")).lower()


def _list_loras() -> list[str]:
    items = []
    if os.path.isdir(LORAS_DIR):
        for fn in sorted(os.listdir(LORAS_DIR)):
            if fn.lower().endswith((".safetensors", ".pt")) and not fn.endswith(".part"):
                items.append(fn)
    # the two halves of a pair are one LoRA: the high noise one stands for both
    return ["Nessun LoRA", *(n for n in items if not (_noise(n) == "low" and _other_half(n, items)))]


def _noise(name: str) -> str:
    """"high" or "low" for half of a pair (Wan 2.2 has two models, each with its own LoRA), "" for a LoRA like all the others."""
    words = re.findall(r"high(?=[-_ ]?noise)|low(?=[-_ ]?noise)|(?<![a-z])(?:high|low)(?![a-z])", os.path.basename(name).lower())
    return words[0] if len(set(words)) == 1 else ""


def _other_half(name: str, names: list[str]) -> str:
    """The file that goes with this one, among these."""
    mine = _noise(name)
    key = lambda n: (os.path.dirname(n), re.sub(r"[^a-z0-9]", "", re.sub(r"high|low", "", os.path.basename(n).lower())))
    return next((n for n in names if mine and _noise(n) not in ("", mine) and key(n) == key(name)), "")


def _halves(name: str) -> tuple[str, str]:
    """For the high and for the low noise model: one LoRA alone goes to both."""
    other = _other_half(name, sorted(os.listdir(LORAS_DIR)) if os.path.isdir(LORAS_DIR) else [])
    return (name, other or name) if _noise(name) != "low" else (other or name, name)


def install_lora_from_file(file_path: str | None):
    if not file_path or not os.path.exists(file_path):
        raise gr.Error("Seleziona prima un file LoRA (.safetensors).")
    os.makedirs(LORAS_DIR, exist_ok=True)
    fname = re.sub(r"[^a-zA-Z0-9._-]", "_", os.path.basename(file_path))
    if not fname.lower().endswith((".safetensors", ".pt")):
        fname += ".safetensors"
    dst = os.path.join(LORAS_DIR, fname)
    shutil.copy2(file_path, dst)
    os.utime(LORAS_DIR, None)
    return gr.Dropdown(choices=_list_loras(), value=fname), f"LoRA caricato: {fname}"


def _hf_json(url: str):
    tok = os.environ.get("HF_TOKEN", "").strip()
    req = urllib.request.Request(url, headers={"User-Agent": "colab-ai-server", **({"Authorization": f"Bearer {tok}"} if tok else {})})
    with urllib.request.urlopen(req, timeout=30) as r:
        return json.load(r)


def _hf_lora(spec: str) -> tuple[str, str, str] | None:
    """(repository, file, version) of a link to Hugging Face, also to the page of the LoRA; None = another site."""
    rev = "main"
    if "::" in spec and "://" not in spec:
        repo, file = (x.strip() for x in spec.split("::", 1))
    else:
        m = re.fullmatch(r"(?:(?:https?://)?(?:www\.)?(?:huggingface\.co|hf\.co)/)([^/]+/[^/]+)(?:/(blob|resolve|tree)/([^/]+)(?:/(.*))?)?/?", re.split(r"[?#]", spec)[0]) or re.fullmatch(r"([\w-][\w.-]*/[\w.-]+)()()()", spec)
        if not m:
            return None
        repo, rev = urllib.parse.unquote(m[1]), m[3] or "main"
        file = urllib.parse.unquote(m[4] or "") if m[2] in ("blob", "resolve") else ""
    if not re.fullmatch(r"[\w.-]+/[\w.-]+", repo):
        raise gr.Error("Link Hugging Face non riconosciuto.")
    if not file:
        names = [f["path"] for f in _hf_json(f"https://huggingface.co/api/models/{repo}/tree/{rev}?recursive=true") if f.get("type") == "file" and f["path"].lower().endswith(".safetensors")]
        names = [n for n in names if "lora" in n.lower()] or names
        names = [n for n in names if _noise(n) != "low"] or names
        if not names:
            raise gr.Error("In questa pagina non c'è un file LoRA (.safetensors).")
        file = names[0]
    return repo, file, rev


def _lora_file_name(repo: str, file: str) -> str:
    """Many have the same name ("pytorch_lora_weights.safetensors"): those take the one of their repository too."""
    name = os.path.basename(file)
    return f"{repo.split('/')[-1]}_{name}" if re.match(r"(pytorch_lora_weights|adapter_model|diffusion_pytorch_model|lora|model|weights)([._-]?(comfyui|comfy|high|low)[a-z_]*)?\.", name.lower()) else name


def install_lora_from_url(src_spec: str, token_in: str = "", half_of: str = ""):
    spec = (src_spec or "").strip()
    if not spec:
        raise gr.Error("Inserisci un URL CivitAI/HuggingFace o ID versione CivitAI.")
    os.makedirs(LORAS_DIR, exist_ok=True)
    tok = (token_in or "").strip() or CFG.get("civitai_token", "")
    dl_url = spec
    fallback_name = ""
    of_hf = None if re.fullmatch(r"\d+", spec) or "civitai." in spec else _hf_lora(spec)

    if re.fullmatch(r"\d+", spec):
        dl_url = f"https://civitai.com/api/download/models/{spec}"
        fallback_name = f"civitai_lora_{spec}.safetensors"
    elif "civitai.com" in spec and "/api/download/" not in spec:
        m_ver = re.search(r"modelVersionId=(\d+)", spec)
        if m_ver:
            vid = m_ver.group(1)
        else:
            m_mod = re.search(r"/models/(\d+)", spec)
            if not m_mod:
                raise gr.Error("URL CivitAI non riconosciuto.")
            info_url = f"https://civitai.com/api/v1/models/{m_mod.group(1)}"
            req = urllib.request.Request(info_url, headers={"User-Agent": "Mozilla/5.0"})
            with urllib.request.urlopen(req, timeout=20) as resp:
                meta = json.loads(resp.read().decode("utf-8"))
            vers = meta.get("modelVersions") or []
            if not vers:
                raise gr.Error("Nessuna versione trovata per questo modello CivitAI.")
            vid = str(vers[0]["id"])
        dl_url = f"https://civitai.com/api/download/models/{vid}"
        fallback_name = f"civitai_lora_{vid}.safetensors"
    elif of_hf:
        repo_id, rel_fn, rev = of_hf
        dl_url = f"https://huggingface.co/{repo_id}/resolve/{rev}/{urllib.parse.quote(rel_fn)}"
        fallback_name = _lora_file_name(repo_id, rel_fn)
    else:
        fallback_name = os.path.basename(urllib.parse.urlparse(dl_url).path) or f"lora_{uuid.uuid4().hex[:6]}.safetensors"

    hdr_path = f"/tmp/lora_hdr_{uuid.uuid4().hex[:8]}.txt"
    tmp_path = os.path.join(LORAS_DIR, f".tmp_{uuid.uuid4().hex[:8]}.part")
    try:
        cmd = ["curl", "-fsSL", "--retry", "3", "-D", hdr_path, "-o", tmp_path]
        if "civitai.com" in dl_url and tok:
            cmd.extend(["-H", f"Authorization: Bearer {tok}"])
        elif of_hf and os.environ.get("HF_TOKEN", "").strip():  # a private one, or one whose licence has been accepted
            cmd.extend(["-H", f"Authorization: Bearer {os.environ['HF_TOKEN'].strip()}"])
        cmd.append(dl_url)
        r = subprocess.run(cmd, check=False, timeout=600)
        if r.returncode != 0:
            shut = of_hf and re.search(r"^HTTP/\S+ (401|403)", open(hdr_path, encoding="utf-8", errors="replace").read() if os.path.exists(hdr_path) else "", flags=re.MULTILINE)
            raise gr.Error(f"Questo LoRA è protetto: apri huggingface.co/{of_hf[0]}, accetta la licenza e riprova." if shut else f"Download LoRA fallito (curl codice {r.returncode}).")
        chosen_name = fallback_name
        if os.path.exists(hdr_path):
            with open(hdr_path, encoding="utf-8", errors="replace") as hf:
                hdr_txt = hf.read()
            m_cd = re.findall(r'filename="?([^"\r\n;]+)"?', hdr_txt, flags=re.IGNORECASE)
            if m_cd and not of_hf:
                chosen_name = os.path.basename(m_cd[-1].strip())
        chosen_name = re.sub(r"[^a-zA-Z0-9._-]", "_", chosen_name or fallback_name)
        if not chosen_name.lower().endswith((".safetensors", ".pt")):
            chosen_name += ".safetensors"
        with open(tmp_path, "rb") as f:
            head = f.read(64).lstrip()
        if head.startswith((b"<!DOCTYPE", b"<html", b"<HTML")) or os.path.getsize(tmp_path) < 100_000:
            raise gr.Error("Questo link non porta a un file LoRA." if "civitai." not in dl_url else "Download LoRA fallito o token CivitAI richiesto/non valido.")
        dst_path = os.path.join(LORAS_DIR, chosen_name)
        os.replace(tmp_path, dst_path)
        os.utime(LORAS_DIR, None)
        sz_mb = os.path.getsize(dst_path) / (1024 * 1024)
        if of_hf and not half_of and _noise(rel_fn):
            try:
                names = [f["path"] for f in _hf_json(f"https://huggingface.co/api/models/{repo_id}/tree/{rev}?recursive=true") if f["path"].lower().endswith(".safetensors")]
                other = _other_half(rel_fn, names)
            except Exception:
                other = ""
            if other:
                install_lora_from_url(f"https://huggingface.co/{repo_id}/resolve/{rev}/{urllib.parse.quote(other)}", token_in, half_of=chosen_name)
                if _noise(chosen_name) == "low":
                    chosen_name = _halves(chosen_name)[0]
        return gr.Dropdown(choices=_list_loras(), value=chosen_name), f"LoRA pronto ({sz_mb:.1f} MB): {chosen_name}"
    finally:
        for p in (hdr_path, tmp_path):
            if os.path.exists(p):
                try:
                    os.remove(p)
                except Exception:
                    pass


def _build_wan22_workflow(
    prompt: str,
    negative_prompt: str,
    width: int,
    height: int,
    seed: int,
    cfg: float,
    steps: int,
    frames: int,
    start_image_name: str | None = None,
    use_lora: bool = True,
    is_t2v: bool = False,
    shift: float = 5.0,
    split_step: int | None = None,
    custom_lora_name: str = "",
    custom_lora_strength: float = 0.8,
    filename_prefix: str | None = None,
    end_image_name: str | None = None,
) -> dict:
    frames = ((max(5, min(121, int(frames))) - 1) // 4) * 4 + 1
    if CFG["unet_loader"] == "UnetLoaderGGUF":
        hi_node = {"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": CFG["unet_name"]}}
        lo_node = {"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": CFG["unet_low_name"]}}
    else:
        weight_dtype = CFG.get("unet_weight_dtype", "default")
        hi_node = {"class_type": "UNETLoader", "inputs": {"unet_name": CFG["unet_name"], "weight_dtype": weight_dtype}}
        lo_node = {"class_type": "UNETLoader", "inputs": {"unet_name": CFG["unet_low_name"], "weight_dtype": weight_dtype}}

    if CFG.get("clip_loader") == "CLIPLoaderGGUF":
        clip_node = {"class_type": "CLIPLoaderGGUF", "inputs": {"clip_name": CFG["clip_name"], "type": "wan"}}
    else:
        clip_node = {"class_type": "CLIPLoader", "inputs": {"clip_name": CFG["clip_name"], "type": "wan", "device": "default"}}

    total_steps = max(4, int(steps))
    raw_split = int(split_step) if split_step is not None else (total_steps // 2)
    half_step = max(1, min(total_steps - 1, raw_split))
    graph: dict = {"1": hi_node, "2": lo_node}

    if use_lora and CFG.get("lora_high") and CFG.get("lora_low"):
        graph["1b"] = {
            "class_type": "LoraLoaderModelOnly",
            "inputs": {"model": ["1", 0], "lora_name": CFG["lora_high"], "strength_model": 1.0},
        }
        graph["2b"] = {
            "class_type": "LoraLoaderModelOnly",
            "inputs": {"model": ["2", 0], "lora_name": CFG["lora_low"], "strength_model": 1.0},
        }
        hi_ref, lo_ref = ["1b", 0], ["2b", 0]
    else:
        hi_ref, lo_ref = ["1", 0], ["2", 0]

    if custom_lora_name and custom_lora_name != "Nessun LoRA":
        for_high, for_low = _halves(custom_lora_name)
        graph["1c"] = {
            "class_type": "LoraLoaderModelOnly",
            "inputs": {"model": hi_ref, "lora_name": for_high, "strength_model": float(custom_lora_strength)},
        }
        graph["2c"] = {
            "class_type": "LoraLoaderModelOnly",
            "inputs": {"model": lo_ref, "lora_name": for_low, "strength_model": float(custom_lora_strength)},
        }
        hi_ref, lo_ref = ["1c", 0], ["2c", 0]

    graph.update({
        "3": {"class_type": "ModelSamplingSD3", "inputs": {"model": hi_ref, "shift": float(shift)}},
        "4": {"class_type": "ModelSamplingSD3", "inputs": {"model": lo_ref, "shift": float(shift)}},
        "5": clip_node,
        "6": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["5", 0], "text": prompt}},
        "7": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["5", 0], "text": negative_prompt}},
        "8": {"class_type": "VAELoader", "inputs": {"vae_name": CFG["vae_name"]}},
    })
    if is_t2v:
        graph["10"] = {
            "class_type": "EmptyHunyuanLatentVideo",
            "inputs": {
                "width": int(width),
                "height": int(height),
                "length": int(frames),
                "batch_size": 1,
            },
        }
        pos_ref, neg_ref, lat_ref = ["6", 0], ["7", 0], ["10", 0]
    else:
        graph["9"] = {"class_type": "LoadImage", "inputs": {"image": start_image_name}}
        graph["10"] = {
            "class_type": "WanImageToVideo",
            "inputs": {
                "positive": ["6", 0],
                "negative": ["7", 0],
                "vae": ["8", 0],
                "start_image": ["9", 0],
                "width": int(width),
                "height": int(height),
                "length": int(frames),
                "batch_size": 1,
            },
        }
        if end_image_name:
            graph["9e"] = {"class_type": "LoadImage", "inputs": {"image": end_image_name}}
            graph["10"]["class_type"] = "WanFirstLastFrameToVideo"
            graph["10"]["inputs"]["end_image"] = ["9e", 0]
        pos_ref, neg_ref, lat_ref = ["10", 0], ["10", 1], ["10", 2]

    graph.update({
        "11": {
            "class_type": "KSamplerAdvanced",
            "inputs": {
                "add_noise": "enable",
                "noise_seed": int(seed),
                "steps": total_steps,
                "cfg": float(cfg),
                "sampler_name": "euler",
                "scheduler": "simple",
                "model": ["3", 0],
                "positive": pos_ref,
                "negative": neg_ref,
                "latent_image": lat_ref,
                "start_at_step": 0,
                "end_at_step": half_step,
                "return_with_leftover_noise": "enable",
            },
        },
        "12": {
            "class_type": "KSamplerAdvanced",
            "inputs": {
                "add_noise": "disable",
                "noise_seed": 0,
                "steps": total_steps,
                "cfg": float(cfg),
                "sampler_name": "euler",
                "scheduler": "simple",
                "model": ["4", 0],
                "positive": pos_ref,
                "negative": neg_ref,
                "latent_image": ["11", 0],
                "start_at_step": half_step,
                "end_at_step": total_steps,
                "return_with_leftover_noise": "disable",
            },
        },
        "13": {"class_type": "VAEDecode", "inputs": {"samples": ["12", 0], "vae": ["8", 0]}},
        "14": {"class_type": "CreateVideo", "inputs": {"images": ["13", 0], "fps": 16.0}},
        "15": {
            "class_type": "SaveVideo",
            "inputs": {
                "video": ["14", 0],
                "filename_prefix": filename_prefix or ("video/wan22_t2v_colab" if is_t2v else "video/wan22_colab"),
                "format": "mp4",
            },
        },
    })
    return graph


def _batch(opts: dict | None) -> int:
    try:
        return max(1, min(4, int((opts or {}).get("batch", 1))))
    except (TypeError, ValueError):
        return 1


def _lora_ok(opts: dict | None) -> bool:
    name = str((opts or {}).get("lora") or "")
    return bool(name) and name != "Nessun LoRA" and os.path.isfile(os.path.join(LORAS_DIR, name))


def _build_checkpoint_workflow(
    prompt: str,
    negative_prompt: str,
    width: int,
    height: int,
    seed: int,
    cfg: float,
    steps: int,
    image_name: str | None = None,
    opts: dict | None = None,
) -> dict:
    """Single-file checkpoint (SD 1.5 / SDXL / Illustrious / Pony ...): the file holds model, text encoders and VAE.
    Text-to-image, or image-to-image when image_name is given. Options: sampler, scheduler, batch, denoise, lora."""
    opts = dict(opts or {})
    sampler = opts.get("sampler") or "dpmpp_2m"
    scheduler = opts.get("scheduler") or "karras"
    batch = _batch(opts)
    denoise = float(opts.get("denoise", 0.65)) if image_name else 1.0
    use_lora = _lora_ok(opts)
    model_src = ["16", 0] if use_lora else ["1", 0]
    clip_src = ["16", 1] if use_lora else ["1", 1]
    g = {
        "1": {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": CFG["checkpoint_name"]}},
        "5": {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": prompt}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": negative_prompt}},
        "8": {"class_type": "EmptyLatentImage", "inputs": {"width": width, "height": height, "batch_size": batch}},
        "9": {
            "class_type": "KSampler",
            "inputs": {
                "model": model_src, "seed": int(seed), "steps": int(steps), "cfg": float(cfg),
                "sampler_name": sampler, "scheduler": scheduler,
                "positive": ["5", 0], "negative": ["6", 0], "latent_image": ["8", 0], "denoise": denoise,
            },
        },
        "14": {"class_type": "VAEDecode", "inputs": {"samples": ["9", 0], "vae": ["1", 2]}},
        "15": {"class_type": "SaveImage", "inputs": {"images": ["14", 0], "filename_prefix": "checkpoint_colab"}},
    }
    if use_lora:
        strength = float(opts.get("lora_strength", 1.0))
        g["16"] = {
            "class_type": "LoraLoader",
            "inputs": {"model": ["1", 0], "clip": ["1", 1], "lora_name": opts["lora"],
                       "strength_model": strength, "strength_clip": strength},
        }
    if opts.get("_repaint"):
        model, latent = add_repaint(g, model_src, ["1", 2], opts["_repaint"]["part"], opts["_repaint"]["zone"], batch)
        g["9"]["inputs"].update({"model": model, "latent_image": latent, "denoise": float(opts.get("denoise", 1.0))})
        del g["8"]
    elif image_name:
        g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
        g["18"] = {"class_type": "ImageScale", "inputs": {"image": ["17", 0], "upscale_method": "lanczos",
                                                           "width": width, "height": height, "crop": "center"}}
        g["19"] = {"class_type": "VAEEncode", "inputs": {"pixels": ["18", 0], "vae": ["1", 2]}}
        g["20"] = {"class_type": "RepeatLatentBatch", "inputs": {"samples": ["19", 0], "amount": batch}}
        g["9"]["inputs"]["latent_image"] = ["20", 0]
        del g["8"]
    return g


_VIDEO_ARCHS = ("wan_t2v", "wan_i2v", "wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15", "diffusers_video")
_AV_ARCHS = ("ltx2", "minimax_h3")  # video + audio in one latent
_FPS24_ARCHS = ("wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15")
_FLUX2_ARCHS = ("flux2_klein4b", "flux2_klein9b", "flux2_dev")
# Empty latent of each image family, as in ComfyUI's official workflows (EmptyLatentImage for the others)
_LATENT_CLASS = {
    **{a: "EmptySD3LatentImage" for a in ("flux_dev", "flux_schnell", "chroma", "sd3", "qwen_image", "lumina2", "z_image", "longcat_image")},
    **{a: "EmptyFlux2LatentImage" for a in (*_FLUX2_ARCHS, "flux3", "moss_image", "ideogram46", "ernie_image")},
    "chroma_radiance": "EmptyChromaRadianceLatentImage",
}
# Families where the negative prompt is a zeroed conditioning when CFG is 1 (it would have no effect)
_ZERO_NEG_ARCHS = ("z_image", *_FLUX2_ARCHS, "flux3", "krea2", "anima", "ernie_image", "longcat_image", "ideogram46", "minimax_h3_image")
# VAEs that decode the whole picture (no tiles)
_NO_TILE_ARCHS = ("minimax_h3", "minimax_h3_image", "chroma_radiance")
_QWEN21_TURBO_SIGMAS = "1.0, 0.978453, 0.95418, 0.926626, 0.89508, 0.845148, 0.704534, 0.414568, 0"


def _custom_video_modes() -> list[str]:
    """What the loaded video model accepts: from text, from a picture, or both."""
    arch = str(CFG.get("arch") or "")
    repo = _model_words()
    if arch == "wan_i2v":
        return ["i2v"]
    if arch in ("wan_t2v", "hunyuan_video"):
        return ["t2v"]
    if arch == "hunyuan_video15":  # two separate models, same structure: only the name tells them apart
        return ["i2v"] if ("i2v" in repo and "t2v" not in repo) else ["t2v"]
    if arch in ("wan22_5b", *_AV_ARCHS):
        return ["t2v", "i2v"]
    if arch == "ltxv":
        if "i2v" in repo and "t2v" not in repo:
            return ["i2v"]
        return ["t2v"] if ("t2v" in repo and "i2v" not in repo) else ["t2v", "i2v"]
    if CFG.get("backend") == "diffusers":
        return ["i2v"] if (any(k in repo for k in ("i2v", "image-to-video", "img2vid")) and "t2v" not in repo) else ["t2v"]
    return (CFG.get("defaults") or {}).get("modes") or ["t2v"]
_LTX2_DISTILLED_SIGMAS = "1.0, 0.99375, 0.9875, 0.98125, 0.975, 0.909375, 0.725, 0.421875, 0.0"


def _clip_loader_node(c_loader: str, c_name: str, c_l_name: str, c_type: str) -> dict:
    if c_loader in ("DualCLIPLoader", "DualCLIPLoaderGGUF") and c_l_name:
        return {"class_type": c_loader, "inputs": {"clip_name1": c_l_name, "clip_name2": c_name, "type": c_type}}
    if c_loader == "CLIPLoaderGGUF" or c_name.lower().endswith(".gguf"):
        # our node: also loads GGUF encoders made by stable-diffusion.cpp tools (no metadata)
        return {"class_type": "CLIPLoaderGGUFAny", "inputs": {"clip_name": c_name, "type": c_type}}
    return {"class_type": "CLIPLoader", "inputs": {"clip_name": c_name, "type": c_type}}


def _unet_loader_node(u_loader: str, u_name: str, u_dtype: str) -> dict:
    if u_loader == "UnetLoaderGGUF" or u_name.lower().endswith(".gguf"):
        return {"class_type": "UnetLoaderGGUFAny", "inputs": {"unet_name": u_name}}
    return {"class_type": "UNETLoader", "inputs": {"unet_name": u_name, "weight_dtype": u_dtype}}


def _build_av_video_workflow(arch: str, prompt: str, negative_prompt: str, width: int, height: int, seed: int,
                             cfg: float, steps: int, frames: int, image_name: str | None, opts: dict,
                             sampler: str, scheduler: str, fps: int) -> dict:
    """LTX-2.x and MiniMax H3: video and audio are generated together (graphs follow ComfyUI's official
    templates, MIT, github.com/Comfy-Org/workflow_templates)."""
    u_loader = str(CFG.get("unet_loader") or "UNETLoader")
    u_name = str(CFG.get("unet_name") or CFG.get("checkpoint_name") or "")
    u_dtype = str(CFG.get("unet_weight_dtype") or "default")
    c_loader = str(CFG.get("clip_loader") or "")
    c_name = str(CFG.get("clip_name") or "")
    c_l_name = str(CFG.get("clip_l_name") or "")
    v_name = str(CFG.get("vae_name") or "")
    a_name = str(CFG.get("audio_vae_name") or "")
    dflts = dict(CFG.get("defaults") or {})
    g: dict = {}
    if u_loader == "CheckpointLoaderSimple":
        g["1"] = {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": u_name}}
        model_src, vae_src = ["1", 0], ["1", 2]
    else:
        g["1"] = _unet_loader_node(u_loader, u_name, u_dtype)
        model_src, vae_src = ["1", 0], None
    if v_name:
        g["3"] = {"class_type": "VAELoader", "inputs": {"vae_name": v_name}}
        vae_src = ["3", 0]
    if a_name:
        g["4"] = {"class_type": "VAELoader", "inputs": {"vae_name": a_name}}
        avae_src = ["4", 0]
    elif u_loader == "CheckpointLoaderSimple" and arch == "ltx2":
        g["4"] = {"class_type": "LTXVAudioVAELoader", "inputs": {"ckpt_name": u_name}}
        avae_src = ["4", 0]
    else:
        avae_src = None
    if not c_name or vae_src is None:
        raise gr.Error("Encoder di testo o VAE mancanti per questo modello: riavvialo dalla scheda Modelli.")
    if u_loader == "CheckpointLoaderSimple" and arch == "ltx2":
        g["2"] = {"class_type": "LTXAVTextEncoderLoader", "inputs": {"text_encoder": c_name, "ckpt_name": u_name, "device": "default"}}
    else:
        g["2"] = _clip_loader_node(c_loader, c_name, c_l_name, "minimax" if arch == "minimax_h3" else "ltxv")
    clip_src = ["2", 0]
    if _lora_ok(opts):
        g["16"] = {"class_type": "LoraLoaderModelOnly", "inputs": {"model": model_src, "lora_name": opts["lora"], "strength_model": float(opts.get("lora_strength", 1.0))}}
        model_src = ["16", 0]
    if image_name:
        g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
    g["11"] = {"class_type": "RandomNoise", "inputs": {"noise_seed": int(seed)}}
    g["12"] = {"class_type": "KSamplerSelect", "inputs": {"sampler_name": sampler}}

    if opts.get("_end"):
        g["17e"] = {"class_type": "LoadImage", "inputs": {"image": opts["_end"]}}

    if arch == "minimax_h3":
        i2v: dict = {"clip": clip_src, "vae": vae_src, "prompt": prompt, "width": int(width), "height": int(height), "length": int(frames)}
        if image_name:
            i2v["first_frame"] = ["17", 0]
        if opts.get("_end"):
            i2v["last_frame"] = ["17e", 0]
        g["5"] = {"class_type": "MiniMaxH3ImageToVideo", "inputs": i2v}
        g["14"] = {"class_type": "BasicGuider", "inputs": {"model": model_src, "conditioning": ["5", 0]}}
        g["13"] = {"class_type": "BasicScheduler", "inputs": {"model": model_src, "scheduler": scheduler or "simple", "steps": int(steps), "denoise": 1.0}}
        g["15"] = {"class_type": "SamplerCustomAdvanced", "inputs": {"noise": ["11", 0], "guider": ["14", 0], "sampler": ["12", 0], "sigmas": ["13", 0], "latent_image": ["5", 1]}}
        g["17d"] = {"class_type": "VAEDecode", "inputs": {"samples": ["15", 0], "vae": vae_src}}
        video_in: dict = {"images": ["17d", 0], "fps": 24.0}
        if avae_src:
            g["18"] = {"class_type": "VAEDecodeAudio", "inputs": {"samples": ["15", 0], "vae": avae_src}}
            video_in["audio"] = ["18", 0]
    else:
        if avae_src is None:
            raise gr.Error("VAE audio mancante per questo modello LTX-2: riavvialo dalla scheda Modelli.")
        g["5"] = {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": prompt}}
        g["6"] = {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": negative_prompt or "pc game, console game, video game, cartoon, childish, ugly"}}
        g["7"] = {"class_type": "LTXVConditioning", "inputs": {"positive": ["5", 0], "negative": ["6", 0], "frame_rate": float(fps)}}
        old = ltx_version(_model_words()) == "2.0"
        distilled = bool(dflts.get("distilled")) or int(steps) <= 10 or float(cfg) <= 1.0
        # big frames in two passes: half the size, then twice as big in the latent and three steps more
        twice = bool(opts.get("_upsampler")) and distilled and two_passes(arch, int(width) * int(height))
        if opts.get("_tail"):  # the last frames of the clip to go on from
            g["17t"] = {"class_type": "LoadVideo", "inputs": {"file": opts["_tail"]}}
            g["17v"] = {"class_type": "GetVideoComponents", "inputs": {"video": ["17t", 0]}}
        begin = ["17v", 0] if opts.get("_tail") else ["17", 0] if image_name else None
        end = ["17e", 0] if opts.get("_end") else None
        guided = bool(end or opts.get("_tail"))

        def shown(tag: str, picture: list, w: int, h: int) -> list:
            g[f"19{tag}"] = {"class_type": "ImageScale", "inputs": {"image": picture, "upscale_method": "lanczos", "width": w, "height": h, "crop": "center"}}
            g[f"20{tag}"] = {"class_type": "LTXVPreprocess", "inputs": {"image": [f"19{tag}", 0], "img_compression": 35 if old else 18}}
            return [f"20{tag}", 0]

        def one_run(tag: str, lat: list, w: int, h: int, sound: list, sigmas: list, seed_node: str, vcfg: float, acfg: float, hold: float) -> tuple[list, list]:
            """The pictures to respect, then the sampler → (video latent, audio latent)."""
            pos, neg = ["7", 0], ["7", 1]
            if guided:
                for i, (pic, at, much) in enumerate([x for x in ((begin, 0, 1.0 if opts.get("_tail") else 0.9), (end, -1, 0.9)) if x[0]]):
                    g[f"21{tag}{i}"] = {"class_type": "LTXVAddGuide", "inputs": {"positive": pos, "negative": neg, "vae": vae_src, "latent": lat, "image": shown(f"{tag}{i}", pic, w, h), "frame_idx": at, "strength": much}}
                    pos, neg, lat = [f"21{tag}{i}", 0], [f"21{tag}{i}", 1], [f"21{tag}{i}", 2]
            elif begin:
                g[f"21{tag}"] = {"class_type": "LTXVImgToVideoInplace", "inputs": {"vae": vae_src, "image": shown(tag, begin, w, h), "latent": lat, "strength": hold, "bypass": False}}
                lat = [f"21{tag}", 0]
            g[f"10{tag}"] = {"class_type": "LTXVConcatAVLatent", "inputs": {"video_latent": lat, "audio_latent": sound}}
            g[f"14{tag}"] = {"class_type": "LTXVDualCFGGuider", "inputs": {"model": model_src, "positive": pos, "negative": neg, "video_cfg": vcfg, "audio_cfg": acfg}}
            g[f"15{tag}"] = {"class_type": "SamplerCustomAdvanced", "inputs": {"noise": [seed_node, 0], "guider": [f"14{tag}", 0], "sampler": ["12", 0], "sigmas": sigmas, "latent_image": [f"10{tag}", 0]}}
            g[f"16{tag}s"] = {"class_type": "LTXVSeparateAVLatent", "inputs": {"av_latent": [f"15{tag}", 0]}}
            if not guided:
                return [f"16{tag}s", 0], [f"16{tag}s", 1]
            g[f"16{tag}c"] = {"class_type": "LTXVCropGuides", "inputs": {"positive": pos, "negative": neg, "latent": [f"16{tag}s", 0]}}
            return [f"16{tag}c", 2], [f"16{tag}s", 1]

        w1, h1 = (int(width) // 2, int(height) // 2) if twice else (int(width), int(height))
        g["8"] = {"class_type": "EmptyLTXVLatentVideo", "inputs": {"width": w1, "height": h1, "length": int(frames), "batch_size": 1}}
        g["9"] = {"class_type": "LTXVEmptyLatentAudio", "inputs": {"frames_number": int(frames), "frame_rate": int(fps), "batch_size": 1, "audio_vae": avae_src}}
        if distilled:
            g["13"] = {"class_type": "ManualSigmas", "inputs": {"sigmas": _LTX2_DISTILLED_SIGMAS}}
            vcfg, acfg = 1.0, 1.0
        else:
            g["13"] = {"class_type": "LTXVScheduler", "inputs": {"steps": int(steps), "max_shift": 2.05, "base_shift": 0.95, "stretch": True, "terminal": 0.1, "latent": ["10", 0]}}
            vcfg, acfg = float(cfg), max(float(cfg), 7.0)
        vlat, alat = one_run("", ["8", 0], w1, h1, ["9", 0], ["13", 0], "11", vcfg, acfg, 0.8 if twice else 1.0)
        if twice:
            g["30"] = {"class_type": "LatentUpscaleModelLoader", "inputs": {"model_name": opts["_upsampler"]}}
            g["31"] = {"class_type": "LTXVLatentUpsampler", "inputs": {"samples": vlat, "upscale_model": ["30", 0], "vae": vae_src}}
            g["32"] = {"class_type": "ManualSigmas", "inputs": {"sigmas": "0.909375, 0.725, 0.421875, 0.0" if old else "0.85, 0.7250, 0.4219, 0.0"}}
            g["33"] = {"class_type": "RandomNoise", "inputs": {"noise_seed": (int(seed) + 1) % 2**50}}
            vlat, alat = one_run("b", ["31", 0], int(width), int(height), alat, ["32", 0], "33", 1.0, 1.0, 1.0)
        g["17d"] = {"class_type": "VAEDecodeTiled", "inputs": {"samples": vlat, "vae": vae_src, "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 16}}
        g["18"] = {"class_type": "LTXVAudioVAEDecode", "inputs": {"samples": alat, "audio_vae": avae_src}}
        video_in = {"images": ["17d", 0], "audio": ["18", 0], "fps": float(fps)}
    g["19v"] = {"class_type": "CreateVideo", "inputs": video_in}
    g["20v"] = {"class_type": "SaveVideo", "inputs": {"video": ["19v", 0], "filename_prefix": "video/custom_colab", "format": "mp4", "codec": "h264"}}
    return g


def _build_custom_media_workflow(
    prompt: str,
    negative_prompt: str,
    width: int,
    height: int,
    seed: int,
    cfg: float,
    steps: int,
    frames: int = 81,
    image_name: str | None = None,
    opts: dict | None = None,
) -> dict:
    """Universal parametric ComfyUI graph builder for any user-added Image or Video model:
    SD 1.5, SDXL, SDXL v-pred, Flux Dev/Schnell, Chroma, SD 3.5, Qwen-Image, Lumina 2,
    Wan T2V/I2V, LTX-Video, and HunyuanVideo (Checkpoints, UNET safetensors, or GGUF)."""
    opts = dict(opts or {})
    arch = str(CFG.get("arch") or "sdxl")
    pkg = str(CFG.get("packaging") or "checkpoint")
    u_loader = str(CFG.get("unet_loader") or "CheckpointLoaderSimple")
    u_name = str(CFG.get("unet_name") or CFG.get("checkpoint_name") or "")
    u_dtype = str(CFG.get("unet_weight_dtype") or "default")
    c_loader = str(CFG.get("clip_loader") or "")
    c_name = str(CFG.get("clip_name") or "")
    c_l_name = str(CFG.get("clip_l_name") or "")
    c_3_name = str(CFG.get("clip_3_name") or "")
    c_type = str(CFG.get("clip_type") or arch)
    v_name = str(CFG.get("vae_name") or "")
    cv_name = str(CFG.get("clip_vision_name") or "")
    dflts = dict(CFG.get("defaults") or {})
    udflts = dict(CFG.get("user_defaults") or {})
    vae_tiling = opts.get("vae_tiling")
    if vae_tiling is None:
        vae_tiling = CFG.get("vae_tiling")
    if vae_tiling is None:
        vae_tiling = (_VRAM < 20000) or (arch in _VIDEO_ARCHS)
    if arch in _NO_TILE_ARCHS:
        vae_tiling = False

    sampler = str(opts.get("sampler") or udflts.get("defaultSampler") or dflts.get("sampler") or "euler")
    scheduler = str(opts.get("scheduler") or udflts.get("defaultScheduler") or dflts.get("scheduler") or "simple")
    shift_val = opts.get("shift")
    if shift_val is None:
        shift_val = udflts.get("defaultShift", dflts.get("shift"))
    batch = _batch(opts)
    denoise = float(opts.get("denoise", 0.65)) if image_name else 1.0
    use_lora = _lora_ok(opts)
    lora_str = float(opts.get("lora_strength", 1.0))

    # Prepend saved trigger words if not already in prompt
    triggers = udflts.get("triggerWords") or dflts.get("triggerWords") or []
    if isinstance(triggers, str):
        triggers = [t.strip() for t in triggers.split(",") if t.strip()]
    if use_lora and opts.get("lora_words"):
        triggers = [*triggers, str(opts["lora_words"])]
    if triggers:
        pl = prompt.lower()
        missing = [t for t in triggers if t and t.lower() not in pl]
        if missing:
            prompt = ", ".join(missing) + ", " + prompt

    # 1) Full checkpoint SD 1.5 / SDXL / SDXL v-pred
    if u_loader == "CheckpointLoaderSimple" and arch in ("sd15", "sd20", "sdxl", "sdxl_vpred"):
        g = _build_checkpoint_workflow(prompt, negative_prompt, width, height, seed, cfg, steps, image_name, {**opts, "sampler": sampler, "scheduler": scheduler})
        if arch == "sdxl_vpred" or dflts.get("vpred"):
            user = g["m4"] if "m4" in g else g["9"]
            g["25"] = {"class_type": "ModelSamplingDiscrete", "inputs": {"model": user["inputs"]["model"], "sampling": "v_prediction", "zsnr": True}}
            user["inputs"]["model"] = ["25", 0]
        if v_name:
            g["3"] = {"class_type": "VAELoader", "inputs": {"vae_name": v_name}}
            g["14"]["inputs"]["vae"] = ["3", 0]
            if "19" in g:
                g["19"]["inputs"]["vae"] = ["3", 0]
        if vae_tiling:
            g["14"] = {"class_type": "VAEDecodeTiled", "inputs": {"samples": ["9", 0], "vae": g["14"]["inputs"]["vae"], "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}}
        return g

    fps = int(opts.get("fps") or udflts.get("defaultFps") or dflts.get("fps") or (24 if arch in _FPS24_ARCHS else 16))
    if arch in _VIDEO_ARCHS:
        frames = frames_for(arch, (int(frames) - 1) / fps, fps)

    # 1b) Dual High-Noise + Low-Noise Wan 2.2 custom repositories
    if arch in ("wan_t2v", "wan_i2v") and CFG.get("unet_low_name"):
        is_t2v = arch == "wan_t2v"
        if not is_t2v and not image_name:
            raise gr.Error("Scegli un'immagine di partenza per questo modello Image-to-Video.")
        sh = float(shift_val if shift_val is not None else (5.0 if is_t2v else 8.0))
        return _build_wan22_workflow(
            prompt, negative_prompt, width, height, seed, cfg, steps, frames, image_name,
            use_lora=False, is_t2v=is_t2v, shift=sh,
            custom_lora_name=str(opts.get("lora") or ""), custom_lora_strength=lora_str,
            filename_prefix="video/custom_wan22_colab", end_image_name=opts.get("_end"),
        )

    # 1c) Video + audio models (LTX-2.x, MiniMax H3): their own graph
    if arch in _AV_ARCHS:
        return _build_av_video_workflow(arch, prompt, negative_prompt, width, height, seed, cfg, steps, frames, image_name, opts, sampler, scheduler, fps)

    g: dict = {}
    # 2) Load main denoiser / checkpoint
    if u_loader == "CheckpointLoaderSimple":
        g["1"] = {"class_type": "CheckpointLoaderSimple", "inputs": {"ckpt_name": u_name}}
        model_src, clip_src, vae_src = ["1", 0], ["1", 1], ["1", 2]
    elif u_loader == "UnetLoaderGGUF":
        g["1"] = _unet_loader_node(u_loader, u_name, u_dtype)
        model_src, clip_src, vae_src = ["1", 0], None, None
    else:
        g["1"] = {"class_type": "UNETLoader", "inputs": {"unet_name": u_name, "weight_dtype": u_dtype}}
        model_src, clip_src, vae_src = ["1", 0], None, None

    # 3) External Text Encoder(s)
    if c_name:
        if c_loader == "TripleCLIPLoader" and c_l_name and c_3_name:
            g["2"] = {"class_type": "TripleCLIPLoader", "inputs": {"clip_name1": c_l_name, "clip_name2": c_name, "clip_name3": c_3_name}}
        elif c_loader in ("DualCLIPLoader", "DualCLIPLoaderGGUF") and c_l_name:
            g["2"] = {"class_type": c_loader, "inputs": {"clip_name1": c_l_name, "clip_name2": c_name, "type": c_type or "flux"}}
        elif c_loader == "CLIPLoaderGGUF":
            g["2"] = _clip_loader_node(c_loader, c_name, "", c_type or "flux")
        else:
            g["2"] = {"class_type": "CLIPLoader", "inputs": {"clip_name": c_name, "type": c_type or "flux"}}
        clip_src = ["2", 0]

    # 4) External VAE
    if arch == "chroma_radiance":  # works on pixels: ComfyUI's built-in "VAE"
        g["3"] = {"class_type": "VAELoader", "inputs": {"vae_name": "pixel_space"}}
        vae_src = ["3", 0]
    elif v_name:
        g["3"] = {"class_type": "VAELoader", "inputs": {"vae_name": v_name}}
        vae_src = ["3", 0]

    if clip_src is None or vae_src is None:
        raise gr.Error("Encoder di testo o VAE mancanti per questo modello: impostali in Impostazioni modello.")

    # Optional LoRA
    if use_lora:
        g["16"] = {"class_type": "LoraLoaderModelOnly", "inputs": {"model": model_src, "lora_name": opts["lora"], "strength_model": lora_str}}
        model_src = ["16", 0]

    # Optional sampling shift
    if arch in ("chroma", "chroma_radiance", "lumina2", "qwen_image", "z_image") and shift_val is not None:
        g["4"] = {"class_type": "ModelSamplingAuraFlow", "inputs": {"model": model_src, "shift": float(shift_val)}}
        model_src = ["4", 0]
    elif arch in ("sd3", "wan_t2v", "wan_i2v", "wan22_5b", "hunyuan_video", "hunyuan_video15") and shift_val is not None:
        g["4"] = {"class_type": "ModelSamplingSD3", "inputs": {"model": model_src, "shift": float(shift_val)}}
        model_src = ["4", 0]
    elif arch == "sdxl_vpred":
        g["4"] = {"class_type": "ModelSamplingDiscrete", "inputs": {"model": model_src, "sampling": "v_prediction", "zsnr": True}}
        model_src = ["4", 0]
    # Model options the official workflows add
    if arch == "chroma_radiance":
        g["22"] = {"class_type": "ChromaRadianceOptions", "inputs": {"model": model_src, "preserve_wrapper": True, "start_sigma": 1.0, "end_sigma": 0.0, "nerf_tile_size": -1, "force_sequential_txt_ids": False}}
        g["23"] = {"class_type": "T5TokenizerOptions", "inputs": {"clip": clip_src, "min_padding": 0, "min_length": 0}}
        model_src, clip_src = ["22", 0], ["23", 0]
    elif arch == "longcat_image" or (arch == "qwen_image" and opts.get("_refs") and float(cfg) > 1.0):
        g["22"] = {"class_type": "CFGNorm", "inputs": {"model": model_src, "strength": 1.0}}
        model_src = ["22", 0]
    elif arch == "moss_image":
        g["22"] = {"class_type": "SkipLayerGuidanceDiTSimple", "inputs": {"model": model_src, "double_layers": "", "single_layers": "22", "start_percent": 0.0, "end_percent": 0.5}}
        model_src = ["22", 0]

    # Prompt encoding
    eff_cfg = float(cfg)
    lat_src = None
    refs = opts.get("_refs") or []
    step = (_IMAGE_CARD.get(arch) or (0, 0, 16))[2]
    if refs:
        pos_src, neg_src, lat_src = add_references(g, arch, _model_words(), refs, clip_src, vae_src, prompt, negative_prompt, (int(width), int(height)), step, eff_cfg <= 1.0 or arch in _GUIDED or arch in _ONE_PASS)
        if lat_src is not None and batch > 1:
            g["20"] = {"class_type": "RepeatLatentBatch", "inputs": {"samples": lat_src, "amount": batch}}
            lat_src = ["20", 0]
    elif arch == "qwen_image21":
        g["5"] = {"class_type": "TextEncodeQwenImage21", "inputs": {"clip": clip_src, "prompt": prompt, "negative_prompt": negative_prompt or "", "resolution": 1024}}
        pos_src, neg_src = ["5", 0], ["5", 1]
    elif arch == "minimax_h3_image":
        g["5"] = {"class_type": "MiniMaxH3ImageConditioning", "inputs": {"clip": clip_src, "vae": vae_src, "prompt": prompt, "width": int(width), "height": int(height)}}
        pos_src, lat_src = ["5", 0], ["5", 1]
        g["6"] = {"class_type": "ConditioningZeroOut", "inputs": {"conditioning": pos_src}}
        neg_src = ["6", 0]
    else:
        g["5"] = {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": prompt}}
        pos_src = ["5", 0]
        if arch in _ZERO_NEG_ARCHS and eff_cfg <= 1.0:
            g["6"] = {"class_type": "ConditioningZeroOut", "inputs": {"conditioning": pos_src}}
        else:
            g["6"] = {"class_type": "CLIPTextEncode", "inputs": {"clip": clip_src, "text": negative_prompt}}
        neg_src = ["6", 0]

    if arch in ("flux_dev", "flux_schnell", "flux2_dev", "hunyuan_video"):
        # guidance is an input of these models: the real CFG stays 1
        g["7"] = {"class_type": "FluxGuidance", "inputs": {"conditioning": pos_src, "guidance": float(cfg if arch != "flux_schnell" else 1.0)}}
        pos_src = ["7", 0]
        eff_cfg = 1.0
    elif arch == "longcat_image":
        g["7"] = {"class_type": "FluxGuidance", "inputs": {"conditioning": pos_src, "guidance": 4.5 if refs else 4.0}}
        g["7n"] = {"class_type": "FluxGuidance", "inputs": {"conditioning": neg_src, "guidance": 4.5 if refs else 4.0}}
        pos_src, neg_src = ["7", 0], ["7n", 0]

    # 5) Video graphs (Wan / LTX / HunyuanVideo)
    if arch in _VIDEO_ARCHS:
        if arch == "wan_i2v":
            if not image_name:
                raise gr.Error("Scegli un'immagine di partenza per questo modello Image-to-Video.")
            g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
            i2v_in: dict = {"positive": pos_src, "negative": neg_src, "vae": vae_src, "width": width, "height": height, "length": int(frames), "batch_size": 1, "start_image": ["17", 0]}
            if cv_name:
                g["18"] = {"class_type": "CLIPVisionLoader", "inputs": {"clip_name": cv_name}}
                g["19"] = {"class_type": "CLIPVisionEncode", "inputs": {"clip_vision": ["18", 0], "image": ["17", 0], "crop": "center"}}
                i2v_in["clip_vision_output"] = ["19", 0]
            g["8"] = {"class_type": "WanImageToVideo", "inputs": i2v_in}
            if opts.get("_end"):
                g["17e"] = {"class_type": "LoadImage", "inputs": {"image": opts["_end"]}}
                if "clip_vision_output" in i2v_in:
                    i2v_in["clip_vision_start_image"] = i2v_in.pop("clip_vision_output")
                i2v_in["end_image"] = ["17e", 0]
                g["8"]["class_type"] = "WanFirstLastFrameToVideo"
            pos_src, neg_src, lat_src = ["8", 0], ["8", 1], ["8", 2]
        elif arch == "ltxv":
            g["21"] = {"class_type": "LTXVConditioning", "inputs": {"positive": pos_src, "negative": neg_src, "frame_rate": float(fps)}}
            pos_src, neg_src = ["21", 0], ["21", 1]
            if image_name:
                g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
                g["8"] = {"class_type": "LTXVImgToVideo", "inputs": {"positive": pos_src, "negative": neg_src, "vae": vae_src, "image": ["17", 0], "width": width, "height": height, "length": int(frames), "batch_size": 1, "strength": 0.85}}
                pos_src, neg_src, lat_src = ["8", 0], ["8", 1], ["8", 2]
            else:
                g["8"] = {"class_type": "EmptyLTXVLatentVideo", "inputs": {"width": width, "height": height, "length": int(frames), "batch_size": 1}}
                lat_src = ["8", 0]
        elif arch == "wan22_5b":
            ti2v: dict = {"vae": vae_src, "width": int(width), "height": int(height), "length": int(frames), "batch_size": 1}
            if image_name:
                g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
                ti2v["start_image"] = ["17", 0]
            g["8"] = {"class_type": "Wan22ImageToVideoLatent", "inputs": ti2v}
            lat_src = ["8", 0]
        elif arch == "hunyuan_video15" and _custom_video_modes() == ["i2v"]:
            if not image_name:
                raise gr.Error("Scegli un'immagine di partenza per questo modello Image-to-Video.")
            g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
            hy_in: dict = {"positive": pos_src, "negative": neg_src, "vae": vae_src, "width": int(width), "height": int(height), "length": int(frames), "batch_size": 1, "start_image": ["17", 0]}
            if cv_name:
                g["18"] = {"class_type": "CLIPVisionLoader", "inputs": {"clip_name": cv_name}}
                g["19"] = {"class_type": "CLIPVisionEncode", "inputs": {"clip_vision": ["18", 0], "image": ["17", 0], "crop": "center"}}
                hy_in["clip_vision_output"] = ["19", 0]
            g["8"] = {"class_type": "HunyuanVideo15ImageToVideo", "inputs": hy_in}
            pos_src, neg_src, lat_src = ["8", 0], ["8", 1], ["8", 2]
        elif arch == "hunyuan_video15":
            g["8"] = {"class_type": "EmptyHunyuanVideo15Latent", "inputs": {"width": int(width), "height": int(height), "length": int(frames), "batch_size": 1}}
            lat_src = ["8", 0]
        else:
            g["8"] = {"class_type": "EmptyHunyuanLatentVideo", "inputs": {"width": width, "height": height, "length": int(frames), "batch_size": 1}}
            lat_src = ["8", 0]

        g["9"] = {
            "class_type": "KSampler",
            "inputs": {"model": model_src, "seed": int(seed), "steps": int(steps), "cfg": eff_cfg,
                       "sampler_name": sampler, "scheduler": scheduler, "positive": pos_src, "negative": neg_src,
                       "latent_image": lat_src, "denoise": 1.0},
        }
        g["14"] = {"class_type": "VAEDecodeTiled", "inputs": {"samples": ["9", 0], "vae": vae_src, "tile_size": 256, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}}
        g["15"] = {"class_type": "CreateVideo", "inputs": {"images": ["14", 0], "fps": float(fps)}}
        g["16s"] = {"class_type": "SaveVideo", "inputs": {"video": ["15", 0], "filename_prefix": "video/custom_colab", "format": "mp4", "codec": "h264"}}
        return g

    # 6) Image graphs
    if opts.get("_repaint"):
        model_src, lat_src = add_repaint(g, model_src, vae_src, opts["_repaint"]["part"], opts["_repaint"]["zone"], batch)
        denoise = float(opts.get("denoise", 1.0))
    elif refs and lat_src is None:
        g["8"] = {"class_type": _LATENT_CLASS.get(arch, "EmptyLatentImage"), "inputs": {"width": width, "height": height, "batch_size": batch}}
        lat_src = ["8", 0]
    elif refs:
        pass
    elif image_name:
        g["17"] = {"class_type": "LoadImage", "inputs": {"image": image_name}}
        g["18"] = {"class_type": "ImageScale", "inputs": {"image": ["17", 0], "upscale_method": "lanczos", "width": width, "height": height, "crop": "center"}}
        g["19"] = {"class_type": "VAEEncode", "inputs": {"pixels": ["18", 0], "vae": vae_src}}
        g["20"] = {"class_type": "RepeatLatentBatch", "inputs": {"samples": ["19", 0], "amount": batch}}
        lat_src = ["20", 0]
    elif lat_src is not None:  # made by the prompt node
        if batch > 1:
            g["20"] = {"class_type": "RepeatLatentBatch", "inputs": {"samples": lat_src, "amount": batch}}
            lat_src = ["20", 0]
    else:
        g["8"] = {"class_type": _LATENT_CLASS.get(arch, "EmptyLatentImage"), "inputs": {"width": width, "height": height, "batch_size": batch}}
        lat_src = ["8", 0]

    # Families with their own noise schedule (another scheduler picked by the user wins)
    sigmas = None
    if scheduler == str(dflts.get("scheduler") or "simple"):
        if arch in _FLUX2_ARCHS:
            sigmas = {"class_type": "Flux2Scheduler", "inputs": {"steps": int(steps), "width": int(width), "height": int(height)}}
        elif arch == "ideogram46":
            sigmas = {"class_type": "Ideogram4Scheduler", "inputs": {"steps": int(steps), "width": int(width), "height": int(height), "mu": 1.25, "std": 2.25, "alpha": 0.25}}
        elif arch == "chroma_radiance":
            sigmas = {"class_type": "BetaSamplingScheduler", "inputs": {"model": model_src, "steps": int(steps), "alpha": 0.4, "beta": 0.4}}
        elif arch == "qwen_image21" and dflts.get("distilled") and int(steps) == 8:
            sigmas = {"class_type": "ManualSigmas", "inputs": {"sigmas": _QWEN21_TURBO_SIGMAS}}
    if sigmas:
        g["13"] = sigmas
        sig_src = ["13", 0]
        if denoise < 1.0:
            g["13d"] = {"class_type": "SplitSigmasDenoise", "inputs": {"sigmas": sig_src, "denoise": denoise}}
            sig_src = ["13d", 1]
        g["11"] = {"class_type": "RandomNoise", "inputs": {"noise_seed": int(seed)}}
        g["12"] = {"class_type": "KSamplerSelect", "inputs": {"sampler_name": sampler}}
        if arch in ("flux2_dev", "ideogram46"):
            g["10"] = {"class_type": "BasicGuider", "inputs": {"model": model_src, "conditioning": pos_src}}
            g.pop("6", None)  # no negative prompt in this graph
        else:
            g["10"] = {"class_type": "CFGGuider", "inputs": {"model": model_src, "positive": pos_src, "negative": neg_src, "cfg": eff_cfg}}
        g["9"] = {"class_type": "SamplerCustomAdvanced", "inputs": {"noise": ["11", 0], "guider": ["10", 0], "sampler": ["12", 0], "sigmas": sig_src, "latent_image": lat_src}}
    else:
        g["9"] = {
            "class_type": "KSampler",
            "inputs": {"model": model_src, "seed": int(seed), "steps": int(steps), "cfg": eff_cfg,
                       "sampler_name": sampler, "scheduler": scheduler, "positive": pos_src, "negative": neg_src,
                       "latent_image": lat_src, "denoise": denoise},
        }
    if vae_tiling:
        g["14"] = {"class_type": "VAEDecodeTiled", "inputs": {"samples": ["9", 0], "vae": vae_src, "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8}}
    else:
        g["14"] = {"class_type": "VAEDecode", "inputs": {"samples": ["9", 0], "vae": vae_src}}
    g["15"] = {"class_type": "SaveImage", "inputs": {"images": ["14", 0], "filename_prefix": "custom_colab"}}
    return g


def _build_workflow(
    prompt: str,
    negative_prompt: str,
    width: int,
    height: int,
    seed: int,
    cfg: float,
    edit_image_name: str | None = None,
    steps: int = 8,
    frames: int = 81,
    use_lora: bool = True,
    duration_s: float = 5.0,
    use_teacache: bool = True,
    lora_name: str = "",
    lora_strength: float = 0.9,
    opts: dict | None = None,
) -> dict:
    fam = CFG.get("model_family")
    opts = dict(opts or {})
    if opts.get("_file"):
        f = opts["_file"]
        return finish_file(f.get("file", ""), f.get("path", ""), (f["w"], f["h"]), f.get("fps", 24.0), float(opts.get("enlarge") or 1), int(opts.get("smooth") or 1))[0]
    if fam == "checkpoint":
        return _build_checkpoint_workflow(prompt, negative_prompt, width, height, seed, cfg, steps, edit_image_name, opts)
    if fam == "custom_media":
        if lora_name and lora_name != "Nessun LoRA" and not opts.get("lora"):
            opts = {**opts, "lora": lora_name, "lora_strength": lora_strength}
        return _build_custom_media_workflow(prompt, negative_prompt, width, height, seed, cfg, steps, frames, edit_image_name, opts)
    raise gr.Error("Nessun modello immagini/video caricato su questa GPU.")


def _apply_vae_tiling(wf: dict, opts: dict | None) -> dict:
    if not (opts or {}).get("vae_tiling") or CFG.get("arch") in _NO_TILE_ARCHS:
        return wf
    for nid, nd in list(wf.items()):
        if isinstance(nd, dict) and nd.get("class_type") == "VAEDecode":
            inp = nd.get("inputs") or {}
            if "samples" in inp and "vae" in inp:
                wf[nid] = {
                    "class_type": "VAEDecodeTiled",
                    "inputs": {"samples": inp["samples"], "vae": inp["vae"], "tile_size": 512, "overlap": 64, "temporal_size": 64, "temporal_overlap": 8},
                }
    return wf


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


def _collect_hw_metrics() -> dict:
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
    with _GEN_LOCK:
        metrics["gen"] = dict(_GEN_STATE)
    return metrics


class _ComfyWS:
    def __init__(self, host: str, port: int, client_id: str) -> None:
        self.sock = socket.create_connection((host, port), timeout=5)
        try:
            key = base64.b64encode(os.urandom(16)).decode("ascii")
            req = (
                f"GET /ws?clientId={client_id} HTTP/1.1\r\n"
                f"Host: {host}:{port}\r\n"
                f"Upgrade: websocket\r\n"
                f"Connection: Upgrade\r\n"
                f"Sec-WebSocket-Key: {key}\r\n"
                f"Sec-WebSocket-Version: 13\r\n\r\n"
            )
            self.sock.sendall(req.encode("ascii"))
            buf = b""
            while b"\r\n\r\n" not in buf:
                chunk = self.sock.recv(4096)
                if not chunk:
                    raise RuntimeError("WebSocket handshake closed")
                buf += chunk
            _, self.buf = buf.split(b"\r\n\r\n", 1)
            self.sock.settimeout(0.4)
        except Exception:
            self.close()
            raise

    def _read_exact(self, n: int) -> bytes:
        while len(self.buf) < n:
            chunk = self.sock.recv(max(4096, n - len(self.buf)))
            if not chunk:
                raise EOFError("WebSocket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def _send_pong(self, payload: bytes) -> None:
        length = len(payload)
        mask = os.urandom(4)
        header = bytearray([0x8A])
        if length < 126:
            header.append(0x80 | length)
        elif length < 65536:
            header.append(0x80 | 126)
            header.extend(struct.pack("!H", length))
        else:
            header.append(0x80 | 127)
            header.extend(struct.pack("!Q", length))
        masked_payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(bytes(header) + mask + masked_payload)

    def recv_json(self) -> dict | None:
        while True:
            try:
                hdr = self._read_exact(2)
            except socket.timeout:
                return None
            opcode = hdr[0] & 0x0F
            masked = (hdr[1] & 0x80) != 0
            length = hdr[1] & 0x7F
            self.sock.settimeout(10.0)
            try:
                if length == 126:
                    length = struct.unpack("!H", self._read_exact(2))[0]
                elif length == 127:
                    length = struct.unpack("!Q", self._read_exact(8))[0]
                mask = self._read_exact(4) if masked else b""
                payload = self._read_exact(length)
            finally:
                self.sock.settimeout(0.4)
            if masked:
                payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
            if opcode == 0x8:
                raise EOFError("WebSocket close frame")
            if opcode == 0x9:
                self._send_pong(payload)
                continue
            if opcode == 0x1:
                return json.loads(payload.decode("utf-8", errors="replace"))
            # Ignore binary/pong frames (0x2, 0xA, etc.) and keep draining


    def close(self) -> None:
        try:
            self.sock.close()
        except Exception:
            pass


_LOAD_CLASSES = {
    "UNETLoader", "UnetLoaderGGUF", "CLIPLoader", "CLIPLoaderGGUF", "DualCLIPLoader",
    "DualCLIPLoaderGGUF", "VAELoader", "CLIPVisionLoader", "LoraLoaderModelOnly",
    "ModelSamplingSD3", "ModelSamplingAuraFlow", "QwenImage21Cache", "LoadImage", "ImageScale",
    "T5TokenizerOptions", "KSamplerSelect", "RandomNoise", "ManualSigmas",
    "BasicScheduler", "EmptyLatentImage", "EmptySD3LatentImage", "EmptyHunyuanLatentVideo", "CFGGuider",
    "LatentUpscaleModelLoader", "EmptyLTXVLatentVideo", "LTXVEmptyLatentAudio", "LTXVConcatAVLatent", "LTXVDualCFGGuider",
    "CLIPLoaderGGUFAny", "UnetLoaderGGUFAny", "LTXVAudioVAELoader", "LTXAVTextEncoderLoader", "BasicGuider", "LTXVScheduler",
    "CheckpointLoaderSimple", "TripleCLIPLoader", "ModelSamplingDiscrete", "EmptyFlux2LatentImage", "EmptyChromaRadianceLatentImage",
    "EmptyHunyuanVideo15Latent", "ChromaRadianceOptions", "CFGNorm", "SkipLayerGuidanceDiTSimple", "Flux2Scheduler", "Ideogram4Scheduler",
    "BetaSamplingScheduler", "SplitSigmasDenoise", "DifferentialDiffusion", "ImageToMask", "LoadVideo", "GetVideoComponents",
}
_ENCODE_CLASSES = {"CLIPTextEncode", "TextEncodeQwenImage21", "WanImageToVideo",
                   "VAEEncode", "CLIPVisionEncode", "LTXVConditioning", "LTXVPreprocess", "LTXVImgToVideoInplace",
                   "MiniMaxH3ImageToVideo", "MiniMaxH3ImageConditioning", "ConditioningZeroOut", "FluxGuidance", "RepeatLatentBatch",
                   "Wan22ImageToVideoLatent", "HunyuanVideo15ImageToVideo", "LTXVImgToVideo", "WanFirstLastFrameToVideo", "LTXVAddGuide",
                   "TextEncodeQwenImageEdit", "TextEncodeQwenImageEditPlus", "ReferenceLatent", "SetLatentNoiseMask", "LTXVLatentUpsampler"}
_SAMPLER_CLASSES = {"SamplerCustomAdvanced", "KSamplerAdvanced", "KSampler"}
_DECODE_CLASSES = {"VAEDecode", "VAEDecodeTiled", "LTXVAudioVAEDecode", "VAEDecodeAudio", "LTXVSeparateAVLatent"}
_FINISH_CLASSES = {"ImageUpscaleWithModel", "DaemonFinish"}
_SAVE_CLASSES = {"SaveImage", "SaveVideo", "CreateVideo"}


def _sampler_units(node: dict, fp_sections: int, wf: dict | None = None) -> int:
    inp = node.get("inputs", {})
    ct = node.get("class_type")
    if ct == "KSamplerAdvanced":
        return max(1, int(inp.get("end_at_step", 1)) - int(inp.get("start_at_step", 0)))
    if ct == "KSampler":
        return max(1, int(inp.get("steps", 20)))
    sig = inp.get("sigmas")
    if wf and isinstance(sig, list) and sig:
        sn = wf.get(str(sig[0])) or {}
        part = 1.0
        if sn.get("class_type") == "SplitSigmasDenoise":
            part = float(sn["inputs"].get("denoise", 1.0))
            sn = wf.get(str(sn["inputs"]["sigmas"][0])) or {}
        if sn.get("class_type") in ("Flux2Scheduler", "Ideogram4Scheduler", "BetaSamplingScheduler"):
            return max(1, round(int(sn["inputs"].get("steps", 8)) * part))
        if sn.get("class_type") == "BasicScheduler":
            return max(1, int(sn["inputs"].get("steps", 8)))
        if sn.get("class_type") == "ManualSigmas":
            return max(1, len([x for x in str(sn["inputs"].get("sigmas", "")).split(",") if x.strip()]) - 1)
    return 8  # updated from the first progress message


_KEPT: dict = {}  # the loaders of the last generation (see loaders in media_tools.py)


def _distilled(steps, cfg) -> bool:
    return bool((CFG.get("defaults") or {}).get("distilled")) or int(steps) <= 10 or float(cfg) <= 1.0


def _real_size(path: str, asked: tuple[int, int]) -> dict:
    """What came out, measured on the file."""
    try:
        if path.lower().endswith((".mp4", ".webm", ".mov")):
            v = probe(path)
            return {"width": v["w"], "height": v["h"], "fps": round(v["fps"], 3), "length": round(v["seconds"], 2)}
        from PIL import Image
        with Image.open(path) as im:
            return {"width": im.size[0], "height": im.size[1]}
    except Exception:
        return {"width": asked[0], "height": asked[1]}


def _join_after(join: dict, new: str) -> str:
    """The clip goes on: old and new in one file (if ffmpeg cannot, the new one alone is still there)."""
    out = new[:-4] + "_unito.mp4"
    r = subprocess.run(join_command(join, probe(new), join["path"], new, out, join.get("skip", 1)), capture_output=True, text=True, timeout=1200)
    if r.returncode != 0 or not os.path.isfile(out):
        print("[join]", (r.stderr or "")[-300:], flush=True)
        return new
    os.remove(new)
    return out


def _remember_output(src: str) -> str:
    dst = os.path.join(OUT_DIR, os.path.basename(src))
    if os.path.abspath(src) != os.path.abspath(dst):
        shutil.move(src, dst)
    _save_to_library(dst)
    _HISTORY.insert(0, dst)
    for old in _HISTORY[_HISTORY_MAX:]:
        try:
            os.remove(old)
        except OSError:
            pass
    del _HISTORY[_HISTORY_MAX:]
    return dst


_DIFF_PIPE_LOCK = threading.Lock()
_DIFF_PIPE = None
_DIFF_CANCEL = threading.Event()


def interrupt_generation():
    _DIFF_CANCEL.set()
    try:
        if CFG.get("backend") != "diffusers":
            _post_json("/interrupt", {})
    except Exception:
        pass
    _set_gen_state(False, 0, "Interrotto", None)
    return _publish(_panel("stopped", "Generazione interrotta"))


def _run_diffusers_generation(prompt_used, neg_used, w, h, seed, cfg, steps, frames, ref_img, is_video, opts, results_out, t0):
    """Universal Diffusers backend runner for multi-folder HF repos (Sana, CogVideoX, Mochi, Flux, SD3, custom pipelines)."""
    global _DIFF_PIPE
    _DIFF_CANCEL.clear()
    repo = str(CFG.get("repo") or "")
    dflts = dict(CFG.get("defaults") or {})
    udflts = dict(CFG.get("user_defaults") or {})
    fps = int(udflts.get("defaultFps") or dflts.get("fps") or 16)
    batch = _batch(opts or {})
    try:
        import inspect
        import torch
        from diffusers import DiffusionPipeline
        with _DIFF_PIPE_LOCK:
            if _DIFF_PIPE is None:
                _set_gen_state(True, 6, f"Download / caricamento {repo}…", None)
                yield gr.update(), _panel("busy", f"Caricamento modello Diffusers ({repo})…", 6, "load", "primo avvio: download da Hugging Face", time.time() - t0), gr.update()
                hf_tok = os.environ.get("HF_TOKEN", "").strip() or None
                use_bf16 = torch.cuda.is_available() and torch.cuda.is_bf16_supported()
                dtype = torch.bfloat16 if use_bf16 else torch.float16
                _DIFF_PIPE = DiffusionPipeline.from_pretrained(repo, torch_dtype=dtype, token=hf_tok, trust_remote_code=True)
                off = str(CFG.get("cpu_offload") or "auto")
                if off == "gpu" and _VRAM >= 35000:
                    _DIFF_PIPE.to("cuda")
                elif _VRAM < 18000 and hasattr(_DIFF_PIPE, "enable_sequential_cpu_offload"):
                    _DIFF_PIPE.enable_sequential_cpu_offload()
                elif hasattr(_DIFF_PIPE, "enable_model_cpu_offload"):
                    _DIFF_PIPE.enable_model_cpu_offload()
                else:
                    _DIFF_PIPE.to("cuda")
                if CFG.get("vae_tiling", True) and hasattr(_DIFF_PIPE, "vae"):
                    if hasattr(_DIFF_PIPE.vae, "enable_tiling"):
                        _DIFF_PIPE.vae.enable_tiling()
                    if hasattr(_DIFF_PIPE.vae, "enable_slicing"):
                        _DIFF_PIPE.vae.enable_slicing()

        pipe = _DIFF_PIPE
        if (opts or {}).get("vae_tiling") and hasattr(pipe, "vae"):
            if hasattr(pipe.vae, "enable_tiling"):
                pipe.vae.enable_tiling()
            if hasattr(pipe.vae, "enable_slicing"):
                pipe.vae.enable_slicing()
        sig = inspect.signature(pipe.__call__).parameters
        kwargs: dict = {"prompt": prompt_used}
        if "negative_prompt" in sig and neg_used:
            kwargs["negative_prompt"] = neg_used
        if "num_inference_steps" in sig:
            kwargs["num_inference_steps"] = int(steps)
        if "guidance_scale" in sig:
            kwargs["guidance_scale"] = float(cfg)
        if "width" in sig and "height" in sig:
            kwargs["width"] = int(w)
            kwargs["height"] = int(h)
        if is_video and "num_frames" in sig:
            kwargs["num_frames"] = int(frames)
        if not is_video and "num_images_per_prompt" in sig and batch > 1:
            kwargs["num_images_per_prompt"] = batch
        if ref_img and "image" in sig:
            from PIL import Image
            with Image.open(ref_img) as _im:
                kwargs["image"] = _im.convert("RGB").resize((int(w), int(h)))
        if "generator" in sig:
            gen_dev = "cpu" if _VRAM < 24000 else "cuda"
            kwargs["generator"] = torch.Generator(device=gen_dev).manual_seed(int(seed) % (2**31 - 1))

        step_state = {"cur": 0, "tot": max(1, int(steps)), "t_sample": time.time()}
        if "callback_on_step_end" in sig:
            def _cb(_pipe, step_idx, _ts, cb_kwargs):
                if _DIFF_CANCEL.is_set():
                    raise InterruptedError("Generazione interrotta dall'utente")
                step_state["cur"] = int(step_idx) + 1
                pct = int(15 + 75 * min(1.0, step_state["cur"] / step_state["tot"]))
                dt_s = max(0.1, time.time() - step_state["t_sample"])
                rem = (step_state["tot"] - step_state["cur"]) * (dt_s / max(1, step_state["cur"]))
                _set_gen_state(True, pct, f"Campionamento · step {step_state['cur']}/{step_state['tot']}", int(rem) if rem > 0 else None)
                return cb_kwargs
            kwargs["callback_on_step_end"] = _cb

        _set_gen_state(True, 15, "Generazione in corso (Diffusers)", None)
        yield gr.update(), _panel("run", "Generazione in corso (Diffusers)…", 15, "sample", f"0/{steps} step", time.time() - t0), gr.update()

        out_box: dict = {"res": None, "err": None}
        def _worker():
            try:
                out_box["res"] = pipe(**kwargs)
            except BaseException as exc:
                out_box["err"] = exc

        th = threading.Thread(target=_worker, daemon=True)
        th.start()
        while th.is_alive():
            cur, tot = step_state["cur"], step_state["tot"]
            pct = 15 + 75 * min(1.0, cur / tot)
            yield gr.update(), _panel("run", "Generazione in corso (Diffusers)", pct, "sample", f"step {cur}/{tot}", time.time() - t0), gr.update()
            th.join(timeout=0.5)

        if out_box["err"] is not None:
            if isinstance(out_box["err"], InterruptedError):
                _set_gen_state(False, 0, "Interrotto", None)
                yield gr.update(), _panel("stopped", "Generazione interrotta", elapsed=time.time() - t0), gr.update()
                return
            raise out_box["err"]

        res = out_box["res"]
        all_paths: list[str] = []
        if is_video and hasattr(res, "frames") and res.frames:
            from diffusers.utils import export_to_video
            final = os.path.join(OUT_DIR, f"{int(time.time())}_diffusers.mp4")
            export_to_video(res.frames[0], final, fps=fps)
            pth = _remember_output(final)
            _HIST_META[pth] = {"prompt": prompt_used, "neg": neg_used, "seed": seed, "img": ref_img, "width": w, "height": h, "ts": int(time.time()), "cfg": float(cfg), "steps": int(steps), "family": _FAM_ID, "opts": dict(opts or {}), "took": round(time.time() - t0)}
            all_paths.append(pth)
        elif hasattr(res, "images") and res.images:
            for bi, im in enumerate(res.images):
                final = os.path.join(OUT_DIR, f"{int(time.time())}_{bi}_diffusers.png")
                im.save(final)
                pth = _remember_output(final)
                _HIST_META[pth] = {"prompt": prompt_used, "neg": neg_used, "seed": seed, "img": ref_img, "width": w, "height": h, "ts": int(time.time()), "cfg": float(cfg), "steps": int(steps), "family": _FAM_ID, "opts": dict(opts or {}), "batch_seed": seed, "batch_index": bi}
                all_paths.append(pth)
        if not all_paths:
            raise RuntimeError("Nessun output restituito dalla pipeline Diffusers.")
        if results_out is not None:
            results_out[:] = all_paths
        dt = time.time() - t0
        _set_gen_state(False, 100, f"Completato in {_fmt_dur(dt)}", None)
        yield all_paths[0], _panel("done", f"Completato in {_fmt_dur(dt)}", 100, None, f"Seed {seed} · {w}×{h}", dt), list(_HISTORY)
    except Exception as exc:
        _set_gen_state(False, 0, "Errore", None)
        yield gr.update(), _panel("error", f"Errore Diffusers: {exc}"[:400], elapsed=time.time() - t0), gr.update()


# The generation runs in a server-side worker thread, NOT inside the Gradio request: if the phone's
# screen turns off and the browser/WebView connection drops, Gradio cancels the request but the
# job keeps being followed to the end, the result is saved and the progress card stays truthful.
_MEDIA_JOBS_PATH = "/content/media_jobs.json"
_JOB_LOCK = threading.Lock()
_JOB: dict = {"id": 0, "running": False, "result": None, "results": [], "source": "ui"}


def _load_media_jobs() -> list[dict]:
    try:
        if os.path.isfile(_MEDIA_JOBS_PATH):
            with open(_MEDIA_JOBS_PATH, encoding="utf-8") as f:
                data = json.load(f)
            if isinstance(data, list):
                return [x for x in data if isinstance(x, dict)]
    except Exception:
        pass
    return []


def _save_media_job(entry: dict) -> None:
    try:
        jobs = _load_media_jobs()
        jid = entry.get("job_id")
        jobs = [j for j in jobs if j.get("job_id") != jid]
        jobs.insert(0, entry)
        jobs = jobs[:20]
        tmp = _MEDIA_JOBS_PATH + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(jobs, f, ensure_ascii=False)
        os.replace(tmp, _MEDIA_JOBS_PATH)
    except Exception:
        pass


def _restore_jobs_on_startup() -> None:
    jobs = _load_media_jobs()
    if not jobs:
        return
    max_id = max((int(j.get("job_id") or 0) for j in jobs), default=0)
    _JOB["id"] = max_id
    for j in jobs:
        if j.get("status") == "done" and isinstance(j.get("items"), list):
            j_meta = j.get("meta") if isinstance(j.get("meta"), dict) else {}
            paths = []
            for fn in j["items"]:
                base = os.path.basename(str(fn))
                cand = next((os.path.join(d, base) for d in (OUT_DIR, LIB_DIR) if os.path.isfile(os.path.join(d, base))), None)
                if cand:
                    if isinstance(j_meta.get(base), dict) and cand not in _HIST_META:
                        _HIST_META[cand] = dict(j_meta[base])
                    paths.append(cand)
                    if cand not in _HISTORY:
                        _HISTORY.append(cand)
            if paths and not _JOB["results"]:
                _JOB["result"] = paths[0]
                _JOB["results"] = paths
                break


_restore_jobs_on_startup()


def _is_oom_error(text: str) -> bool:
    low = (text or "").lower()
    return any(
        k in low
        for k in (
            "out of memory",
            "cuda_error_out_of_memory",
            "cuda out of memory",
            "allocation on device",
            "cublas_status_alloc_failed",
            "not enough memory",
            "oom",
        )
    )


def _free_gpu_vram() -> None:
    if CFG.get("backend") != "diffusers":
        try:
            # only the card: asked to forget the RAM too, ComfyUI keeps the weights it has and reads them again next to the old ones,
            # and with a large model the machine runs out of memory (measured on an L4 with LTX 2.5: 20 GB stayed behind)
            body = json.dumps({"unload_models": True, "free_memory": False}).encode("utf-8")
            req = urllib.request.Request(
                f"{COMFY_URL}/free",
                data=body,
                headers={"Content-Type": "application/json"},
                method="POST",
            )
            with urllib.request.urlopen(req, timeout=10):
                pass
        except Exception:
            pass
    try:
        import gc
        gc.collect()
    except Exception:
        pass
    try:
        import torch
        if torch.cuda.is_available():
            torch.cuda.empty_cache()
            torch.cuda.ipc_collect()
    except Exception:
        pass


def _shrink_size_for_oom(size: tuple | None, args) -> tuple[int, int] | None:
    fam = CFG.get("model_family", "custom_media")
    is_vid = (
        fam == "custom_media" and (CFG.get("kind") == "video" or CFG.get("arch") in _VIDEO_ARCHS)
    )
    w = h = 0
    if size and len(size) == 2:
        w, h = int(size[0]), int(size[1])
    elif len(args) >= 3 and isinstance(args[2], str):
        rl = args[2]
        if is_vid and rl in VIDEO_RATIOS:
            w, h = VIDEO_RATIOS[rl]
        elif rl in RATIOS:
            w, h = RATIOS[rl]
    if w <= 0 or h <= 0:
        return None
    arch = str(CFG.get("arch") or "")
    step = video_step(arch, w * h) if is_vid else (_IMAGE_CARD.get(arch) or (0, 0, 32))[2]
    nw, nh = _fit(w, h, w * h * 0.64, step)
    return (nw, nh) if min(nw, nh) >= 256 and nw * nh < w * h else None


def _job_worker(job_id: int, args, kwargs) -> None:
    result = None
    results: list = []
    source = "ui"
    with _JOB_LOCK:
        if _JOB["id"] == job_id:
            source = str(_JOB.get("source") or "ui")
    prompt_preview = str(args[0] if args else "")[:200]
    _save_media_job({
        "job_id": job_id,
        "status": "running",
        "source": source,
        "prompt": prompt_preview,
        "ts": int(time.time()),
        "items": [],
    })

    def _run_once(run_args, run_kwargs) -> tuple[str | None, list, str]:
        res_local = None
        out_list: list = []
        err_text = ""
        kw = {**run_kwargs, "results_out": out_list}
        try:
            for out in _run_generation_core(*run_args, **kw):
                _publish(out[1])
                if isinstance(out[0], str) and os.path.exists(out[0]):
                    res_local = out[0]
                info = getattr(out[1], "info", None)
                if isinstance(info, dict) and info.get("state") == "error":
                    err_text = f"{info.get('title', '')} {info.get('detail', '')}".strip()
        except Exception as exc:  # never leave the card stuck on a percentage
            err_text = str(exc)
            _set_gen_state(False, 0, "Errore", None)
            _publish(_panel("error", f"Errore: {exc}"[:400]))
        return res_local, out_list, err_text

    err_msg = ""
    try:
        result, results, err_msg = _run_once(args, kwargs)
        if not result and not results and _is_oom_error(err_msg):
            new_size = _shrink_size_for_oom(kwargs.get("size"), args)
            _free_gpu_vram()
            retry_opts = dict(kwargs.get("opts") or {})
            retry_opts["vae_tiling"] = True
            retry_opts["batch"] = 1
            if "hires_scale" in retry_opts:
                retry_opts["hires_scale"] = 1.0
            retry_kwargs = {**kwargs, "opts": retry_opts}
            if new_size:
                retry_kwargs["size"] = new_size
                msg_sz = f" ({new_size[0]}×{new_size[1]})"
            else:
                msg_sz = ""
            _set_gen_state(True, 2, f"VRAM piena: riprovo automaticamente{msg_sz}...", None)
            _publish(_panel("busy", f"VRAM piena: libero memoria e riprovo automaticamente{msg_sz}…", 2, "load", "OOM recovery attivo", 0))
            time.sleep(1.5)
            result, results, err_msg = _run_once(args, retry_kwargs)
    finally:
        final_results = list(results) or ([result] if result else [])
        with _JOB_LOCK:
            if _JOB["id"] == job_id:
                _JOB.update(running=False, result=result, results=final_results)
        _save_media_job({
            "job_id": job_id,
            "status": "done" if final_results else "error",
            "source": source,
            "prompt": prompt_preview,
            "ts": int(time.time()),
            "items": [os.path.basename(p) for p in final_results if os.path.exists(p)],
            "meta": {os.path.basename(p): dict(_HIST_META[p]) for p in final_results if p in _HIST_META},
            "error": (err_msg[:300] if not final_results and err_msg else ""),
        })


def _start_job(args, kwargs, source: str = "ui") -> tuple[int, bool]:
    """Starts the background job unless one is running. Returns (job_id, started)."""
    with _JOB_LOCK:
        if _JOB["running"]:
            return _JOB["id"], False
        _JOB["id"] += 1
        job_id = _JOB["id"]
        _JOB.update(running=True, result=None, results=[], source=source)
        _publish(_panel("busy", "Invio richiesta a ComfyUI…", 1, "queue", elapsed=0))
        threading.Thread(target=_job_worker, args=(job_id, args, kwargs), daemon=True).start()
        return job_id, True


def run_generation(*args, **kwargs):
    """Starts (or re-attaches to) the background job and mirrors its progress to Gradio."""
    job_id, _ = _start_job(args, kwargs)  # a running job (e.g. started before a reconnect) is followed
    last_seq = -1
    while True:
        with _JOB_LOCK:
            running = _JOB["running"] and _JOB["id"] == job_id
            result = _JOB["result"]
        with _GEN_LOCK:
            seq, html_now = _LIVE["seq"], _LIVE["html"]
        if not running:
            break
        if seq != last_seq:
            last_seq = seq
            yield gr.update(), html_now, gr.update()
        time.sleep(0.4)
    with _GEN_LOCK:
        html_now = _LIVE["html"]
    yield (result if result else gr.update()), html_now, list(_HISTORY)


def _run_generation_core(
    prompt: str,
    neg: str,
    ratio_label: str,
    seed_in,
    cfg: float,
    ref_img: str | None = None,
    steps: int = 8,
    frames: int = 81,
    use_lora: bool = True,
    duration_s: float = 5.0,
    use_teacache: bool = True,
    lora_name: str = "",
    lora_strength: float = 0.9,
    size: tuple | None = None,
    opts: dict | None = None,
    results_out: list | None = None,
):
    """Generator for Gradio: yields (result, progress_html, gallery) about twice per second."""
    t0 = time.time()
    fam = CFG.get("model_family", "custom_media")
    is_custom_vid = fam == "custom_media" and (CFG.get("kind") == "video" or CFG.get("arch") in _VIDEO_ARCHS)
    is_wan = is_custom_vid and CFG.get("arch") in ("wan_t2v", "wan_i2v")
    opts = dict(opts or {})
    made = opts.pop("_made", None)  # a picture or a clip already made, to enlarge or make smoother: no prompt
    is_video = bool(made["video"]) if made else is_custom_vid
    scale, times = float(opts.get("enlarge") or 1), int(opts.get("smooth") or 1) if is_video else 1

    def fail(msg: str):
        _set_gen_state(False, 0, "Errore", None)
        return gr.update(), _panel("error", msg, elapsed=time.time() - t0), gr.update()

    if not made and (not prompt or not prompt.strip()):
        yield fail("Scrivi un prompt prima di generare.")
        return
    if not made and fam == "custom_media" and CFG.get("arch") in ("wan_i2v", "hunyuan_video15") and _custom_video_modes() == ["i2v"] and not ref_img:
        yield fail("Carica l'immagine di partenza (Start Frame) per questo modello video.")
        return
    try:
        if size:
            w, h = int(size[0]), int(size[1])
        elif is_custom_vid:
            w, h = VIDEO_RATIOS[ratio_label]
        else:
            w, h = RATIOS[ratio_label]
    except KeyError:
        yield fail(f"Formato non valido: {ratio_label}")
        return
    try:
        seed_val = int(seed_in) if seed_in not in (None, "") else -1
    except (TypeError, ValueError):
        seed_val = -1
    seed = random.randint(1, 2**50) if seed_val < 0 else seed_val

    prompt_used, neg_used = (prompt or "").strip(), (neg or "").strip()
    translated = False
    if not made and (_needs_translation(prompt_used) or _needs_translation(neg_used)):
        first = _TR["model"] is None and not _TR["failed"]
        yield gr.update(), _panel("busy", "Traduzione del prompt in inglese…", 2, "queue",
                                  "primo utilizzo: scarico il traduttore (~1 min)" if first else "", time.time() - t0), gr.update()
        new_p, new_n = _to_english(prompt_used), _to_english(neg_used)
        translated = (new_p != prompt_used) or (new_n != neg_used)
        prompt_used, neg_used = new_p, new_n

    if CFG.get("backend") == "diffusers":
        yield from _run_diffusers_generation(prompt_used, neg_used, w, h, seed, float(cfg), int(steps), int(frames), ref_img, is_video, opts, results_out, t0)
        return

    # small files needed only now, from their own site (the first time on this machine)
    twice = not made and is_custom_vid and two_passes(str(CFG.get("arch")), w * h, _distilled(steps, cfg))
    need = [x for x, on in (("ltx" + ltx_version(_model_words()), twice), ("enlarge_video" if is_video else "enlarge", scale > 1), ("smooth", times > 1)) if on]
    for what in [x for x in need if not os.path.isfile(_extra_path(x))]:
        _set_gen_state(True, 1, "Scarico un file che serve", None)
        yield gr.update(), _panel("busy", "Scarico un file che serve…", 1, "queue", f"{EXTRA_FILES[what][2]} MB, solo la prima volta su questa GPU", time.time() - t0), gr.update()
        try:
            _get_extra(what)
        except RuntimeError as exc:
            if what.startswith("ltx") and w * h <= 1280 * 736:
                twice = False  # this size is made in one pass too
                continue
            yield fail("Il file per i formati grandi di LTX 2.5 si scarica solo dopo aver accettato la licenza su Hugging Face (Lightricks/LTX-2.5): fallo, poi riprova. Intanto usa 720p o meno."
                       if what == "ltx2.5" else f"File necessario {exc}. Riprova tra poco.")
            return

    _set_gen_state(True, 1, "Invio a ComfyUI", None)
    yield gr.update(), _panel("busy", "Invio richiesta a ComfyUI…", 1, "queue", elapsed=0), gr.update()

    ws = None
    prompt_id = None
    start_lib = None
    work = None  # the part of a photo that is made again
    refs, mask, join = opts.pop("_photos", None) or [], opts.pop("_mask", None), opts.pop("_after", None)
    out_size = (w, h)
    inner = dict(opts)
    try:
        if ref_img:
            start_lib = _save_to_library(ref_img) or ref_img
            _LAST_START["path"] = start_lib
        if made:
            inner["_file"] = {"path": made["path"], "w": made["w"], "h": made["h"], "fps": made.get("fps", 24.0)} if is_video else _send_picture(made["path"], 4096)
        elif mask:
            arch = str(CFG.get("arch") or "sdxl")
            lim = image_limits(arch, _model_words(), _VRAM, (1024, 1024))
            work = repaint_files(ref_img, mask, lim["native_px"], lim["step"], OUT_DIR)
            w, h = work["size"]
            inner["_repaint"] = {"part": _send_file(work["part"]), "zone": _send_file(work["zone"])}
            if edits_with_words(arch, _model_words()):
                inner["_refs"] = [{"file": inner["_repaint"]["part"], "w": w, "h": h}]
        elif refs:
            inner["_refs"] = [_send_picture(p) for p in refs]
        if opts.get("_last"):
            inner["_end"] = _send_picture(inner.pop("_last"))["file"]
        if twice:
            inner["_upsampler"] = extra_name("ltx" + ltx_version(_model_words()))
        if join and CFG.get("arch") == "ltx2" and join["frames"] >= 9:  # goes on from the last nine frames: the movement continues too
            tail = os.path.join(OUT_DIR, f"tail_{uuid.uuid4().hex[:8]}.mp4")
            n = join["frames"]
            try:
                subprocess.run(["ffmpeg", "-y", "-v", "error", "-i", join["path"], "-vf", f"select=gte(n\\,{n - 9}),setpts=N/{join['fps']:.4f}/TB", "-an", "-c:v", "libx264", "-crf", "8", "-pix_fmt", "yuv420p", tail], check=True, timeout=300)
                inner["_tail"] = _send_file(tail)
                join["skip"] = 9
            finally:
                if os.path.exists(tail):
                    try:
                        os.remove(tail)
                    except OSError:
                        pass
        edit_name = _upload_image(ref_img) if ref_img and not (made or mask or refs) else None
        try:
            ws = _ComfyWS(urllib.parse.urlparse(COMFY_URL).hostname, urllib.parse.urlparse(COMFY_URL).port or 8188, CLIENT_ID)
        except Exception:
            ws = None
        wf = _apply_vae_tiling(_build_workflow(
            prompt_used, neg_used, w, h, seed, float(cfg), edit_name, int(steps), int(frames),
            bool(use_lora), float(duration_s), bool(use_teacache), lora_name, float(lora_strength), inner,
        ), inner)
        if not made and not work and (scale > 1 or times > 1):
            out_size = finish_graph(wf, (w, h), scale, times)
        wf = pruned(wf)
        if made:
            wf.update(_KEPT)
        else:
            _KEPT.clear()
            _KEPT.update(loaders(wf))
        prompt_id = _post_json("/prompt", {"prompt": wf, "client_id": CLIENT_ID})["prompt_id"]
    except gr.Error as exc:
        yield fail(str(exc))
        if ws is not None:
            ws.close()
        return
    except Exception as exc:
        yield fail(f"ComfyUI non raggiungibile: {exc}")
        if ws is not None:
            ws.close()
        return

    fp_sections = 1
    sampler_ids = sorted((k for k, n in wf.items() if n.get("class_type") in _SAMPLER_CLASSES), key=lambda k: (len(k), k))
    units = {k: _sampler_units(wf[k], fp_sections, wf) for k in sampler_ids}
    done_units: dict[str, int] = {k: 0 for k in sampler_ids}
    # a step of the second pass of LTX works on four times the pixels
    cost = {k: 4.0 if twice and k == sampler_ids[-1] and len(sampler_ids) > 1 else 1.0 for k in sampler_ids}
    seen_samplers: set = set()
    last_ids = [k for k, n in wf.items() if n.get("class_type") in _FINISH_CLASSES]
    last_done = [0, 0]  # of the final step: enlarging, more frames
    top = (4 if made else 72) if last_ids else 90

    phase, detail = "queue", "In attesa che ComfyUI inizi"
    phase_t0 = time.time()
    sample_t0: float | None = None
    last_step_t: float | None = None
    started = False
    finished = False
    out_path = None
    last_emit = 0.0
    shown_pct = 0.0
    last_hist = time.time()
    max_wait = 7200 if is_video else 2700  # a 1080p video on a small GPU is slow, not stuck

    def total_pct(now: float) -> float:
        if phase == "queue":
            return 1.0
        if phase == "load":  # unknown duration: ease towards 16% so the bar keeps moving
            return 2 + 13 * (1 - math.exp(-(now - phase_t0) / 25.0))
        if phase == "encode":
            return 15 + 3 * (1 - math.exp(-(now - phase_t0) / 5.0))
        if phase == "sample":
            tot = max(1, sum(units[k] * cost[k] for k in units))
            d = sum(done_units[k] * cost[k] for k in units)
            # Steps can take tens of seconds on video: advance inside the current step using the
            # average step time measured so far (or a slow ease before the first step completes).
            ref = last_step_t or sample_t0 or phase_t0
            if d > 0 and sample_t0 is not None and last_step_t is not None:
                avg = max(0.5, (last_step_t - sample_t0) / d)
                partial = min(0.9, (now - ref) / avg)
            else:
                partial = 0.9 * (1 - math.exp(-(now - ref) / 12.0))
            return 18 + (top - 18) * (min(tot, d + partial) / tot)
        if phase == "decode":
            return top + 6 * (1 - math.exp(-(now - phase_t0) / (20.0 if is_video else 2.0)))
        if phase == "finish":
            got = last_done[0] / last_done[1] if last_done[1] else 0.5 * (1 - math.exp(-(now - phase_t0) / 10.0))
            return top + 6 + (92 - top) * got
        if phase == "save":
            return 98.0
        return 0.0

    def eta(now: float):
        if phase == "finish" and last_done[0] > 2:
            return (now - phase_t0) / last_done[0] * (last_done[1] - last_done[0])
        if phase != "sample" or sample_t0 is None:
            return None
        d = sum(done_units[k] * cost[k] for k in units)
        tot = max(1, sum(units[k] * cost[k] for k in units))
        if d <= 0:
            return None
        rate = (now - sample_t0) / d
        rem = (tot - d) * rate
        return rem + (0.15 * tot * rate if is_video else 1.5)

    def set_phase(p: str, det: str):
        nonlocal phase, detail, phase_t0
        if p != phase:
            phase, phase_t0 = p, time.time()
        detail = det

    titles = {
        "queue": "In coda",
        "load": "Caricamento modelli in VRAM",
        "encode": "Codifica prompt e immagine",
        "sample": "Generazione in corso",
        "decode": "Decodifica " + ("video" if is_video else "immagine"),
        "finish": " e ".join([x for x, on in (("Ingrandimento", scale > 1), ("Fluidità", times > 1)) if on]) or "Scrittura del video",
        "save": "Salvataggio risultato",
    }

    try:
        while time.time() - t0 < max_wait:
            if ws is not None:
                drain_t0 = time.monotonic()
                while time.monotonic() - drain_t0 < 0.35:
                    try:
                        msg = ws.recv_json()
                    except Exception:
                        ws.close()
                        ws = None
                        break
                    if msg is None:
                        break
                    mtype = msg.get("type")
                    data = msg.get("data") or {}
                    if mtype == "status" and not started:
                        q = ((data.get("status") or {}).get("exec_info") or {}).get("queue_remaining")
                        if isinstance(q, int) and q > 1:
                            set_phase("queue", f"{q - 1} generazioni davanti a te")
                        continue
                    if data.get("prompt_id") and data.get("prompt_id") != prompt_id:
                        continue
                    if mtype == "execution_start":
                        started = True
                        set_phase("load", "Preparazione")
                    elif mtype == "execution_error":
                        node_t = data.get("node_type") or data.get("node_id") or "nodo"
                        exc_m = data.get("exception_message") or "Errore durante l'esecuzione del grafo."
                        raise gr.Error(f"Errore ComfyUI ({node_t}): {exc_m}")
                    elif mtype == "execution_interrupted":
                        _set_gen_state(False, 0, "Interrotto", None)
                        yield gr.update(), _panel("stopped", "Generazione interrotta", elapsed=time.time() - t0), gr.update()
                        return
                    elif mtype == "executing":
                        node = data.get("node")
                        if node is None:
                            finished = True
                            continue
                        started = True
                        ct = (wf.get(str(node)) or {}).get("class_type", "")
                        if ct in _SAMPLER_CLASSES:
                            seen_samplers.add(str(node))
                            if sample_t0 is None:
                                sample_t0 = time.time()
                            idx = sampler_ids.index(str(node)) if str(node) in sampler_ids else 0
                            label = ""
                            if is_wan and len(sampler_ids) == 2:
                                label = "fase High-Noise" if idx == 0 else "fase Low-Noise"
                            set_phase("sample", label or "Campionamento")
                        elif ct in _FINISH_CLASSES:
                            for k in sampler_ids:
                                done_units[k] = units[k]
                            set_phase("finish", f"{out_size[0]}×{out_size[1]}" if scale > 1 else "")
                        elif ct in _DECODE_CLASSES and len(seen_samplers) < len(sampler_ids):
                            # intermediate decode of a two-pass (HD refine) graph: still sampling
                            for k in seen_samplers:
                                done_units[k] = units[k]
                            detail = "Rifinitura HD"
                        elif ct in _DECODE_CLASSES:
                            for k in sampler_ids:
                                done_units[k] = units[k]
                            set_phase("decode", "VAE " + ("video (può richiedere un po')" if is_video else "immagine"))
                        elif ct in _SAVE_CLASSES:
                            set_phase("save", "Codifica MP4" if ct == "CreateVideo" else "Scrittura file")
                        elif ct in _ENCODE_CLASSES and seen_samplers:
                            detail = "Rifinitura HD"  # re-encode between the two passes: still sampling
                        elif ct in _ENCODE_CLASSES:
                            set_phase("encode", "Testo" + (" + immagine" if edit_name else ""))
                        elif ct in _LOAD_CLASSES and phase in ("queue", "load"):
                            set_phase("load", "Prima generazione: i pesi vengono caricati in VRAM")
                    elif mtype in ("progress", "progress_state"):
                        node, val, mx = None, 0, 0
                        if mtype == "progress":
                            node, val, mx = str(data.get("node") or ""), int(data.get("value", 0)), int(data.get("max", 0))
                        else:
                            for nid, ninfo in (data.get("nodes") or {}).items():
                                if isinstance(ninfo, dict) and ninfo.get("state") == "running" and float(ninfo.get("max", 0)) > 0:
                                    node, val, mx = str(nid), int(ninfo.get("value", 0)), int(ninfo.get("max", 0))
                                    break
                        if node in last_ids and mx > 1:
                            last_done[:] = [val, mx]
                            continue
                        if not node or node not in units or mx <= 0:
                            continue
                        if mx <= 1 and val <= 0:
                            continue  # "0 of 1" placeholder sent when a node starts, not the real step count
                        if sample_t0 is None:
                            sample_t0 = time.time()
                        if phase != "sample":
                            set_phase("sample", "Campionamento")
                        last_step_t = time.time()
                        units[node] = mx
                        done_units[node] = val
                        idx = sampler_ids.index(node)
                        pre = ("High-Noise " if idx == 0 else "Low-Noise ") if (is_wan and len(sampler_ids) == 2) else ("prima passata, " if idx == 0 else "dettagli, ") if twice else ""
                        detail = f"{pre}step {val}/{mx}"

            now = time.time()
            if now - last_emit >= 0.45:
                # never move backwards and rise smoothly: phase changes (two-pass graphs, re-encodes)
                # must not make the bar jump around
                pct = total_pct(now)
                pct = max(shown_pct, min(pct, shown_pct + 6.0)) if shown_pct > 0 else pct
                shown_pct = pct
                e = eta(now)
                busy = phase in ("queue", "load", "decode", "save") or (phase == "sample" and sum(done_units.values()) == 0)
                _set_gen_state(True, int(pct), f"{titles[phase]} · {detail}" if detail else titles[phase], int(e) if e else None)
                yield gr.update(), _panel("busy" if busy else "run", titles[phase], pct, phase, detail, now - t0, e), gr.update()
                last_emit = now

            if finished or now - last_hist >= 1.5:
                last_hist = now
                hist = _get_json(f"/history/{prompt_id}")
                if prompt_id in hist:
                    entry = hist[prompt_id]
                    status = entry.get("status", {})
                    if status.get("status_str") == "error":
                        msgs = status.get("messages") or []
                        if any(m and m[0] == "execution_interrupted" for m in msgs):
                            _set_gen_state(False, 0, "Interrotto", None)
                            yield gr.update(), _panel("stopped", "Generazione interrotta", elapsed=now - t0), gr.update()
                            return
                        raise gr.Error(f"Errore ComfyUI: {msgs}")
                    outputs = entry.get("outputs", {})
                    save_ids = [k for k, n in wf.items() if n.get("class_type") in ("SaveImage", "SaveVideo", "DaemonFinish")]
                    ordered = [outputs[k] for k in save_ids if k in outputs] + [v for k, v in outputs.items() if k not in save_ids]
                    all_paths: list[str] = []
                    for node_out in ordered:
                        items = (node_out.get("images") or []) + (node_out.get("videos") or []) + (node_out.get("gifs") or [])
                        if not items:
                            continue
                        for bi, im in enumerate(items if not is_video else items[:1]):
                            q = urllib.parse.urlencode({
                                "filename": im["filename"],
                                "subfolder": im.get("subfolder", ""),
                                "type": im.get("type", "output"),
                            })
                            final = os.path.join(OUT_DIR, f"{int(time.time())}_{bi}_{os.path.basename(im['filename'])}")
                            part = final + ".part"
                            try:
                                with urllib.request.urlopen(f"{COMFY_URL}/view?{q}", timeout=120) as resp, open(part, "wb") as out_f:
                                    while True:
                                        chunk = resp.read(256 * 1024)
                                        if not chunk:
                                            break
                                        out_f.write(chunk)
                                os.replace(part, final)
                            except Exception:
                                if os.path.exists(part):
                                    try:
                                        os.remove(part)
                                    except OSError:
                                        pass
                                raise
                            if work:
                                put_back(final, work)
                            if join:
                                final = _join_after(join, final)
                            pth = _remember_output(final)
                            _HIST_META[pth] = {
                                "prompt": prompt, "neg": neg or "", "seed": seed,
                                "img": start_lib, **_real_size(pth, (w, h)),
                                "ts": int(time.time()),
                                "cfg": float(cfg), "steps": int(steps), "family": (_FAM_ID if fam == "checkpoint" else fam),
                                "opts": {**{k: v for k, v in opts.items() if not k.startswith("_")}, "base": [w, h]},
                                "took": round(time.time() - t0),
                                "batch_seed": seed, "batch_index": bi,
                            }
                            if made:  # the same picture as before, only bigger: its story stays
                                _HIST_META[pth].update(made.get("meta") or {})
                            all_paths.append(pth)
                        break
                    if all_paths:
                        # the gallery shows newest first: keep the first image of the batch as the main result
                        out_path = all_paths[0]
                        if results_out is not None:
                            results_out[:] = all_paths
                        break
            if ws is None:
                time.sleep(0.4)
    except gr.Error as exc:
        _set_gen_state(False, 0, "Errore", None)
        yield gr.update(), _panel("error", str(exc)[:400], elapsed=time.time() - t0), gr.update()
        return
    except Exception as exc:
        _set_gen_state(False, 0, "Errore", None)
        yield gr.update(), _panel("error", f"Errore: {exc}"[:400], elapsed=time.time() - t0), gr.update()
        return
    finally:
        if ws is not None:
            ws.close()

    if not out_path:
        _set_gen_state(False, 0, "Timeout", None)
        yield gr.update(), _panel("error", "Timeout: la generazione non è terminata in tempo.", elapsed=time.time() - t0), gr.update()
        return
    dt = time.time() - t0
    _set_gen_state(False, 100, f"Completato in {dt:.1f}s", None)
    meta = _HIST_META.get(out_path) or {}
    if is_video:
        extra = f"{meta.get('width', w)}×{meta.get('height', h)} · {meta.get('length', 0):.1f} s · {meta.get('fps', 0):g} fps".replace(".", ",")
    else:
        extra = f"{meta.get('width', w)}×{meta.get('height', h)}"
        if results_out and len(results_out) > 1:
            extra += f" · {len(results_out)} immagini"
    if lora_name and lora_name != "Nessun LoRA":
        extra += f" · LoRA {lora_name}"
    if translated:
        shown = prompt_used if len(prompt_used) <= 160 else prompt_used[:157] + "…"
        extra += f" · prompt inviato: «{shown}»"
    yield out_path, _panel("done", f"Completato in {_fmt_dur(dt)}", 100, None, extra if made else f"Seed {seed} · {extra}", dt), list(_HISTORY)


def run_chroma(p, n, r, s, c, st):
    yield from run_generation(p, n, r, s, c, None, int(st), 81, True)


def run_custom_video(img, p, n, r, dur, st, c, lora_name, lora_str, s):
    d = dict(CFG.get("defaults") or {})
    u = dict(CFG.get("user_defaults") or {})
    fps = int(u.get("defaultFps") or d.get("fps") or (24 if _ARCH in _FPS24_ARCHS else 16))
    frames = max(17, int(round(float(dur))) * fps + 1)
    yield from run_generation(p, n, r, s, float(c), img or None, int(st), frames, True, float(dur), True, lora_name, float(lora_str))


def run_custom_video_t2v(p, n, r, dur, st, c, lora_name, lora_str, s):
    yield from run_custom_video(None, p, n, r, dur, st, c, lora_name, lora_str, s)


# ----------------------------------------------------------------------------------------------
# UI
# ----------------------------------------------------------------------------------------------
_FAM = CFG.get("model_family", "custom_media")
_ARCH = CFG.get("arch") or "sdxl"
_IS_CUSTOM_MEDIA = _FAM == "custom_media"
_IS_CUSTOM_VIDEO = _IS_CUSTOM_MEDIA and (CFG.get("kind") == "video" or _ARCH in _VIDEO_ARCHS)
_FAM_ID = (CFG.get("custom_id") or f"custom_{_ARCH}") if _IS_CUSTOM_MEDIA else (f"checkpoint_{_ARCH}" if _FAM == "checkpoint" else _FAM)
_VRAM = int(CFG.get("vram_total_mb", 0))
_IS_T4 = _VRAM < 20000
_IS_VIDEO = _IS_CUSTOM_VIDEO

_NAME, _KIND = "Modello", "Immagini"
if _FAM == "checkpoint":
    _NAME, _KIND = (CFG.get("display_name") or "Checkpoint personalizzato"), "Testo → Immagine · modello aggiunto dall'utente"
elif _IS_CUSTOM_MEDIA:
    _eng = "Diffusers" if CFG.get("backend") == "diffusers" else "ComfyUI"
    _NAME = CFG.get("display_name") or "Modello personalizzato"
    _KIND = f"{'Video' if _IS_CUSTOM_VIDEO else 'Immagini'} · {_ARCH.upper()} ({_eng})"
_TITLE = f"{_NAME} · Colab"

_CSS = """
:root, .dark { --cx-bg:#0b1120; --cx-card:#111a2e; --cx-card2:#0f172a; --cx-line:#1e2b45; --cx-text:#e2e8f0;
  --cx-mute:#8a9bb8; --cx-acc:#22d3ee; --cx-acc2:#818cf8; --cx-ok:#22c55e; --cx-err:#f87171; }
body, .gradio-container { background: var(--cx-bg) !important; color: var(--cx-text) !important; }
.gradio-container { max-width: 1280px !important; margin: 0 auto !important; padding: 12px 14px 28px !important; }
footer { display: none !important; }
.cx-hdr { display:flex; flex-wrap:wrap; align-items:center; justify-content:space-between; gap:10px;
  padding:14px 18px; border-radius:16px; border:1px solid var(--cx-line);
  background: radial-gradient(1200px 120px at 0% 0%, rgba(34,211,238,.16), transparent 60%),
              radial-gradient(900px 120px at 100% 0%, rgba(129,140,248,.16), transparent 60%), var(--cx-card2); }
.cx-hdr h1 { margin:2px 0 0; font-size:22px; font-weight:700; letter-spacing:-.01em; color:var(--cx-text); }
.cx-kicker { font-size:12px; text-transform:uppercase; letter-spacing:.12em; color:var(--cx-acc); font-weight:600; }
.cx-chips { display:flex; flex-wrap:wrap; gap:6px; }
.cx-chip { font-size:12px; padding:5px 10px; border-radius:999px; background:rgba(148,163,184,.08);
  border:1px solid var(--cx-line); color:var(--cx-mute); white-space:nowrap; }
.cx-card { background: var(--cx-card) !important; border:1px solid var(--cx-line) !important; border-radius:16px !important;
  padding:14px !important; }
.cx-hint { font-size:12.5px; color:var(--cx-mute); line-height:1.45; }
.cx-hint b { color: var(--cx-text); }
.cx-gen button, button.cx-gen { min-height:48px !important; font-size:16px !important; font-weight:700 !important;
  background: linear-gradient(90deg, #06b6d4, #6366f1) !important; border:none !important; color:#fff !important; }
button.cx-stop { min-height:48px !important; background: transparent !important; border:1px solid #7f1d1d !important;
  color:#fca5a5 !important; }
.cx-result { border-radius:14px !important; overflow:hidden; }
/* progress card */
.pp { border:1px solid var(--cx-line); background:var(--cx-card2); border-radius:14px; padding:12px 14px; }
.pp-top { display:flex; justify-content:space-between; align-items:center; gap:8px; font-size:14px; font-weight:600; color:var(--cx-text); }
.pp-ico { display:inline-block; width:18px; color:var(--cx-acc); }
.pp-pct { font-family: ui-monospace, monospace; color:var(--cx-acc); font-size:15px; }
.pp-bar { height:10px; border-radius:999px; background:#1b2740; overflow:hidden; margin:10px 0 9px; position:relative; }
.pp-fill { height:100%; border-radius:999px; background:linear-gradient(90deg,#06b6d4,#818cf8); transition: width .45s ease; position:relative; }
.pp-busy .pp-fill::after { content:""; position:absolute; inset:0;
  background: repeating-linear-gradient(-45deg, rgba(255,255,255,.22) 0 8px, transparent 8px 16px);
  background-size: 22px 22px; animation: ppmove .8s linear infinite; }
.pp-run .pp-fill::after { content:""; position:absolute; top:0; bottom:0; width:60px; right:0;
  background: linear-gradient(90deg, transparent, rgba(255,255,255,.45)); animation: ppglow 1.4s ease-in-out infinite; }
@keyframes ppmove { from { background-position: 0 0; } to { background-position: 22px 0; } }
@keyframes ppglow { 0%,100% { opacity:.15 } 50% { opacity:.8 } }
.pp-done .pp-fill { background: linear-gradient(90deg,#16a34a,#22c55e); }
.pp-done .pp-ico, .pp-done .pp-pct { color: var(--cx-ok); }
.pp-error { border-color:#7f1d1d; background: rgba(127,29,29,.18); }
.pp-error .pp-ico, .pp-stopped .pp-ico { color: var(--cx-err); }
.pp-error .pp-bar, .pp-stopped .pp-bar, .pp-idle .pp-bar { display:none; }
.pp-phases { display:flex; flex-wrap:wrap; gap:5px; }
.pp-ph { font-size:11px; padding:3px 8px; border-radius:999px; border:1px solid var(--cx-line); color:#5b6b88; }
.pp-ph.done { color:#86efac; border-color:#14532d; background:rgba(34,197,94,.08); }
.pp-ph.cur { color:#0b1120; background:var(--cx-acc); border-color:var(--cx-acc); font-weight:700; }
.pp-idle .pp-phases, .pp-error .pp-phases, .pp-stopped .pp-phases { display:none; }
.pp-result { margin-top:10px; display:flex; flex-direction:column; gap:6px; }
.pp-result img, .pp-result video { width:100%; max-height:420px; object-fit:contain; border-radius:10px; background:#000; }
.pp-result a { color: var(--cx-acc); font-size:13px; text-decoration:none; }
.pp-meta { display:flex; flex-wrap:wrap; gap:6px 14px; margin-top:8px; font-size:12.5px; color:var(--cx-mute); }
.pp-detail { color: var(--cx-text); }
@media (max-width: 720px) {
  .gradio-container { padding: 8px 8px 20px !important; }
  .cx-hdr h1 { font-size:18px; }
}
"""

_THEME = gr.themes.Base(
    primary_hue=gr.themes.colors.cyan,
    secondary_hue=gr.themes.colors.indigo,
    neutral_hue=gr.themes.colors.slate,
    radius_size=gr.themes.sizes.radius_lg,
    font=[gr.themes.GoogleFont("Inter"), "system-ui", "sans-serif"],
).set(
    body_background_fill="#0b1120", body_background_fill_dark="#0b1120",
    body_text_color="#e2e8f0", body_text_color_dark="#e2e8f0",
    body_text_color_subdued="#8a9bb8", body_text_color_subdued_dark="#8a9bb8",
    background_fill_primary="#111a2e", background_fill_primary_dark="#111a2e",
    background_fill_secondary="#0f172a", background_fill_secondary_dark="#0f172a",
    block_background_fill="#111a2e", block_background_fill_dark="#111a2e",
    block_border_color="#1e2b45", block_border_color_dark="#1e2b45",
    block_label_text_color="#8a9bb8", block_label_text_color_dark="#8a9bb8",
    block_title_text_color="#cbd5e1", block_title_text_color_dark="#cbd5e1",
    border_color_primary="#1e2b45", border_color_primary_dark="#1e2b45",
    input_background_fill="#0b1324", input_background_fill_dark="#0b1324",
    input_border_color="#24324f", input_border_color_dark="#24324f",
    button_secondary_background_fill="#16223a", button_secondary_background_fill_dark="#16223a",
    button_secondary_text_color="#e2e8f0", button_secondary_text_color_dark="#e2e8f0",
)


_LIVE_JS = r"""
<script>
(function () {
  // Mirrors the server-side progress card every 700 ms (plain GET requests are never buffered by the
  // tunnel, unlike the streaming queue). Gradio's own copy of the card is hidden once this works.
  var seq = -1;
  function host() {
    var g = document.getElementById("cx-panel");
    if (!g) return null;
    var live = document.getElementById("cx-live");
    if (!live) {
      live = document.createElement("div");
      live.id = "cx-live";
      g.parentNode.insertBefore(live, g);
    }
    return { g: g, live: live };
  }
  // A file dropped outside the upload box must not make the webview open (and get stuck on) the file itself.
  // Gradio's own drop zones keep working: this only cancels the browser's default navigation.
  window.addEventListener("dragover", function (e) { e.preventDefault(); });
  window.addEventListener("drop", function (e) { e.preventDefault(); });
  var timer = null;
  var shownResult = "";
  function base() { return window.location.pathname.replace(/\/[^\/]*$/, "/"); }
  function showMissedResult(h, j) {
    // After a disconnect (screen off) Gradio never delivers the result: show it from the server state.
    if (!j.result || j.result === shownResult) return;
    shownResult = j.result;
    var name = j.result.split("/").pop();
    var res = document.querySelector(".cx-result");
    if (res && res.innerHTML.indexOf(name) >= 0) return; // Gradio already shows it
    var url = base() + "gradio_api/file=" + encodeURI(j.result);
    var media = j.is_video
      ? '<video src="' + url + '" controls autoplay loop playsinline></video>'
      : '<img src="' + url + '" alt="risultato">';
    h.live.insertAdjacentHTML("beforeend",
      '<div class="pp-result">' + media + '<a href="' + url + '" target="_blank" download>⬇ Scarica ' +
      name.replace(/[<>&"]/g, "") + "</a></div>");
  }
  function schedule(ms) {
    if (timer) clearTimeout(timer);
    timer = setTimeout(tick, ms);
  }
  function tick() {
    timer = null;
    fetch(base() + "ui-progress", { cache: "no-store" })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (j) {
        var h = host();
        if (j && h) {
          if (j.seq !== seq) {
            seq = j.seq;
            h.live.innerHTML = j.html;
            h.g.style.display = "none";
            shownResult = "";
          }
          if (!j.active) showMissedResult(h, j);
        }
      })
      .catch(function () {})
      .then(function () { schedule(document.hidden ? 3000 : 700); });
  }
  // Coming back from screen-off / network loss: resync immediately instead of waiting
  document.addEventListener("visibilitychange", function () { if (!document.hidden) schedule(50); });
  window.addEventListener("online", function () { schedule(50); });
  window.addEventListener("focus", function () { schedule(50); });
  schedule(800);
})();
</script>
"""


def _header():
    unet = str(CFG.get("unet_name", ""))
    unet = unet if len(unet) <= 42 else unet[:39] + "…"
    gr.HTML(
        f'<div class="cx-hdr"><div><div class="cx-kicker">{html.escape(_KIND)}</div><h1>{html.escape(_NAME)}</h1></div>'
        f'<div class="cx-chips"><span class="cx-chip">GPU {html.escape(str(CFG.get("gpu", "")))}</span>'
        f'<span class="cx-chip">{_VRAM / 1024:.0f} GB VRAM</span>'
        f'<span class="cx-chip" title="{html.escape(str(CFG.get("unet_name", "")))}">{html.escape(unet)}</span></div></div>'
    )


def _result_column(video: bool):
    """Right column: live progress, result, session history. Returns (panel, out, gallery)."""
    with gr.Column(scale=6, min_width=320):
        panel = gr.HTML(_idle_panel(), elem_id="cx-panel")
        if video:
            out = gr.Video(label="Video generato", height=440, elem_classes="cx-result", autoplay=True, loop=True)
        else:
            out = gr.Image(label="Risultato", type="filepath", format="png", height=440, elem_classes="cx-result")
        gallery = gr.Gallery(label="Cronologia di questa sessione", value=list(_HISTORY), columns=4, height=220,
                             object_fit="cover", allow_preview=False)
    return panel, out, gallery


def _seed_box():
    return gr.Number(value=-1, precision=0, label="Seed (-1 = casuale)", minimum=-1)


def _buttons(label: str):
    with gr.Row():
        go = gr.Button(label, variant="primary", scale=4, elem_classes="cx-gen")
        stop = gr.Button("⏹ Stop", scale=1, elem_classes="cx-stop")
    return go, stop


def _lora_box(default_strength: float, open_: bool):
    with gr.Accordion("LoRA (opzionale · CivitAI / HuggingFace)", open=open_):
        with gr.Row():
            lora = gr.Dropdown(choices=_list_loras(), value="Nessun LoRA", label="LoRA attivo", scale=3)
            lora_str = gr.Slider(minimum=0.0, maximum=2.0, step=0.05, value=default_strength, label="Forza", scale=2)
        with gr.Row():
            lora_url = gr.Textbox(label="URL o ID CivitAI · oppure repo::file.safetensors", scale=3)
            lora_tok = gr.Textbox(label="Token CivitAI (opz.)", type="password", scale=2)
        with gr.Row():
            lora_dl = gr.Button("⬇ Scarica LoRA", scale=1)
            lora_file = gr.File(label="…o carica .safetensors", file_types=[".safetensors", ".pt"], type="filepath", scale=2)
        lora_info = gr.Markdown("", elem_classes="cx-hint")
    lora_dl.click(install_lora_from_url, inputs=[lora_url, lora_tok], outputs=[lora, lora_info])
    lora_file.change(install_lora_from_file, inputs=[lora_file], outputs=[lora, lora_info])
    return lora, lora_str


_PICKERS: list = []  # (gallery, image component) pairs refreshed on page load


def _image_picker(target_img):
    """Gallery of saved images: a tap puts the picture into the start-image field."""
    with gr.Accordion("📚 Immagini salvate (tocca per usarle · restano finché la GPU è accesa)", open=False):
        g = gr.Gallery(value=_list_library(), columns=4, height=200, object_fit="cover",
                       allow_preview=False, show_label=False)

    def _pick(evt: gr.SelectData):
        lib = _list_library()
        return lib[evt.index] if 0 <= evt.index < len(lib) else gr.update()

    g.select(_pick, inputs=None, outputs=target_img, show_progress="hidden")
    _PICKERS.append((g, target_img))
    return g


_HIST_WIRED: set = set()


def _wire(go, stop, fn, inputs, panel, out, gallery):
    evt = go.click(fn, inputs=inputs, outputs=[out, panel, gallery], show_progress="hidden", concurrency_limit=1)
    stop.click(interrupt_generation, inputs=None, outputs=panel, cancels=[evt], show_progress="hidden")

    # A tap on the history shows the item in the main player (the gallery's own full-screen preview opened a
    # second <video> decoder, which froze the WebKit webview of the desktop app) and reloads the prompt,
    # negative prompt, seed and start image it was made with, so it can be edited and regenerated.
    texts = [c for c in inputs if isinstance(c, gr.Textbox)]
    p_box = texts[0] if texts else None
    n_box = texts[1] if len(texts) > 1 else None
    seed_box = next((c for c in inputs if isinstance(c, gr.Number)), None)
    img_box = next((c for c in inputs if isinstance(c, gr.Image)), None)
    targets = [out] + [c for c in (p_box, n_box, seed_box, img_box) if c is not None]

    def _show_from_history(evt: gr.SelectData):
        keep = gr.update()
        if not (0 <= evt.index < len(_HISTORY)):
            return [keep] * len(targets)
        path = _HISTORY[evt.index]
        meta = _HIST_META.get(path)
        res = [path]
        for comp in targets[1:]:
            if meta is None:
                res.append(keep)
            elif comp is p_box:
                res.append(meta["prompt"])
            elif comp is n_box:
                res.append(meta["neg"])
            elif comp is seed_box:
                res.append(meta["seed"])
            else:
                img = meta.get("img")
                res.append(img if img and os.path.isfile(img) else keep)
        return res

    if id(gallery) not in _HIST_WIRED:
        _HIST_WIRED.add(id(gallery))
        gallery.select(_show_from_history, inputs=None, outputs=targets, show_progress="hidden")
    return evt


with gr.Blocks(title=_TITLE) as demo:
    _header()
    with gr.Row(equal_height=False):
        if _IS_CUSTOM_VIDEO:
            cv_d = dict(CFG.get("defaults") or {})
            cv_u = dict(CFG.get("user_defaults") or {})
            _cv_modes = _custom_video_modes()
            cv_need_img = _cv_modes == ["i2v"]
            cv_opt_img = len(_cv_modes) > 1
            cv_fps = int(cv_u.get("defaultFps") or cv_d.get("fps") or (24 if _ARCH in _FPS24_ARCHS else 16))
            cv_steps_def = int(cv_u.get("defaultSteps") or cv_d.get("steps") or 20)
            cv_cfg_def = float(cv_u.get("defaultCfg") or cv_d.get("cfg") or 4.0)
            with gr.Column(scale=5, min_width=320, elem_classes="cx-card"):
                cv_img = gr.Image(label="Immagine di partenza" + (" (facoltativa)" if cv_opt_img else ""),
                                  type="filepath", height=240) if (cv_need_img or cv_opt_img) else None
                if cv_img is not None:
                    _image_picker(cv_img)
                cv_p = gr.Textbox(label="Prompt", lines=4, placeholder="Descrivi la scena e il movimento del video…")
                with gr.Row():
                    cv_r = gr.Dropdown(list(VIDEO_RATIOS.keys()),
                                       value="Compatto T4 (640x384)" if _IS_T4 else "480p Orizzontale (832x480)", label="Risoluzione")
                    cv_dur = gr.Slider(1, 6 if _IS_T4 else 10, step=1, value=int(cv_d.get("seconds") or (3 if _IS_T4 else 4)),
                                       label=f"Durata (s · {cv_fps} fps)")
                with gr.Accordion("Impostazioni avanzate", open=False):
                    cv_n = gr.Textbox(label="Prompt negativo", lines=2,
                                      value=cv_d.get("negativeDefault") or "static, blurry, low quality, artifacts, deformed")
                    with gr.Row():
                        cv_st = gr.Slider(4, 50, step=1, value=cv_steps_def, label="Step")
                        cv_c = gr.Slider(1.0, 12.0, step=0.5, value=cv_cfg_def, label="CFG")
                    cv_s = _seed_box()
                cv_lora, cv_lora_str = _lora_box(0.8, False)
                go, stop = _buttons("🎬 Genera video")
            panel, out, gallery = _result_column(True)
            if cv_img is not None:
                _wire(go, stop, run_custom_video, [cv_img, cv_p, cv_n, cv_r, cv_dur, cv_st, cv_c, cv_lora, cv_lora_str, cv_s], panel, out, gallery)
            else:
                _wire(go, stop, run_custom_video_t2v, [cv_p, cv_n, cv_r, cv_dur, cv_st, cv_c, cv_lora, cv_lora_str, cv_s], panel, out, gallery)
        else:
            with gr.Column(scale=5, min_width=320, elem_classes="cx-card"):
                p_ch = gr.Textbox(label="Prompt", lines=5, placeholder="Descrivi l'immagine in dettaglio (Chroma ama i prompt ricchi)…")
                r_ch = gr.Dropdown(list(RATIOS.keys()), value="Veloce su T4 (768x768)" if _IS_T4 else "1:1 Quadrato (1024x1024)",
                                   label="Formato")
                with gr.Accordion("Impostazioni avanzate", open=False):
                    n_ch = gr.Textbox(label="Prompt negativo", lines=2, value="low quality, blurry, worst quality, artifacts, deformed")
                    with gr.Row():
                        st_ch = gr.Slider(12, 35, step=1, value=15 if _IS_T4 else 20, label="Step")
                        c_ch = gr.Slider(1.0, 8.0, step=0.5, value=3.5, label="CFG")
                    s_ch = _seed_box()
                go, stop = _buttons("✨ Genera immagine")
            panel, out, gallery = _result_column(False)
            _wire(go, stop, run_chroma, [p_ch, n_ch, r_ch, s_ch, c_ch, st_ch], panel, out, gallery)
    # Restore session history + an honest idle/ongoing state after a page reload (e.g. the app's tab)
    def _on_load():
        with _GEN_LOCK:
            st = dict(_GEN_STATE)
        with _GEN_LOCK:
            live = _LIVE["html"]
        with _JOB_LOCK:
            running = _JOB["running"]
        p = live if ((st.get("active") or running) and live) else _idle_panel()
        return p, list(_HISTORY)

    demo.load(_on_load, inputs=[], outputs=[panel, gallery], show_progress="hidden")

    def _on_load_pickers():
        lib = _list_library()
        last = _LAST_START["path"] if _LAST_START["path"] and os.path.isfile(_LAST_START["path"]) else None
        outs = []
        for _ in _PICKERS:
            outs += [lib, last if last else gr.update()]
        return outs

    if _PICKERS:
        demo.load(_on_load_pickers, inputs=[],
                  outputs=[c for pair in _PICKERS for c in pair], show_progress="hidden")

_app, _, _ = demo.queue(max_size=8, default_concurrency_limit=1).launch(
    server_name="127.0.0.1",
    server_port=int(os.environ.get("UI_PORT", "7860")),
    show_error=True,
    prevent_thread_lock=True,
    allowed_paths=[OUT_DIR, LIB_DIR, "/tmp"],
    theme=_THEME,
    css=_CSS,
    head=_LIVE_JS,
)


@_app.get("/colab-stats")
def _colab_stats(x_api_key: str = Header(default="")):
    if x_api_key != CFG.get("api_key", ""):
        raise HTTPException(status_code=401, detail="Unauthorized")
    return _collect_hw_metrics()


# Move /colab-stats before Gradio catch-all routes
_app.router.routes.insert(0, _app.router.routes.pop())


@_app.get("/ui-progress")
def _ui_progress():
    with _JOB_LOCK:
        running, result = _JOB["running"], _JOB["result"]
    with _GEN_LOCK:
        return {
            "seq": _LIVE["seq"],
            "html": _LIVE["html"] or _idle_panel(),
            "active": _LIVE["active"] or running,
            "result": None if running else result,
            "is_video": bool(result) and str(result).lower().endswith((".mp4", ".webm", ".mov")),
        }


_app.router.routes.insert(0, _app.router.routes.pop())


# ----------------------------------------------------------------------------------------------
# JSON API for the app's native image screen (no web page). Same X-Api-Key as /colab-stats.
# The Cloudflare tunnel buffers streaming responses, so progress is polled (GET /api/v1/progress).
# ----------------------------------------------------------------------------------------------
from fastapi import Body, Query  # noqa: E402
from fastapi.responses import Response  # noqa: E402
try:
    from fastapi.responses import FileResponse  # noqa: E402
except ImportError:
    FileResponse = None  # type: ignore[assignment]

_API_N0 = len(_app.router.routes)
_SAMPLERS_FALLBACK = ["euler", "euler_ancestral", "heun", "dpmpp_2m", "dpmpp_2m_sde", "dpmpp_3m_sde", "res_multistep", "uni_pc", "deis", "ddim"]
_SCHEDULERS_FALLBACK = ["beta", "simple", "normal", "sgm_uniform", "karras", "exponential", "ddim_uniform"]
_COMFY_CHOICES_CACHE: dict[tuple[str, str], list[str]] = {}


def _api_auth(key: str) -> None:
    if key != CFG.get("api_key", ""):
        raise HTTPException(status_code=401, detail="Unauthorized")


def _comfy_choices(node: str, field: str, fallback: list[str]) -> list[str]:
    if CFG.get("backend") == "diffusers":
        return list(fallback)
    key = (node, field)
    cached = _COMFY_CHOICES_CACHE.get(key)
    if cached is not None:
        return list(cached)
    try:
        info = _get_json(f"/object_info/{node}")[node]["input"]["required"][field][0]
        if isinstance(info, list) and info:
            choices = [str(x) for x in info]
            _COMFY_CHOICES_CACHE[key] = choices
            return list(choices)
    except Exception:
        pass
    return list(fallback)


def _api_item(path: str) -> dict:
    m = dict(_HIST_META.get(path) or {})
    m.pop("img", None)
    m["name"] = os.path.basename(path)
    m["video"] = path.lower().endswith((".mp4", ".webm", ".mov"))
    m.setdefault("ts", int(os.path.getmtime(path)) if os.path.exists(path) else 0)
    return m


def _image_limits() -> dict:
    d = dict(CFG.get("defaults") or {})
    return image_limits(_ARCH, _model_words(), _VRAM, (int(d.get("width") or 1024), int(d.get("height") or 1024)))


def _comfy() -> bool:
    return CFG.get("backend") != "diffusers"


def _image_modes() -> list[str]:
    if _comfy():
        return image_modes(_ARCH, _model_words())
    return ["t2i", "i2i"] if any(k in _model_words() for k in ("img2img", "i2i", "edit", "kontext")) else ["t2i"]


@_app.get("/api/v1/info")
def _api_info(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    caps = {"image": not _IS_VIDEO, "video": _IS_VIDEO, "native": True, "v": 2}
    lim = _image_limits()
    d, u = dict(CFG.get("defaults") or {}), dict(CFG.get("user_defaults") or {})
    if _FAM == "checkpoint":
        d = {"steps": 25, "cfg": 7.0, "sampler": "dpmpp_2m", "scheduler": "karras", "negativeDefault": "low quality, worst quality, blurry, deformed, extra fingers, bad anatomy, watermark", **d}
    if _IS_VIDEO:
        vc = _video_caps()
        caps.update(vc["caps"])
        sizes = vc["sizes"]
    else:
        sizes = image_sizes(lim)
        c = image_controls(_ARCH, _model_words(), d, u, _VRAM, _comfy())
        sampler, sched = str(u.get("defaultSampler") or d.get("sampler") or "euler"), str(u.get("defaultScheduler") or d.get("scheduler") or "simple")
        modes = _image_modes()
        # a model of 16 megapixels starts from 4: the others are one touch away
        first = min((z for z in sizes if z["aspect"] == "1:1"), key=lambda z: abs(math.log(z["w"] * z["h"] / min(lim["native_px"], 4 * 1024 * 1024))))
        uw, uh = int(u.get("defaultWidth") or 0), int(u.get("defaultHeight") or 0)
        caps.update({
            **c, "modes": modes, "sampler_default": sampler, "scheduler_default": sched, "hires": None,
            "denoise": [0.1, 1.0, 0.65] if "i2i" in modes else None,
            # the painted part: from scratch for the models that look at the photo, almost for the others
            "repaint": [0.3, 1.0, 1.0 if c["refs"] else 0.9] if "inpaint" in modes else None,
            "enlarge": [1, 2, 4] if _comfy() else None, "enlarge_side": 4096,
            "default_size": [uw, uh] if uw and uh else [first["w"], first["h"]],
            "negative_default": d.get("negativeDefault") or ("low quality, worst quality, blurry, deformed, watermark" if c["negative"] else ""),
            "defaults_sig": f"{c['steps'][2]}|{c['cfg'] and c['cfg'][2]}|{sampler}|{sched}|{c['shift'] and c['shift'][2]}",
        })
    return {
        "family": _FAM_ID, "name": _NAME, "kind": _KIND, "gpu": CFG.get("gpu", ""), "vram_mb": _VRAM,
        "unet": CFG.get("unet_name", ""), "caps": caps, "max_side": max(max(z["w"], z["h"]) for z in sizes),
        # what the model makes by itself: the size it was made for, the largest one here, the grid of its sides
        "arch": _ARCH, "native_px": lim["native_px"], "made_px": lim["made_px"], "max_px": lim["max_px"], "size_step": lim["step"],
        "samplers": _comfy_choices("KSamplerSelect", "sampler_name", _SAMPLERS_FALLBACK),
        "schedulers": _comfy_choices("BasicScheduler", "scheduler", _SCHEDULERS_FALLBACK),
        "loras": [x for x in _list_loras() if x != "Nessun LoRA"],
        "sizes": sizes,
    }


# Video models in the native screen: what each family accepts (modes, sizes, length, speed presets)


def _video_allowed() -> set[tuple[int, int]]:
    """Sizes a request may use: the ones the app lists plus those the web page has always offered."""
    ok = {(z["w"], z["h"]) for z in _video_caps()["sizes"]}
    for k, v in VIDEO_RATIOS.items():
        if (k.startswith("Compatto") and _VRAM >= 20000) or (max(v) > 832 and _VRAM < 38000):
            continue
        ok.add(tuple(v))
    return ok


def _video_caps() -> dict:
    d, u = dict(CFG.get("defaults") or {}), dict(CFG.get("user_defaults") or {})
    comfy = _comfy()
    fps = int(u.get("defaultFps") or d.get("fps") or (24 if _ARCH in _FPS24_ARCHS else 16))
    steps = int(u.get("defaultSteps") or d.get("steps") or 20)
    cfg = float(u.get("defaultCfg") or d.get("cfg") or 4.0)
    sampler, sched = str(u.get("defaultSampler") or d.get("sampler") or "euler"), str(u.get("defaultScheduler") or d.get("scheduler") or "simple")
    shift = u.get("defaultShift", d.get("shift"))
    distilled = _distilled(steps, cfg)
    sizes = video_formats(_ARCH, _VRAM, distilled)
    # the distilled LTX-2 always runs its own 8 steps without CFG: no controls that would do nothing
    fixed = _ARCH == "ltx2" and distilled
    single = fixed or one_pass(_ARCH, bool(d.get("distilled")), cfg)
    want = {"ltx2": "540p", "ltxv": "540p", "wan22_5b": "720p", "minimax_h3": "768p"}.get(_ARCH, "480p")
    wide = [z for z in sizes if z["label"].startswith("16:9") and not z["slow"]] or sizes
    first = next((z for z in wide if z["label"].endswith(want)), wide[-1])
    paces = video_fps(_ARCH, fps) if comfy else [fps]
    modes = _custom_video_modes()
    c = {
        "modes": modes, "fps": fps, "fps_choices": paces if len(paces) > 1 else None,
        "seconds": video_seconds(_ARCH, fps, _VRAM), "seconds_at": {str(f): video_seconds(_ARCH, f, _VRAM) for f in paces},
        "steps": None if fixed else [1 if steps <= 12 else 4, 30 if steps <= 12 else 50, steps],
        "cfg": None if single else [1.0, 12.0, cfg], "cfg_name": "Guida" if _ARCH == "hunyuan_video" else "CFG",
        "negative": not single and _ARCH != "hunyuan_video",
        "negative_default": d.get("negativeDefault") or "static, blurry, low quality, artifacts, deformed",
        "sampler": comfy, "scheduler": comfy and _ARCH != "ltx2", "sampler_default": sampler, "scheduler_default": sched,
        "shift": [0.5, 12.0, float(shift)] if (shift is not None and comfy and _ARCH not in _AV_ARCHS) else None,
        "lora": comfy, "audio": _ARCH in _AV_ARCHS, "batch": 1, "custom_size": False, "hires": None, "denoise": None,
        "last_frame": comfy and "i2v" in modes and takes_last_frame(_ARCH, _model_words()),
        "continue": comfy and "i2v" in modes,
        "enlarge": [1, 2, 4] if comfy else None, "enlarge_side": 4096, "smooth": [1, 2] if comfy else None,
        "default_size": [first["w"], first["h"]],
        "defaults_sig": f"{steps}|{cfg}|{sampler}|{sched}|{shift}|{fps}",
    }
    return {"caps": c, "sizes": sizes}


def _made_file(name, what: str, video: bool | None = None) -> str:
    """A file of the gallery or one just uploaded, by its name."""
    base = os.path.basename(str(name or ""))
    path = next((os.path.join(x, base) for x in (LIB_DIR, OUT_DIR) if base and os.path.isfile(os.path.join(x, base))), None)
    if not path or (video is not None and path.lower().endswith(_VID_EXT) != video):
        raise HTTPException(status_code=400, detail=what)
    return path


def _final_touch(body: dict, caps: dict) -> dict:
    """Bigger and smoother than the model makes it, when asked."""
    big, more = int(_num(body, "enlarge", 1, 4, 1)), int(_num(body, "smooth", 1, 2, 1))
    return {**({"enlarge": big} if caps.get("enlarge") and big > 1 else {}), **({"smooth": more} if caps.get("smooth") and more > 1 else {})}


def _api_generate_video(body: dict, prompt: str):
    vc = _video_caps()["caps"]
    if not _IS_CUSTOM_VIDEO:
        raise HTTPException(status_code=400, detail="Nessun modello video caricato su questa GPU.")
    d, u = dict(CFG.get("defaults") or {}), dict(CFG.get("user_defaults") or {})
    w, h = int(_num(body, "width", 64, 8192, 0)), int(_num(body, "height", 64, 8192, 0))
    if (w, h) not in _video_allowed():
        w, h = vc["default_size"]
    mode = str(body.get("mode") or vc["modes"][0])
    after = None
    if body.get("continue_from"):
        if not vc["continue"]:
            raise HTTPException(status_code=400, detail="Questo modello genera solo da testo: non può continuare un video.")
        path = _made_file(body["continue_from"], "Il video da continuare non è più sulla GPU: sceglilo di nuovo.", True)
        after, mode = {"path": path, **probe(path)}, "i2v"
    if mode not in vc["modes"]:
        if mode == "i2v":
            raise HTTPException(status_code=400, detail="Questo modello video genera solo da testo e non accetta immagini di partenza.")
        raise HTTPException(status_code=400, detail="Questo modello video richiede un'immagine di partenza.")
    img_path = None
    if after:
        img_path = last_frame(after["path"], os.path.join(OUT_DIR, f"last_{uuid.uuid4().hex[:8]}.png"))
    elif mode == "i2v":
        img_path = _made_file(body.get("image"), "Scegli prima l'immagine di partenza.", False)
    fps = int(_num(body, "fps", 8, 60, vc["fps"]))
    fps = fps if fps in (vc["fps_choices"] or [vc["fps"]]) else vc["fps"]
    lo, hi, dflt = vc["seconds_at"][str(fps)]
    secs = round(_num(body, "seconds", lo, hi, dflt), 1)
    lora = os.path.basename(str(body.get("lora") or ""))
    lora = lora if lora in _list_loras() else ""
    lora_str = _num(body, "lora_strength", -2.0, 2.0, 0.8)
    steps = int(_num(body, "steps", vc["steps"][0], vc["steps"][1], vc["steps"][2])) if vc["steps"] else int(d.get("steps") or 8)
    cfg = _num(body, "cfg", 1.0, 12.0, vc["cfg"][2]) if vc["cfg"] else 1.0
    opts = {
        "seconds": secs, "mode": mode, "fps": fps, "steps": steps,
        "sampler": str(body.get("sampler") or vc["sampler_default"]), "scheduler": str(body.get("scheduler") or vc["scheduler_default"]),
        "lora": lora, "lora_strength": lora_str, "lora_words": str(body.get("lora_words") or "")[:80], **_final_touch(body, vc),
    }
    if vc["shift"] and body.get("shift") is not None:
        opts["shift"] = _num(body, "shift", 0.5, 12.0, vc["shift"][2])
    if body.get("last_image") and vc["last_frame"] and mode == "i2v":
        opts["_last"] = _made_file(body["last_image"], "L'immagine finale non è più sulla GPU: sceglila di nuovo.", False)
    if after:
        opts["continued"] = True
        if body.get("join", True):
            opts["_after"] = after
    args = (prompt, str(body.get("negative") or "") if vc["negative"] else "", "", body.get("seed", -1), cfg, img_path, steps, frames_for(_ARCH, secs, fps), True, float(secs), True, lora, lora_str)
    return _started(args, {"size": (w, h), "opts": opts})


def _started(args, kwargs) -> dict:
    job_id, started = _start_job(args, kwargs, source="app")
    if not started:
        raise HTTPException(status_code=409, detail="C'è già una generazione in corso.")
    return {"job_id": job_id}


def _num(body: dict, key: str, lo: float, hi: float, default: float) -> float:
    try:
        v = float(body.get(key, default))
    except (TypeError, ValueError):
        v = default
    if not math.isfinite(v):
        v = default
    return max(lo, min(hi, v))


@_app.post("/api/v1/generate")
def _api_generate(body: dict = Body(...), x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    prompt = str(body.get("prompt") or "").strip()
    if not prompt:
        raise HTTPException(status_code=400, detail="Scrivi un prompt prima di generare.")
    if _IS_VIDEO:
        return _api_generate_video(body, prompt)
    d, u = dict(CFG.get("defaults") or {}), dict(CFG.get("user_defaults") or {})
    if _FAM == "checkpoint":
        d = {"steps": 25, "cfg": 7.0, "sampler": "dpmpp_2m", "scheduler": "karras", **d}
    c, lim, modes = image_controls(_ARCH, _model_words(), d, u, _VRAM, _comfy()), _image_limits(), _image_modes()
    mode = str(body.get("mode") or modes[0])
    if mode == "i2i" and mode not in modes and "edit" in modes:
        mode = "edit"  # an older app: these models look at the photo, they do not start from it
    if mode not in modes:
        raise HTTPException(status_code=400, detail="Questo modello richiede un'immagine di partenza." if mode == "t2i" else "Questo modello genera solo da testo e non accetta immagini in ingresso."
                            if modes == ["t2i"] else "Questo modello non sa lavorare in questo modo.")
    names = [str(x) for x in (body.get("images") or [])] or [str(body.get("image") or "")]
    photos = [_made_file(n, "Scegli prima l'immagine di partenza.", False) for n in (names[:max(1, c["refs"])] if mode == "edit" else names[:1])] if mode != "t2i" else []
    w, h = int(_num(body, "width", 64, 8192, 1024)), int(_num(body, "height", 64, 8192, 1024))
    if body.get("like_photo") and photos:  # the shape of the photo, with the pixels asked
        from PIL import Image, ImageOps
        with Image.open(photos[0]) as im:
            iw, ih = ImageOps.exif_transpose(im).size
        r = max(0.25, min(4.0, iw / ih))
        w, h = _fit(r, 1.0, w * h, lim["step"])
    if w * h > lim["max_px"] * 1.06 or w % lim["step"] or h % lim["step"] or min(w, h) < 256:
        w, h = _fit(w, h, max(256 * 256, min(w * h, lim["max_px"])), lim["step"])
    opts = {
        "mode": mode, "batch": int(_num(body, "batch", 1, c["batch"], 1)),
        "sampler": str(body.get("sampler") or u.get("defaultSampler") or d.get("sampler") or "euler"),
        "scheduler": str(body.get("scheduler") or u.get("defaultScheduler") or d.get("scheduler") or "simple"),
        "lora": os.path.basename(str(body.get("lora") or "")), "lora_strength": _num(body, "lora_strength", -2.0, 2.0, 1.0), "lora_words": str(body.get("lora_words") or "")[:80],
        **(_final_touch(body, {"enlarge": _comfy()}) if mode != "inpaint" else {}),
    }
    if mode == "i2i":
        opts["denoise"] = _num(body, "denoise", 0.1, 1.0, 0.65)
    elif mode == "inpaint":
        opts["denoise"] = _num(body, "denoise", 0.3, 1.0, 1.0 if c["refs"] else 0.9)
        opts["_mask"] = _made_file(body.get("mask"), "Colora prima la zona da cambiare.", False)
    elif mode == "edit":
        opts["_photos"] = photos
        opts["photos"] = len(photos)
    if c["shift"] and body.get("shift") is not None:
        opts["shift"] = _num(body, "shift", 0.5, 12.0, c["shift"][2])
    steps = int(_num(body, "steps", *c["steps"]))
    cfg = _num(body, "cfg", *c["cfg"]) if c["cfg"] else 1.0
    return _started((prompt, str(body.get("negative") or "") if c["negative"] else "", "", body.get("seed", -1), cfg, photos[0] if photos else None, steps, 81, True), {"size": (w, h), "opts": opts})


@_app.post("/api/v1/finish")
def _api_finish(body: dict = Body(...), x_api_key: str = Header(default="")):
    """Bigger or smoother: a picture or a clip already made."""
    _api_auth(x_api_key)
    if not _comfy():
        raise HTTPException(status_code=400, detail="Con questo modello non si può: serve un modello che gira con ComfyUI.")
    path = _made_file(body.get("name"), "Il file non è più sulla GPU.")
    video = path.lower().endswith(_VID_EXT)
    opts = _final_touch(body, {"enlarge": True, "smooth": video})
    if not opts:
        raise HTTPException(status_code=400, detail="Scegli quanto ingrandire.")
    real = probe(path) if video else _real_size(path, (0, 0))
    w, h = real.get("w") or real["width"], real.get("h") or real["height"]
    if opts.get("enlarge") and final_size(w, h, 2)[0] <= w * 1.05:
        raise HTTPException(status_code=400, detail="È già alla misura più grande (4K).")
    meta = {k: v for k, v in (body.get("meta") or _HIST_META.get(path) or {}).items() if k in ("prompt", "neg", "seed", "cfg", "steps", "family")}
    opts["_made"] = {"path": path, "video": video, "w": w, "h": h, "fps": real.get("fps", 24.0), "meta": meta}
    return _started((str(meta.get("prompt") or ""), "", "", meta.get("seed", 0) or 0, 1.0, None, 1, 1, False), {"size": (w, h), "opts": opts})


@_app.get("/api/v1/progress")
def _api_progress(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    with _JOB_LOCK:
        job = {"job_id": _JOB["id"], "running": _JOB["running"], "results": list(_JOB["results"]), "source": _JOB["source"]}
    with _GEN_LOCK:
        info = dict(_LIVE.get("info") or {}) or {"state": "idle", "title": "Pronto", "pct": 0}
        seq = _LIVE["seq"]
    job["seq"] = seq
    job["info"] = info
    job["items"] = [_api_item(p) for p in job.pop("results") if os.path.exists(p)] if not job["running"] else []
    return job


@_app.get("/api/v1/jobs")
def _api_jobs(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    out = []
    for j in _load_media_jobs():
        resolved = []
        for fn in (j.get("items") or []):
            base = os.path.basename(str(fn))
            cand = next((os.path.join(d, base) for d in (OUT_DIR, LIB_DIR) if os.path.isfile(os.path.join(d, base))), None)
            if cand:
                resolved.append(_api_item(cand))
        out.append({
            "job_id": j.get("job_id"),
            "status": j.get("status"),
            "source": j.get("source"),
            "prompt": j.get("prompt", ""),
            "ts": j.get("ts", 0),
            "error": j.get("error", ""),
            "items": resolved,
        })
    return {"jobs": out}


@_app.post("/api/v1/cancel")
def _api_cancel(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    interrupt_generation()
    return {"ok": True}


@_app.get("/api/v1/history")
def _api_history(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    return {"items": [_api_item(p) for p in list(_HISTORY) if os.path.exists(p)]}


@_app.get("/api/v1/library")
def _api_library(x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    return {"items": [os.path.basename(p) for p in _list_library()[:120]]}


@_app.get("/api/v1/file")
def _api_file(name: str = Query(...), thumb: int = Query(0), x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    base = os.path.basename(name)
    path = next((os.path.join(d, base) for d in (OUT_DIR, LIB_DIR) if os.path.isfile(os.path.join(d, base))), None)
    if not path:
        raise HTTPException(status_code=404, detail="File non trovato")
    if thumb and path.lower().endswith((".mp4", ".webm", ".mov")):
        try:
            import io as _io
            from PIL import Image
            r = subprocess.run(["ffmpeg", "-v", "error", "-ss", "0.5", "-i", path, "-frames:v", "1", "-f", "image2pipe",
                                "-vcodec", "png", "-"], capture_output=True, timeout=60)
            if r.returncode == 0 and r.stdout:
                with Image.open(_io.BytesIO(r.stdout)) as im:
                    im = im.convert("RGB")
                    im.thumbnail((384, 384), Image.Resampling.LANCZOS)
                    buf = _io.BytesIO()
                    im.save(buf, format="JPEG", quality=82)
                return Response(buf.getvalue(), media_type="image/jpeg")
        except Exception:
            pass
        raise HTTPException(status_code=404, detail="Anteprima video non disponibile")
    if thumb and path.lower().endswith(_LIB_EXT):
        try:
            from PIL import Image
            import io as _io
            with Image.open(path) as im:
                im = im.convert("RGB")
                im.thumbnail((384, 384), Image.Resampling.LANCZOS)
                buf = _io.BytesIO()
                im.save(buf, format="JPEG", quality=82)
            return Response(buf.getvalue(), media_type="image/jpeg")
        except Exception:
            pass
    mime = mimetypes.guess_type(path)[0] or "application/octet-stream"
    if FileResponse is not None:
        return FileResponse(path, media_type=mime)
    with open(path, "rb") as f:
        return Response(f.read(), media_type=mime)


@_app.post("/api/v1/upload")
def _api_upload(body: dict = Body(...), x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    try:
        raw = base64.b64decode(str(body.get("data_base64") or ""), validate=False)
    except Exception:
        raise HTTPException(status_code=400, detail="Immagine non valida")
    ext = os.path.splitext(os.path.basename(str(body.get("name") or "img.png")))[1].lower()
    most = 70 if ext in _VID_EXT else 40
    if len(raw) < 100 or len(raw) > most * 1024 * 1024:
        raise HTTPException(status_code=400, detail=f"File vuoto o troppo grande (max {most} MB)")
    if ext in _VID_EXT:
        dst = os.path.join(OUT_DIR, f"clip_{hashlib.md5(raw).hexdigest()[:12]}{ext}")
        with open(dst, "wb") as f:
            f.write(raw)
        try:
            v = probe(dst)
        except Exception:
            os.remove(dst)
            raise HTTPException(status_code=400, detail="Il file non è un video leggibile")
        return {"name": os.path.basename(dst), "width": v["w"], "height": v["h"], "seconds": round(v["seconds"], 2)}
    if ext not in _LIB_EXT:
        ext = ".png"
    tmp = os.path.join(OUT_DIR, f"upload_{uuid.uuid4().hex[:8]}{ext}")
    with open(tmp, "wb") as f:
        f.write(raw)
    try:
        from PIL import Image
        with Image.open(tmp) as im:
            im.verify()
    except Exception:
        os.remove(tmp)
        raise HTTPException(status_code=400, detail="Il file non è un'immagine leggibile")
    if body.get("mask"):  # not a picture of the gallery
        for old in sorted((os.path.join(OUT_DIR, n) for n in os.listdir(OUT_DIR) if n.startswith("mask_")), key=os.path.getmtime)[:-8]:
            try:
                os.remove(old)
            except OSError:
                pass
        dst = os.path.join(OUT_DIR, f"mask_{uuid.uuid4().hex[:8]}{ext}")
        os.replace(tmp, dst)
        return {"name": os.path.basename(dst)}
    lib = _save_to_library(tmp)
    try:
        os.remove(tmp)
    except OSError:
        pass
    if not lib:
        raise HTTPException(status_code=500, detail="Salvataggio non riuscito")
    _LAST_START["path"] = lib
    return {"name": os.path.basename(lib)}


@_app.post("/api/v1/lora")
def _api_lora(body: dict = Body(...), x_api_key: str = Header(default="")):
    _api_auth(x_api_key)
    try:
        _, msg = install_lora_from_url(str(body.get("url") or ""), str(body.get("token") or ""))
    except gr.Error as exc:
        raise HTTPException(status_code=400, detail=str(exc.message if hasattr(exc, "message") else exc))
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Download LoRA fallito: {exc}")
    return {"message": msg, "loras": [x for x in _list_loras() if x != "Nessun LoRA"]}


# Put the API routes before Gradio's catch-all routes
_api_routes = _app.router.routes[_API_N0:]
del _app.router.routes[_API_N0:]
_app.router.routes[0:0] = _api_routes


while True:
    time.sleep(60)
