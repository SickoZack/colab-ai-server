"""The image and video server (gradio_ui.py) loaded without a GPU: Gradio and FastAPI are stand-ins, ComfyUI is a small web
server on this computer that takes the graphs, checks their links and answers with small real files made by ffmpeg."""
import http.server
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import types
import urllib.parse
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent / "src-tauri/scripts"
CODE = "".join((SCRIPTS / f).read_text(encoding="utf-8") for f in ("media_caps.py", "media_tools.py", "gradio_ui.py")).split("\nwhile True:\n")[0]
MODELS = {  # architecture: (name, kind, defaults)
    "sd15": ("dreamshaper_8", "image", {"steps": 25, "cfg": 7.0}), "sdxl": ("juggernautXL", "image", {"steps": 25, "cfg": 6.5}), "sdxl_vpred": ("noobai-vpred", "image", {"steps": 25, "cfg": 5.0, "vpred": True}),
    "sd20": ("sd-v2-1", "image", {"steps": 25, "cfg": 7.0, "width": 768}),
    "flux_dev": ("flux1-dev", "image", {"steps": 24, "cfg": 3.5, "shift": 1.15}), "flux_schnell": ("flux1-schnell", "image", {"steps": 4, "cfg": 1.0, "distilled": True}),
    "flux_dev:kontext": ("flux1-dev-kontext", "image", {"steps": 20, "cfg": 2.5}),
    "chroma": ("chroma1-hd", "image", {"steps": 26, "cfg": 3.5, "shift": 1.0, "scheduler": "beta"}), "chroma_radiance": ("chroma1-radiance", "image", {"steps": 30, "cfg": 3.5, "shift": 1.0, "scheduler": "beta"}),
    "sd3": ("sd3.5_large", "image", {"steps": 20, "cfg": 4.0, "shift": 3.0}), "lumina2": ("lumina_2", "image", {"steps": 30, "cfg": 4.0, "shift": 6.0}),
    "qwen_image": ("qwen_image_2512", "image", {"steps": 50, "cfg": 4.0, "shift": 3.1}), "qwen_image:edit": ("qwen_image_edit_2511", "image", {"steps": 40, "cfg": 4.0, "shift": 3.1}),
    "qwen_image:first": ("qwen_image_edit", "image", {"steps": 20, "cfg": 2.5, "shift": 3.0}),
    "qwen_image21": ("qwen_image_2.1", "image", {"steps": 25, "cfg": 1.0, "distilled": True}), "z_image": ("z_image_turbo", "image", {"steps": 8, "cfg": 1.0, "shift": 3.0, "distilled": True}),
    "krea2": ("krea2_turbo", "image", {"steps": 8, "cfg": 1.0, "distilled": True}), "flux2_klein4b": ("flux-2-klein-4b", "image", {"steps": 4, "cfg": 1.0, "distilled": True}),
    "flux2_klein9b": ("flux-2-klein-base-9b", "image", {"steps": 20, "cfg": 5.0}), "flux2_dev": ("flux2-dev", "image", {"steps": 20, "cfg": 4.0}), "flux3": ("flux3-image-klein-base", "image", {"steps": 50, "cfg": 3.5}),
    "ideogram46": ("ideogram4.6", "image", {"steps": 12, "cfg": 1.0, "distilled": True}), "moss_image": ("moss_image", "image", {"steps": 25, "cfg": 2.5, "sampler": "er_sde"}),
    "minimax_h3_image": ("minimax_h3_image", "image", {"steps": 6, "cfg": 1.0, "distilled": True}), "anima": ("anima", "image", {"steps": 30, "cfg": 4.0}), "ernie_image": ("ernie", "image", {"steps": 20, "cfg": 4.0}),
    "longcat_image": ("longcat_image", "image", {"steps": 20, "cfg": 4.0}), "longcat_image:edit": ("longcat_image_edit", "image", {"steps": 50, "cfg": 4.5}),
    "ltx2": ("ltx-2.3-22b-distilled", "video", {"steps": 8, "cfg": 1.0, "distilled": True, "fps": 24}), "ltx2:dev": ("ltx-2.3-22b-dev", "video", {"steps": 20, "cfg": 3.0, "fps": 24}),
    "ltxv": ("ltxv-13b", "video", {"steps": 25, "cfg": 3.0, "fps": 24}), "minimax_h3": ("minimax_h3", "video", {"steps": 20, "cfg": 1.0, "fps": 24}),
    "wan22_5b": ("wan2.2_ti2v_5B", "video", {"steps": 20, "cfg": 5.0, "shift": 8.0, "fps": 24}), "wan_t2v": ("wan2.1_t2v_14B", "video", {"steps": 20, "cfg": 5.0, "shift": 5.0, "fps": 16}),
    "wan_i2v": ("wan2.1_i2v_480p", "video", {"steps": 20, "cfg": 5.0, "shift": 8.0, "fps": 16}), "wan_i2v:22": ("wan2.2_i2v_high", "video", {"steps": 20, "cfg": 3.5, "shift": 8.0, "fps": 16}),
    "hunyuan_video": ("hunyuan_video_t2v", "video", {"steps": 24, "cfg": 1.0, "shift": 7.0, "fps": 24}), "hunyuan_video15": ("hunyuanvideo1.5_i2v", "video", {"steps": 20, "cfg": 6.0, "shift": 7.0, "fps": 24}),
}


BOXES: list = []  # folders to remove at the end


class Stop(Exception):
    def __init__(self, status_code=0, detail=""):
        super().__init__(detail)
        self.status_code, self.detail, self.message = status_code, detail, detail


class Any(type):
    def __getattr__(cls, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Anything


class Anything(metaclass=Any):
    """Stands for every piece of the web page."""
    def __init__(self, *_, **__): pass
    def __call__(self, *_, **__): return Anything()
    def __getattr__(self, name):
        if name.startswith("__"):
            raise AttributeError(name)
        return Anything()
    def __enter__(self): return self
    def __exit__(self, *_): return False
    def __iter__(self): return iter((Anything(), Anything(), Anything()))


class Routes:
    """`@_app.get("/x")` leaves the function as it is and remembers it."""
    def __init__(self):
        self.calls, self.router = {}, types.SimpleNamespace(routes=[])
    def get(self, path):
        def keep(f):
            self.calls[path] = f
            self.router.routes.append(path)
            return f
        return keep
    post = get


class Comfy(http.server.BaseHTTPRequestHandler):
    """ComfyUI: takes files and graphs, makes the results at once."""
    def log_message(self, *_): pass
    def _say(self, data, kind="application/json", code=200):
        body = data if isinstance(data, bytes) else json.dumps(data).encode()
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        raw, s = self.rfile.read(int(self.headers.get("Content-Length") or 0)), self.server
        if self.path == "/upload/image":
            name = re.search(rb'filename="([^"]+)"', raw).group(1).decode()
            (s.box / name).write_bytes(raw.split(b"\r\n\r\n", 1)[1].rsplit(b"\r\n--", 1)[0])
            return self._say({"name": name})
        if self.path == "/prompt":
            g = json.loads(raw)["prompt"]
            s.graphs.append(g)
            s.done[str(len(s.graphs))] = s.make(g)
            return self._say({"prompt_id": str(len(s.graphs))})
        self._say({})

    def do_GET(self):
        s, u = self.server, urllib.parse.urlparse(self.path)
        if u.path.startswith("/history/"):
            k = u.path.split("/")[-1]
            return self._say({k: {"status": {"status_str": "success"}, "outputs": s.done[k]}} if k in s.done else {})
        if u.path == "/view":
            return self._say((s.box / urllib.parse.parse_qs(u.query)["filename"][0]).read_bytes(), "application/octet-stream")
        self._say({}, code=404)


class ComfyServer(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self, box):
        super().__init__(("127.0.0.1", 0), Comfy)
        self.box, self.graphs, self.done = Path(box), [], {}
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def make(self, g):
        """A real file of the size the graph asks."""
        for k, n in g.items():
            i = n["inputs"]
            if n["class_type"] == "SaveImage":
                w, h, many = canvas(g, i["images"][0])
                files = []
                for b in range(many):
                    files.append({"filename": f"o{len(self.graphs)}_{b}.png", "subfolder": "", "type": "output"})
                    self.ffmpeg("-f", "lavfi", "-i", f"color=c=red:s={w}x{h}:d=1", "-frames:v", "1", files[-1]["filename"])
                return {k: {"images": files}}
            if n["class_type"] in ("SaveVideo", "DaemonFinish"):
                name = f"o{len(self.graphs)}.mp4"
                if n["class_type"] == "SaveVideo":
                    src = g[str(i["video"][0])]["inputs"]
                    w, h, frames = clip(g)
                    fps, times = float(src["fps"]), 1
                else:
                    w, h, fps, times = i["width"], i["height"], i["fps"], i["times"]
                    frames = clip(g)[2] if "images" in i else 24
                self.ffmpeg("-f", "lavfi", "-i", f"testsrc=s={w}x{h}:r={fps * times}:d={frames / fps}", "-f", "lavfi", "-i", f"sine=d={frames / fps}", "-preset", "ultrafast", "-pix_fmt", "yuv420p", name)
                return {k: {"images": [{"filename": name, "subfolder": "", "type": "output"}], "animated": [True]}}

    def ffmpeg(self, *a):
        subprocess.run(["ffmpeg", "-y", "-v", "error", *a[:-1], str(self.box / a[-1])], check=True)


def canvas(g, k):
    """Size and number of the pictures a graph makes, followed back from its end."""
    seen, todo, many = set(), [k], 1
    size = None
    while todo:
        k = str(todo.pop(0))
        if k in seen or k not in g:
            continue
        seen.add(k)
        n, i = g[k]["class_type"], g[k]["inputs"]
        if n == "RepeatLatentBatch":
            many = i["amount"]
        if size is None and n in ("ImageScale",) or n.startswith("Empty") or n == "MiniMaxH3ImageConditioning":
            size = size or (i["width"], i["height"])
            many = max(many, i.get("batch_size", 1))
        todo += [v[0] for v in i.values() if isinstance(v, list) and v]
    return (*(size or (512, 512)), many)


def clip(g):
    last = [n["inputs"] for n in g.values() if "length" in n["inputs"]][-1]
    twice = any(n["class_type"] == "LTXVLatentUpsampler" for n in g.values())
    return last["width"] * (2 if twice else 1), last["height"] * (2 if twice else 1), last["length"]


def load(model, vram=40960, comfy=None, **more):
    """The server with this model of MODELS loaded → its names (functions and tables)."""
    arch = model.split(":")[0]
    name, kind, d = MODELS[model]
    box = tempfile.mkdtemp(prefix="daemon_media_")
    BOXES.append(box)
    whole = arch in ("sd15", "sd20", "sdxl", "sdxl_vpred")
    cfg = {"model_family": "custom_media", "arch": arch, "kind": kind, "repo": f"someone/{name}", "unet_name": f"{name}.safetensors", "checkpoint_name": f"{name}.safetensors", "unet_loader": "CheckpointLoaderSimple" if whole else "UNETLoader",
           "clip_name": "" if whole else "te.safetensors", "clip_loader": "CLIPLoader", "vae_name": "" if whole else "vae.safetensors", "audio_vae_name": "avae.safetensors", "vram_total_mb": vram, "gpu": "TEST", "api_key": "k",
           "defaults": {"sampler": "euler", "scheduler": "simple", **d}, "user_defaults": {}, **more}
    Path(box, "cfg.json").write_text(json.dumps(cfg))
    app = Routes()
    gr = types.ModuleType("gradio")
    gr.__getattr__ = lambda n: Anything
    gr.Error = Stop
    gr.update = lambda *_, **__: None
    fake = types.ModuleType("fastapi")
    fake.HTTPException, fake.Header, fake.Body, fake.Query = Stop, (lambda default="": default), (lambda *_, **__: None), (lambda *_, **__: None)
    answers = types.ModuleType("fastapi.responses")
    answers.Response = lambda content, media_type="": types.SimpleNamespace(body=content, media_type=media_type)
    old = {k: sys.modules.get(k) for k in ("gradio", "fastapi", "fastapi.responses")}
    sys.modules.update({"gradio": gr, "fastapi": fake, "fastapi.responses": answers})
    env = {"COMFY_RUNTIME_JSON": f"{box}/cfg.json", "COMFY_URL": f"http://127.0.0.1:{comfy.server_port}" if comfy else "http://127.0.0.1:9", "UI_OUT_DIR": f"{box}/out", "UI_LIB_DIR": f"{box}/lib", "COMFY_LORAS_DIR": f"{box}/models/loras"}
    before = {k: os.environ.get(k) for k in env}
    os.environ.update(env)
    ns = {"__name__": "media_under_test"}
    code = CODE.replace('"/content/media_jobs.json"', repr(f"{box}/jobs.json"))
    code = code.replace("_app, _, _ = demo.queue(max_size=8, default_concurrency_limit=1).launch(", "_app = _TEST_APP; demo.queue().launch(")
    code = code.replace("now - last_hist >= 1.5", "True").replace("time.sleep(0.4)", "time.sleep(0.01)")  # no need to wait here
    ns["_TEST_APP"] = app
    try:
        exec(compile(code, "media_server", "exec"), ns)
    finally:
        for k, v in before.items():
            os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
        for k, v in old.items():
            sys.modules.pop(k, None) if v is None else sys.modules.__setitem__(k, v)
    ns["BOX"] = Path(box)
    return ns, app.calls
