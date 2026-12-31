"""Colab AI Server helper nodes.

CLIPLoaderGGUFAny / UnetLoaderGGUFAny: like ComfyUI-GGUF's loaders, but they also load GGUF files written by
stable-diffusion.cpp tools (no metadata at all, tensors already named like the original checkpoint), e.g. the
MiniMax H3 bundles, and image/video models newer than ComfyUI-GGUF's own list (ComfyUI recognises them from the
tensors). Everything else goes straight to ComfyUI-GGUF.

DaemonFinish: the last step of a video, one frame at a time: more frames, bigger frames, then the file.
"""
import logging
import os
import subprocess
import sys
import tempfile
import warnings
import wave

import torch
import comfy.sd
import folder_paths
import nodes


def _gguf_pkg():
    for name, mod in list(sys.modules.items()):
        f = str(getattr(mod, "__file__", "") or "")
        if "ComfyUI-GGUF" in f and f.endswith("nodes.py") and isinstance(getattr(mod, "CLIPLoaderGGUF", None), type):
            base = name.rsplit(".", 1)[0]
            return mod, sys.modules.get(base + ".ops"), sys.modules.get(base + ".dequant")
    raise RuntimeError("ComfyUI-GGUF non installato")


def _gguf_loader():
    return sys.modules.get(_gguf_pkg()[0].__name__.rsplit(".", 1)[0] + ".loader")


def _raw_sd(path, text=True):
    import gguf
    _, ops, dq = _gguf_pkg()
    reader = gguf.GGUFReader(path)
    orig_shape = getattr(_gguf_loader(), "get_orig_shape", None) or (lambda *_: None)
    sd = {}
    for t in reader.tensors:
        with warnings.catch_warnings():
            warnings.filterwarnings("ignore", message="The given NumPy array is not writable")
            tt = torch.from_numpy(t.data)
        shape = orig_shape(reader, t.name) or torch.Size(tuple(int(v) for v in reversed(t.shape)))
        if t.tensor_type in {gguf.GGMLQuantizationType.F32, gguf.GGMLQuantizationType.F16}:
            tt = tt.view(*shape)
        w = ops.GGMLTensor(tt, tensor_type=t.tensor_type, tensor_shape=shape)
        if t.tensor_type == gguf.GGMLQuantizationType.BF16:
            # plain BF16 weights (vision tower, norms): real tensors, so any layer type can take them
            w = dq.dequantize_tensor(w, dtype=torch.bfloat16 if len(shape) > 1 else torch.float32)
        elif len(shape) <= 1 and t.tensor_type not in {gguf.GGMLQuantizationType.F32, gguf.GGMLQuantizationType.F16}:
            # quantized norms / biases: tiny, and ComfyUI reads the model dtype from them
            w = dq.dequantize_tensor(w, dtype=torch.float32)
        # GGUF has no 5D tensors: the Qwen3-VL Conv3d patch embedding [C, 3, 2, 16, 16] is stored as [C*3, 2, 16, 16]
        if t.name.endswith("patch_embed.proj.weight") and len(shape) == 4 and shape[1] == 2 and shape[0] % 3 == 0:
            if t.tensor_type not in {gguf.GGMLQuantizationType.F32, gguf.GGMLQuantizationType.F16, gguf.GGMLQuantizationType.BF16}:
                w = dq.dequantize_tensor(w, dtype=torch.bfloat16)
            w = w.as_subclass(torch.Tensor).reshape(shape[0] // 3, 3, *shape[1:])
        sd[t.name] = w
    for k in (("model.embed_tokens.weight", "model.language_model.embed_tokens.weight") if text else ()):
        if k in sd and getattr(sd[k], "tensor_type", None) not in (None, gguf.GGMLQuantizationType.F32, gguf.GGMLQuantizationType.F16):
            sd[k] = dq.dequantize_tensor(sd[k], dtype=torch.float16)  # huge vocab: dequantize once (as ComfyUI-GGUF does)
    q = {k: v for k, v in sd.items() if getattr(v, "tensor_type", None) is not None and v.tensor_type not in (gguf.GGMLQuantizationType.F32, gguf.GGMLQuantizationType.F16)}
    if q:
        q[max(q, key=lambda k: q[k].numel())].is_largest_weight = True
    logging.info(f"[colab] GGUF without metadata loaded as state dict: {len(sd)} tensors")
    return sd


def _has_arch(path):
    import gguf
    try:
        r = gguf.GGUFReader(path)
        return "general.architecture" in r.fields
    except Exception:
        return True


def _known_image_arch(path):
    """True when ComfyUI-GGUF's own loader takes this image/video model."""
    import gguf
    known = set(getattr(_gguf_loader(), "IMG_ARCH_LIST", ())) | {"pig", "cow"}
    try:
        f = gguf.GGUFReader(path).get_field("general.architecture")
        return f is not None and str(bytes(f.parts[f.data[-1]]), "utf-8") in known
    except Exception:
        return True


class CLIPLoaderGGUFAny:
    @classmethod
    def INPUT_TYPES(s):
        files = sorted(set(folder_paths.get_filename_list("clip") + (folder_paths.get_filename_list("clip_gguf") if "clip_gguf" in folder_paths.folder_names_and_paths else [])))
        return {"required": {"clip_name": (files,), "type": nodes.CLIPLoader.INPUT_TYPES()["required"]["type"]}}

    RETURN_TYPES = ("CLIP",)
    FUNCTION = "load_clip"
    CATEGORY = "loaders"
    TITLE = "CLIPLoader (GGUF, any)"

    def load_clip(self, clip_name, type="stable_diffusion"):
        gg, _, _ = _gguf_pkg()
        base = gg.CLIPLoaderGGUF()
        path = folder_paths.get_full_path("clip", clip_name)
        if not path and "clip_gguf" in folder_paths.folder_names_and_paths:
            path = folder_paths.get_full_path("clip_gguf", clip_name)
        if not path or not path.endswith(".gguf") or _has_arch(path):
            return base.load_clip(clip_name, type)
        clip_type = getattr(comfy.sd.CLIPType, type.upper(), comfy.sd.CLIPType.STABLE_DIFFUSION)
        return (base.load_patcher([path], clip_type, [_raw_sd(path, text=True)]),)


class UnetLoaderGGUFAny:
    @classmethod
    def INPUT_TYPES(s):
        files = sorted(set(folder_paths.get_filename_list("unet") + (folder_paths.get_filename_list("unet_gguf") if "unet_gguf" in folder_paths.folder_names_and_paths else [])))
        return {"required": {"unet_name": (files,)}}

    RETURN_TYPES = ("MODEL",)
    FUNCTION = "load_unet"
    CATEGORY = "loaders"
    TITLE = "Unet Loader (GGUF, any)"

    def load_unet(self, unet_name):
        gg, _, _ = _gguf_pkg()
        path = folder_paths.get_full_path("unet", unet_name)
        if not path and "unet_gguf" in folder_paths.folder_names_and_paths:
            path = folder_paths.get_full_path("unet_gguf", unet_name)
        if not path or not path.endswith(".gguf") or _known_image_arch(path):
            return gg.UnetLoaderGGUF().load_unet(unet_name)
        ops = gg.GGMLOps()
        ops.Linear.dequant_dtype = None
        ops.Linear.patch_dtype = None
        model = comfy.sd.load_diffusion_model_state_dict(_raw_sd(path, text=False), model_options={"custom_operations": ops})
        if model is None:
            raise RuntimeError(f"Tipo di modello non riconosciuto da ComfyUI: {unet_name}")
        model = gg.GGUFModelPatcher.clone(model)
        model.patch_on_device = False
        return (model,)


class DaemonFinish:
    """A 4K clip does not fit in memory all at once: frames come in a few at a time (just made, or from the file of a
    clip), get their in-between ones, are enlarged one by one and go straight to ffmpeg."""

    @classmethod
    def INPUT_TYPES(s):
        return {
            "required": {"fps": ("FLOAT", {"default": 24.0, "min": 1.0, "max": 240.0, "step": 0.001}),
                         "width": ("INT", {"default": 1920, "min": 2, "max": 8192, "step": 2}),
                         "height": ("INT", {"default": 1088, "min": 2, "max": 8192, "step": 2}),
                         "times": ("INT", {"default": 1, "min": 1, "max": 4})},
            "optional": {"images": ("IMAGE",), "audio": ("AUDIO",), "file": ("STRING", {"default": ""}),
                         "upscale_model": ("UPSCALE_MODEL",), "interp_model": ("INTERP_MODEL",)},
        }

    RETURN_TYPES = ()
    OUTPUT_NODE = True
    FUNCTION = "run"
    CATEGORY = "video"
    TITLE = "Finish video (bigger, smoother)"

    def run(self, fps, width, height, times, images=None, audio=None, file="", upscale_model=None, interp_model=None):
        import comfy.model_management as mm
        import comfy.utils as cu
        if interp_model is None:
            times = 1
        src_info = None if images is not None else self._look(file)
        total = (images.shape[0] if images is not None else src_info[2]) * times
        folder, name, n, sub, _ = folder_paths.get_save_image_path("video/daemon", folder_paths.get_output_directory(), width, height)
        out = os.path.join(folder, f"{name}_{n:05}_.mp4")
        sound = None
        hook = cu.PROGRESS_BAR_HOOK
        enc = None
        err_file = tempfile.TemporaryFile()
        try:
            sound = file if images is None else self._wav(audio)
            cmd = ["ffmpeg", "-y", "-v", "error", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{width}x{height}", "-r", f"{fps * times:.6f}", "-i", "-"]
            if sound:
                cmd += ["-i", sound, "-map", "0:v", "-map", "1:a?", "-c:a", "aac", "-b:a", "192k"]
            cmd += ["-vf", "scale=out_color_matrix=bt709:out_range=tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709",
                    "-c:v", "libx264", "-preset", "veryfast", "-crf", "17", "-pix_fmt", "yuv420p", "-movflags", "+faststart", out]
            bar = cu.ProgressBar(max(1, total))
            cu.set_progress_bar_global_hook(None)  # the nodes used inside would count their own pieces
            enc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stderr=err_file)
            ready = False
            for part in self._smooth(self._frames(images, file, src_info), interp_model, times):
                if upscale_model is not None and (interp_model is not None or not ready):  # the other model may have taken its place
                    mm.load_models_gpu([upscale_model.patcher], memory_required=2 * 1024**3, force_full_load=True)
                    ready = True
                for i in range(part.shape[0]):
                    mm.throw_exception_if_processing_interrupted()
                    f = self._bigger(part[i:i + 1], upscale_model, width, height, mm, cu)
                    enc.stdin.write((f[0].clamp(0, 1) * 255.0).round().to(torch.uint8).cpu().numpy().tobytes())
                    bar.update(1)
            enc.stdin.close()
            rc = enc.wait()
            err_file.seek(0)
            err = err_file.read().decode("utf-8", "replace")
            if rc != 0:
                raise RuntimeError(f"Il video non è stato scritto: {err[-300:]}")
        except BrokenPipeError:
            if enc is not None and enc.poll() is None:
                try:
                    enc.wait(timeout=5)
                except Exception:
                    pass
            err_file.seek(0)
            err = err_file.read().decode("utf-8", "replace")
            raise RuntimeError(f"Il video non è stato scritto: {err[-300:]}")
        finally:
            cu.set_progress_bar_global_hook(hook)
            if enc is not None:
                try:
                    if enc.stdin and not enc.stdin.closed:
                        enc.stdin.close()
                except Exception:
                    pass
                if enc.poll() is None:
                    enc.kill()
                try:
                    enc.wait(timeout=5)
                except Exception:
                    pass
            err_file.close()
            if sound and sound != file and os.path.exists(sound):
                try:
                    os.remove(sound)
                except OSError:
                    pass
        return {"ui": {"images": [{"filename": os.path.basename(out), "subfolder": sub, "type": "output"}], "animated": (True,)}}

    @staticmethod
    def _look(file):
        r = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-count_packets", "-show_entries", "stream=width,height,nb_read_packets", "-of", "csv=p=0", file], capture_output=True, text=True, check=True)
        w, h, n = (int(v) for v in r.stdout.strip().split("\n")[0].split(",")[:3])
        return w, h, n

    def _frames(self, images, file, src_info=None):
        if images is not None:
            for i in range(images.shape[0]):
                yield images[i:i + 1, ..., :3].float()
            return
        w, h, _ = src_info if src_info is not None else self._look(file)
        dec = subprocess.Popen(["ffmpeg", "-v", "error", "-i", file, "-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE)
        try:
            while True:
                raw = dec.stdout.read(w * h * 3)
                if len(raw) < w * h * 3:
                    return
                yield torch.frombuffer(bytearray(raw), dtype=torch.uint8).reshape(1, h, w, 3).float() / 255.0
        finally:
            try:
                if dec.stdout and not dec.stdout.closed:
                    dec.stdout.close()
            except Exception:
                pass
            if dec.poll() is None:
                dec.kill()
            try:
                dec.wait(timeout=5)
            except Exception:
                pass

    @staticmethod
    def _smooth(frames, model, times):
        """Batches of frames; with a model, `times` as many (the frames between two are made by it)."""
        if times < 2:
            yield from frames
            return
        node, keep, last = nodes.NODE_CLASS_MAPPINGS["FrameInterpolate"], [], None
        for f in frames:
            keep.append(f)
            if len(keep) == 9:
                yield node.execute(model, torch.cat(keep), times).result[0][:-1]
                keep = keep[-1:]
        if len(keep) > 1:
            last = node.execute(model, torch.cat(keep), times).result[0]
        elif keep:
            last = keep[0]
        if last is not None:  # the pace is `times` as fast: the last frame stays as long as the others
            yield torch.cat([last, *[last[-1:]] * (times - 1)])

    @staticmethod
    def _bigger(frame, model, width, height, mm, cu):
        x = frame.movedim(-1, 1)
        if model is not None:
            dev, tile = model.patcher.load_device, 512
            while True:
                try:
                    x = cu.tiled_scale(x.to(dev), lambda a: model(a.float()), tile_x=tile, tile_y=tile, overlap=16, upscale_amount=model.scale, output_device=dev if tile == 512 else "cpu")
                    break
                except Exception as e:
                    mm.raise_non_oom(e)
                    tile //= 2
                    if tile < 128:
                        raise
                    mm.soft_empty_cache()
        if tuple(x.shape[-2:]) != (height, width):
            down = x.shape[-1] >= width and x.shape[-2] >= height
            x = torch.nn.functional.interpolate(x.float(), size=(height, width), mode="area" if down else "bicubic", **({} if down else {"align_corners": False}))
        return x.movedim(1, -1)

    @staticmethod
    def _wav(audio):
        if not audio or audio.get("waveform") is None or audio["waveform"].numel() == 0:
            return ""
        a = audio["waveform"][0].float().cpu().clamp(-1, 1)
        fd, path = tempfile.mkstemp(suffix=".wav")
        with os.fdopen(fd, "wb") as f, wave.open(f, "wb") as w:
            w.setnchannels(a.shape[0])
            w.setsampwidth(2)
            w.setframerate(int(audio["sample_rate"]))
            w.writeframes((a.T * 32767.0).round().to(torch.int16).contiguous().numpy().tobytes())
        return path


NODE_CLASS_MAPPINGS = {"CLIPLoaderGGUFAny": CLIPLoaderGGUFAny, "UnetLoaderGGUFAny": UnetLoaderGGUFAny, "DaemonFinish": DaemonFinish}
NODE_DISPLAY_NAME_MAPPINGS = {"CLIPLoaderGGUFAny": "CLIPLoader (GGUF, any)", "UnetLoaderGGUFAny": "Unet Loader (GGUF, any)", "DaemonFinish": "Finish video (bigger, smoother)"}
