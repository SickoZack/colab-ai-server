"""Colab AI Server helper nodes.

CLIPLoaderGGUFAny / UnetLoaderGGUFAny: like ComfyUI-GGUF's loaders, but they also load GGUF files written by
stable-diffusion.cpp tools (no metadata at all, tensors already named like the original checkpoint), e.g. the
MiniMax H3 bundles, and image/video models newer than ComfyUI-GGUF's own list (ComfyUI recognises them from the
tensors). Everything else goes straight to ComfyUI-GGUF.
"""
import logging
import sys
import warnings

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
        if not path.endswith(".gguf") or _has_arch(path):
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
        if not path.endswith(".gguf") or _known_image_arch(path):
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


NODE_CLASS_MAPPINGS = {"CLIPLoaderGGUFAny": CLIPLoaderGGUFAny, "UnetLoaderGGUFAny": UnetLoaderGGUFAny}
NODE_DISPLAY_NAME_MAPPINGS = {"CLIPLoaderGGUFAny": "CLIPLoader (GGUF, any)", "UnetLoaderGGUFAny": "Unet Loader (GGUF, any)"}
