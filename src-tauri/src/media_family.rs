//! Recognises an image/video model from what is INSIDE its file (tensor names and shapes), with the same
//! rules ComfyUI uses to load it (comfy/model_detection.py). A file name can lie, the tensors can't: this is
//! what decides text encoders, VAE and generation settings. Also reads GGUF headers in the same form.

use serde_json::{json, Map, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// A family the app can run (id used everywhere as "arch").
    Model(&'static str),
    /// A real model the app has no workflow for (readable name).
    Unsupported(&'static str),
    /// A component or an add-on, not a model that can be started (what it is).
    NotModel(&'static str),
    Unknown,
}

const PREFIXES: &[&str] = &["model.diffusion_model.", "diffusion_model.", "model.model.", "net.", "model."];

/// GGUF `general.architecture` values of language models / text encoders (never an image or video model).
const TEXT_GGUF: &[&str] = &[
    "llama", "qwen2", "qwen2vl", "qwen3", "qwen3vl", "qwen3vlmoe", "qwen3moe", "qwen35", "qwen35moe", "qwen3next", "gemma", "gemma2", "gemma3",
    "gemma3n", "gemma4", "t5", "t5encoder", "clip", "mistral", "mistral3", "phi3", "bert", "glm4", "gpt-oss", "deepseek2",
];

struct Keys {
    m: HashMap<String, Vec<u64>>,
}

impl Keys {
    fn new(obj: &Map<String, Value>) -> Self {
        let mut best = ("", 0usize);
        for p in PREFIXES {
            let n = obj.keys().filter(|k| k.starts_with(p)).count();
            if n > best.1 && n > 5 {
                best = (p, n);
            }
        }
        let m = obj
            .iter()
            .filter(|(k, _)| *k != "__metadata__")
            .map(|(k, v)| {
                let shape = v.get("shape").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|x| x.as_u64()).collect()).unwrap_or_default();
                (k.strip_prefix(best.0).unwrap_or(k).to_string(), shape)
            })
            .collect();
        Keys { m }
    }
    fn has(&self, k: &str) -> bool {
        self.m.contains_key(k)
    }
    fn dim(&self, k: &str, i: usize) -> u64 {
        self.m.get(k).and_then(|s| s.get(i)).copied().unwrap_or(0)
    }
    fn any(&self, f: impl Fn(&str) -> bool) -> bool {
        self.m.keys().any(|k| f(k))
    }
    fn starts(&self, p: &str) -> bool {
        self.any(|k| k.starts_with(p))
    }
    fn contains(&self, p: &str) -> bool {
        self.any(|k| k.contains(p))
    }
}

/// `hint` (repo, tags, file name) only separates variants with identical tensors (schnell, v-prediction, i2v).
pub fn detect(header: &Value, hint: &str) -> Found {
    let Some(obj) = header.as_object() else { return Found::Unknown };
    let h = hint.to_ascii_lowercase();
    let gguf_arch = obj.get("__metadata__").and_then(|m| m.get("general.architecture")).and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
    if TEXT_GGUF.contains(&gguf_arch.as_str()) {
        return Found::NotModel("un modello di linguaggio o un encoder di testo");
    }
    let k = Keys::new(obj);
    if k.m.is_empty() {
        return Found::Unknown;
    }

    // add-ons that reuse the names of the model they extend
    if k.starts("control_model.") || k.starts("controlnet_") || k.starts("controlnet.") || k.contains("controlnet_cond_embedding") || k.contains("input_hint_block") || k.has("control_proj_in.weight") {
        return Found::NotModel("un ControlNet");
    }
    if k.starts("image_proj.") || k.starts("ip_adapter.") {
        return Found::NotModel("un IP-Adapter");
    }
    if k.contains(".motion_modules.") && !k.has("conv_in.weight") {
        return Found::NotModel("un modulo di movimento AnimateDiff");
    }

    if k.has("joint_blocks.0.context_block.attn.qkv.weight") || (k.has("transformer_blocks.0.attn.add_q_proj.weight") && k.has("pos_embed.proj.weight")) {
        return Found::Model("sd3");
    }
    if k.has("clf.1.weight") {
        return Found::Unsupported("Stable Cascade");
    }
    if k.has("double_layers.0.attn.w1q.weight") || k.has("joint_transformer_blocks.0.attn.add_k_proj.weight") {
        return Found::Unsupported("AuraFlow");
    }
    if k.has("mlp_t5.0.weight") {
        return Found::Unsupported("Hunyuan-DiT");
    }
    if k.has("txt_in.individual_token_refiner.blocks.0.norm1.weight") {
        if k.has("vision_in.proj.0.weight") || k.has("cond_type_embedding.weight") {
            return if h.contains("1080p_sr") || h.contains("1080p-sr") { Found::Unsupported("l'upscaler di HunyuanVideo 1.5") } else { Found::Model("hunyuan_video15") };
        }
        if k.starts("clean_x_embedder") {
            return Found::Unsupported("FramePack");
        }
        if k.dim("img_in.proj.weight", 0) > 0 && k.m["img_in.proj.weight"].len() < 5 {
            return Found::Unsupported("HunyuanImage");
        }
        return Found::Model("hunyuan_video");
    }
    if k.has("content_mode_blocks.image.0.attn_out.weight") && k.has("single_stream_modulations.txt.lin.weight") {
        return Found::Model("flux3");
    }
    let radiance = k.starts("distilled_guidance_layer.") && !k.has("img_in.weight");
    if ["weight", "scale"].iter().any(|s| k.has(&format!("double_blocks.0.img_attn.norm.key_norm.{s}"))) && (k.has("img_in.weight") || radiance) {
        let ctx = k.dim("txt_in.weight", 1);
        if k.has("double_stream_modulation_img.lin.weight") {
            return Found::Model(match ctx {
                7680 => "flux2_klein4b",
                12288 => "flux2_klein9b",
                _ => "flux2_dev",
            });
        }
        if radiance {
            return Found::Model("chroma_radiance");
        }
        if k.starts("distilled_guidance_layer.") {
            return Found::Model("chroma");
        }
        if ctx == 3584 {
            return Found::Model("longcat_image");
        }
        if ![0, 64].contains(&k.dim("img_in.weight", 1)) {
            return Found::Unsupported("Flux Fill / Canny / Depth (vuole un'immagine guida)");
        }
        return Found::Model(if k.starts("guidance_in.") && !h.contains("schnell") { "flux_dev" } else { "flux_schnell" });
    }
    if k.has("t5_yproj.weight") {
        return Found::Unsupported("Mochi");
    }
    if k.has("adaln_basis") && k.has("audio_proj_in.weight") {
        return Found::Unsupported("MiniMax H3 in formato Diffusers (ComfyUI non lo legge: cerca la versione ComfyUI o GGUF)");
    }
    if k.has("video_patch_proj.weight") && k.has("condition_proj.weight") {
        if !k.has("blocks.0.attn.qkv_proj.weight") {
            return Found::Unsupported("MiniMax H3 in un formato che ComfyUI non legge");
        }
        return Found::Model(if k.has("audio_patch_proj.weight") { "minimax_h3" } else { "minimax_h3_image" });
    }
    if k.has("adaln_single.emb.timestep_embedder.linear_1.bias") {
        if k.has("pos_embed.proj.bias") {
            return Found::Unsupported("PixArt");
        }
        return Found::Model(if k.has("audio_adaln_single.linear.weight") { "ltx2" } else { "ltxv" });
    }
    if k.has("genre_embedder.weight") || k.has("encoder.lyric_encoder.layers.0.input_layernorm.weight") {
        return Found::Unsupported("ACE-Step (musica)");
    }
    if k.has("blocks.block0.blocks.0.block.attn.to_q.0.weight") {
        return Found::Unsupported("Cosmos");
    }
    if k.has("cap_embedder.1.weight") && (k.has("noise_refiner.0.attention.k_norm.weight") || (k.has("noise_refiner.0.attention.norm_k.weight") && k.has("noise_refiner.0.attention.to_k.weight"))) {
        if k.has("dec_net.cond_embed.weight") {
            return Found::Unsupported("Z-Image in versione pixel");
        }
        return match k.dim("cap_embedder.1.weight", 0) {
            2304 => Found::Model("lumina2"),
            // Z-Image without its padding token is Ming-Image (another encoder)
            _ if k.has("cap_pad_token") => Found::Model("z_image"),
            _ => Found::Unsupported("Ming-Image"),
        };
    }
    if k.has("blocks.0.norm1.linear.weight") && k.has("patch_embed.proj.weight") {
        return Found::Unsupported("CogVideoX in versione ComfyUI");
    }
    if k.has("head.modulation") && k.has("blocks.0.ffn.0.weight") {
        for (key, name) in [
            ("control_adapter.conv.weight", "Wan Fun Camera (vuole un movimento di camera)"),
            ("casual_audio_encoder.encoder.final_linear.weight", "Wan S2V (parlato → video)"),
            ("audio_proj.audio_proj_glob_1.layer.bias", "Wan HuMo (audio → video)"),
            ("face_adapter.fuser_blocks.0.k_norm.weight", "Wan Animate (vuole un video guida)"),
            ("patch_embedding_mask.weight", "Wan SCAIL / video guida"),
            ("patch_embedding_pose.weight", "Wan SCAIL / video guida"),
            ("patch_embedding_global.weight", "Wan con riferimenti multipli"),
            ("lq_proj_in.conv1.weight", "FlashVSR (upscaler video)"),
        ] {
            if k.has(key) {
                return Found::Unsupported(name);
            }
        }
        // input channels of the 3D patch layer (GGUF files without the original shape merge the first two sizes)
        let pe = k.m.get("patch_embedding.weight").cloned().unwrap_or_default();
        let inp = if pe.len() == 5 { pe[1] } else { pe.first().copied().unwrap_or(0) / k.m.get("head.modulation").and_then(|m| m.last()).copied().unwrap_or(1).max(1) };
        if k.dim("head.head.weight", 0) == 192 {
            return if [0, 48].contains(&inp) { Found::Model("wan22_5b") } else { Found::Unsupported("Wan 2.2 5B Fun Control (vuole un video guida)") };
        }
        if k.has("vace_patch_embedding.weight") {
            return Found::Model("wan_t2v"); // VACE without references is a text-to-video model
        }
        if h.contains("fun_control") || h.contains("fun-control") || inp > 36 {
            return Found::Unsupported("Wan Fun Control (vuole un video guida)");
        }
        return Found::Model(if k.has("img_emb.proj.0.bias") || inp == 36 { "wan_i2v" } else { "wan_t2v" });
    }
    if k.has("latent_in.weight") && k.has("cond_in.weight") {
        return Found::Unsupported("Hunyuan3D (modelli 3D)");
    }
    if k.has("caption_projection.0.linear.weight") || k.has("t_embedder1.mlp.0.weight") {
        return Found::Unsupported("HiDream");
    }
    if k.has("blocks.0.mlp.layer1.weight") {
        return if k.has("llm_adapter.blocks.0.cross_attn.q_proj.weight") { Found::Model("anima") } else { Found::Unsupported("Cosmos Predict 2") };
    }
    if k.has("time_caption_embed.timestep_embedder.linear_1.bias") {
        return Found::Unsupported("OmniGen 2");
    }
    if k.has("txt_in.text_norm.weight") && k.has("modulation.1.weight") && k.has("transformer_blocks.0.attn.norm_q.weight") && k.has("img_in.weight") && k.has("proj_out.weight") {
        return Found::Model("qwen_image21");
    }
    if k.has("txt_norm.weight") {
        return if k.dim("txt_norm.weight", 0) == 2560 { Found::Unsupported("Mage-Flow") } else { Found::Model("qwen_image") };
    }
    if k.has("embed_image_indicator.weight") && k.has("final_layer.linear.weight") {
        return if k.has("ref_latent_proj.weight") { Found::Model("ideogram46") } else { Found::Unsupported("Ideogram 4 (vuole due modelli insieme)") };
    }
    if k.has("shared_block_modulation.weight") && k.has("layers.0.proj.ffn_up_gate.weight") {
        return Found::Model("moss_image");
    }
    if k.has("transformer_blocks.0.scale_shift_table_context") {
        return Found::Unsupported("PAN 2");
    }
    if k.has("txtfusion.projector.weight") {
        return Found::Model("krea2");
    }
    if k.has("visual_transformer_blocks.0.cross_attention.key_norm.weight") {
        return Found::Unsupported("Kandinsky 5");
    }
    if k.has("layers.0.mlp.linear_fc2.weight") {
        return Found::Model("ernie_image");
    }

    // Stable Diffusion UNets (original or Diffusers names)
    if k.has("input_blocks.0.0.weight") || (k.has("conv_in.weight") && k.starts("down_blocks.") && k.starts("up_blocks.")) {
        if k.contains("time_stack.") || k.contains("time_mixer") || k.contains("temporal_transformer_blocks") {
            return Found::Unsupported("Stable Video Diffusion");
        }
        let inp = k.dim("input_blocks.0.0.weight", 1).max(k.dim("conv_in.weight", 1));
        if inp > 4 {
            return Found::Unsupported("Stable Diffusion inpainting / modifica (vuole una maschera)");
        }
        let ctx = k.m.iter().filter(|(n, s)| n.ends_with("attn2.to_k.weight") && s.len() == 2).map(|(_, s)| s[1]).max().unwrap_or(0);
        let vpred = k.has("v_pred") || obj.contains_key("v_pred") || obj.contains_key("edm_vpred.sigma_max") || ["vpred", "v-pred", "v_pred"].iter().any(|w| h.contains(w));
        return match ctx {
            768 => Found::Model("sd15"),
            1024 => Found::Model("sd20"),
            1280 => Found::Unsupported("SDXL Refiner"),
            2048 => Found::Model(if vpred { "sdxl_vpred" } else { "sdxl" }),
            _ => Found::Unknown,
        };
    }
    // Flux 1 with Diffusers names in a single file: ComfyUI converts it
    if k.has("x_embedder.weight") && k.starts("single_transformer_blocks.") {
        if k.starts("double_stream_modulation_img.") || k.starts("distilled_guidance_layer.") {
            return Found::Unsupported("un modello Flux 2 / Chroma in formato Diffusers");
        }
        return Found::Model(if k.starts("time_text_embed.guidance_embedder.") && !h.contains("schnell") { "flux_dev" } else { "flux_schnell" });
    }
    if k.starts("condition_embedder.") && k.starts("blocks.") {
        return Found::Unsupported("Wan in formato Diffusers");
    }

    if k.has("decoder.conv_in.weight") || k.has("decoder.conv_in.conv.weight") || (k.starts("decoder.") && (k.starts("encoder.") || k.starts("quant_conv") || k.starts("post_quant_conv"))) {
        return Found::NotModel("un VAE");
    }
    if k.has("dec_in_proj.weight") || k.starts("vocoder.") {
        return Found::NotModel("un VAE audio");
    }
    if k.starts("vision_model.") || k.starts("visual.") {
        return Found::NotModel("un encoder di immagini");
    }
    if k.starts("wav2vec2.") {
        return Found::NotModel("un encoder audio");
    }
    if k.contains(".self_attn.q_proj") || k.has("token_embd.weight") || k.has("shared.weight") || k.has("embed_tokens.weight") || k.starts("text_model.") || k.starts("language_model.") {
        return Found::NotModel("un modello di linguaggio o un encoder di testo");
    }
    Found::Unknown
}

/// What to tell the user about a file that can't be started (None = it can).
pub fn explain(f: &Found) -> Option<String> {
    match f {
        Found::Model(_) => None,
        Found::Unsupported(n) => Some(format!("Questo file è {n}: l'app non ha ancora un flusso per questo tipo di modello.")),
        Found::NotModel(n) => Some(format!("Questo file è {n}, non un modello che si può avviare da solo.")),
        Found::Unknown => Some("Non riconosco il tipo di questo modello: ComfyUI non saprebbe caricarlo.".into()),
    }
}

/// Families with the same tensors: only the user or the name can tell them apart.
pub fn same_group(a: &str, b: &str) -> bool {
    let g = |x: &str| match x {
        "flux_dev" | "flux_schnell" => "flux",
        "sdxl" | "sdxl_vpred" => "sdxl",
        _ => "",
    };
    a == b || (!g(a).is_empty() && g(a) == g(b))
}

/// Official repositories split in many files (Diffusers / original format) and the same weights already
/// prepared for ComfyUI: (original, ComfyUI repo, `family_key` of the file). Only open, ungated originals.
const COMFY_COPIES: &[(&str, &str, &str)] = &[
    ("qwen/qwen-image", "Comfy-Org/Qwen-Image_ComfyUI", "qwen-image"),
    ("qwen/qwen-image-2512", "Comfy-Org/Qwen-Image_ComfyUI", "qwen-image-2512"),
    ("qwen/qwen-image-2.1", "Comfy-Org/Qwen-Image-2.1", "qwen-image-2.1"),
    ("unsloth/qwen-image-2.1", "Comfy-Org/Qwen-Image-2.1", "qwen-image-2.1"),
    ("qwen/qwen-image-2.1-turbo", "Comfy-Org/Qwen-Image-2.1", "qwen-image-2.1-turbo"),
    ("tongyi-mai/z-image", "Comfy-Org/z_image", "z-image"),
    ("tongyi-mai/z-image-turbo", "Comfy-Org/z_image_turbo", "z-image-turbo"),
    ("unsloth/z-image-turbo", "Comfy-Org/z_image_turbo", "z-image-turbo"),
    ("openmoss-team/moss-image-sft", "Comfy-Org/MOSS-Image", "moss-image-sft"),
    ("openmoss-team/moss-image-base", "Comfy-Org/MOSS-Image", "moss-image-base"),
    ("minimaxai/minimax-h3-image", "Comfy-Org/MiniMax-H3-Image", "minimax-h3-image-pruned"),
    ("minimaxai/minimax-h3", "Comfy-Org/MiniMax-H3", "minimax-h3-fl2va-pruned"),
    ("baidu/ernie-image", "Comfy-Org/ERNIE-Image", "ernie-image"),
    ("baidu/ernie-image-turbo", "Comfy-Org/ERNIE-Image", "ernie-image-turbo"),
    ("meituan-longcat/longcat-image", "Comfy-Org/LongCat-Image", "longcat-image"),
    ("black-forest-labs/flux.2-klein-4b", "Comfy-Org/flux2-klein-4B", "flux-2-klein-4b"),
    ("black-forest-labs/flux.2-klein-base-4b", "Comfy-Org/flux2-klein-4B", "flux-2-klein-base-4b"),
    ("alpha-vllm/lumina-image-2.0", "Comfy-Org/Lumina_Image_2.0_Repackaged", "lumina-2-model"),
    ("lodestones/chroma1-hd", "Comfy-Org/Chroma1-HD_repackaged", "chroma1-hd"),
    ("tencent/hunyuanvideo", "Comfy-Org/HunyuanVideo_repackaged", "hunyuan-video-t2v-720p"),
    ("tencent/hunyuanvideo-1.5", "Comfy-Org/HunyuanVideo_1.5_repackaged", "hunyuanvideo1.5-720p-t2v"),
    ("wan-ai/wan2.1-t2v-1.3b", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-t2v-1.3b"),
    ("wan-ai/wan2.1-t2v-14b", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-t2v-14b"),
    ("wan-ai/wan2.1-i2v-14b-480p", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-i2v-480p-14b"),
    ("wan-ai/wan2.1-i2v-14b-720p", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-i2v-720p-14b"),
    ("wan-ai/wan2.1-vace-14b", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-vace-14b"),
    ("wan-ai/wan2.1-vace-1.3b", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "wan2.1-vace-1.3b"),
    ("wan-ai/wan2.2-t2v-a14b", "Comfy-Org/Wan_2.2_ComfyUI_Repackaged", "wan2.2-t2v-high-noise-14b"),
    ("wan-ai/wan2.2-i2v-a14b", "Comfy-Org/Wan_2.2_ComfyUI_Repackaged", "wan2.2-i2v-high-noise-14b"),
    ("wan-ai/wan2.2-ti2v-5b", "Comfy-Org/Wan_2.2_ComfyUI_Repackaged", "wan2.2-ti2v-5b"),
];

/// Same model, ready for ComfyUI: (repo, family of files) for an official repo that ComfyUI can't load as it is.
pub fn comfy_copy(repo: &str) -> Option<(&'static str, &'static str)> {
    let r = repo.to_ascii_lowercase();
    let r = r.strip_suffix("-diffusers").unwrap_or(&r);
    COMFY_COPIES.iter().find(|(o, _, _)| *o == r).map(|(_, c, f)| (*c, *f))
}

/// GGUF header -> same JSON shape as a `.safetensors` header (names, shapes; metadata strings).
/// Err("TRUNCATED:<arch>") when more bytes are needed.
pub fn gguf_header(b: &[u8]) -> Result<Value, String> {
    if b.len() < 24 || &b[0..4] != b"GGUF" {
        return Err("Non è un file GGUF.".into());
    }
    let mut meta = Map::new();
    let mut out = Map::new();
    let mut p = 4usize;
    match walk(b, &mut p, &mut meta, &mut out) {
        Some(()) => {
            out.insert("__metadata__".into(), Value::Object(meta));
            Ok(Value::Object(out))
        }
        None => Err(format!("TRUNCATED:{}", meta.get("general.architecture").and_then(|v| v.as_str()).unwrap_or(""))),
    }
}

fn take<'a>(b: &'a [u8], p: &mut usize, n: usize) -> Option<&'a [u8]> {
    let s = b.get(*p..p.checked_add(n)?)?;
    *p += n;
    Some(s)
}
fn u32_at(b: &[u8], p: &mut usize) -> Option<u32> {
    Some(u32::from_le_bytes(take(b, p, 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], p: &mut usize) -> Option<u64> {
    Some(u64::from_le_bytes(take(b, p, 8)?.try_into().ok()?))
}
fn str_at(b: &[u8], p: &mut usize) -> Option<String> {
    let n = u64_at(b, p)? as usize;
    Some(String::from_utf8_lossy(take(b, p, n)?).into_owned())
}
fn width(t: u32) -> Option<usize> {
    Some(match t {
        0 | 1 | 7 => 1,
        2 | 3 => 2,
        4..=6 => 4,
        10..=12 => 8,
        _ => return None,
    })
}

fn walk(b: &[u8], p: &mut usize, meta: &mut Map<String, Value>, out: &mut Map<String, Value>) -> Option<()> {
    let _version = u32_at(b, p)?;
    let n_tensors = u64_at(b, p)?;
    let n_kv = u64_at(b, p)?;
    let mut orig: HashMap<String, Vec<u64>> = HashMap::new();
    for _ in 0..n_kv {
        let k = str_at(b, p)?;
        match u32_at(b, p)? {
            8 => {
                let v = str_at(b, p)?;
                if v.len() < 4096 {
                    meta.insert(k, json!(v));
                }
            }
            9 => {
                fn skip_arr(b: &[u8], p: &mut usize, et: u32, n: usize, depth: u8) -> Option<()> {
                    if depth > 8 || n > b.len().saturating_sub(*p) {
                        return None;
                    }
                    match et {
                        8 => {
                            for _ in 0..n {
                                let l = usize::try_from(u64_at(b, p)?).ok()?;
                                take(b, p, l)?;
                            }
                        }
                        9 => {
                            for _ in 0..n {
                                let sub_et = u32_at(b, p)?;
                                let sub_n = usize::try_from(u64_at(b, p)?).ok()?;
                                skip_arr(b, p, sub_et, sub_n, depth + 1)?;
                            }
                        }
                        _ => {
                            let w = width(et)?;
                            take(b, p, n.checked_mul(w)?)?;
                        }
                    }
                    Some(())
                }
                let et = u32_at(b, p)?;
                let n = usize::try_from(u64_at(b, p)?).ok()?;
                if et != 8 && et != 9 {
                    let w = width(et)?;
                    let raw = take(b, p, n.checked_mul(w)?)?;
                    // shapes GGUF can't express (5D convolutions) are stored apart by ComfyUI's converter
                    if let Some(name) = k.strip_prefix("comfy.gguf.orig_shape.") {
                        orig.insert(name.to_string(), raw.chunks(w).map(|c| c.iter().rev().fold(0u64, |a, x| (a << 8) | *x as u64)).collect());
                    }
                } else {
                    skip_arr(b, p, et, n, 0)?;
                }
            }
            t => {
                take(b, p, width(t)?)?;
            }
        }
    }
    for _ in 0..n_tensors {
        let name = str_at(b, p)?;
        let nd = u32_at(b, p)? as usize;
        if nd > 8 {
            return None;
        }
        let mut dims = (0..nd).map(|_| u64_at(b, p)).collect::<Option<Vec<u64>>>()?;
        dims.reverse();
        let ty = u32_at(b, p)?;
        u64_at(b, p)?;
        let shape = orig.get(&name).cloned().unwrap_or(dims);
        out.insert(name, json!({"dtype": format!("GGML{ty}"), "shape": shape}));
    }
    Some(())
}
