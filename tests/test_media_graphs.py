"""The work sent to ComfyUI, for every model and every way of working, up to the finished file (media_server.py)."""
import base64
import io
import json
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import media_server as M  # noqa: E402
from PIL import Image, ImageDraw  # noqa: E402

BOX = Path(tempfile.mkdtemp(prefix="daemon_graphs_"))
COMFY = M.ComfyServer(BOX)


def tearDownModule():
    COMFY.shutdown()
    shutil.rmtree(BOX, ignore_errors=True)
    for d in M.BOXES:
        shutil.rmtree(d, ignore_errors=True)


def png(w, h, paint=None, color=(40, 90, 200)):
    im = Image.new("RGB", (w, h), color)
    if paint:
        ImageDraw.Draw(im).rectangle(paint, fill=(255, 255, 255))
    b = io.BytesIO()
    im.save(b, format="PNG")
    return base64.b64encode(b.getvalue()).decode()


class Server:
    def __init__(self, model, vram=40960, **more):
        self.ns, self.calls = M.load(model, vram, COMFY, **more)
        self.info = self.calls["/api/v1/info"]("k")
        for what in self.ns["EXTRA_FILES"]:  # as if they were already there
            p = Path(self.ns["_extra_path"](what))
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b"x")

    def up(self, name="a.png", data=None, **more):
        return self.calls["/api/v1/upload"]({"name": name, "data_base64": data or png(900, 600), **more}, "k")["name"]

    def run(self, path="/api/v1/generate", **body):
        """→ (graph, file, what is written about it)"""
        n = len(COMFY.graphs)
        self.calls[path]({"prompt": "a red fox in the snow", "seed": 7, **body}, "k")
        for _ in range(600):
            p = self.calls["/api/v1/progress"]("k")
            if not p["running"]:
                break
            time.sleep(0.02)
        if not p["items"]:
            raise AssertionError(p["info"])
        item = p["items"][0]
        return COMFY.graphs[n] if len(COMFY.graphs) > n else None, Path(self.ns["OUT_DIR"], item["name"]), item


def types(g):
    return sorted(n["class_type"] for n in g.values())


def one(g, kind):
    return next(n["inputs"] for n in g.values() if n["class_type"] == kind)


class Loras(unittest.TestCase):
    """What a link to a LoRA leads to, and the two halves of a pair."""
    def setUp(self):
        self.s = Server("z_image")
        self.ns = self.s.ns

    def test_links(self):
        of = self.ns["_hf_lora"]
        for u in ("https://huggingface.co/a-b/c.d/blob/main/x/y%20z.safetensors?download=true", "a-b/c.d::x/y z.safetensors", "hf.co/a-b/c.d/resolve/main/x/y%20z.safetensors"):
            self.assertEqual(of(u), ("a-b/c.d", "x/y z.safetensors", "main"), u)
        self.assertIsNone(of("https://example.com/a/b.safetensors"))
        self.ns["_hf_json"] = lambda u: [{"type": "file", "path": p} for p in ("model.safetensors", "my_low_noise_lora.safetensors", "my_high_noise_lora.safetensors")]
        for u in ("https://huggingface.co/a/b", "a/b", "https://huggingface.co/a/b/tree/main"):
            self.assertEqual(of(u), ("a/b", "my_high_noise_lora.safetensors", "main"), u)

    def test_names(self):
        name = self.ns["_lora_file_name"]
        self.assertEqual(name("who/lcm-lora-sdxl", "pytorch_lora_weights.safetensors"), "lcm-lora-sdxl_pytorch_lora_weights.safetensors")
        self.assertEqual(name("who/pixel", "pytorch_lora_weights.comfyui.safetensors"), "pixel_pytorch_lora_weights.comfyui.safetensors")
        self.assertEqual(name("who/x", "d/orbit_style.safetensors"), "orbit_style.safetensors")

    def test_pairs(self):
        d = Path(self.ns["LORAS_DIR"])
        d.mkdir(parents=True, exist_ok=True)
        pairs = [("wan22_14b_i2v_orbit_high_noise.safetensors", "wan22_14b_i2v_orbit_low_noise.safetensors"), ("Style-HIGH-v1.safetensors", "Style-LOW-v1.safetensors")]
        for n in [*pairs[0], *pairs[1], "slow_flow.safetensors", "highlands.safetensors"]:
            (d / n).write_bytes(b"x")
        for hi, lo in pairs:
            self.assertEqual(self.ns["_halves"](hi), (hi, lo))
            self.assertEqual(self.ns["_halves"](lo), (hi, lo))
        self.assertEqual(self.ns["_halves"]("slow_flow.safetensors"), ("slow_flow.safetensors",) * 2)
        seen = self.ns["_list_loras"]()
        self.assertEqual([n for n in seen if "low" in n.lower() and "slow" not in n], [], "one for each pair")
        self.assertTrue({"slow_flow.safetensors", "highlands.safetensors", pairs[0][0], pairs[1][0]} <= set(seen))

    def test_words(self):
        d = Path(self.ns["LORAS_DIR"])
        d.mkdir(parents=True, exist_ok=True)
        (d / "px.safetensors").write_bytes(b"x")
        said = lambda **b: json.dumps(self.s.run(mode="t2i", width=1024, height=1024, **b)[0])
        self.assertIn("pixel art, a red fox", said(lora="px.safetensors", lora_words="pixel art"))
        self.assertEqual(said(lora="px.safetensors", lora_words="pixel art", prompt="a fox, Pixel Art").lower().count("pixel art"), 1)
        self.assertNotIn("pixel art", said(lora_words="pixel art"), "without the LoRA they say nothing")


class Graphs(unittest.TestCase):
    def linked(self, g, what):
        for k, n in g.items():
            for name, v in n["inputs"].items():
                if isinstance(v, list):
                    self.assertIn(str(v[0]), g, f"{what}: {n['class_type']}.{name} goes nowhere")
                    self.assertLess(v[1], 3, what)
        self.assertEqual(self.pruned(g), set(g), what)

    @staticmethod
    def pruned(g):
        ns = {}
        exec((M.SCRIPTS / "media_tools.py").read_text(), {"re": __import__("re")}, ns)
        return set(ns["pruned"](g))

    def pictures(self, part):
        for model in [m for m, (_, kind, _) in M.MODELS.items() if kind == "image"][part::4]:
            s = Server(model)
            photo, second = s.up(), s.up("b.png", png(500, 800, color=(200, 40, 40)))
            mask = s.up("m.png", png(900, 600, (300, 200, 420, 330), (0, 0, 0)), mask=True)
            z = next(z for z in s.info["sizes"] if z["aspect"] == "3:2" and (z["native"] or z["w"] * z["h"] > 3e6))
            for mode in s.info["caps"]["modes"]:
                with self.subTest(model=model, mode=mode):
                    body = {"mode": mode, "width": z["w"], "height": z["h"], "image": photo, "mask": mask}
                    if mode == "edit":
                        body.update(images=[photo, second], like_photo=True, prompt="put the hat of photo 2 on the fox of image 1")
                    g, f, item = s.run(**body)
                    self.linked(g, f"{model} {mode}")
                    refs = min(2, s.info["caps"]["refs"]) if mode == "edit" else 1 if mode == "inpaint" and s.info["caps"]["refs"] else 0
                    seen = sum(t in ("ReferenceLatent",) for t in types(g)) or sum("image" in k for n in g.values() if n["class_type"].startswith(("TextEncodeQwen", "MiniMaxH3Image")) for k in n["inputs"])
                    self.assertEqual(seen > 0, refs > 0, types(g))
                    if mode == "inpaint":
                        self.assertIn("SetLatentNoiseMask", types(g))
                        im = Image.open(f)
                        self.assertEqual(im.size, (900, 600), "the photo keeps its size")
                        self.assertEqual((im.getpixel((5, 5)), im.getpixel((360, 265))[0] > 200), ((40, 90, 200), True), "only the painted part is new")
                    else:
                        self.assertEqual(Image.open(f).size, (item["width"], item["height"]))
                        want = (z["w"], z["h"])
                        self.assertTrue(all(abs(a - b) <= s.info["size_step"] for a, b in zip((item["width"], item["height"]), want)), (item, want))

    def test_pictures_in_every_way_1(self): self.pictures(0)
    def test_pictures_in_every_way_2(self): self.pictures(1)
    def test_pictures_in_every_way_3(self): self.pictures(2)
    def test_pictures_in_every_way_4(self): self.pictures(3)

    def test_every_video_model(self):
        for model, (name, kind, d) in M.MODELS.items():
            if kind != "video":
                continue
            s = Server(model)
            c, photo = s.info["caps"], s.up()
            z = min(s.info["sizes"], key=lambda z: z["w"] * z["h"])
            for mode in c["modes"]:
                with self.subTest(model=model, mode=mode):
                    g, f, item = s.run(mode=mode, width=z["w"], height=z["h"], seconds=2, image=photo)
                    self.linked(g, f"{model} {mode}")
                    self.assertEqual((item["width"], item["height"], item["fps"]), (z["w"], z["h"], c["fps"]))
                    self.assertAlmostEqual(item["length"], 2, delta=0.4)
            if c["last_frame"]:
                with self.subTest(model=model, mode="last"):
                    g, f, _ = s.run(mode="i2v", width=z["w"], height=z["h"], seconds=2, image=photo, last_image=s.up("z.png", png(600, 600)))
                    self.linked(g, model)
                    self.assertTrue(any(t in ("WanFirstLastFrameToVideo", "LTXVAddGuide") for t in types(g)) or "last_frame" in one(g, "MiniMaxH3ImageToVideo"), types(g))

    def test_ltx_makes_big_frames_in_two_passes(self):
        for vram, w, h in ((40960, 2560, 1408), (81920, 3840, 2176), (23034, 1920, 1088)):
            s = Server("ltx2", vram)
            self.assertIn((w, h), {(z["w"], z["h"]) for z in s.info["sizes"]})
            g, _, item = s.run(mode="t2v", width=w, height=h, seconds=1, fps=48)
            self.linked(g, "ltx2")
            small = one(g, "EmptyLTXVLatentVideo")
            self.assertEqual((small["width"], small["height"], small["length"] % 8, small["width"] % 32, small["height"] % 32), (w // 2, h // 2, 1, 0, 0))
            self.assertEqual((item["width"], item["height"], item["fps"]), (w, h, 48))
            self.assertEqual(one(g, "LatentUpscaleModelLoader")["model_name"], "ltx-2.3-spatial-upscaler-x2-1.1.safetensors")
        small = Server("ltx2").run(mode="t2v", width=960, height=544, seconds=1)[0]
        self.assertNotIn("LTXVLatentUpsampler", types(small))
        whole = Server("ltx2:dev").run(mode="t2v", width=1920, height=1088, seconds=1)[0]
        self.assertNotIn("LTXVLatentUpsampler", types(whole))

    def test_a_missing_upsampler_does_not_stop_720p(self):
        s = Server("ltx2")
        Path(s.ns["_extra_path"]("ltx2.3")).unlink()
        def no(_): raise RuntimeError("non scaricato")
        s.ns["_get_extra"] = no
        g, _, item = s.run(mode="t2v", width=1280, height=704, seconds=1)
        self.assertEqual((item["width"], "LTXVLatentUpsampler" in types(g)), (1280, False))
        with self.assertRaises(AssertionError) as e:
            s.run(mode="t2v", width=1920, height=1088, seconds=1)
        self.assertIn("non scaricato", str(e.exception))

    def test_a_clip_goes_on(self):
        for model, skip in (("ltx2", 9), ("wan22_5b", 1)):
            s = Server(model)
            z = min(s.info["sizes"], key=lambda z: z["w"] * z["h"])
            _, first, a = s.run(mode="t2v", width=z["w"], height=z["h"], seconds=2)
            g, f, b = s.run(continue_from=first.name, width=z["w"], height=z["h"], seconds=2)
            self.linked(g, model)
            self.assertEqual("LoadVideo" in types(g), skip == 9)
            self.assertAlmostEqual(b["length"], a["length"] * 2 - skip / a["fps"], delta=0.15)
            self.assertEqual((b["width"], b["height"]), (z["w"], z["h"]))
            alone = s.run(continue_from=first.name, width=z["w"], height=z["h"], seconds=2, join=False)[2]
            self.assertAlmostEqual(alone["length"], a["length"], delta=0.1)
        with self.assertRaises(M.Stop):
            Server("wan_t2v").run(continue_from="x.mp4")

    def test_bigger_and_smoother(self):
        s = Server("sdxl")
        g, f, item = s.run(mode="t2i", width=1024, height=1024, enlarge=4)
        self.linked(g, "enlarge")
        w = Server("ltx2:dev").ns["loaders"]({"1": {"class_type": "UNETLoader", "inputs": {"unet_name": "x"}}, "16": {"class_type": "LoraLoaderModelOnly", "inputs": {"model": ["1", 0], "lora_name": "l"}}, "9": {"class_type": "KSampler", "inputs": {"model": ["16", 0]}}})
        self.assertEqual((set(w), w["keep_16"]["inputs"]["model"]), ({"keep_1", "keep_16"}, ["keep_1", 0]))
        self.assertEqual((item["width"], item["height"], item["opts"]["base"], item["opts"]["enlarge"]), (4096, 4096, [1024, 1024], 4))
        g, f2, again = s.run("/api/v1/finish", name=s.up("c.png", png(700, 500)), enlarge=2, meta={"prompt": "the old one", "seed": 3})
        self.assertEqual((again["width"], again["height"], again["prompt"], again["seed"]), (1400, 1000, "the old one", 3))
        self.assertEqual([n for n in types(g) if n == "CheckpointLoaderSimple"], ["CheckpointLoaderSimple"], "the model is named, so ComfyUI keeps it")
        with self.assertRaises(M.Stop) as e:
            s.run("/api/v1/finish", name=f.name, enlarge=2)
        self.assertIn("4K", str(e.exception))
        v = Server("wan22_5b")
        z = min(v.info["sizes"], key=lambda z: z["w"] * z["h"])
        g, clip, item = v.run(mode="t2v", width=z["w"], height=z["h"], seconds=1, enlarge=2, smooth=2)
        self.linked(g, "video")
        self.assertEqual((item["width"], item["height"], item["fps"]), (z["w"] * 2, z["h"] * 2, 48))
        self.assertNotIn("SaveVideo", types(g))
        self.assertEqual(one(g, "UpscaleModelLoader")["model_name"], "realesr-general-x4v3.pth")
        g, _, item = v.run("/api/v1/finish", name=clip.name, smooth=2)
        self.assertEqual((types(g), item["fps"]), (["CLIPLoader", "DaemonFinish", "FrameInterpolationModelLoader", "UNETLoader", "VAELoader"], 96))
        # a clip of another device comes up first
        up = v.up("my.mp4", base64.b64encode(clip.read_bytes()).decode())
        self.assertTrue(up.startswith("clip_"))
        self.assertEqual(v.run("/api/v1/finish", name=up, enlarge=2)[2]["width"], min(4096, z["w"] * 4))

    def test_requests_that_cannot_work(self):
        s = Server("flux_dev:kontext")
        for body, words in (({"mode": "t2i"}, "immagine di partenza"), ({"mode": "edit"}, "Scegli prima"), ({"mode": "inpaint", "image": s.up()}, "Colora prima")):
            with self.assertRaises(M.Stop) as e:
                s.run(**body)
            self.assertIn(words, str(e.exception))
        self.assertIn("ReferenceLatent", types(s.run(mode="i2i", image=s.up())[0]), "an older app asks i2i")
        w = Server("sdxl", 15360)
        item = w.run(mode="t2i", width=5000, height=5000)[2]
        self.assertLessEqual(item["width"] * item["height"], 1.7 * 1024 * 1024)
        with self.assertRaises(M.Stop):
            Server("wan_t2v").run(mode="i2v", image="a.png")

    def test_too_much_for_the_card_is_done_smaller(self):
        s = Server("ltx2", 23034)
        w, h = s.ns["_shrink_size_for_oom"]((1920, 1088), ())
        self.assertTrue(w % 64 == 0 and h % 64 == 0 and abs(w / h - 1920 / 1088) < 0.12 and w * h < 1920 * 1088, (w, h))
        self.assertEqual(Server("sdxl").ns["_shrink_size_for_oom"]((1024, 1024), ()), (832, 832))

    def test_names_of_the_photos(self):
        ns = {}
        exec((M.SCRIPTS / "media_caps.py").read_text(), ns)
        f = ns["name_pictures"]
        self.assertEqual(f("put the hat of photo 2 on image 1", "minimax_h3_image"), "put the hat of <Picture 2> on <Picture 1>")
        self.assertEqual(f("the person of the second one, image 1", "flux3"), "the person of the second one, <ref_image_0>")
        self.assertEqual(f("metti la foto 2 dietro", "qwen_image"), "metti la Picture 2 dietro")
        self.assertEqual(f("<Picture 1> with 3 images and photo 12", "minimax_h3_image"), "<Picture 1> with 3 images and photo 12")

    def test_the_part_to_redo(self):
        ns = {}
        exec((M.SCRIPTS / "media_caps.py").read_text(), ns)
        px = 1024 * 1024
        for size, box in (((4000, 3000), (1900, 1400, 1980, 1480)), ((4000, 3000), (0, 0, 60, 60)), ((800, 600), (100, 100, 700, 500)), ((500, 3000), (10, 2900, 490, 3000)), ((64, 64), (0, 0, 64, 64))):
            x0, y0, x1, y1 = ns["crop_box"](size, box, px)
            self.assertTrue(0 <= x0 <= box[0] and 0 <= y0 <= box[1] and box[2] <= x1 <= size[0] and box[3] <= y1 <= size[1], (size, box, (x0, y0, x1, y1)))
        x0, y0, x1, y1 = ns["crop_box"]((4000, 3000), (1900, 1400, 1980, 1480), px)
        self.assertTrue(330 <= x1 - x0 <= 700, "a detail is not enlarged too much")


if __name__ == "__main__":
    unittest.main()
