# What every image and video model can really do: the sizes it makes by itself, how long, with which controls. It goes in
# front of gradio_ui.py (see lib.rs) and has nothing of the machine in it, so it can be tried anywhere (tests/test_media_caps.py).
# The numbers come from the model cards and from ComfyUI's official documentation and workflows (docs.comfy.org,
# github.com/Comfy-Org/workflow_templates, MIT), read in December 2026.
import math
import re

_K = 1024 * 1024  # one "megapixel" of these models: 1024 x 1024

# family: native size, largest one it makes by itself (in units of 1024x1024), step of the sides,
#         pictures it can take as a reference to change them with words (0 = none; "name" = only some of its models)
_IMAGE_CARD = {
    "sd15": (0.25, 0.6, 64, 0), "sd20": (0.56, 1.0, 64, 0), "sdxl": (1.0, 1.6, 64, 0), "sdxl_vpred": (1.0, 1.6, 64, 0),
    "flux_dev": (1.0, 2.0, 16, "name"), "flux_schnell": (1.0, 2.0, 16, 0), "chroma": (1.0, 1.6, 16, 0), "chroma_radiance": (1.0, 1.6, 32, 0),
    "sd3": (1.0, 1.6, 16, 0), "lumina2": (1.0, 1.6, 16, 0),
    "qwen_image": (1.68, 1.76, 16, "name"), "qwen_image21": (4.0, 4.0, 32, 4),
    "z_image": (1.0, 4.0, 16, 0), "krea2": (1.0, 4.0, 16, 0),
    "flux2_klein4b": (1.0, 4.0, 16, 4), "flux2_klein9b": (1.0, 4.0, 16, 4), "flux2_dev": (1.0, 4.0, 16, 4), "flux3": (1.0, 2.0, 16, 4),
    "ideogram46": (2.0, 4.0, 32, 1), "moss_image": (1.0, 4.0, 16, 0), "minimax_h3_image": (16.0, 16.0, 32, 4),
    "anima": (1.0, 1.6, 16, 0), "ernie_image": (1.0, 1.6, 16, 0), "longcat_image": (1.0, 1.6, 16, "name"),
}
# These follow the number the user picks as "guidance": it is an input of the model, not a second pass (no negative prompt)
_GUIDED = ("flux_dev", "flux2_dev")
# Always one pass: no CFG, no negative prompt, whatever the settings say
_ONE_PASS = ("flux_schnell", "minimax_h3_image", "ideogram46", "minimax_h3")

_ASPECTS = (("1:1", 1, 1), ("4:5", 4, 5), ("3:4", 3, 4), ("2:3", 2, 3), ("9:16", 9, 16), ("5:4", 5, 4), ("4:3", 4, 3), ("3:2", 3, 2), ("16:9", 16, 9), ("21:9", 21, 9))
# side of the square: what everybody calls it
_TIERS = ((512, "512"), (768, "768"), (1024, "1K"), (1280, "1280"), (1440, "1440"), (2048, "2K"), (2880, "3K"), (4096, "4K"))

# family: (tiers, longest side of a frame it makes by itself, fps it knows, seconds [least, most, usual],
#          frames = every * n + plus, last frame too, sound)
_VIDEO_CARD = {
    "ltx2": (("360p", "480p", "540p", "720p", "1080p", "1440p", "2160p"), (24, 25, 30, 48, 50), (1, 20, 5), (8, 1), True, True),
    "ltxv": (("360p", "480p", "540p", "720p"), (24, 25, 30), (1, 10, 4), (8, 1), False, False),
    "minimax_h3": (("360p", "480p", "540p", "768p"), (24,), (1, 15, 5), (17, 5), True, True),
    "wan22_5b": (("360p", "480p", "720p"), (24,), (1, 5, 5), (4, 1), False, False),
    "wan_t2v": (("360p", "480p", "720p"), (16,), (1, 5, 5), (4, 1), False, False),
    "wan_i2v": (("360p", "480p", "720p"), (16,), (1, 5, 5), (4, 1), True, False),
    "hunyuan_video": (("360p", "480p", "540p", "720p"), (24,), (1, 5, 5), (4, 1), False, False),
    "hunyuan_video15": (("360p", "480p", "720p"), (24,), (1, 5, 5), (4, 1), False, False),
}


def _fit(a: float, b: float, px: float, step: int) -> tuple[int, int]:
    """The sides of a picture a:b with about px pixels, on the grid of the model."""
    w = math.sqrt(px * a / b)
    return max(step, int(round(w / step)) * step), max(step, int(round(w * b / a / step)) * step)


def edits_with_words(arch: str, name: str) -> int:
    """How many pictures the model can take to change them as the prompt says. 0 = it only starts from one, more or less."""
    refs = (_IMAGE_CARD.get(arch) or (0, 0, 0, 0))[3]
    if refs != "name":
        return refs
    n = re.sub(r"[\s_]+", "-", name.lower())
    if arch == "flux_dev":
        return 2 if "kontext" in n else 0
    return (3 if arch == "qwen_image" and re.search(r"edit-?(25|plus)", n) else 1) if "edit" in n else 0


def image_modes(arch: str, name: str) -> list[str]:
    """t2i = from words, edit = change a picture with words, inpaint = redo the painted part, i2i = another version of it."""
    refs = edits_with_words(arch, name)
    if (_IMAGE_CARD.get(arch) or (0, 0, 0, 0))[3] == "name" and refs:  # made only to edit
        return ["edit", "inpaint"]
    return ["t2i", *(["edit"] if refs else []), "inpaint", *(["i2i"] if arch != "minimax_h3_image" else [])]


def name_pictures(prompt: str, arch: str) -> str:
    """"photo 2", "immagine 2"... written the way the model was taught to read them."""
    say = {"minimax_h3_image": lambda n: f"<Picture {n}>", "flux3": lambda n: f"<ref_image_{n - 1}>",
           "qwen_image": lambda n: f"Picture {n}", "qwen_image21": lambda n: f"Picture {n}"}.get(arch, lambda n: f"image {n}")
    return re.sub(r"(?i)(?<![<\w])(?:the\s+)?(?:foto(?:grafia)?|immagine|figura|image|picture|photo|pic)\s*(?:n[°.]?\s*)?([1-9])(?!\d|[\w>])", lambda m: say(int(m.group(1))), prompt)


def ref_size(iw: int, ih: int, w: int, h: int, step: int, most: float = 1.0) -> tuple[int, int]:
    """Size of a reference picture: exactly the canvas when they have the same shape (nothing moves), else its own shape."""
    if abs(math.log((iw / ih) / (w / h))) < 0.04 and w * h <= max(most, 1.0) * _K * 4.2:
        return w, h
    return _fit(iw, ih, min(most * _K, iw * ih), step)


def crop_box(size: tuple[int, int], box: tuple[int, int, int, int], px: int) -> tuple[int, int, int, int]:
    """The part of a picture to work on when only the painted box changes: the box with room around it, so that a small
    detail of a big photo is redone at the full size of the model, and the rest of the photo is not touched at all."""
    big_w, big_h = size
    x0, y0, x1, y1 = box
    w, h = max(1, x1 - x0), max(1, y1 - y0)
    room = max(48, int(0.45 * max(w, h)))
    least = math.sqrt(px) / 3  # not enlarged more than three times
    cw, ch = max(w + 2 * room, least), max(h + 2 * room, least)
    cw, ch = max(cw, ch / 1.9), max(ch, cw / 1.9)
    cw, ch = min(big_w, int(round(cw))), min(big_h, int(round(ch)))
    left = min(max(0, (x0 + x1 - cw) // 2), big_w - cw)
    top = min(max(0, (y0 + y1 - ch) // 2), big_h - ch)
    return left, top, left + cw, top + ch


def image_limits(arch: str, name: str, vram_mb: int, default: tuple[int, int]) -> dict:
    """Native and largest size (pixels) of this model on this card, and the step of its sides."""
    native, most, step, _ = _IMAGE_CARD.get(arch) or (max(0.25, default[0] * default[1] / _K), max(1.5, default[0] * default[1] / _K), 16, 0)
    n = name.lower()
    if arch == "krea2" and "raw" in n:  # up to 1024 a side: the 1K-2K range belongs to Turbo
        most = 1.0
    if arch == "sd3" and "medium" in n:
        most = 2.0
    # what the card holds while it decodes and samples; bigger ones are left to the enlargement
    room = 2.0 if vram_mb < 20000 else 4.0 if vram_mb < 38000 else 9.0 if vram_mb < 70000 else 16.0
    if arch in ("sd15", "sd20", "sdxl", "sdxl_vpred"):
        room = max(room, most)
    most = min(most, room)
    return {"native_px": int(min(native, most) * _K), "made_px": int(native * _K), "max_px": int(most * _K), "step": step}


def image_sizes(lim: dict) -> list[dict]:
    """Every aspect ratio at every size the model makes by itself. `native`: the one it was trained at."""
    out = []
    least = 0.45 if lim["native_px"] < 3 * _K else 0.2  # smaller than this it draws badly
    sides = [t for t in _TIERS if lim["native_px"] * least <= t[0] ** 2 <= lim["max_px"] * 1.03 and not (t[0] == 1280 and lim["max_px"] > 1.9 * _K)]
    near = min(_TIERS, key=lambda t: abs(math.log(t[0] ** 2 / lim["native_px"])))
    if near not in sides:
        sides = sorted([*sides, near])
    for name, a, b in _ASPECTS:
        seen = set()
        for side, tier in sides:
            px = lim["native_px"] if (side, tier) == near else side * side
            w, h = _fit(a, b, min(px, lim["max_px"]), lim["step"])
            if (w, h) in seen:
                continue
            seen.add((w, h))
            out.append({"aspect": name, "tier": tier, "w": w, "h": h, "native": (side, tier) == near, "over": px > lim["made_px"] * 1.3})
    return out


def one_pass(arch: str, distilled: bool, cfg: float) -> bool:
    """The model does everything in one pass: CFG and negative prompt do nothing, so they are not shown."""
    return arch in _ONE_PASS or (distilled and cfg <= 1.0)


def image_controls(arch: str, name: str, d: dict, u: dict, vram_mb: int, comfy: bool) -> dict:
    """The controls that do something with this model, with its own values."""
    steps = int(u.get("defaultSteps") or d.get("steps") or 24)
    cfg = float(u.get("defaultCfg") or d.get("cfg") or 4.0)
    shift = u.get("defaultShift", d.get("shift"))
    fast = steps <= 12
    single = one_pass(arch, bool(d.get("distilled")), cfg)
    guided = arch in _GUIDED and not single
    refs = edits_with_words(arch, name) if comfy else 0
    return {
        "steps": [1 if fast else 4, 16 if steps <= 8 else 30 if fast else 60, steps],
        "cfg": None if single else [1.0, 10.0 if guided or cfg < 6 else 20.0, cfg],
        "cfg_name": "Guida" if guided else "CFG",
        "negative": not single and not guided,
        "shift": [0.5, 12.0, float(shift)] if shift is not None and comfy and arch in ("chroma", "chroma_radiance", "lumina2", "qwen_image", "z_image", "sd3") else None,
        "sampler": comfy, "scheduler": comfy,
        "refs": refs,
        "batch": 1 if arch == "minimax_h3_image" else 2 if vram_mb < 20000 else 4,
        "lora": comfy,
    }


_VIDEO_SIDES = {  # name: (wide side, narrow side) of 16:9, the square, 4:3, 21:9
    "360p": ((640, 360), 480, (512, 384), (832, 352)), "480p": ((832, 480), 640, (640, 480), (1120, 480)), "540p": ((960, 544), 720, (832, 624), (1280, 544)),
    "720p": ((1280, 720), 960, (960, 720), (1680, 720)), "768p": ((1344, 768), 1024, (1024, 768), (1536, 672)), "1080p": ((1920, 1088), 1440, (1440, 1088), (2560, 1088)),
    "1440p": ((2560, 1440), 1920, (1920, 1440), (3440, 1440)), "2160p": ((3840, 2176), 2880, (2880, 2176), (5120, 2176)),
}


def video_step(arch: str, area: int = 0) -> int:
    if two_passes(arch, area):  # half the size is on the grid too
        return 64
    return 32 if arch in ("ltxv", "ltx2", "wan22_5b", "minimax_h3") else 16


def two_passes(arch: str, area: int, distilled: bool = True) -> bool:
    """LTX-2 makes big frames as its authors do: at half the size, then twice as big in the latent and three steps more."""
    return arch == "ltx2" and distilled and area > 960 * 544


def ltx_version(name: str) -> str:
    n = name.lower()
    m = re.search(r"ltx[-_. ]?(?:v|video)?[-_. ]?2[-_.]?([35])(?!\d)", n)
    return f"2.{m.group(1)}" if m else "2.3" if "22b" in n else "2.0"


def video_limits(arch: str, vram_mb: int, distilled: bool = True) -> tuple[tuple[str, ...], int, int]:
    """(tiers, largest area, area above which this card gets slow).

    What costs memory is how much the model compresses the picture, not the pixels alone: LTX and Wan 2.2 5B pack 32x32
    pixels in one token, Wan 14B and the others 16x16 (four times as many tokens at the same size)."""
    t4, big, huge = vram_mb < 20000, vram_mb >= 38000, vram_mb >= 70000
    p720, p1080, p1440, p2160 = 1280 * 736, 1920 * 1088, 2560 * 1440, 3840 * 2176
    known = (_VIDEO_CARD.get(arch) or (("360p", "480p", "720p"),))[0]
    if arch == "ltx2" and not distilled:  # one pass of twenty steps and more, at the full size
        return tuple(t for t in known if t not in ("1440p", "2160p")), 1280 * 736 if t4 else p1080, 960 * 544 if t4 else p1080 if big else p720
    if arch == "ltx2":  # in two passes: much lighter than it looks
        most = p1080 if t4 else p2160 if huge else p1440
        return tuple(t for t in known if not (big and t == "360p")), most, 960 * 544 if t4 else p2160 if huge else p1440 if big else p1080
    if arch == "ltxv":
        return known, p720, 960 * 544 if t4 else p720
    if arch == "wan22_5b":  # a 720p model
        return known, p720, 832 * 480 if t4 else p720
    if arch == "minimax_h3":  # made for 768x1344
        return known if big else ("360p", "480p", "540p"), 1344 * 768 if big else 960 * 544, 1344 * 768 if big else 640 * 384
    if big:
        return known, 1280 * 720, 1280 * 720
    if not t4 and arch in ("wan_t2v", "wan_i2v", "hunyuan_video15"):  # fits with the offload, slowly
        return known, 1280 * 720, 640 * 640
    return ("360p", "480p"), 640 * 640, 640 * 640


def video_formats(arch: str, vram_mb: int, distilled: bool = True) -> list[dict]:
    """Aspect ratios and sizes, up to what the model AND the card can do."""
    tiers, area_max, slow_over = video_limits(arch, vram_mb, distilled)
    out = []
    for tier in tiers:
        (w, h), sq, (cw, ch), (uw, uh) = _VIDEO_SIDES[tier]
        for name, a, b in (("16:9", w, h), ("9:16", h, w), ("1:1", sq, sq), ("4:3", cw, ch), ("3:4", ch, cw), ("21:9", uw, uh)):
            st = video_step(arch, a * b if distilled else 0)
            a, b = (max(st, int(round(v / st)) * st) for v in (a, b))
            if a * b <= area_max and not any((z["w"], z["h"]) == (a, b) for z in out):
                out.append({"label": f"{name} · {tier}", "w": a, "h": b, "slow": a * b > slow_over})
    return out


def video_seconds(arch: str, fps: int, vram_mb: int) -> list[int]:
    lo, most, usual = (_VIDEO_CARD.get(arch) or ((), (), (1, 5, 4)))[2]
    if arch == "hunyuan_video15" and vram_mb >= 38000:
        most = 10
    if vram_mb < 20000:
        most = min(most, 10 if arch == "ltx2" else 8)
        usual = min(usual, 5)
    if fps > 30:  # twice the frames in the same memory
        most = max(lo + 1, most // 2)
    return [lo, most, usual]


def video_fps(arch: str, default: int) -> list[int]:
    known = (_VIDEO_CARD.get(arch) or ((), (default,)))[1]
    return sorted({*known, default})


def frames_for(arch: str, seconds: float, fps: float) -> int:
    """Frames on the grid of the model: 8n+1 for LTX, 17n+5 for MiniMax H3, 4n+1 for the others."""
    every, plus = (_VIDEO_CARD.get(arch) or ((), (), (), (4, 1)))[3]
    n = max(1, round((seconds * fps + 1 - plus) / every))
    return every * n + plus


def takes_last_frame(arch: str, name: str) -> bool:
    if arch == "wan_i2v":  # the 14B "i2v" of Wan 2.2; the 2.1 one has a model apart for this
        return "2.2" in name or "2_2" in name or "wan22" in name.lower()
    return bool((_VIDEO_CARD.get(arch) or ((), (), (), (), False))[4])


def final_size(w: int, h: int, scale: float) -> tuple[int, int]:
    """After the enlargement: even sides, 4K at most (8 megapixels for a video frame, 16 for a picture)."""
    k = min(scale, 4096 / max(w, h) if max(w, h) * scale > 4096 else scale)
    return max(2, int(round(w * k / 2)) * 2), max(2, int(round(h * k / 2)) * 2)


