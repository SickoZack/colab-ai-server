"""Sizes, length and controls offered for each model and GPU (media_caps.py), without starting the server."""
import math
import unittest
from pathlib import Path

NS = {}
exec((Path(__file__).resolve().parent.parent / "src-tauri/scripts/media_caps.py").read_text(encoding="utf-8"), NS)
T4, L4, A100, H100 = 15360, 23034, 40960, 81920


def sizes(arch, vram):
    return {(z["w"], z["h"]) for z in NS["video_formats"](arch, vram)}


def pictures(arch, vram, name="", default=(1024, 1024)):
    lim = NS["image_limits"](arch, name, vram, default)
    return lim, NS["image_sizes"](lim)


class VideoFormats(unittest.TestCase):
    def test_sides_and_labels(self):
        for arch in (*NS["_VIDEO_CARD"], "diffusers_video"):
            for vram in (T4, L4, A100, H100):
                f, step = NS["video_formats"](arch, vram), NS["video_step"](arch)
                self.assertTrue(f)
                self.assertTrue(all(z["w"] % step == 0 and z["h"] % step == 0 for z in f), arch)
                self.assertEqual(len({(z["w"], z["h"]) for z in f}), len(f), arch)

    def test_each_model_up_to_its_own_limit(self):
        self.assertIn((1920, 1088), sizes("ltx2", T4))
        self.assertIn((2560, 1408), sizes("ltx2", L4))  # half of it is on the grid too
        self.assertIn((3840, 2176), sizes("ltx2", H100))
        self.assertIn((1344, 768), sizes("minimax_h3", A100))
        self.assertNotIn((1920, 1088), sizes("minimax_h3", H100))
        self.assertNotIn((1280, 720), sizes("hunyuan_video", L4))

    def test_length_and_frames(self):
        self.assertEqual(NS["video_seconds"]("ltx2", 24, A100), [1, 20, 5])
        self.assertEqual(NS["video_seconds"]("ltx2", 50, A100), [1, 10, 5])
        self.assertEqual(NS["video_seconds"]("wan_t2v", 16, A100)[1], 5)
        self.assertEqual(NS["video_seconds"]("minimax_h3", 24, A100)[1], 15)
        self.assertEqual(NS["frames_for"]("minimax_h3", 5, 24), 124)
        self.assertEqual(NS["frames_for"]("wan_t2v", 5, 16), 81)
        self.assertEqual(NS["frames_for"]("ltx2", 5, 24), 121)
        for arch in NS["_VIDEO_CARD"]:
            every, plus = NS["_VIDEO_CARD"][arch][3]
            for s in (1, 2.5, 5, 9):
                self.assertEqual((NS["frames_for"](arch, s, 24) - plus) % every, 0)
        self.assertEqual(NS["video_fps"]("ltx2", 24), [24, 25, 30, 48, 50])
        self.assertTrue(NS["takes_last_frame"]("wan_i2v", "wan2.2_i2v_high") and not NS["takes_last_frame"]("wan_i2v", "wan2.1_i2v_480p"))


class Pictures(unittest.TestCase):
    def test_native_and_largest(self):
        for arch, vram, name, big in (("minimax_h3_image", H100, "", 4096), ("minimax_h3_image", L4, "", 2048), ("qwen_image21", A100, "", 2048), ("flux2_dev", A100, "", 2048), ("krea2", A100, "krea2_turbo", 2048),
                                      ("krea2", A100, "krea2_raw", 1024), ("z_image", L4, "", 2048), ("flux_dev", L4, "", 1440), ("sdxl", T4, "", 1280), ("sd15", T4, "", 768), ("qwen_image", A100, "", 1328)):
            lim, l = pictures(arch, vram, name)
            square = max(z["w"] for z in l if z["aspect"] == "1:1")
            self.assertAlmostEqual(square, big, delta=lim["step"], msg=f"{arch} {vram} {lim}")

    def test_every_size_is_on_the_grid_and_inside_the_limits(self):
        for arch in NS["_IMAGE_CARD"]:
            for vram in (T4, L4, A100, H100):
                lim, l = pictures(arch, vram)
                self.assertEqual(len({z["aspect"] for z in l}), 10, arch)
                for z in l:
                    self.assertTrue(z["w"] % lim["step"] == 0 and z["h"] % lim["step"] == 0, (arch, z))
                    self.assertLess(z["w"] * z["h"], lim["max_px"] * 1.12 + 1, (arch, vram, z))
                for a in {z["aspect"] for z in l}:
                    self.assertEqual(sum(z["native"] for z in l if z["aspect"] == a), 1, (arch, a))
        wide = next(z for z in pictures("sdxl", A100)[1] if z["aspect"] == "16:9" and z["native"])
        self.assertEqual((wide["w"], wide["h"]), (1344, 768))

    def test_only_the_controls_that_do_something(self):
        c = lambda arch, d, name="", vram=A100: NS["image_controls"](arch, name, d, {}, vram, True)
        turbo = c("z_image", {"steps": 8, "cfg": 1.0, "distilled": True, "shift": 3.0})
        self.assertEqual((turbo["cfg"], turbo["negative"], turbo["steps"], turbo["shift"]), (None, False, [1, 16, 8], [0.5, 12.0, 3.0]))
        dev = c("flux_dev", {"steps": 24, "cfg": 3.5, "shift": 1.15})
        self.assertEqual((dev["cfg_name"], dev["cfg"], dev["negative"], dev["shift"]), ("Guida", [1.0, 10.0, 3.5], False, None))
        xl = c("sdxl", {"steps": 25, "cfg": 6.5})
        self.assertEqual((xl["cfg"], xl["negative"], xl["steps"], xl["refs"]), ([1.0, 20.0, 6.5], True, [4, 60, 25], 0))
        self.assertEqual(c("minimax_h3_image", {"steps": 6, "cfg": 1.0})["cfg"], None)

    def test_which_models_change_a_picture_with_words(self):
        e = NS["edits_with_words"]
        self.assertEqual([e("qwen_image", "qwen_image_edit_2511_fp8"), e("qwen_image", "Qwen-Image-Edit"), e("qwen_image", "qwen_image_2512"), e("flux_dev", "flux1-dev-kontext"), e("flux_dev", "flux1-dev"),
                          e("flux2_dev", "x"), e("sdxl", "sdxl edit"), e("longcat_image", "longcat_image_edit")], [3, 1, 0, 2, 0, 4, 0, 1])

    def test_enlarged(self):
        f = NS["final_size"]
        self.assertEqual((f(1024, 1024, 2), f(1024, 1024, 4), f(1344, 768, 4), f(1920, 1088, 2)), ((2048, 2048), (4096, 4096), (4096, 2340), (3840, 2176)))
        self.assertTrue(math.isclose(4096 / 2340, 1344 / 768, rel_tol=0.01))


if __name__ == "__main__":
    unittest.main()
