"""Video sizes offered per model and GPU (gradio_ui.py), without starting the server."""
import unittest
from pathlib import Path

SRC = (Path(__file__).resolve().parent.parent / "src-tauri/scripts/gradio_ui.py").read_text(encoding="utf-8")
CODE = SRC[SRC.index("_VIDEO_TIER_NAMES ="):SRC.index("def _video_allowed()")]


def formats(arch, vram):
    ns = {"_ARCH": arch, "_VRAM": vram}
    exec(CODE, ns)
    return ns["_video_formats"](), ns["_video_step"]()


class VideoFormats(unittest.TestCase):
    def test_sides_and_labels(self):
        for arch in ("ltx2", "ltxv", "wan22_5b", "wan_t2v", "wan_i2v", "hunyuan_video", "hunyuan_video15", "minimax_h3", "diffusers_video"):
            for vram in (15000, 23034, 40000):
                f, step = formats(arch, vram)
                self.assertTrue(f)
                self.assertTrue(all(z["w"] % step == 0 and z["h"] % step == 0 for z in f), arch)
                self.assertEqual(len({(z["w"], z["h"]) for z in f}), len(f), arch)

    def test_ltx_is_not_held_at_480p(self):
        self.assertIn((1920, 1088), {(z["w"], z["h"]) for z in formats("ltx2", 23034)[0]})
        self.assertIn((1280, 704), {(z["w"], z["h"]) for z in formats("ltx2", 15000)[0]})
        self.assertNotIn((1280, 720), {(z["w"], z["h"]) for z in formats("hunyuan_video", 23034)[0]})


if __name__ == "__main__":
    unittest.main()
