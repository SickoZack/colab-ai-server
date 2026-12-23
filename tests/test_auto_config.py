"""The automatic configuration on the VM: conversation cache and context of every kind of model.
The same cases are checked in gguf.rs (cache_of_every_kind_of_model): app and VM must agree."""
import importlib.util
import json
import os
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
os.environ["COLAB_API_KEY"] = "test-only-" * 4
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("remote_start", ROOT / "src-tauri/scripts/remote_start.py")
rs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rs)
CASES = json.loads((ROOT / "tests/kv_cases.json").read_text(encoding="utf-8"))


def meta_of(case):
    return {"general.architecture": case["arch"], **{f"{case['arch']}.{k}": v for k, v in case["meta"].items()}}


class AutoConfig(unittest.TestCase):
    def test_cache_of_every_kind_of_model(self):
        for case in CASES:
            with self.subTest(case["name"]):
                s = rs.kv_shape(meta_of(case))
                self.assertEqual([s["elems"], s["swa"], s["window"], s["attn_layers"]], case["expect"])

    def test_context_fits_next_to_the_weights(self):
        for case in CASES:
            for vram_mb in (15360, 23034, 40960, 81920):
                with self.subTest(case["name"], vram=vram_mb):
                    meta = {**meta_of(case), f"{case['arch']}.context_length": 1048576}
                    weights = vram_mb / 1024 * 0.6
                    steps, _ = rs.custom_ctx_candidates(meta, weights, 0.0, vram_mb)
                    s, ctx = rs.kv_shape(meta), steps[0][0]
                    cells = s["window"] * rs.parallel_slots_for(vram_mb) + 512
                    used = weights + 1 + 0.06 * weights + (s["elems"] * ctx + s["swa"] * cells) * 1.0625 / 1024 ** 3
                    self.assertLessEqual(used, vram_mb / 1024 + 0.05)
                    self.assertGreaterEqual(ctx, 8192)

    def test_empty_header_does_not_crash(self):
        steps, _ = rs.custom_ctx_candidates({}, 8.0, 0.0, 15360)
        self.assertGreaterEqual(steps[0][0], 4096)

    def test_same_size_same_version_as_the_app(self):
        q = [{"name": n, "size": 10 * 1024 ** 3, "files": [n]} for n in ("BF16", "F16")]
        self.assertEqual(rs.custom_pick_quant(q, 40960)["name"], "F16")

    def test_reason_of_a_failed_start(self):
        oom = "0.05.1 E ggml_backend_cuda_buffer_type_alloc_buffer: failed to allocate CUDA0 buffer\nwarnings.warn('resource_tracker: x')\n0.05.960.794 E srv  server_run_i: exiting due to model loading error"
        self.assertIn("failed to allocate CUDA0", rs.failure_reason(oom))
        self.assertIn("unknown model architecture", rs.failure_reason("error loading model: unknown model architecture: 'x'\n/content/llama-server(+0x2305)[0x58]"))
        self.assertTrue(rs.failure_reason(""))


if __name__ == "__main__":
    unittest.main()
