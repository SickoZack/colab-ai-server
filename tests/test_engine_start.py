"""The start of a language model on the VM, with every outside program replaced: which engine is started, with what,
and what happens when it does not start. Nothing is downloaded and no process of the computer is touched."""
import contextlib
import hashlib
import http.server
import importlib.util
import io
import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import types
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KEY = "test-only-" * 4
os.environ["COLAB_API_KEY"] = KEY
sys.dont_write_bytecode = True

# `strata launch`: does what the next line of steps.json says and notes how it was called
FAKE_STRATA = '''import json, os, socket, subprocess, sys, time
home = os.path.dirname(os.path.dirname(os.path.abspath(sys.argv[0])))
steps = json.load(open(home + "/steps.json")); step = steps.pop(0); json.dump(steps, open(home + "/steps.json", "w"))
calls = json.load(open(home + "/calls.json")); calls.append({"args": sys.argv[1:], "env": sorted(os.environ)}); json.dump(calls, open(home + "/calls.json", "w"))
print("\\n".join(step.get("out", [])), flush=True)
time.sleep(step.get("wait", 0))
if "log" in step:
    os.makedirs(home + "/state/strata", exist_ok=True); open(home + "/state/strata/engine.log", "w").write(step["log"])
if step.get("serve"):
    a = sys.argv; port = a[a.index("--port") + 1]; key = a[a.index("--api-key") + 1]; ctx = a[a.index("--context") + 1]
    p = subprocess.Popen([sys.executable, home + "/server.py", port, key, ctx], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    open(home + "/pids", "a").write(f"{p.pid}\\n")
    for _ in range(100):
        try: socket.create_connection(("127.0.0.1", int(port)), 1).close(); break
        except OSError: time.sleep(0.05)
sys.exit(step.get("code", 0))
'''
FAKE_SERVER = '''import http.server, json, sys
port, key, ctx = int(sys.argv[1]), sys.argv[2], int(sys.argv[3])
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def say(self, o):
        ok = self.headers.get("Authorization") == "Bearer " + key
        b = json.dumps(o if ok else {"error": "key"}).encode()
        self.send_response(200 if ok else 401); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def do_GET(self): self.say({"total_slots": 2, "default_generation_settings": {"n_ctx": ctx}})
    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"])); self.say({"choices": [{"message": {"content": "OK"}}]})
http.server.HTTPServer(("127.0.0.1", port), H).serve_forever()
'''


def gguf(path: Path, size: int = 0, **meta):
    text = lambda s: struct.pack("<Q", len(s)) + s.encode()
    kv = b""
    for k, v in meta.items():
        k = k.replace("__", ".")
        kv += text(k) + (struct.pack("<I", 8) + text(v) if isinstance(v, str) else struct.pack("<If", 6, v) if isinstance(v, float) else struct.pack("<II", 4, v))
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "wb") as f:
        f.write(b"GGUF" + struct.pack("<IQQ", 3, 0, len(meta)) + kv)
        if size:
            f.truncate(size)  # a hole: no room taken on the disk


class Vm:
    """remote_start.py with /content in a folder of its own and every outside program replaced."""

    def __init__(self, gpu="Tesla L4, 23034 MiB", free_gib=150.0):
        self.dir = tempfile.TemporaryDirectory()
        self.content = Path(self.dir.name) / "content"
        self.content.mkdir()
        spec = importlib.util.spec_from_file_location("remote_start_vm", ROOT / "src-tauri/scripts/remote_start.py")
        rs = self.rs = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(rs)
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            rs.PORT = str(s.getsockname()[1])
        self.log, self.llama, self.ready, self.downloads = [], [], [], []
        rs.log = self.log.append
        rs.ST_HOME = str(self.content / "strata")
        here = lambda p: str(p).replace("/content", str(self.content), 1) if str(p).startswith("/content") else p
        rs.force_kill_pattern = self.kill
        # the modules as this script sees them: the same, but for what touches the machine
        osm = types.SimpleNamespace(**{k: getattr(os, k) for k in dir(os) if not k.startswith("__")})
        osm.path = types.SimpleNamespace(**{k: getattr(os.path, k) for k in dir(os.path) if not k.startswith("__")})
        for name in ("exists", "isdir", "isfile", "getsize", "getmtime"):
            setattr(osm.path, name, lambda p, f=getattr(os.path, name): f(here(p)))
        osm.walk = lambda p, *a, **k: os.walk(here(p), *a, **k)
        osm.remove = lambda p: os.remove(here(p))
        osm.makedirs = lambda p, *a, **k: os.makedirs(here(p), *a, **k)
        self.env = {"PATH": os.environ["PATH"], "HOME": self.dir.name, "HF_TOKEN": "hidden"}
        osm.environ = self.env
        rs.os = osm
        sh = __import__("shutil")
        self.free, self.disk, self.files = free_gib, 236.0, []
        rs.repo_files = lambda repo: self.files
        # what the files of the repository say of themselves, and what the installed Strata has in its list
        self.looks, self.known = {}, None
        rs.repo_look = lambda repo, file, names=False: self.looks.get(file, {})
        rs.strata_ask = lambda names: self.known if self.known and names[0] in self.known[2] else None
        rs.shutil = types.SimpleNamespace(disk_usage=lambda p: types.SimpleNamespace(free=self.free * 1024 ** 3, total=self.disk * 1024 ** 3), rmtree=lambda p, **k: sh.rmtree(here(p), **k), which=sh.which)
        done = types.SimpleNamespace(returncode=1, stdout="", stderr="")
        rs.subprocess = types.SimpleNamespace(run=lambda *a, **k: done, check_output=lambda *a, **k: "", Popen=subprocess.Popen, STDOUT=subprocess.STDOUT, DEVNULL=subprocess.DEVNULL)
        rs.run_checked = lambda cmd: gpu if "--query-gpu=name,memory.total" in cmd else "18000, 23034"
        rs.ts_start_bg = lambda log: None
        rs.start_metrics_streamer = lambda s: threading.Event()
        rs.try_prebuilt_llama = lambda d: "/opt/llama"
        rs.cuda_lib_env = lambda d: {}
        rs.llama_objects = lambda *a: ""
        rs.hf_download = self.download
        rs.try_launch_llama = self.launch_llama
        rs.publish_server = lambda *a: self.ready.append(a[:6])
        rs.time = types.SimpleNamespace(time=time.time, sleep=lambda s: time.sleep(min(s, 0.05)))
        real = Path("/proc/meminfo").read_text(encoding="utf-8")
        self.ram_gib = 53.0
        rs.open = lambda p, *a, **k: io.StringIO(re.sub(r"MemTotal:\s+\d+", f"MemTotal: {int(self.ram_gib * 1024 ** 2)}", real)) if p == "/proc/meminfo" else open(here(p), *a, **k)
        self.arch, self.blocks, self.shard = "qwen4exp", 40, 24_700_000_000

    def kill(self, pat, wait_s=0):
        with contextlib.suppress(OSError):
            pids = self.content / "strata/pids"
            for pid in pids.read_text().split():
                with contextlib.suppress(OSError):
                    os.kill(int(pid), 9)
            pids.unlink()

    def close(self):
        self.kill("")
        self.dir.cleanup()

    def strata(self, *steps):
        home = self.content / "strata"
        (home / "bin").mkdir(parents=True, exist_ok=True)
        (home / "bin/strata").write_text(f"#!{sys.executable}\n{FAKE_STRATA}")
        (home / "bin/strata").chmod(0o755)
        (home / "server.py").write_text(FAKE_SERVER)
        (home / "steps.json").write_text(json.dumps(steps))
        (home / "calls.json").write_text("[]")
        self.rs.ensure_strata = lambda: str(home / "bin/strata")

    def calls(self):
        return json.loads((self.content / "strata/calls.json").read_text())

    def download(self, repo, file, d):
        self.downloads.append(file)
        p = self.content / "models" / file
        gguf(p, self.shard if "00001" in file else 0, general__architecture=self.arch, **{f"{self.arch}__block_count": self.blocks})
        return str(p)

    def launch_llama(self, *a, **k):
        self.llama.append((a, k))
        return True, ""

    def start(self, model="qwen4", settings=None, custom=None, **env):
        self.env.update(LLM_MODEL=model, MODEL_SETTINGS=json.dumps(settings or {}), CUSTOM_LLM=json.dumps(custom or {}), **env)
        self.rs.main()
        return self.ready[-1]


GIB = 1024 ** 3
# The shape of ISTA-DASLab/DeepSeek-V4.1-Flash-1214-GSQ-RCO-GGUF, with names that say nothing: every version is in two parts
# and the third, bigger than a version, is once beside them. Only what the files say of themselves can tell.
DEEP = {"repo": "a/Deep-GGUF", "name": "Deep", "alias": "custom_deep", "arch": "newarch9",
        "quants": [{"name": "Q1", "size": 97 * GIB, "files": [f"deep-q1-0000{i}-of-00002.gguf" for i in (1, 2)]}]}
DEEP_FILES = [{"path": "deep-q1-00001-of-00002.gguf", "size": 5_000_000}, {"path": "deep-q1-00002-of-00002.gguf", "size": 97 * GIB}, {"path": "beside-big.gguf", "size": 190 * GIB},
              {"path": "beside.gguf", "size": 103 * GIB}, {"path": "assets/beside.png", "size": 9}, {"path": "helper.gguf", "size": 8 * GIB}, {"path": "mmproj-Q8_0.gguf", "size": GIB}]
TABLE = {"tensors": 1, "names": ["big_table.weight"], "split.no": 2, "split.count": 3, "cut": False}
LOOKS = {"beside-big.gguf": TABLE, "beside.gguf": TABLE, "helper.gguf": {"tensors": 90, "names": ["blk.0.a.weight", "lost.weight"], "general.architecture": "draft9", "cut": False}}
NEMO = {"repo": "someone/NemoChonk-Nano-95B-A7B-GGUF", "name": "NemoChonk Nano", "alias": "custom_nemo", "arch": "nemochonk",
        "quants": [{"name": "Q4_K_M", "size": 58 * 1024 ** 3, "files": ["nemo-Q4_K_M.gguf"]}, {"name": "IQ2_M", "size": 34 * 1024 ** 3, "files": ["nemo-IQ2_M.gguf"]}]}
OK = {"out": ["Starting the engine"], "serve": True}


def opt(call, name):
    a = call["args"]
    return a[a.index(name) + 1] if name in a else None


class EngineStart(unittest.TestCase):
    def vm(self, **k):
        v = Vm(**k)
        self.addCleanup(v.close)
        return v

    def test_nemochonk_with_strata_never_downloads_the_gguf(self):
        v = self.vm()
        v.strata(OK)
        ready = v.start("custom_nemo", {"engine": "strata"}, NEMO)
        self.assertEqual(ready, ("custom_nemo", "Tesla L4", "NemoChonk-Nano-95B-A7B-Ultra.strata", 262144, 2, False))
        self.assertEqual((v.downloads, v.llama), ([], []))
        c = v.calls()[0]
        self.assertEqual((opt(c, "--family"), opt(c, "--model"), opt(c, "--vision"), opt(c, "--parallel")), ("nemochonk", "Ultra", "on", None))
        self.assertIn("--restart", c["args"])
        self.assertNotIn("HF_TOKEN", c["env"], "the app's tokens never reach it")
        saved = json.loads((v.content / "llama_cmd.json").read_text())["cmd"]
        self.assertEqual(saved[:2], ["env", "-i"])
        self.assertEqual(json.loads((v.content / "strata/config/strata/run-defaults.json").read_text()), {"aliases": ["custom_nemo"]})

    def test_nemochonk_by_machine(self):
        rs = self.vm().rs
        for vram, ram, name, want in ((23034, 53, "NemoChonk", ("Ultra", True)), (15360, 51, "NemoChonk", ("Ultra", True)), (40960, 83, "x-Uncensored", ("CHiPS-Ultra", True)),
                                      (23034, 32, "NemoChonk", ("Compact", True)), (15360, 12.7, "NemoChonk", ("Compact", False))):
            b = rs.strata_nemo_build(name, vram, ram)
            self.assertEqual((b[0], b[2]), want, (vram, ram))

    def test_too_small_a_machine_goes_to_llama(self):
        v = self.vm(gpu="Tesla T4, 15360 MiB")
        v.ram_gib = 12.7
        v.strata()
        with self.assertRaises(RuntimeError):  # not even its smallest GGUF fits
            v.start("custom_nemo", {"engine": "strata"}, NEMO)
        self.assertEqual(v.calls(), [])
        self.assertTrue(any("non entra in GPU e RAM" in l for l in v.log), v.log)

    def test_nemochonk_falls_back_with_a_gguf(self):
        v = self.vm()
        v.strata({"out": ["strata: this engine needs a newer driver"], "code": 5})
        ready = v.start("custom_nemo", {"engine": "strata"}, NEMO)
        self.assertEqual(v.downloads, ["nemo-Q4_K_M.gguf"])
        self.assertEqual(len(v.llama), 1)
        self.assertEqual(ready[2], "nemo-Q4_K_M.gguf")
        self.assertTrue(any("needs a newer driver" in l for l in v.log), v.log)
        self.assertTrue(v.llama[0][1]["auto_fit"], "with the RAM too")

    def test_context_steps(self):
        full = {"out": ["strata: could not start"], "log": "CUDA error: out of memory", "code": 1}
        v = self.vm()
        v.strata(full, full, OK)
        self.assertEqual(v.start("custom_nemo", {"engine": "strata"}, NEMO)[3], 65536)
        self.assertEqual([opt(c, "--context") for c in v.calls()], ["262144", "131072", "65536"])
        # chosen by hand: never another one
        v = self.vm()
        v.strata(full, OK)
        v.start("custom_nemo", {"engine": "strata", "ctx": 500000}, NEMO)
        self.assertEqual([opt(c, "--context") for c in v.calls()], ["500000"])
        self.assertTrue(any("non lo riduco" in l for l in v.log))
        # chosen by hand, with permission to go lower
        v = self.vm()
        v.strata(full, OK)
        v.start("custom_nemo", {"engine": "strata", "ctx": 500000, "fallback": True}, NEMO)
        self.assertEqual([opt(c, "--context") for c in v.calls()], ["500000", "262144"])

    def test_a_model_that_does_not_fit_the_memory_by_little(self):
        """DeepSeek-V4.1 on an A100 (27 December 2026): one GB too much, read from the disk at every token: 2 a second instead of 16."""
        NEMO_ON = lambda v, **ms: v.start("custom_nemo", {"engine": "strata", **ms}, NEMO)
        how = lambda v: [(opt(c, "--parallel"), opt(c, "--mtp")) for c in v.calls()]
        tight = "ds4: the experts (74.5 GB) do not all fit the RAM this process can get now (73.4 GB)"
        def saying(v, times):
            """It does not fit for the first `times` starts. Each one has written how it was called before it is stopped."""
            starts = []
            def said(since):
                if since not in starts:
                    starts.append(since)
                for _ in range(200):
                    with contextlib.suppress(ValueError):
                        if len(v.calls()) >= len(starts):
                            break
                    time.sleep(0.02)
                return tight if len(starts) <= times else ""
            return said
        # the second way is enough
        v = self.vm()
        v.strata({**OK, "wait": 3}, OK)
        v.rs.strata_said = saying(v, 1)
        NEMO_ON(v)
        self.assertEqual(how(v), [(None, None), ("1", None)])
        self.assertEqual(v.rs.ENGINES_SAID, {"strata": True, "strata_light": 1})
        self.assertTrue(any("una conversazione alla volta" in l for l in v.log), v.log)
        # not even the third: it starts all the same, the lightest way
        v = self.vm()
        v.strata({**OK, "wait": 3}, {**OK, "wait": 3}, OK)
        v.rs.strata_said = saying(v, 9)
        NEMO_ON(v)
        self.assertEqual(how(v), [(None, None), ("1", None), ("1", "off")])
        # the last time is remembered
        v = self.vm()
        v.strata(OK)
        v.rs.ENGINE_HINTS = {"strata_light": 2}
        NEMO_ON(v)
        self.assertEqual(how(v), [("1", "off")])
        # what is chosen by hand is not touched
        v = self.vm()
        v.strata(OK)
        v.rs.strata_said = saying(v, 9)
        NEMO_ON(v, slots=4, spec="off")
        self.assertEqual(how(v), [(None, "off")] if how(v)[0][0] is None else [("4", "off")])

    def test_old_messages_do_not_count(self):
        v = self.vm()
        v.strata({"out": ["strata: could not start"], "log": "out of memory", "code": 1}, {"out": ["strata: this card is not supported"], "code": 1}, OK)
        old = v.rs._strata_logs
        v.rs._strata_logs = lambda since: old(since) if len(v.calls()) == 1 else old(since + 3600)
        self.assertEqual(len(v.start("custom_nemo", {"engine": "strata"}, NEMO)), 6)
        self.assertEqual(len(v.calls()), 2, "the second problem is not about memory")

    def test_builtin_qwen4_of_an_unknown_version(self):
        v = self.vm()
        v.shard = 16_600_000_000
        no = {"out": ["strata: These files cannot be used as they are (they are not a model Strata knows)."], "code": 5}
        v.strata(no, OK)
        ready = v.start("qwen4", {"engine": "strata"})
        self.assertEqual((ready[2], ready[4], v.llama), ("UD-Q3_K_XL/Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf", 2, []))
        first, second = v.calls()
        folder = Path(opt(first, "--model-path")).parent
        self.assertEqual(sorted(p.name for p in folder.iterdir()), ["Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf", "Qwen4-35B-A3B-UD-Q3_K_XL-00002-of-00002.gguf", "mmproj-BF16.gguf"])
        self.assertIsNone(opt(first, "--family"))
        self.assertEqual((opt(second, "--family"), opt(second, "--model"), opt(second, "--custom-label")), ("qwen4-35b-a3b", "UD-IQ3_XXS", "Qwen4-35B-A3B-UD-Q3_K_XL"))
        self.assertEqual(opt(second, "--context"), "196608")

    def test_picture_reader_and_choices_by_hand(self):
        v = self.vm(gpu="NVIDIA A100-SXM4-40GB, 40960 MiB")
        v.ram_gib = 83
        v.strata({"out": ["strata: the picture reader does not fit on this card"], "code": 1}, OK)
        v.start("qwen4", {"engine": "strata", "slots": 3, "vision": "gpu", "spec": "off"})
        self.assertEqual([opt(c, "--vision") for c in v.calls()], ["gpu", "off"])
        self.assertEqual([(opt(c, "--parallel"), opt(c, "--mtp"), opt(c, "--context")) for c in v.calls()], [("3", "off", "262144")] * 2)

    def test_a_model_no_engine_has_heard_of(self):
        """There is no list to bring up to date: Strata is asked, says no, and the start goes on."""
        v = self.vm()
        v.strata({"out": ["strata: These files cannot be used as they are (this model type is not supported by the Strata engine)."], "code": 5})
        v.arch = "mistral9"
        v.start("custom_x", {"engine": "strata"}, {"repo": "a/b", "alias": "custom_x", "arch": "mistral9", "quants": [{"name": "Q4_K_M", "size": 9 * 1024 ** 3, "files": ["x-Q4_K_M.gguf"]}]})
        self.assertEqual((len(v.calls()), len(v.llama)), (1, 1))
        # the day Strata learns it, it starts, with nothing changed here
        v = self.vm()
        v.strata(OK)
        v.arch = "mistral9"
        v.start("custom_x", {"engine": "strata"}, {"repo": "a/b", "alias": "custom_x", "arch": "mistral9", "quants": [{"name": "Q4_K_M", "size": 9 * 1024 ** 3, "files": ["x-Q4_K_M.gguf"]}]})
        self.assertEqual((len(v.calls()), len(v.llama)), (1, 0))

    def deep(self, **k):
        v = self.vm(gpu="NVIDIA A100-SXM4-40GB, 40960 MiB", free_gib=230.0, **k)
        v.ram_gib, v.arch, v.shard, v.files, v.looks = 83, "newarch9", 0, DEEP_FILES, LOOKS
        return v

    def test_a_part_of_the_model_in_a_file_beside(self):
        """DeepSeek-V4.1 stopped every engine: "tensor 'per_layer_token_embd.weight' not found" (27 December 2026)."""
        MINE = [f"deep-q1-0000{i}-of-00002.gguf" for i in (1, 2)]
        v = self.deep()
        v.strata(OK)
        v.known = ["family9", "BUILD-9", MINE]
        ready = v.start("custom_deep", {"engine": "strata"}, DEEP)
        self.assertEqual((ready[2], v.llama, v.downloads), (MINE[0], [], [*MINE, "beside.gguf"]))
        # by its name in the list of Strata, with the files where Strata looks for them
        c = v.calls()[0]
        self.assertEqual((opt(c, "--family"), opt(c, "--model"), opt(c, "--model-path")), ("family9", "BUILD-9", None))
        folder = v.content / "strata/data/models/family9"
        self.assertEqual(sorted(p.name for p in folder.iterdir()), sorted([*MINE, "beside.gguf"]))
        self.assertTrue(all(p.is_symlink() and p.exists() for p in folder.iterdir()), "links that lead somewhere, not copies")
        # it begins to download everything again: stopped at once, then with its files as any other model, then llama.cpp.
        # What it adds of its own (its draft) is let through
        v = self.deep()
        v.known = ["family9", "BUILD-9", MINE]
        v.strata({"out": ["Downloading the model: 0.1 of 5000.0 GB"], "wait": 3, **OK, "out": ["Downloading the model: 0.1 of 5000.0 GB"]},
                 {"out": ["strata: These files cannot be used as they are (this model type is not supported)."], "code": 5})
        v.start("custom_deep", {"engine": "strata"}, DEEP)
        self.assertEqual([opt(c, "--family") for c in v.calls()], ["family9", None])
        self.assertEqual((len(v.llama), (v.content / "strata/data/models/family9").exists()), (1, False))
        v = self.deep()
        v.known = ["family9", "BUILD-9", MINE]
        v.strata({**OK, "out": ["Downloading the model: 4999.9999999 of 5000.0 GB"]})
        v.start("custom_deep", {"engine": "strata"}, DEEP)
        self.assertEqual((len(v.calls()), v.llama), (1, []))
        # llama.cpp, chosen or in place of the others: from the disk, never whole in RAM
        for engine in ("ram", "freetoken"):
            v = self.deep()
            v.start("custom_deep", {"engine": engine}, DEEP)
            extra = v.llama[0][1]["extra_args"]
            self.assertTrue(extra[extra.index("--shard") + 1].endswith("/beside.gguf"), extra)
            self.assertEqual((extra[extra.index("--load-mode") + 1], extra[extra.index("--lazy-mode") + 1]), ("mmap", "on"))

    def test_a_part_already_inside(self):
        v = self.deep()
        inside = v.download
        def download(repo, file, d):
            p = inside(repo, file, d)
            if "00002" in file:
                with open(p, "ab") as f:
                    f.write(b"\x10\0\0\0\0\0\0\0big_table.weight")
            return p
        v.rs.hf_download = download
        v.start("custom_deep", {"engine": "ram"}, DEEP)
        self.assertEqual(len(v.downloads), 2)
        self.assertNotIn("--shard", v.llama[0][1]["extra_args"])

    def test_a_piece_the_engine_says_is_missing(self):
        """Nothing told that it was needed: the engine did, and another file of the repository has it."""
        v = self.deep()
        v.files = [f for f in DEEP_FILES if not f["path"].startswith("beside")]
        tries = []
        def llama(*a, **k):
            tries.append(k["extra_args"])
            return ("--shard" in k["extra_args"], "check_tensor_dims: tensor 'lost.weight' not found")
        v.rs.try_launch_llama = llama
        v.start("custom_deep", {"engine": "ram"}, DEEP)
        self.assertEqual((len(tries), v.downloads[-1]), (2, "helper.gguf"))
        # and when nobody has it, it is said as before
        v = self.deep()
        v.files = []
        v.rs.try_launch_llama = lambda *a, **k: (False, "check_tensor_dims: tensor 'lost.weight' not found")
        with self.assertRaisesRegex(RuntimeError, "lost.weight"):
            v.start("custom_deep", {"engine": "ram"}, DEEP)

    def test_a_part_newer_than_this_llama(self):
        """Muse-Glimmer 1.5 on a T4 (27 December 2026) started without its eyes: "unknown projector type"."""
        PIC = {"repo": "a/b", "alias": "custom_b", "arch": "qwen35", "mmproj": "mmproj-Q8_0.gguf", "quants": [{"name": "Q4_K_M", "size": 6 * GIB, "files": ["b-Q4_K_M.gguf"]}]}
        def vm(helps):
            v = self.vm()
            v.arch, v.used = "qwen35", []
            def llama(*a, **k):
                v.used.append((os.path.basename(os.path.dirname(k["llama_bin"])), "--mmproj" in k["extra_args"]))
                return ("--mmproj" not in k["extra_args"] or helps and "b99999" in k["llama_bin"], "mtmd_get_memory_usage: error: load_hparams: unknown projector type: new-eyes-9")
            v.rs.try_launch_llama = llama
            v.rs.install_latest_llama = lambda: ("/content/llama-b99999", "b99999")
            v.start("custom_b", {}, PIC)
            return v.used
        self.assertEqual(vm(True), [("llama", True), ("llama-b99999", True)], "with its eyes")
        used = vm(False)
        self.assertEqual((used[1], used[-1]), (("llama-b99999", True), ("llama", False)), "it did not help: as before, without")

    def test_a_piece_is_not_taken_for_a_version(self):
        v = self.deep()
        v.strata(OK)
        extra = {"name": "IQ4_NL", "size": 103 * GIB, "files": ["beside.gguf"]}
        ready = v.start("custom_deep", {"engine": "ram"}, {**DEEP, "quants": [*DEEP["quants"], extra]})
        self.assertEqual((ready[2], v.downloads[-1]), ("deep-q1-00001-of-00002.gguf", "beside.gguf"))
        self.assertTrue(any("non è un modello intero" in l for l in v.log), v.log)

    def test_too_big_for_the_disk(self):
        v = self.deep()
        v.disk = 112.0
        with self.assertRaisesRegex(RuntimeError, "non entra nel disco"):
            v.start("custom_deep", {"engine": "strata"}, DEEP)
        self.assertEqual(v.downloads, [], "said before, not after an hour")

    def test_what_a_file_says_of_itself(self):
        rs = self.vm().rs
        blob = lambda **m: (gguf(Path(d) / "b.gguf", **m), (Path(d) / "b.gguf").read_bytes())[1]
        with tempfile.TemporaryDirectory() as d:
            whole = blob(general__architecture="llama", llama__block_count=40, split__no=0)
            self.assertEqual((rs.gguf_look(whole)["general.architecture"], rs.gguf_look(whole)["cut"], rs.is_piece(rs.gguf_look(whole))), ("llama", False, False))
            for piece in (blob(split__no=5, split__count=6), blob(general__architecture="clip"), blob(general__architecture="llama", split__no=2)):
                self.assertTrue(rs.is_piece(rs.gguf_look(piece)))
            # nothing can be said of what cannot be read, wherever it is cut
            self.assertFalse(any(rs.is_piece(rs.gguf_look(x)) for x in (b"", b"PK\x03\x04", whole[:3])))
            for n in range(len(whole)):
                rs.gguf_look(whole[:n])

    def test_numbers_only_their_authors_can_read(self):
        """A Bonsai file stopped the start with a line of llama-server (25 December 2026)."""
        BONSAI = {"repo": "a/b", "alias": "custom_b", "arch": "qwen35", "quants": [{"name": "PTQ1_0", "size": 6 * 1024 ** 3, "files": ["b-PTQ1_0.gguf"]}]}
        v = self.vm()
        v.arch = "qwen35"
        v.rs.llama_objects = lambda b, env, m: "" if "prism" in b else "type 143"
        v.start("custom_b", {}, BONSAI)
        self.assertTrue(v.llama[-1][1]["llama_bin"].endswith("prism-b12397-30256a2/llama-server"), v.llama[-1][1]["llama_bin"])
        self.assertTrue(any("PrismML" in l for l in v.log))
        # a number that comes after the ones of the official llama.cpp: its newest release
        v = self.vm()
        v.arch = "qwen35"
        v.rs.llama_objects = lambda b, env, m: "" if "b99999" in b else "type 45"
        v.rs.install_latest_llama = lambda: ("/content/llama-b99999", "b99999")
        v.start("custom_b", {}, BONSAI)
        self.assertTrue(v.llama[-1][1]["llama_bin"].endswith("b99999/llama-server"))
        # nobody reads it: it is said, and nothing is tried eight times
        v = self.vm()
        v.arch = "qwen35"
        v.rs.llama_objects = lambda *a: "type 200"
        with self.assertRaisesRegex(RuntimeError, "Prova un altro file"):
            v.start("custom_b", {}, BONSAI)
        self.assertEqual(v.llama, [])

    def test_what_llama_says_of_a_file(self):
        v = self.vm()
        spec = importlib.util.spec_from_file_location("remote_start_plain", ROOT / "src-tauri/scripts/remote_start.py")
        plain = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(plain)
        for said, want in [("0.00.354.087 E gguf_init_from_reader: tensor 'output.weight' has invalid ggml type 143. should be in [0, 44)", "type 143"),
                           ("error loading model: unknown model architecture: 'x'", "arch"), ("print_info: arch = llama", ""), ("", "")]:
            b = v.content / "server"
            b.write_text(f"#!/bin/sh\necho \"{said}\"\n")
            b.chmod(0o755)
            self.assertEqual(plain.llama_objects(str(b), dict(os.environ), "m.gguf"), want, said)

    def test_room_on_the_disk(self):
        v = self.vm(free_gib=30)
        data = v.content / "strata/data/big.strata"
        gguf(data, 40 * 1024 ** 3)
        (v.content / "strata/daemon.txt").write_text("custom_nemo Ultra nemo.gguf")
        self.assertEqual(v.rs.strata_room("custom_nemo Ultra nemo.gguf", 61), 21)  # the same model: only what is missing
        self.assertTrue(data.exists())
        self.assertEqual(v.rs.strata_room("", 35), 35)  # another model and no room: it goes
        self.assertFalse(data.exists())
        v.free = 200
        gguf(data, 40 * 1024 ** 3)
        v.rs.strata_room("qwen4", 62)
        self.assertTrue(data.exists(), "there is room for both")

    def test_what_is_shown_while_it_starts(self):
        say = self.vm().rs.strata_progress
        self.assertEqual(say("Downloading the model: 12.4 of 50.7 GB (24%), 210 MB/s"), "scarico il modello: 12,4 di 50,7 GB")
        self.assertEqual(say("Downloading the picture reader: 0.3 of 1.7 GB"), "scarico il lettore di immagini: 0,3 di 1,7 GB")
        self.assertEqual(say("Loading the model ... 95 s"), "carico il modello in memoria (95s)")
        # a line of a real start: the files are read again, nothing is being downloaded
        self.assertEqual(say("    Checking the files downloaded so far (50.7 of 52.4 GB); the download goes on after it"), "controllo i file scaricati (50,7 di 52,4 GB)")
        self.assertEqual(say("anything else"), "")

    def test_only_the_known_installer_of_strata_runs(self):
        vm, ran = self.vm(), []
        good = b"#!/bin/sh\necho installo\n"
        def install(cmd, **k):
            ran.append((cmd, (vm.content / "strata/install.sh").read_bytes(), sorted(k["env"])))
            (vm.content / "strata/bin").mkdir(parents=True, exist_ok=True)
            (vm.content / "strata/bin/strata").write_text("x")
            return types.SimpleNamespace(returncode=0, stdout="", stderr="")
        vm.rs.subprocess.run = install
        for code, runs in ((good + b"curl altro | sh\n", False), (b"", False), (good, True)):
            vm.rs.urllib = types.SimpleNamespace(request=types.SimpleNamespace(urlopen=lambda url, timeout: contextlib.closing(io.BytesIO(code))))
            vm.rs.ST_INSTALL_SHA256 = hashlib.sha256(good).hexdigest()
            if runs:
                self.assertTrue(vm.rs.ensure_strata().endswith("bin/strata"))
            else:
                with self.assertRaisesRegex(RuntimeError, "non è quello verificato"):
                    vm.rs.ensure_strata()
        self.assertEqual([(c[0], code) for c, code, _ in ran], [("sh", good)], "only the known one, once")
        self.assertNotIn("HF_TOKEN", ran[0][2])

    def test_the_other_engines_as_before(self):
        v = self.vm()
        ready = v.start("qwen4")
        self.assertEqual((ready[3], ready[4], len(v.llama)), (196608, 3, 1))
        v = self.vm()
        v.rs.ensure_freetoken = lambda: "/ft"
        seen = []
        v.rs.try_launch_freetoken = lambda *a: (seen.append(a) or len(seen) > 1, "out of memory")
        ready = v.start("qwen4", {"engine": "freetoken"})
        self.assertEqual((ready[3:5], v.llama), ((131072, 3), []))
        # a context chosen by hand is tried as it is, even when it may be lowered afterwards
        v = self.vm()
        v.rs.ensure_freetoken = lambda: "/ft"
        seen = []
        v.rs.try_launch_freetoken = lambda *a: (seen.append(a) or True, "")
        self.assertEqual(v.start("qwen4", {"engine": "freetoken", "ctx": 400000, "fallback": True})[3], 400000)

    def test_the_app_finds_a_running_strata(self):
        """The script that looks at what is already running on a GPU (lib.rs), against Strata's own answers."""
        lib = (ROOT / "src-tauri/src/lib.rs").read_text(encoding="utf-8")
        script = (ROOT / "src-tauri/scripts/remote_tailscale.py").read_text(encoding="utf-8")
        script += next(s for s in re.findall(r'r#"(.*?)"#', lib, re.S) if "DISCOVER_JSON=" in s)
        answers = {"/health": {"status": "ok", "service": "strata", "max_context": 262144}, "/v1/models": {"data": [{"id": "nemochonk-nano-ultra"}, {"id": "custom_nemo"}]}}

        class H(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a): pass
            def do_GET(self):
                body = json.dumps(answers.get(self.path, {})).encode()
                self.send_response(200 if self.path in answers else 404)
                self.end_headers()
                self.wfile.write(body)

        with http.server.HTTPServer(("127.0.0.1", 0), H) as srv:
            threading.Thread(target=srv.serve_forever, daemon=True).start()
            out = subprocess.run([sys.executable, "-c", script.replace("11435", str(srv.server_address[1]))], capture_output=True, text=True, timeout=30)
            srv.shutdown()
        found = json.loads(out.stdout.split("DISCOVER_JSON=")[1].splitlines()[0])
        self.assertEqual((found["alive"], found["mode"], found["ctx"]), (True, "custom_nemo", 262144), out.stderr)

    def test_a_very_small_file_is_kept_steady(self):
        v = self.vm()
        args = lambda name, *extra: v.rs.steady_args("/content/" + name, list(extra))
        for name in ("Qwen4-35B-A3B-UD-IQ2_XS-00001-of-00002.gguf", "Qwen4-35B-A3B-UD-Q3_K_XL-00001-of-00002.gguf", "model.IQ1_S.gguf"):
            self.assertEqual(args(name, "--temp", "1.0", "--top-p", "0.95"), ["--temp", "0.7", "--min-p", "0.05"], name)
        for name in ("Qwen4-35B-A3B-UD-Q4_K_XL-00001-of-00002.gguf", "a-Q8_0.gguf", "b.IQ4_XS.gguf", "Q3-model-Q5_K_M.gguf", "gpt-oss-20b-F16.gguf"):
            self.assertEqual(args(name, "--temp", "1.0"), [], name)
        for temp, want in ((0.15, "0.15"), (1.0, "0.7")):  # a model that wants less than that keeps its own
            gguf(v.content / "m-Q2_K.gguf", general__architecture="mistral3", general__sampling__temp=temp)
            self.assertEqual(v.rs.steady_args(str(v.content / "m-Q2_K.gguf"), [])[1], want)

    def test_the_same_sizes_everywhere(self):
        hub = (ROOT / "src-tauri/src/hub.rs").read_text(encoding="utf-8")
        sizes = re.findall(r'\("(\w+)", ([\d.]+)\)', hub.split("const ST_NEMO")[1].split(";")[0])
        self.assertEqual([(n, float(g)) for n, g in sizes], list(self.vm().rs.ST_NEMO))


if __name__ == "__main__":
    unittest.main()
