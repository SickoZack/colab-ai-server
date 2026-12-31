# What the models do besides a picture from words: change a photo as told, redo the painted part of it, end a clip on a
# chosen frame, go on from a clip already made, come out bigger and smoother. Pieces of ComfyUI graphs, written after
# ComfyUI's documentation and official workflows (docs.comfy.org, github.com/Comfy-Org/workflow_templates, MIT).
# It goes between media_caps.py and gradio_ui.py and uses nothing of the machine, except where it says so.
import json
import os
import subprocess

# Small files fetched the first time they are needed: what for → (folder of ComfyUI, address, MB)
EXTRA_FILES = {
    "enlarge": ("upscale_models", "https://huggingface.co/Comfy-Org/Real-ESRGAN_repackaged/resolve/main/RealESRGAN_x4plus.safetensors", 67),
    "enlarge_video": ("upscale_models", "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesr-general-x4v3.pth", 5),
    "smooth": ("frame_interpolation", "https://huggingface.co/Comfy-Org/frame_interpolation/resolve/main/frame_interpolation/rife_v4.26.safetensors", 23),
    "ltx2.0": ("latent_upscale_models", "https://huggingface.co/Lightricks/LTX-2/resolve/main/ltx-2-spatial-upscaler-x2-1.0.safetensors", 996),
    "ltx2.3": ("latent_upscale_models", "https://huggingface.co/Lightricks/LTX-2.3/resolve/main/ltx-2.3-spatial-upscaler-x2-1.1.safetensors", 996),
    "ltx2.5": ("latent_upscale_models", "https://huggingface.co/Lightricks/LTX-2.5/resolve/main/latent_upscale_models/ltx-2.5-latent-spatial-upscaler-x2-bf16-1.0.safetensors", 996),
}


def extra_name(what: str) -> str:
    return os.path.basename(EXTRA_FILES[what][1])


# ------------------------------------------------------------------------------------------------ pictures
def _scaled(g: dict, nid: str, picture: dict, size: tuple[int, int]) -> list:
    """The uploaded picture, at the size asked (center crop only when the shape is another one)."""
    g[nid] = {"class_type": "LoadImage", "inputs": {"image": picture["file"]}}
    if (picture["w"], picture["h"]) == tuple(size):
        return [nid, 0]
    g[nid + "s"] = {"class_type": "ImageScale", "inputs": {"image": [nid, 0], "upscale_method": "lanczos", "width": size[0], "height": size[1], "crop": "center"}}
    return [nid + "s", 0]


def add_references(g: dict, arch: str, name: str, refs: list[dict], clip: list, vae: list, prompt: str, negative: str,
                   size: tuple[int, int], step: int, one_pass: bool) -> tuple[list, list, list | None]:
    """The photos the model has to look at while it follows the prompt → (positive, negative, latent or None).
    `refs`: [{"file": name in ComfyUI, "w": 1200, "h": 800}], the first one is the photo to change."""
    w, h = size
    most = 1.0 if len(refs) > 1 else 4.2
    pics = [_scaled(g, f"r{i}", p, ref_size(p["w"], p["h"], w, h, step, most if i == 0 else 1.0)) for i, p in enumerate(refs)]
    prompt = name_pictures(prompt, arch)

    if arch == "qwen_image21":
        inp = {"clip": clip, "vae": vae, "prompt": prompt, "negative_prompt": negative or "", "resolution": 0}
        inp.update({f"images.image_{i + 1}": p for i, p in enumerate(pics)})
        g["5"] = {"class_type": "TextEncodeQwenImage21", "inputs": inp}
        same = ref_size(refs[0]["w"], refs[0]["h"], w, h, step, most) == (w, h)
        return ["5", 0], ["5", 1], ["5", 2] if same else None

    if arch == "minimax_h3_image":
        inp = {"clip": clip, "vae": vae, "prompt": prompt, "width": w, "height": h}
        inp.update({f"images.image_{i}": p for i, p in enumerate(pics)})
        g["5"] = {"class_type": "MiniMaxH3ImageConditioning", "inputs": inp}
        g["6"] = {"class_type": "ConditioningZeroOut", "inputs": {"conditioning": ["5", 0]}}
        return ["5", 0], ["6", 0], ["5", 1]

    if arch in ("qwen_image", "longcat_image"):  # the text encoder looks at the photos too
        low = name.lower()
        many = arch == "qwen_image" and edits_with_words(arch, name) > 1
        for nid, text in (("5", prompt), ("6", negative or "")):
            inp = {"clip": clip, "vae": vae, "prompt": text}
            inp.update({f"image{i + 1}": p for i, p in enumerate(pics[:3])} if many else {"image": pics[0]})
            g[nid] = {"class_type": "TextEncodeQwenImageEditPlus" if many else "TextEncodeQwenImageEdit", "inputs": inp}
        how = "index" if arch == "longcat_image" else "index_timestep_zero" if re.search(r"25[-_]?11", low) else ""
        if not how:
            return ["5", 0], ["6", 0], None
        for nid in ("5", "6"):
            g[nid + "m"] = {"class_type": "FluxKontextMultiReferenceLatentMethod", "inputs": {"conditioning": [nid, 0], "reference_latents_method": how}}
        return ["5m", 0], ["6m", 0], None

    # Flux Kontext, Flux.2, Flux.3, Ideogram: the photos are added to the conditioning, one after the other
    g["5"] = {"class_type": "CLIPTextEncode", "inputs": {"clip": clip, "text": prompt}}
    g["6"] = {"class_type": "ConditioningZeroOut", "inputs": {"conditioning": ["5", 0]}} if one_pass else {"class_type": "CLIPTextEncode", "inputs": {"clip": clip, "text": negative or ""}}
    if arch == "flux_dev" and len(pics) > 1:  # Kontext knows one picture: two go side by side
        g["rj"] = {"class_type": "ImageStitch", "inputs": {"image1": pics[0], "direction": "right", "match_image_size": True, "spacing_width": 0, "spacing_color": "white", "image2": pics[1]}}
        pics = [["rj", 0]]
    pos, neg = ["5", 0], ["6", 0]
    for i, p in enumerate(pics):
        g[f"r{i}e"] = {"class_type": "VAEEncode", "inputs": {"pixels": p, "vae": vae}}
        g[f"r{i}p"] = {"class_type": "ReferenceLatent", "inputs": {"conditioning": pos, "latent": [f"r{i}e", 0]}}
        g[f"r{i}n"] = {"class_type": "ReferenceLatent", "inputs": {"conditioning": neg, "latent": [f"r{i}e", 0]}}
        pos, neg = [f"r{i}p", 0], [f"r{i}n", 0]
    return pos, neg, None


def add_repaint(g: dict, model: list, vae: list, picture: str, mask: str, batch: int) -> tuple[list, list]:
    """Only the painted part (white in `mask`) is made again → (model, latent). Both files have the size of the canvas."""
    g["17"] = {"class_type": "LoadImage", "inputs": {"image": picture}}
    g["19"] = {"class_type": "VAEEncode", "inputs": {"pixels": ["17", 0], "vae": vae}}
    g["20"] = {"class_type": "RepeatLatentBatch", "inputs": {"samples": ["19", 0], "amount": batch}}
    g["m1"] = {"class_type": "LoadImage", "inputs": {"image": mask}}
    g["m2"] = {"class_type": "ImageToMask", "inputs": {"image": ["m1", 0], "channel": "red"}}
    g["m3"] = {"class_type": "SetLatentNoiseMask", "inputs": {"samples": ["20", 0], "mask": ["m2", 0]}}
    g["m4"] = {"class_type": "DifferentialDiffusion", "inputs": {"model": model, "strength": 1.0}}  # soft edges
    return ["m4", 0], ["m3", 0]


def repaint_files(photo: str, mask: str, px: int, step: int, folder: str) -> dict:
    """Cuts out of the photo the part to work on, with its mask, at the size of the model. → files, size and where it goes back."""
    from PIL import Image, ImageFilter, ImageOps
    with Image.open(photo) as im:
        full = ImageOps.exif_transpose(im).convert("RGB")
    with Image.open(mask) as im:
        paint = im.convert("L").resize(full.size, Image.Resampling.BILINEAR).point(lambda v: 255 if v > 90 else 0)
    box = paint.getbbox()
    if not box:
        raise ValueError("Colora prima la zona da cambiare.")
    area = crop_box(full.size, box, px)
    cw, ch = area[2] - area[0], area[3] - area[1]
    w, h = _fit(cw, ch, px, step)
    part, zone = full.crop(area).resize((w, h), Image.Resampling.LANCZOS), paint.crop(area).resize((w, h), Image.Resampling.BILINEAR)
    grow = max(5, min(61, int(min(w, h) * 0.035) | 1))  # wide enough to melt light and colour with what is around
    wide = zone.filter(ImageFilter.MaxFilter(grow)).filter(ImageFilter.GaussianBlur(grow / 2))
    out = {"size": (w, h), "area": area, "photo": photo, "part": os.path.join(folder, "repaint_part.png"), "zone": os.path.join(folder, "repaint_zone.png")}
    part.save(out["part"])
    wide.convert("RGB").save(out["zone"])
    return out


def put_back(result: str, work: dict) -> None:
    """The part made again goes back in its place, with a soft edge: the rest of the photo stays the original, pixel by pixel."""
    from PIL import Image, ImageOps
    x0, y0, x1, y1 = work["area"]
    with Image.open(work["photo"]) as im:
        full = ImageOps.exif_transpose(im).convert("RGB")
    with Image.open(result) as im:
        new = im.convert("RGB").resize((x1 - x0, y1 - y0), Image.Resampling.LANCZOS)
    with Image.open(work["zone"]) as im:
        soft = im.convert("L").resize((x1 - x0, y1 - y0), Image.Resampling.BILINEAR)
    full.paste(new, (x0, y0), soft)
    full.save(result)


# ------------------------------------------------------------------------------------------------ out of the model
def finish_graph(wf: dict, size: tuple[int, int], scale: float, times: int) -> tuple[int, int]:
    """Bigger and smoother than the model makes it: the end of the graph is changed. → size of the file."""
    big = final_size(*size, scale) if scale > 1 else tuple(size)
    for nid, n in list(wf.items()):
        if n["class_type"] == "SaveImage" and scale > 1:
            n["inputs"]["images"] = _enlarge(wf, n["inputs"]["images"], big)
        elif n["class_type"] == "CreateVideo" and (scale > 1 or times > 1):
            for k in [k for k, s in wf.items() if s["class_type"] == "SaveVideo"]:
                del wf[k]
            wf[nid] = _finish_video(wf, big, float(n["inputs"]["fps"]), scale, times, {k: n["inputs"][k] for k in ("images", "audio") if k in n["inputs"]})
    return big


def _enlarge(wf: dict, picture: list, size: tuple[int, int]) -> list:
    wf["90"] = {"class_type": "UpscaleModelLoader", "inputs": {"model_name": extra_name("enlarge")}}
    wf["91"] = {"class_type": "ImageUpscaleWithModel", "inputs": {"upscale_model": ["90", 0], "image": picture}}
    wf["92"] = {"class_type": "ImageScale", "inputs": {"image": ["91", 0], "upscale_method": "lanczos", "width": size[0], "height": size[1], "crop": "disabled"}}
    return ["92", 0]


def _finish_video(wf: dict, size: tuple[int, int], fps: float, scale: float, times: int, source: dict) -> dict:
    inp = {"fps": fps, "width": size[0], "height": size[1], "times": int(times), **source}
    if scale > 1:
        wf["90"] = {"class_type": "UpscaleModelLoader", "inputs": {"model_name": extra_name("enlarge_video")}}
        inp["upscale_model"] = ["90", 0]
    if times > 1:
        wf["93"] = {"class_type": "FrameInterpolationModelLoader", "inputs": {"model_name": extra_name("smooth")}}
        inp["interp_model"] = ["93", 0]
    return {"class_type": "DaemonFinish", "inputs": inp}


def pruned(wf: dict) -> dict:
    """Only the nodes that lead to a file."""
    keep: set = set()
    todo = [k for k, n in wf.items() if n["class_type"] in ("SaveImage", "SaveVideo", "DaemonFinish")]
    while todo:
        k = todo.pop()
        if k in wf and k not in keep:
            keep.add(k)
            todo += [str(v[0]) for v in wf[k]["inputs"].values() if isinstance(v, list) and v]
    return {k: n for k, n in wf.items() if k in keep}


_LOADERS = ("UNETLoader", "UnetLoaderGGUF", "UnetLoaderGGUFAny", "CLIPLoader", "CLIPLoaderGGUF", "CLIPLoaderGGUFAny", "DualCLIPLoader", "DualCLIPLoaderGGUF", "TripleCLIPLoader",
            "VAELoader", "CheckpointLoaderSimple", "CLIPVisionLoader", "LTXVAudioVAELoader", "LTXAVTextEncoderLoader", "LatentUpscaleModelLoader", "LoraLoader", "LoraLoaderModelOnly")


def loaders(wf: dict) -> dict:
    """The nodes that hold the model, to name them in a work that does not use it. ComfyUI throws away what the work in hand does not
    name: the next one would read the model again (even 30 GB) with the old copy still in memory, and the machine would run out of it."""
    names = {k: f"keep_{k}" for k, n in wf.items() if n["class_type"] in _LOADERS}
    return {names[k]: {"class_type": wf[k]["class_type"], "inputs": {i: [names[str(v[0])], v[1]] if isinstance(v, list) and v and str(v[0]) in names else v for i, v in wf[k]["inputs"].items()}} for k in names}


def finish_file(name: str, path: str, size: tuple[int, int], fps: float, scale: float, times: int) -> tuple[dict, tuple[int, int]]:
    """The same, for a picture or a clip already made. `name`: the picture in ComfyUI, `path`: the clip on the disk."""
    big = final_size(*size, scale) if scale > 1 else tuple(size)
    if name:
        wf: dict = {"1": {"class_type": "LoadImage", "inputs": {"image": name}}}
        wf["15"] = {"class_type": "SaveImage", "inputs": {"images": _enlarge(wf, ["1", 0], big), "filename_prefix": "custom_colab"}}
        return wf, big
    wf = {}
    wf["15"] = _finish_video(wf, big, fps, scale, times, {"file": path})
    return wf, big


# ------------------------------------------------------------------------------------------------ clips (ffmpeg of the machine)
def _probe_num(v, default: float = 0.0) -> float:
    try:
        x = float(v)
        return x if x == x and x not in (float("inf"), float("-inf")) else default
    except (TypeError, ValueError):
        return default


def probe(path: str) -> dict:
    """Size, pace, frames and sound of a clip."""
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,width,height,avg_frame_rate,nb_frames,duration:format=duration", "-of", "json", path], capture_output=True, text=True, timeout=60)
    d = json.loads(r.stdout or "{}")
    v = next((s for s in d.get("streams", []) if s.get("codec_type") == "video"), None)
    if not v or not v.get("width") or not v.get("height"):
        raise ValueError("Il video non è leggibile.")
    a, _, b = str(v.get("avg_frame_rate") or "24/1").partition("/")
    na, nb = _probe_num(a, 0.0), _probe_num(b or 1, 1.0)
    fps = (na / nb) if (na > 0 and nb > 0) else 24.0
    secs = _probe_num(v.get("duration"), 0.0) or _probe_num((d.get("format") or {}).get("duration"), 0.0)
    nb_f = int(_probe_num(v.get("nb_frames"), 0.0))
    return {"w": int(v["width"]), "h": int(v["height"]), "fps": fps, "frames": nb_f or round(secs * fps), "seconds": secs,
            "sound": any(s.get("codec_type") == "audio" for s in d.get("streams", []))}


def last_frame(video: str, out: str) -> str:
    """The last picture of a clip: the next one starts from it."""
    for back in ("-0.2", "-1", "-3"):
        try:
            os.remove(out)
        except OSError:
            pass
        r = subprocess.run(["ffmpeg", "-y", "-v", "error", "-sseof", back, "-i", video, "-update", "1", "-q:v", "1", out], capture_output=True, timeout=120)
        if r.returncode == 0 and os.path.isfile(out) and os.path.getsize(out) > 100:
            return out
    raise ValueError("Non riesco a leggere l'ultimo fotogramma del video.")


def join_command(first: dict, second: dict, a: str, b: str, out: str, skip: int = 1) -> list[str]:
    """ffmpeg command: `b` after `a` in one file, same size and pace, without the `skip` frames they have in common."""
    w, h = max((first["w"], first["h"]), (second["w"], second["h"]), key=lambda s: s[0] * s[1])
    fps = max(first["fps"], second["fps"])
    cut = skip / second["fps"]
    look = f"scale={w}:{h}:flags=lanczos,fps={fps:.4f},setsar=1,format=yuv420p"
    graph = [f"[0:v]{look}[v0]", f"[1:v]trim=start={cut:.4f},setpts=PTS-STARTPTS,{look}[v1]"]
    sound = first["sound"] or second["sound"]
    if sound:
        even = "aresample=48000,aformat=channel_layouts=stereo"
        for i, (c, secs) in enumerate(((first, first["seconds"]), (second, max(0.1, second["seconds"] - cut)))):
            graph.append(f"[{i}:a]{'atrim=start=%.4f,asetpts=PTS-STARTPTS,' % cut if i else ''}{even}[a{i}]" if c["sound"] else f"anullsrc=r=48000:cl=stereo,atrim=duration={secs:.4f}[a{i}]")
        graph.append("[v0][a0][v1][a1]concat=n=2:v=1:a=1[v][a]")
    else:
        graph.append("[v0][v1]concat=n=2:v=1:a=0[v]")
    return ["ffmpeg", "-y", "-v", "error", "-i", a, "-i", b, "-filter_complex", ";".join(graph), "-map", "[v]", *(["-map", "[a]", "-c:a", "aac", "-b:a", "192k"] if sound else []),
            "-c:v", "libx264", "-preset", "veryfast", "-crf", "17", "-pix_fmt", "yuv420p", "-movflags", "+faststart", out]


