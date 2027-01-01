//! Zero-download header inspection, architecture fingerprinting, companion auto-pairing,
//! and per-GPU VRAM estimation for Image & Video models (Hugging Face & CivitAI).
//!
//! Reads only the tiny JSON header of `.safetensors` files (HTTP Range 0..256 KB),
//! `.gguf` metadata headers, or `model_index.json` / `scheduler_config.json` for `diffusers`
//! repos — never downloading multi-gigabyte weights onto the user's PC or phone.

use crate::hub::GPUS;
use crate::media_family::{self, Found};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const GIB: f64 = 1024.0 * 1024.0 * 1024.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFile {
    pub role: String, // "clip", "clip2", "clip3", "vae", "clip_vision", "audio_vae", "upscaler"
    pub repo: String,
    pub file: String,
    pub loader: String, // e.g. "CLIPLoader", "CLIPLoaderGGUF", "DualCLIPLoader", "VAELoader"
    #[serde(default)]
    pub clip_type: String, // e.g. "flux", "sd3", "wan", "ltxv", "hunyuan_video", "chroma", "lumina2"
    pub size_gib: f64,
    #[serde(default)]
    pub min_vram_gib: f64,
    #[serde(default)]
    pub max_vram_gib: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaVariant {
    pub name: String,
    pub file: String,
    pub size: u64,
    pub packaging: String, // "checkpoint" | "unet" | "gguf" | "diffusers"
    pub dtype: String,     // "bf16" | "fp16" | "fp8" | "gguf" | "int8" | "unknown"
    #[serde(default)]
    pub low_noise_file: Option<String>,
    #[serde(default)]
    pub civitai_url: Option<String>,
    #[serde(default)]
    pub warning: Option<String>,
    #[serde(default)]
    pub incompatible_quant: bool,
    /// CivitAI: download link of the LOW-noise partner (Wan 2.2 A14B pairs are separate versions there)
    #[serde(default)]
    pub low_noise_civitai_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaDefaults {
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub cfg: f64,
    pub sampler: String,
    pub scheduler: String,
    #[serde(default)]
    pub shift: Option<f64>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub seconds: Option<u32>,
    #[serde(default)]
    pub vpred: bool,
    #[serde(default)]
    pub distilled: bool,
    #[serde(default)]
    pub modes: Vec<String>,
    #[serde(default)]
    pub trigger_words: Vec<String>,
    #[serde(default)]
    pub negative_default: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafetensorsFingerprint {
    pub arch: String,
    pub kind: String,      // "image" | "video"
    pub packaging: String, // "checkpoint" | "unet"
    pub has_clip: bool,
    pub has_vae: bool,
    pub vpred: bool,
    pub dtype: String,
    pub incompatible_quant: Option<String>,
    pub tensor_count: usize,
    pub confidence: String, // "high" | "unknown"
    /// Why this file can't be started (another kind of model, or a component), if so.
    pub problem: Option<String>,
}

/// Parses a raw `.safetensors` byte prefix (8-byte LE header length + JSON header).
/// Returns `(header_json, needed_total_bytes)` — if `bytes.len() < needed_total_bytes`,
/// caller can fetch a slightly larger HTTP Range.
pub fn parse_safetensors_header(bytes: &[u8]) -> Result<(Value, usize), String> {
    if bytes.len() < 16 {
        return Err("Intestazione safetensors troppo corta.".into());
    }
    let header_len = u64::from_le_bytes(bytes[0..8].try_into().unwrap()) as usize;
    if header_len == 0 || header_len > 32 * 1024 * 1024 {
        return Err("Intestazione safetensors non valida.".into());
    }
    let needed = 8 + header_len;
    if bytes.len() < needed {
        return Err(format!("TRUNCATED:{needed}"));
    }
    let json_slice = &bytes[8..needed];
    let val: Value =
        serde_json::from_slice(json_slice).map_err(|_| "Header JSON safetensors non leggibile.".to_string())?;
    Ok((val, needed))
}

/// What a `.safetensors` file is, from its header: family (same rules as ComfyUI), format, packaging.
pub fn fingerprint_safetensors(header: &Value, hint_name: &str) -> SafetensorsFingerprint {
    let empty = serde_json::Map::new();
    let obj = header.as_object().unwrap_or(&empty);
    let meta_str = obj.get("__metadata__").map(|v| v.to_string().to_ascii_lowercase()).unwrap_or_default();
    let mut has_clip = false;
    let mut has_vae = false;
    let mut has_vpred_key = meta_str.contains("v_prediction");
    let mut comfy_quant = meta_str.contains("_quantization_metadata");
    let mut dtype_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut tensor_count = 0usize;
    for (k, v) in obj {
        if k == "__metadata__" {
            continue;
        }
        tensor_count += 1;
        // only the weights count: a quantized file is full of small float scales
        if k.ends_with(".weight") {
            if let Some(dt) = v.get("dtype").and_then(|d| d.as_str()) {
                *dtype_counts.entry(dt.to_ascii_uppercase()).or_insert(0) += 1;
            }
        }
        comfy_quant |= k.ends_with(".comfy_quant");
        has_vpred_key |= k == "v_pred" || k == "edm_vpred.sigma_max";
        has_vae |= k.starts_with("first_stage_model.") || k.starts_with("vae.");
        has_clip |= k.starts_with("cond_stage_model.") || k.starts_with("conditioner.embedders.") || k.starts_with("text_encoders.");
    }
    let has_int8 = dtype_counts.contains_key("I8");
    let top = dtype_counts.iter().max_by_key(|(_, n)| **n).map(|(d, _)| d.as_str()).unwrap_or("");
    let dtype = if has_int8 || comfy_quant && dtype_counts.contains_key("U8") {
        "int8"
    } else if dtype_counts.keys().any(|d| d.starts_with("F8_")) {
        "fp8"
    } else {
        match top {
            "BF16" => "bf16",
            "F16" => "fp16",
            "F32" => "fp32",
            "U8" => "int8",
            _ => "unknown",
        }
    };
    // INT8 / W4A8 written by ComfyUI's tools says so in the file, and ComfyUI loads it; any other INT8 it can't
    let incompatible_quant = (has_int8 && !comfy_quant).then(|| "Questo file è in un formato INT8 che ComfyUI non legge. Scegli una variante BF16, FP8 o GGUF.".to_string());
    let vpred_hint = if has_vpred_key { " vpred" } else { "" };
    let found = media_family::detect(header, &format!("{hint_name}{vpred_hint}"));
    let (arch, confidence) = match &found {
        Found::Model(a) => (*a, "high"),
        _ => ("", "unknown"),
    };
    let packaging = if has_vae && (has_clip || arch == "ltxv" || arch == "ltx2") {
        // LTX official checkpoints embed the VAE only (the text encoder is separate)
        "checkpoint"
    } else {
        "unet"
    };
    SafetensorsFingerprint {
        arch: arch.into(),
        kind: if is_video_arch(arch) { "video" } else { "image" }.into(),
        packaging: packaging.into(),
        has_clip,
        has_vae,
        vpred: arch == "sdxl_vpred",
        dtype: dtype.into(),
        incompatible_quant,
        tensor_count,
        confidence: confidence.into(),
        problem: media_family::explain(&found),
    }
}

/// MiniMax H3 (text/image to video with audio) from a repo name, tag or file name.
pub fn is_minimax_h3_text(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    t.contains("minimax-h3") || t.contains("minimax_h3") || t.contains("minimaxh3") || t.contains("minimax h3")
}

/// LTX-2.x (video + audio, Gemma text encoder) rather than the old LTX-Video 0.9 (T5).
pub fn is_ltx2_text(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    ["ltx-2", "ltx2", "ltx_2", "ltx 2", "ltxv2", "ltxv-2", "ltx25", "ltx23"].iter().any(|k| t.contains(k))
}

/// LTX 2.5 uses the Gemma 4 encoder; LTX 2 / 2.3 use Gemma 3.
pub fn is_ltx25_text(t: &str) -> bool {
    let t = t.to_ascii_lowercase();
    ["ltx-2.5", "ltx2.5", "ltx_2.5", "ltx_2_5", "ltx-2-5", "ltx25", "ltx 2.5"].iter().any(|k| t.contains(k))
}

/// Fingerprints a `diffusers` `model_index.json` (plus optional `scheduler_config.json`).
pub fn fingerprint_diffusers(model_index: &Value, scheduler_cfg: Option<&Value>, repo: &str) -> (String, String, String, bool) {
    let cls = model_index
        .get("_class_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let cl = cls.to_ascii_lowercase();
    let rl = repo.to_ascii_lowercase();
    let vpred = scheduler_cfg
        .and_then(|s| s.get("prediction_type"))
        .and_then(|v| v.as_str())
        .map(|s| s.eq_ignore_ascii_case("v_prediction"))
        .unwrap_or(false);

    if cl.contains("wanimagetovideo") || (cl.contains("wan") && rl.contains("i2v")) {
        return ("wan_i2v".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("wan") {
        return ("wan_t2v".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("ltx2") {
        return ("ltx2".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("ltx") {
        return ("ltxv".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("hunyuanvideo") {
        return ("hunyuan_video".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("cogvideo") || cl.contains("mochi") || cl.contains("allegro") || cl.contains("video") {
        return ("diffusers_video".into(), "video".into(), "diffusers".into(), vpred);
    }
    if cl.contains("flux") {
        let a = if rl.contains("schnell") { "flux_schnell" } else { "flux_dev" };
        return (a.into(), "image".into(), "diffusers".into(), vpred);
    }
    if cl.contains("stablediffusion3") {
        return ("sd3".into(), "image".into(), "diffusers".into(), vpred);
    }
    if cl.contains("stablediffusionxl") {
        return (if vpred { "sdxl_vpred" } else { "sdxl" }.into(), "image".into(), "diffusers".into(), vpred);
    }
    if cl == "stablediffusionpipeline" {
        return ("sd15".into(), "image".into(), "diffusers".into(), vpred);
    }
    if cl.contains("lumina") {
        return ("lumina2".into(), "image".into(), "diffusers".into(), vpred);
    }
    if cl.contains("qwenimage") {
        return ("qwen_image".into(), "image".into(), "diffusers".into(), vpred);
    }
    // Generic diffusers image pipeline (Sana, PixArt, Kolors, AuraFlow, Kandinsky, custom pipelines...)
    ("diffusers_image".into(), "image".into(), "diffusers".into(), vpred)
}

/// Maps CivitAI `baseModel` string + name into our canonical architecture & kind.
pub fn arch_from_civitai_base(base_model: &str, name: &str) -> (String, String) {
    let b = base_model.to_ascii_lowercase();
    let n = name.to_ascii_lowercase();
    if b.contains("chroma") || n.contains("chroma") {
        return ("chroma".into(), "image".into());
    }
    if let Some(a) = new_family_from_text(&format!("{b} {n}")) {
        return (a.into(), if is_video_arch(a) { "video" } else { "image" }.into());
    }
    if b.contains("flux") {
        let a = if b.contains("schnell") || n.contains("schnell") { "flux_schnell" } else { "flux_dev" };
        return (a.into(), "image".into());
    }
    if b.contains("sd 3") || b.contains("sd3") {
        return ("sd3".into(), "image".into());
    }
    if b.contains("wan") {
        let a = if b.contains("i2v") || n.contains("i2v") { "wan_i2v" } else { "wan_t2v" };
        return (a.into(), "video".into());
    }
    if is_minimax_h3_text(&b) || is_minimax_h3_text(&n) {
        return ("minimax_h3".into(), "video".into());
    }
    if b.contains("ltx") {
        let a = if is_ltx2_text(&b) || is_ltx2_text(&n) { "ltx2" } else { "ltxv" };
        return (a.into(), "video".into());
    }
    if b.contains("hunyuan") && (b.contains("video") || n.contains("video")) {
        return ("hunyuan_video".into(), "video".into());
    }
    if b.contains("sd 2") {
        return ("sd20".into(), "image".into());
    }
    if b.contains("lumina") {
        return ("lumina2".into(), "image".into());
    }
    if b.contains("qwen") {
        return ("qwen_image".into(), "image".into());
    }
    if b.contains("illustrious") || b.contains("noob") || b.contains("pony") || b.contains("sdxl") || b.contains("xl") {
        let vpred = b.contains("vpred") || n.contains("vpred") || n.contains("v-pred") || n.contains("v_pred");
        return (if vpred { "sdxl_vpred" } else { "sdxl" }.into(), "image".into());
    }
    if b.contains("sd 1.5") || b.contains("sd 1.4") || b.contains("sd1") {
        return ("sd15".into(), "image".into());
    }
    let (a, k) = guess_arch_from_text(&n, &b);
    (a.into(), k.into())
}

/// Recent families from a repo / file / CivitAI name (used only when the file itself can't be read).
pub fn new_family_from_text(t: &str) -> Option<&'static str> {
    let t = t.to_ascii_lowercase().replace(['_', ' ', '.'], "-");
    let has = |k: &str| t.contains(k);
    Some(if has("minimax-h3-image") {
        "minimax_h3_image"
    } else if has("qwen-image-2-1") || has("qwen-image-21") {
        "qwen_image21"
    } else if has("z-image") || has("zimage") {
        "z_image"
    } else if has("flux-3") || has("flux3") {
        "flux3"
    } else if has("flux-2") || has("flux2") {
        if has("klein") {
            if has("9b") { "flux2_klein9b" } else { "flux2_klein4b" }
        } else {
            "flux2_dev"
        }
    } else if has("krea-2") || has("krea2") {
        "krea2"
    } else if has("moss-image") {
        "moss_image"
    } else if has("ideogram-4-6") {
        "ideogram46"
    } else if has("ernie-image") {
        "ernie_image"
    } else if has("longcat-image") {
        "longcat_image"
    } else if has("radiance") && has("chroma") {
        "chroma_radiance"
    } else if has("hunyuanvideo-1-5") || has("hunyuanvideo1-5") || has("hunyuan-video-1-5") {
        "hunyuan_video15"
    } else if has("wan") && has("ti2v") && has("5b") {
        "wan22_5b"
    } else if t.split('-').any(|w| w == "anima") {
        "anima"
    } else {
        return None;
    })
}

pub fn guess_arch_from_text(text: &str, extra: &str) -> (&'static str, &'static str) {
    let all = format!("{} {}", text.to_ascii_lowercase(), extra.to_ascii_lowercase());
    if let Some(a) = new_family_from_text(&all) {
        return (a, if is_video_arch(a) { "video" } else { "image" });
    }
    if all.contains("wan2") || all.contains("wan-2") || all.contains("wan_2") || all.contains("wan-ai") {
        return (if all.contains("i2v") { "wan_i2v" } else { "wan_t2v" }, "video");
    }
    if is_minimax_h3_text(&all) {
        return ("minimax_h3", "video");
    }
    if is_ltx2_text(&all) {
        return ("ltx2", "video");
    }
    if all.contains("ltx-video") || all.contains("ltxv") {
        return ("ltxv", "video");
    }
    if all.contains("hunyuanvideo") || all.contains("hunyuan-video") || all.contains("framepack") {
        return ("hunyuan_video", "video");
    }
    if all.contains("cogvideo") || all.contains("mochi") || all.contains("text-to-video") || all.contains("image-to-video") {
        return ("diffusers_video", "video");
    }
    if all.contains("chroma") {
        return ("chroma", "image");
    }
    if all.contains("flux") {
        return (if all.contains("schnell") { "flux_schnell" } else { "flux_dev" }, "image");
    }
    if all.contains("sd3") || all.contains("stable-diffusion-3") {
        return ("sd3", "image");
    }
    if all.contains("qwen-image") || all.contains("qwen_image") {
        return ("qwen_image", "image");
    }
    if all.contains("lumina") {
        return ("lumina2", "image");
    }
    if all.contains("illustrious") || all.contains("noobai") || all.contains("pony") || all.contains("sdxl") || all.contains("xl") {
        let vp = all.contains("vpred") || all.contains("v-pred") || all.contains("v_pred");
        return (if vp { "sdxl_vpred" } else { "sdxl" }, "image");
    }
    if all.contains("sd15") || all.contains("sd-1.5") || all.contains("v1-5") || all.contains("1.5") {
        return ("sd15", "image");
    }
    ("sdxl", "image")
}

/// Human-readable label for each supported architecture family.
pub fn arch_label(arch: &str) -> &'static str {
    match arch {
        "sd15" => "SD 1.5",
        "sdxl" => "SDXL / Pony / Illustrious",
        "sdxl_vpred" => "SDXL v-prediction",
        "flux_dev" => "Flux.1 Dev",
        "flux_schnell" => "Flux.1 Schnell",
        "chroma" => "Chroma",
        "sd3" => "Stable Diffusion 3 / 3.5",
        "qwen_image" => "Qwen-Image",
        "lumina2" => "Lumina 2",
        "sd20" => "SD 2.x / SD Turbo",
        "qwen_image21" => "Qwen-Image 2.1",
        "z_image" => "Z-Image",
        "flux2_klein4b" => "Flux.2 Klein 4B",
        "flux2_klein9b" => "Flux.2 Klein 9B",
        "flux2_dev" => "Flux.2 Dev",
        "flux3" => "Flux 3 Klein",
        "krea2" => "Krea 2",
        "anima" => "Anima",
        "moss_image" => "MOSS-Image",
        "ideogram46" => "Ideogram 4.6",
        "ernie_image" => "ERNIE-Image",
        "longcat_image" => "LongCat-Image",
        "chroma_radiance" => "Chroma Radiance",
        "minimax_h3_image" => "MiniMax H3 Image",
        "wan22_5b" => "Wan 2.2 5B (testo o immagine)",
        "hunyuan_video15" => "HunyuanVideo 1.5",
        "wan_t2v" => "Wan Video T2V",
        "wan_i2v" => "Wan Video I2V",
        "ltxv" => "LTX-Video",
        "ltx2" => "LTX-2 (video + audio)",
        "minimax_h3" => "MiniMax H3 (video + audio)",
        "hunyuan_video" => "HunyuanVideo",
        "diffusers_image" => "Diffusers (Immagini)",
        "diffusers_video" => "Diffusers (Video)",
        _ => "Checkpoint / Generico",
    }
}

pub fn is_video_arch(arch: &str) -> bool {
    matches!(arch, "wan_t2v" | "wan_i2v" | "ltxv" | "ltx2" | "wan22_5b" | "minimax_h3" | "hunyuan_video" | "hunyuan_video15" | "diffusers_video")
}

/// Auto-pairs companion Text Encoder(s), VAE, and optional CLIP-Vision for an architecture + GPU VRAM.
/// If the user's own Hugging Face repo already contains matching encoder/VAE files, prefers them first.
pub fn companions_for(arch: &str, packaging: &str, vram_gib: f64, repo: &str, tree: &[Value]) -> Vec<CompanionFile> {
    // a full checkpoint brings its own encoders and VAE (LTX ones only the VAE)
    if packaging == "diffusers" || (packaging == "checkpoint" && !matches!(arch, "ltxv" | "ltx2")) {
        return vec![];
    }
    if let Some(list) = official_companions(arch, vram_gib) {
        return list;
    }
    let mut out = Vec::new();
    let find_in_repo = |needles: &[&str], exts: &[&str]| -> Option<(String, f64)> {
        for f in tree {
            if f.get("type").and_then(|t| t.as_str()) != Some("file") {
                continue;
            }
            let path = f.get("path").and_then(|p| p.as_str()).unwrap_or("");
            let lower = path.to_ascii_lowercase();
            if !exts.iter().any(|e| lower.ends_with(e)) {
                continue;
            }
            if needles.iter().all(|n| lower.contains(n)) {
                let sz = f
                    .pointer("/lfs/size")
                    .and_then(|s| s.as_u64())
                    .or_else(|| f.get("size").and_then(|s| s.as_u64()))
                    .unwrap_or(0) as f64
                    / GIB;
                return Some((path.to_string(), sz.max(0.2)));
            }
        }
        None
    };

    match arch {
        "ltxv" => {
            let (tr, tf, tl, ts) = if vram_gib < 18.0 {
                ("city96/t5-v1_1-xxl-encoder-gguf", "t5-v1_1-xxl-encoder-Q5_K_M.gguf", "CLIPLoaderGGUF", 3.4)
            } else {
                ("comfyanonymous/flux_text_encoders", "t5xxl_fp8_e4m3fn_scaled.safetensors", "CLIPLoader", 4.9)
            };
            out.push(CompanionFile {
                role: "clip".into(),
                repo: tr.into(),
                file: tf.into(),
                loader: tl.into(),
                clip_type: "ltxv".into(),
                size_gib: ts,
                min_vram_gib: 0.0,
                max_vram_gib: 0.0,
            });
            if packaging != "checkpoint" {
                // each LTX-Video generation has its own VAE: the repo's one first, else the matching open copy
                let r = repo.to_ascii_lowercase();
                let (vr, vf, vs) = match find_in_repo(&["vae"], &[".safetensors"]) {
                    Some((f, sz)) => (repo.to_string(), f, sz),
                    None if r.contains("13b") || r.contains("0.9.7") || r.contains("0.9.8") => ("wsbagnsv1/ltxv-13b-0.9.7-dev-GGUF".into(), "ltxv-13b-0.9.7-vae-BF16.safetensors".into(), 2.32),
                    None if r.contains("0.9.6") => ("city96/LTX-Video-0.9.6-dev-gguf".into(), "LTX-Video-0.9.6-VAE-BF16.safetensors".into(), 2.32),
                    None if r.contains("0.9.5") => ("city96/LTX-Video-0.9.5-gguf".into(), "LTX-Video-0.9.5-VAE-BF16.safetensors".into(), 2.32),
                    None => ("city96/LTX-Video-gguf".to_string(), "LTX-Video-VAE-BF16.safetensors".to_string(), 0.78),
                };
                {
                    out.push(CompanionFile {
                        role: "vae".into(),
                        repo: vr,
                        file: vf,
                        loader: "VAELoader".into(),
                        clip_type: String::new(),
                        size_gib: vs,
                        min_vram_gib: 0.0,
                        max_vram_gib: 0.0,
                    });
                }
            }
        }
        "ltx2" | "minimax_h3" => {
            // the repo's own encoder / VAEs first (uncensored bundles ship them), else the official ones
            let files: Vec<(String, f64)> = tree
                .iter()
                .filter(|f| f.get("type").and_then(|t| t.as_str()) == Some("file"))
                .filter_map(|f| {
                    let path = f.get("path")?.as_str()?.to_string();
                    let low = path.to_ascii_lowercase();
                    if !(low.ends_with(".safetensors") || low.ends_with(".gguf")) {
                        return None;
                    }
                    let sz = f.pointer("/lfs/size").and_then(|s| s.as_u64()).or_else(|| f.get("size").and_then(|s| s.as_u64())).unwrap_or(0) as f64 / GIB;
                    Some((path, sz.max(0.2)))
                })
                .collect();
            // Comfy-Org keeps many versions side by side (some too big for Colab): there the tested set below is used
            let comfy_org = repo.starts_with("Comfy-Org/");
            let pick = |want: &dyn Fn(&str) -> bool| files.iter().filter(|_| !comfy_org).find(|(p, _)| want(&p.to_ascii_lowercase())).cloned();
            let fname = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
            let own_te = pick(&|l: &str| {
                let n = l.rsplit('/').next().unwrap_or(l);
                !n.contains("connector")
                    && (l.contains("text_encoder") || n.contains("textencoder") || n.contains("text-encoder") || n.contains("gemma") || n.contains("qwen3vl") || n.contains("qwen3_vl"))
            });
            let own_conn = pick(&|l: &str| l.contains("connector"));
            let own_vae = pick(&|l: &str| l.contains("vae") && !l.contains("audio"));
            let own_audio = pick(&|l: &str| l.contains("vae") && l.contains("audio"));
            let ltx25 = arch == "ltx2" && (is_ltx25_text(repo) || files.iter().any(|(p, _)| is_ltx25_text(&fname(p))));
            let comp = |role: &str, r: &str, f: &str, loader: &str, ct: &str, sz: f64| CompanionFile {
                role: role.into(),
                repo: r.into(),
                file: f.into(),
                loader: loader.into(),
                clip_type: ct.into(),
                size_gib: sz,
                min_vram_gib: 0.0,
                max_vram_gib: 0.0,
            };
            let ct = if arch == "minimax_h3" { "minimax" } else { "ltxv" };
            let gguf_loader = |f: &str| if f.to_ascii_lowercase().ends_with(".gguf") { "CLIPLoaderGGUF" } else { "CLIPLoader" };
            if arch == "minimax_h3" {
                match own_te {
                    Some((f, sz)) => out.push(comp("clip", repo, &f, gguf_loader(&f), ct, sz)),
                    // Q4 GGUF of the 32B Qwen3-VL encoder: tested on L4 (the official nvfp4 one is for Blackwell GPUs)
                    None => out.push(comp("clip", "MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M", "Sakura-MiniMax-H3-TextEncoder-Uncensored-Q4_K_M-14.05GiB.gguf", "CLIPLoaderGGUF", ct, 14.05)),
                }
            } else if ltx25 {
                match own_te {
                    Some((f, sz)) => out.push(comp("clip", repo, &f, gguf_loader(&f), ct, sz)),
                    // Lightricks/LTX-2.5 is gated: this int8 Gemma 4 encoder (with the LTX projection) is open
                    None => out.push(comp("clip", "DeepNeuralNerd/Gemma-4-12B-it-uncensored-heretic-DeepNeuralNerd-LTX_2.5_ComfyUI", "Gemma-4-12B-it-uncensored-heretic - DeepNeuralNerd -LTX 2.5-ComfyUI-int8convrot.safetensors", "CLIPLoader", ct, 12.26)),
                }
            } else {
                // LTX 2 / 2.3: Gemma 3 + the model's embeddings connector (unsloth's recipe)
                match own_te {
                    Some((f, sz)) => out.push(comp("clip", repo, &f, "DualCLIPLoaderGGUF", ct, sz)),
                    None => out.push(comp("clip", "unsloth/gemma-3-12b-it-qat-GGUF", "gemma-3-12b-it-qat-UD-Q4_K_XL.gguf", "DualCLIPLoaderGGUF", ct, 7.3)),
                }
                let dist = repo.to_ascii_lowercase().contains("distill") || files.iter().any(|(p, _)| p.to_ascii_lowercase().contains("distill"));
                match own_conn {
                    Some((f, sz)) => out.push(comp("clip2", repo, &f, "DualCLIPLoaderGGUF", ct, sz)),
                    None => {
                        let conn = if dist { "text_encoders/ltx-2.3-22b-distilled_embeddings_connectors.safetensors" } else { "text_encoders/ltx-2.3-22b-dev_embeddings_connectors.safetensors" };
                        out.push(comp("clip2", "unsloth/LTX-2.3-GGUF", conn, "DualCLIPLoaderGGUF", ct, 2.15));
                    }
                }
            }
            if packaging != "checkpoint" {
                match (own_vae, arch) {
                    (Some((f, sz)), _) => out.push(comp("vae", repo, &f, "VAELoader", "", sz)),
                    (None, "minimax_h3") => out.push(comp("vae", "Comfy-Org/MiniMax-H3", "vae/minimax_h3_video_vae_fp16.safetensors", "VAELoader", "", 4.85)),
                    (None, _) if ltx25 => out.push(comp("vae", "unsloth/LTX-2.5-GGUF", "vae/ltx-2.5-video-vae-conv-bf16.safetensors", "VAELoader", "", 1.35)),
                    (None, _) => out.push(comp("vae", "unsloth/LTX-2.3-GGUF", "vae/ltx-2.3-22b-dev_video_vae.safetensors", "VAELoader", "", 1.35)),
                }
                match (own_audio, arch) {
                    (Some((f, sz)), _) => out.push(comp("audio_vae", repo, &f, "VAELoader", "", sz)),
                    (None, "minimax_h3") => out.push(comp("audio_vae", "Comfy-Org/MiniMax-H3", "vae/minimax_h3_audio_vae_fp32.safetensors", "VAELoader", "", 0.56)),
                    (None, _) if ltx25 => out.push(comp("audio_vae", "unsloth/LTX-2.5-GGUF", "vae/ltx-2.5-audio-vae-bf16.safetensors", "VAELoader", "", 0.34)),
                    (None, _) => out.push(comp("audio_vae", "unsloth/LTX-2.3-GGUF", "vae/ltx-2.3-22b-dev_audio_vae.safetensors", "VAELoader", "", 0.34)),
                }
            }
        }
        _ => {}
    }
    out
}

/// Encoders and VAE of ComfyUI's official workflow for each family (all from open repos, checked).
/// Smaller encoders on the 16 GB T4. None = the family needs a look at the repo (LTX, MiniMax H3).
fn official_companions(arch: &str, vram_gib: f64) -> Option<Vec<CompanionFile>> {
    let t4 = vram_gib < 18.0;
    let c = |role: &str, repo: &str, file: &str, loader: &str, ct: &str, size_gib: f64| CompanionFile {
        role: role.into(),
        repo: repo.into(),
        file: file.into(),
        loader: loader.into(),
        clip_type: ct.into(),
        size_gib,
        min_vram_gib: 0.0,
        max_vram_gib: 0.0,
    };
    let vae = |repo: &str, file: &str, sz: f64| c("vae", repo, file, "VAELoader", "", sz);
    // black-forest-labs keeps ae.safetensors behind a license page: Comfy-Org publishes the same file openly
    let flux_vae = || vae("Comfy-Org/Lumina_Image_2.0_Repackaged", "split_files/vae/ae.safetensors", 0.31);
    let flux2_vae = || vae("Comfy-Org/flux2-dev", "split_files/vae/flux2-vae.safetensors", 0.31);
    let qwen_vae = || vae("Comfy-Org/Qwen-Image_ComfyUI", "split_files/vae/qwen_image_vae.safetensors", 0.24);
    let t5 = |role: &str, loader: &str, ct: &str| {
        if t4 {
            c(role, "city96/t5-v1_1-xxl-encoder-gguf", "t5-v1_1-xxl-encoder-Q5_K_M.gguf", &format!("{loader}GGUF"), ct, 3.4)
        } else {
            c(role, "comfyanonymous/flux_text_encoders", "t5xxl_fp8_e4m3fn_scaled.safetensors", loader, ct, 4.9)
        }
    };
    let umt5 = || {
        if t4 {
            c("clip", "city96/umt5-xxl-encoder-gguf", "umt5-xxl-encoder-Q5_K_M.gguf", "CLIPLoaderGGUF", "wan", 4.1)
        } else {
            c("clip", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "split_files/text_encoders/umt5_xxl_fp8_e4m3fn_scaled.safetensors", "CLIPLoader", "wan", 6.3)
        }
    };
    let qwen4b = |ct: &str| {
        if t4 {
            c("clip", "Comfy-Org/z_image_turbo", "split_files/text_encoders/qwen_3_4b_fp8_mixed.safetensors", "CLIPLoader", ct, 5.25)
        } else {
            c("clip", "Comfy-Org/z_image_turbo", "split_files/text_encoders/qwen_3_4b.safetensors", "CLIPLoader", ct, 7.49)
        }
    };
    let qwen3vl8b = |ct: &str| {
        if t4 {
            c("clip", "Comfy-Org/Qwen3-VL", "text_encoders/qwen3vl_8b_w4a8.safetensors", "CLIPLoader", ct, 5.88)
        } else {
            c("clip", "Comfy-Org/Qwen3-VL", "text_encoders/qwen3vl_8b_int8_convrot.safetensors", "CLIPLoader", ct, 8.71)
        }
    };
    let qwen3vl4b = |ct: &str| c("clip", "Comfy-Org/Krea-2", "text_encoders/qwen3vl_4b_int8_convrot.safetensors", "CLIPLoader", ct, 4.52);
    let qwen25vl = |repo: &str, ct: &str| c("clip", repo, "split_files/text_encoders/qwen_2.5_vl_7b_fp8_scaled.safetensors", "CLIPLoader", ct, 8.74);
    const SD35: &str = "Comfy-Org/stable-diffusion-3.5-fp8";
    Some(match arch {
        "sd15" => vec![
            c("clip", SD35, "text_encoders/clip_l.safetensors", "CLIPLoader", "stable_diffusion", 0.23),
            vae("stabilityai/sd-vae-ft-mse-original", "vae-ft-mse-840000-ema-pruned.safetensors", 0.31),
        ],
        "sdxl" | "sdxl_vpred" => vec![
            c("clip", SD35, "text_encoders/clip_l.safetensors", "DualCLIPLoader", "sdxl", 0.23),
            c("clip2", SD35, "text_encoders/clip_g.safetensors", "DualCLIPLoader", "sdxl", 1.29),
            vae("madebyollin/sdxl-vae-fp16-fix", "sdxl_vae.safetensors", 0.31),
        ],
        "sd3" => vec![
            c("clip", SD35, "text_encoders/clip_l.safetensors", "TripleCLIPLoader", "sd3", 0.23),
            c("clip2", SD35, "text_encoders/clip_g.safetensors", "TripleCLIPLoader", "sd3", 1.29),
            c("clip3", "comfyanonymous/flux_text_encoders", "t5xxl_fp8_e4m3fn_scaled.safetensors", "TripleCLIPLoader", "sd3", 4.9),
            vae("Shio-Koube/SD-3.5-vae", "diffusion_pytorch_model.safetensors", 0.16),
        ],
        "flux_dev" | "flux_schnell" => vec![
            c("clip", "comfyanonymous/flux_text_encoders", "clip_l.safetensors", if t4 { "DualCLIPLoaderGGUF" } else { "DualCLIPLoader" }, "flux", 0.23),
            t5("clip2", "DualCLIPLoader", "flux"),
            flux_vae(),
        ],
        "chroma" => vec![t5("clip", "CLIPLoader", "chroma"), flux_vae()],
        // works directly on pixels: no VAE to download ("pixel_space" is built into ComfyUI)
        "chroma_radiance" => vec![t5("clip", "CLIPLoader", "chroma")],
        "flux2_klein4b" => vec![qwen4b("flux2"), flux2_vae()],
        "flux2_klein9b" => vec![c("clip", "Comfy-Org/flux2-klein-9B", "split_files/text_encoders/qwen_3_8b_fp8mixed.safetensors", "CLIPLoader", "flux2", 8.07), flux2_vae()],
        "flux2_dev" => vec![c("clip", "Comfy-Org/flux2-dev", "split_files/text_encoders/mistral_3_small_flux2_fp8.safetensors", "CLIPLoader", "flux2", 16.8), flux2_vae()],
        "flux3" => vec![qwen3vl4b("flux3"), flux2_vae()],
        "krea2" => vec![qwen3vl4b("krea2"), qwen_vae()],
        "anima" => vec![c("clip", "circlestone-labs/Anima", "split_files/text_encoders/qwen_3_06b_base.safetensors", "CLIPLoader", "stable_diffusion", 1.11), qwen_vae()],
        "qwen_image" => vec![qwen25vl("Comfy-Org/Qwen-Image_ComfyUI", "qwen_image"), qwen_vae()],
        "qwen_image21" => vec![qwen3vl8b("qwen_image"), vae("Comfy-Org/Qwen-Image-2.1", "vae/qwen_image_2.1_vae_bf16.safetensors", 0.63)],
        "longcat_image" => vec![qwen25vl("Comfy-Org/Qwen-Image_ComfyUI", "longcat_image"), flux_vae()],
        "lumina2" => vec![
            c("clip", "Comfy-Org/Lumina_Image_2.0_Repackaged", "split_files/text_encoders/gemma_2_2b_fp16.safetensors", "CLIPLoader", "lumina2", 4.87),
            flux_vae(),
        ],
        "z_image" => vec![qwen4b("lumina2"), flux_vae()],
        "moss_image" => vec![
            if t4 {
                c("clip", "Comfy-Org/MOSS-Image", "text_encoders/qwen3.5_9b_w4a8_gptq.safetensors", "CLIPLoader", "moss_image", 6.84)
            } else {
                c("clip", "Comfy-Org/MOSS-Image", "text_encoders/qwen3.5_9b_int8_convrot.safetensors", "CLIPLoader", "moss_image", 9.08)
            },
            vae("Comfy-Org/MOSS-Image", "vae/flux2-vae_small.safetensors", 0.23),
        ],
        "ideogram46" => vec![qwen3vl8b("ideogram4"), flux2_vae()],
        "ernie_image" => vec![c("clip", "Comfy-Org/ERNIE-Image", "text_encoders/ministral-3-3b.safetensors", "CLIPLoader", "flux2", 7.19), flux2_vae()],
        "minimax_h3_image" => vec![
            // same encoder as the H3 video model: the Q4 GGUF fits Colab's RAM, the official files don't
            c("clip", "MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M", "Sakura-MiniMax-H3-TextEncoder-Uncensored-Q4_K_M-14.05GiB.gguf", "CLIPLoaderGGUF", "minimax", 14.05),
            vae("Comfy-Org/MiniMax-H3-Image", "vae/minimax_h3_image_vae_fp16.safetensors", 1.09),
        ],
        "wan_t2v" => vec![umt5(), vae("Comfy-Org/Wan_2.1_ComfyUI_repackaged", "split_files/vae/wan_2.1_vae.safetensors", 0.24)],
        "wan_i2v" => vec![
            umt5(),
            vae("Comfy-Org/Wan_2.1_ComfyUI_repackaged", "split_files/vae/wan_2.1_vae.safetensors", 0.24),
            c("clip_vision", "Comfy-Org/Wan_2.1_ComfyUI_repackaged", "split_files/clip_vision/clip_vision_h.safetensors", "CLIPVisionLoader", "", 1.2),
        ],
        "wan22_5b" => vec![umt5(), vae("Comfy-Org/Wan_2.2_ComfyUI_Repackaged", "split_files/vae/wan2.2_vae.safetensors", 1.31)],
        "hunyuan_video" => vec![
            c("clip", "Comfy-Org/HunyuanVideo_repackaged", "split_files/text_encoders/clip_l.safetensors", "DualCLIPLoader", "hunyuan_video", 0.23),
            c("clip2", "Comfy-Org/HunyuanVideo_repackaged", "split_files/text_encoders/llava_llama3_fp8_scaled.safetensors", "DualCLIPLoader", "hunyuan_video", 8.47),
            vae("Comfy-Org/HunyuanVideo_repackaged", "split_files/vae/hunyuan_video_vae_bf16.safetensors", 0.46),
        ],
        "hunyuan_video15" => vec![
            c("clip", "Comfy-Org/HunyuanVideo_1.5_repackaged", "split_files/text_encoders/qwen_2.5_vl_7b_fp8_scaled.safetensors", "DualCLIPLoader", "hunyuan_video_15", 8.74),
            c("clip2", "Comfy-Org/HunyuanVideo_1.5_repackaged", "split_files/text_encoders/byt5_small_glyphxl_fp16.safetensors", "DualCLIPLoader", "hunyuan_video_15", 0.41),
            vae("Comfy-Org/HunyuanVideo_1.5_repackaged", "split_files/vae/hunyuanvideo15_vae_fp16.safetensors", 2.35),
            c("clip_vision", "Comfy-Org/HunyuanVideo_1.5_repackaged", "split_files/clip_vision/sigclip_vision_patch14_384.safetensors", "CLIPVisionLoader", "", 0.8),
        ],
        "sd20" => vec![],
        _ => return None,
    })
}

/// The fast versions of SDXL are not all alike: each was taught with steps, guidance and sampler of its own, and with those of
/// another one the picture comes out burnt. (side, steps, cfg, sampler, scheduler)
fn fast_xl(h: &str) -> Option<(u32, u32, f64, &'static str, &'static str)> {
    let has = |l: &[&str]| l.iter().any(|w| h.contains(w));
    let four = has(&["4step", "4-step", "4_step"]);
    if has(&["sdxl-turbo", "sdxl_turbo", "sd_xl_turbo", "sd-xl-turbo"]) { Some((512, 4, 1.0, "euler_ancestral", "normal")) } // the one of Stability
    else if has(&["lightning", "hyper"]) { Some((1024, if four { 4 } else { 8 }, 1.0, "euler", "sgm_uniform")) }
    else if has(&["dmd", "lcm"]) { Some((1024, if four { 4 } else { 8 }, 1.0, "lcm", "sgm_uniform")) }
    else if has(&["turbo"]) { Some((1024, 7, 2.0, "dpmpp_sde", "karras")) } // the ones made by the community
    else { Some((1024, 6, 2.0, "dpmpp_2m", "karras")) }
}

/// Optimal default generation parameters for an architecture + filename/name hints (distilled, turbo, etc.).
pub fn default_params_for(arch: &str, name_hint: &str, trigger_words: Vec<String>) -> MediaDefaults {
    let h = name_hint.to_ascii_lowercase();
    let distilled = arch == "flux_schnell"
        || h.contains("schnell")
        || h.contains("turbo")
        || h.contains("lightning")
        || h.contains("hyper")
        || h.contains("lcm")
        || h.contains("dmd")
        || h.contains("4step")
        || h.contains("4-step")
        || h.contains("8step")
        || h.contains("8-step")
        || h.contains("distill");
    let vpred = arch == "sdxl_vpred" || h.contains("vpred") || h.contains("v-pred");

    // families added from ComfyUI's official workflows: (width, height, steps, cfg, sampler, scheduler, shift, fps)
    let klein_base = ["klein-base", "klein_base", "base-4b", "base-9b"].iter().any(|w| h.contains(w));
    let new = match arch {
        "sd20" if distilled => Some((512, 512, 4, 1.0, "euler", "normal", None, None)),
        "sd20" => Some((768, 768, 25, 7.0, "dpmpp_2m", "karras", None, None)),
        "qwen_image21" => Some((2048, 2048, if distilled { 8 } else { 25 }, 1.0, "euler", "simple", None, None)),
        "z_image" if distilled => Some((1024, 1024, 8, 1.0, "res_multistep", "simple", Some(3.0), None)),
        "z_image" => Some((1024, 1024, 25, 4.0, "res_multistep", "simple", Some(3.0), None)),
        "flux2_klein4b" | "flux2_klein9b" if klein_base => Some((1024, 1024, 20, 5.0, "euler", "simple", None, None)),
        "flux2_klein4b" | "flux2_klein9b" => Some((1024, 1024, 4, 1.0, "euler", "simple", None, None)),
        "flux2_dev" => Some((1024, 1024, if distilled { 8 } else { 20 }, 4.0, "euler", "simple", None, None)),
        // "base" is the whole model, the other one is distilled (4 to 16 steps, no guidance)
        "flux3" if h.contains("base") => Some((1024, 1024, 50, 3.5, "euler", "simple", None, None)),
        "flux3" => Some((1024, 1024, 16, 1.0, "euler", "simple", None, None)),
        "flux_dev" if h.contains("kontext") => Some((1024, 1024, if distilled { 8 } else { 20 }, 2.5, "euler", "simple", None, None)),
        "qwen_image" if h.contains("edit") && !distilled => Some((1024, 1024, 40, 4.0, "euler", "simple", Some(3.1), None)),
        "krea2" if h.contains("raw") => Some((1024, 1024, 28, 4.0, "euler", "simple", None, None)),
        "krea2" => Some((1024, 1024, 8, 1.0, "euler", "simple", None, None)),
        "anima" => Some((1024, 1024, if distilled { 8 } else { 30 }, if distilled { 1.0 } else { 4.0 }, "euler", "simple", None, None)),
        "ideogram46" => Some((1440, 1440, 12, 1.0, "euler", "simple", None, None)),
        "moss_image" => Some((1024, 1024, 25, 2.5, "er_sde", "simple", None, None)),
        "ernie_image" => Some((1024, 1024, if distilled { 8 } else { 20 }, if distilled { 1.0 } else { 4.0 }, "euler", "simple", None, None)),
        "longcat_image" => Some((1024, 1024, if distilled { 8 } else { 20 }, if distilled { 1.0 } else { 4.0 }, "euler", "simple", None, None)),
        "chroma_radiance" => Some((1024, 1024, 30, 3.5, "euler", "beta", Some(1.0), None)),
        "minimax_h3_image" => Some((2048, 2048, 6, 1.0, "euler", "simple", None, None)),
        "wan22_5b" => Some((1280, 704, if distilled { 6 } else { 20 }, if distilled { 1.0 } else { 5.0 }, "uni_pc", "simple", Some(8.0), Some(24))),
        "hunyuan_video15" => Some((848, 480, if h.contains("step_distill") || h.contains("step-distill") { 8 } else { 20 }, if h.contains("distill") { 1.0 } else { 6.0 }, "euler", "simple", Some(7.0), Some(24))),
        _ => None,
    };
    if let Some((width, height, steps, cfg, sampler, scheduler, shift, fps)) = new {
        let video = fps.is_some();
        return MediaDefaults {
            width,
            height,
            steps,
            cfg,
            sampler: sampler.into(),
            scheduler: scheduler.into(),
            shift,
            fps,
            seconds: fps.map(|_| 4),
            vpred: false,
            distilled: cfg <= 1.0,
            modes: if video { vec!["t2v".into(), "i2v".into()] } else { vec!["t2i".into(), "i2i".into()] },
            trigger_words,
            // with CFG 1 a negative prompt has no effect
            negative_default: if cfg <= 1.0 {
                String::new()
            } else if video {
                "static, blurry, worst quality, low quality, artifacts, deformed".into()
            } else {
                "worst quality, low quality, blurry, deformed, watermark".into()
            },
        };
    }

    match arch {
        "sd15" => MediaDefaults {
            width: 512,
            height: 512,
            steps: if distilled { 6 } else { 25 },
            cfg: if distilled { 2.0 } else { 7.0 },
            sampler: "dpmpp_2m".into(),
            scheduler: "karras".into(),
            shift: None,
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: "low quality, worst quality, blurry, deformed, bad anatomy, extra fingers, watermark".into(),
        },
        "sdxl" | "sdxl_vpred" => { let (side, steps, cfg, sampler, scheduler) = fast_xl(&h).filter(|_| distilled).unwrap_or(if vpred { (1024, 25, 5.0, "euler_ancestral", "normal") } else { (1024, 25, 6.5, "dpmpp_2m", "karras") }); MediaDefaults {
            width: side,
            height: side,
            steps,
            cfg,
            sampler: sampler.into(),
            scheduler: scheduler.into(),
            shift: None,
            fps: None,
            seconds: None,
            vpred,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: "low quality, worst quality, blurry, deformed, extra fingers, bad anatomy, watermark".into(),
        } }
        "flux_dev" | "flux_schnell" => MediaDefaults {
            width: 1024,
            height: 1024,
            steps: if distilled { 4 } else { 24 },
            cfg: if distilled { 1.0 } else { 3.5 },
            sampler: "euler".into(),
            scheduler: "simple".into(),
            shift: Some(1.15),
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: String::new(),
        },
        "chroma" => MediaDefaults {
            width: 1024,
            height: 1024,
            steps: if distilled { 8 } else { 20 },
            cfg: if distilled { 1.5 } else { 3.5 },
            sampler: "euler".into(),
            scheduler: "beta".into(),
            shift: Some(1.0),
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: "low quality, worst quality, blurry, deformed, ugly, watermark".into(),
        },
        "sd3" => MediaDefaults {
            width: 1024,
            height: 1024,
            steps: if distilled { 6 } else { 24 },
            cfg: if distilled { 1.5 } else { 4.5 },
            sampler: "dpmpp_2m".into(),
            scheduler: "sgm_uniform".into(),
            shift: Some(3.0),
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: "low quality, blurry, deformed, ugly, watermark".into(),
        },
        "qwen_image" => MediaDefaults {
            width: 1328,
            height: 1328,
            steps: if distilled { 8 } else { 30 },
            cfg: if distilled { 1.0 } else { 4.0 },
            sampler: "euler".into(),
            scheduler: "simple".into(),
            shift: Some(3.1),
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: if distilled { String::new() } else { "low resolution, low quality, deformed limbs, deformed fingers, oversaturated, waxy skin, blurry distorted text".into() },
        },
        "lumina2" => MediaDefaults {
            width: 1024,
            height: 1024,
            steps: if distilled { 8 } else { 24 },
            cfg: if distilled { 1.5 } else { 4.0 },
            sampler: "res_multistep".into(),
            scheduler: "simple".into(),
            shift: Some(6.0),
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into(), "i2i".into()],
            trigger_words,
            negative_default: "blurry, ugly, deformed, bad quality".into(),
        },
        "wan_t2v" | "wan_i2v" => MediaDefaults {
            width: 832,
            height: 480,
            steps: if distilled { 6 } else { 20 },
            cfg: if distilled { 1.0 } else { 5.0 },
            sampler: "uni_pc".into(),
            scheduler: "simple".into(),
            shift: Some(if arch == "wan_i2v" { 8.0 } else { 5.0 }),
            fps: Some(16),
            seconds: Some(4),
            vpred: false,
            distilled,
            modes: vec![if arch == "wan_i2v" { "i2v".into() } else { "t2v".into() }],
            trigger_words,
            negative_default: "static, blurry, worst quality, low quality, artifacts, deformed".into(),
        },
        "ltxv" => MediaDefaults {
            width: 768,
            height: 512,
            steps: if distilled { 8 } else { 25 },
            cfg: if distilled { 1.0 } else { 3.0 },
            sampler: "euler".into(),
            scheduler: "normal".into(),
            shift: None,
            fps: Some(24),
            seconds: Some(4),
            vpred: false,
            distilled,
            modes: vec!["t2v".into(), "i2v".into()],
            trigger_words,
            negative_default: "low quality, worst quality, deformed, distorted, blurry, watermark".into(),
        },
        "ltx2" => MediaDefaults {
            width: 960,
            height: 544,
            steps: if distilled { 8 } else { 20 },
            cfg: if distilled { 1.0 } else { 3.0 },
            sampler: "euler_ancestral".into(),
            scheduler: "simple".into(),
            shift: None,
            fps: Some(24),
            seconds: Some(4),
            vpred: false,
            distilled,
            modes: vec!["t2v".into(), "i2v".into()],
            trigger_words,
            negative_default: "pc game, console game, video game, cartoon, childish, ugly, blurry, low quality".into(),
        },
        "minimax_h3" => MediaDefaults {
            width: 640,
            height: 384,
            steps: if distilled { 8 } else { 20 },
            cfg: 1.0,
            sampler: "res_multistep".into(),
            scheduler: "simple".into(),
            shift: None,
            fps: Some(24),
            seconds: Some(3),
            vpred: false,
            distilled,
            modes: vec!["t2v".into(), "i2v".into()],
            trigger_words,
            negative_default: String::new(),
        },
        "hunyuan_video" => MediaDefaults {
            width: 848,
            height: 480,
            steps: if distilled { 8 } else { 20 },
            cfg: 6.0, // its guidance is an input of the model: with 1 it hardly follows the prompt
            sampler: "euler".into(),
            scheduler: "simple".into(),
            shift: Some(7.0),
            fps: Some(24),
            seconds: Some(4),
            vpred: false,
            distilled,
            modes: vec!["t2v".into()],
            trigger_words,
            negative_default: "blurry, low quality, deformed, watermark".into(),
        },
        "diffusers_video" => MediaDefaults {
            width: 720,
            height: 480,
            steps: if distilled { 8 } else { 25 },
            cfg: if distilled { 1.5 } else { 6.0 },
            sampler: "euler".into(),
            scheduler: "normal".into(),
            shift: None,
            fps: Some(16),
            seconds: Some(4),
            vpred: false,
            distilled,
            modes: vec!["t2v".into()],
            trigger_words,
            negative_default: "blurry, low quality, distorted, watermark".into(),
        },
        _ => MediaDefaults {
            width: 1024,
            height: 1024,
            steps: if distilled { 6 } else { 24 },
            cfg: if distilled { 1.5 } else { 5.0 },
            sampler: "euler".into(),
            scheduler: "normal".into(),
            shift: None,
            fps: None,
            seconds: None,
            vpred: false,
            distilled,
            modes: vec!["t2i".into()],
            trigger_words,
            negative_default: "low quality, blurry, deformed, watermark".into(),
        },
    }
}

/// Estimates GPU VRAM needed (GiB) and optimal memory knobs for a media variant on a given GPU.
#[allow(clippy::too_many_arguments)]
pub fn estimate_media_vram(
    variant_size_bytes: u64,
    dtype: &str,
    arch: &str,
    packaging: &str,
    vram_gib: f64,
    force_precision: Option<&str>,
    force_offload: Option<&str>,
    force_tiling: Option<bool>,
) -> Value {
    let raw_gib = if variant_size_bytes > 0 {
        variant_size_bytes as f64 / GIB
    } else {
        // Fallback estimate for diffusers folder repos without single file size
        match arch {
            "sd15" => 2.2,
            "sdxl" | "sdxl_vpred" => 6.5,
            "flux_dev" | "flux_schnell" => 23.0,
            "chroma" => 17.0,
            "sd3" => 16.0,
            "qwen_image" => 20.0,
            "lumina2" => 5.2,
            "wan_t2v" | "wan_i2v" => 14.5,
            "ltxv" => 9.5,
            "ltx2" => 14.0,
            "minimax_h3" => 11.5,
            "hunyuan_video" => 24.0,
            "diffusers_video" => 12.0,
            _ => 8.0,
        }
    };

    let is_video = is_video_arch(arch);
    let can_cast_fp8 = packaging != "gguf" && matches!(dtype, "bf16" | "fp16" | "fp32" | "unknown");
    let activation_base = if is_video {
        if vram_gib < 18.0 { 2.6 } else { 3.8 }
    } else if arch == "sd15" {
        1.1
    } else {
        if vram_gib < 18.0 { 1.6 } else { 2.2 }
    };

    // Determine effective denoiser weight precision
    let auto_fp8 = can_cast_fp8 && (raw_gib + activation_base + 1.8 > vram_gib * 0.90);
    let use_fp8 = match force_precision {
        Some("fp8") | Some("fp8_e4m3fn") => can_cast_fp8,
        Some("bf16") | Some("fp16") | Some("default") => false,
        _ => auto_fp8,
    };
    let denoiser_gib = if use_fp8 { (raw_gib * 0.52).max(1.2) } else { raw_gib };

    // Encoder + VAE memory in VRAM (ComfyUI unloads encoder after conditioning when lowvram/offload is on)
    let full_enc_gib = match arch {
        "sd15" => 0.5,
        "sdxl" | "sdxl_vpred" => 1.6,
        "flux_dev" | "flux_schnell" | "chroma" => if vram_gib < 18.0 { 3.6 } else { 5.2 },
        "sd3" => 6.5,
        "qwen_image" => 8.8,
        "lumina2" => 5.2,
        "chroma_radiance" => if vram_gib < 18.0 { 3.6 } else { 5.2 },
        "sd20" => 1.0,
        "anima" => 1.2,
        "krea2" | "flux3" => 4.6,
        "z_image" | "flux2_klein4b" => if vram_gib < 18.0 { 5.4 } else { 7.6 },
        "qwen_image21" | "ideogram46" => if vram_gib < 18.0 { 6.0 } else { 8.8 },
        "moss_image" => if vram_gib < 18.0 { 7.0 } else { 9.2 },
        "ernie_image" => 7.3,
        "flux2_klein9b" => 8.2,
        "longcat_image" => 8.8,
        "flux2_dev" => 16.9,
        "wan_t2v" | "wan_i2v" | "wan22_5b" => if vram_gib < 18.0 { 4.3 } else { 6.5 },
        "ltxv" => if vram_gib < 18.0 { 3.6 } else { 5.0 },
        // big LLM encoders: ComfyUI keeps them in RAM and only moves them in to read the prompt
        "ltx2" | "minimax_h3" | "minimax_h3_image" => 4.0,
        "hunyuan_video" | "hunyuan_video15" => 9.2,
        _ => 3.5,
    };

    let auto_offload = denoiser_gib + full_enc_gib + activation_base + 1.2 > vram_gib * 0.92;
    let cpu_offload = match force_offload {
        Some("cpu") => true,
        Some("gpu") => false,
        _ => auto_offload,
    };
    // When offloaded to CPU RAM, ComfyUI / diffusers swaps encoder out before denoising: peak VRAM only holds denoiser + VAE/overhead
    let aux_gib = if cpu_offload {
        if is_video { 0.9 } else { 0.6 }
    } else {
        full_enc_gib + 0.4
    };

    let auto_tiling = is_video || vram_gib < 20.0 || (denoiser_gib + aux_gib + activation_base > vram_gib * 0.85);
    let vae_tiling = force_tiling.unwrap_or(auto_tiling);
    let act_gib = if vae_tiling { activation_base * 0.78 } else { activation_base };
    let cuda_sys = 1.0 + 0.04 * denoiser_gib;
    let total_gib = denoiser_gib + aux_gib + act_gib + cuda_sys;
    // encoders bigger than the T4 machine's 12.7 GB of RAM can't even be read there
    let ram_ok = vram_gib >= 18.0 || !matches!(arch, "minimax_h3_image" | "flux2_dev");
    let fits = ram_ok && total_gib <= vram_gib * 0.98;
    let tight = fits && total_gib > vram_gib * 0.84;

    json!({
        "denoiserGiB": (denoiser_gib * 100.0).round() / 100.0,
        "auxGiB": (aux_gib * 100.0).round() / 100.0,
        "activationGiB": ((act_gib + cuda_sys) * 100.0).round() / 100.0,
        "totalGiB": (total_gib * 100.0).round() / 100.0,
        "vramGiB": vram_gib,
        "fits": fits,
        "tight": tight,
        "autoFp8": auto_fp8,
        "useFp8": use_fp8,
        "autoOffload": auto_offload,
        "cpuOffload": cpu_offload,
        "autoTiling": auto_tiling,
        "vaeTiling": vae_tiling,
        "weightDtype": if use_fp8 { "fp8_e4m3fn" } else { "default" },
        "ramEstimateGiB": ((if cpu_offload { full_enc_gib + 2.5 } else { 2.5 }) * 10.0).round() / 10.0,
    })
}

/// Picks the highest-quality compatible variant from `variants` for a given GPU VRAM.
/// Weight files ComfyUI on Colab can't load: quantized for other runtimes (torchao, bitsandbytes, MLX,
/// AWQ, GPTQ). Repos often ship them next to usable GGUF / ComfyUI files. Returns the reason.
/// Same model, different precision: the file name without precision / quantization words
/// ("wan2.2_t2v_14B_fp8_scaled" and "wan2.2_t2v_14B_bf16" -> "wan2.2-t2v-14b"). A generic file name
/// (diffusion_pytorch_model, model) takes its folder's name.
pub fn family_key(file: &str) -> String {
    let parts: Vec<&str> = file.split('/').collect();
    let base = parts.last().copied().unwrap_or("");
    let stem = base.rsplit_once('.').map(|(a, _)| a).unwrap_or(base).to_ascii_lowercase();
    let stem = if (stem.starts_with("diffusion_pytorch_model") || stem == "model") && parts.len() >= 2 {
        parts[parts.len() - 2].to_ascii_lowercase()
    } else {
        stem
    };
    const PREC: &[&str] = &[
        "fp8", "fp16", "fp32", "bf16", "f16", "f32", "f8", "e4m3fn", "e5m2", "e4m3", "e4m3fnuz", "scaled", "int8", "int4", "nf4",
        "fp4", "nvfp4", "mxfp4", "gguf", "comfy", "comfyui", "mixed", "quant", "quantized", "gptq", "awq", "bnb", "torchao", "convrot", "fp8mixed", "w4a8", "w6a8", "w4a4", "mxfp8",
    ];
    let is_q = |t: &str| {
        let t = t.trim_start_matches('i');
        t.len() >= 2 && t.starts_with('q') && t[1..].chars().all(|c| c.is_ascii_digit())
    };
    let mut out: Vec<&str> = vec![];
    let mut after_q = false;
    for t in stem.split(['-', '_', ' ']).filter(|t| !t.is_empty()) {
        if PREC.contains(&t) || is_q(t) {
            after_q = is_q(t);
            continue;
        }
        if after_q && t.len() <= 3 && (["k", "m", "s", "l", "xs", "xxs", "nl", "0", "1"].contains(&t)) {
            continue;
        }
        after_q = false;
        out.push(t);
    }
    out.join("-")
}

/// In a repo that holds several different models (a "collection" like Comfy-Org/Wan_2.2_ComfyUI_Repackaged),
/// the automatic choice per GPU stays inside the model the user picked (`anchor`).
pub fn same_family(variants: &[MediaVariant], anchor: &str) -> Vec<MediaVariant> {
    if anchor.is_empty() {
        return variants.to_vec();
    }
    let fam = family_key(anchor);
    let mine: Vec<MediaVariant> = variants.iter().filter(|v| family_key(&v.file) == fam).cloned().collect();
    if mine.is_empty() { variants.to_vec() } else { mine }
}

/// The file to propose first. In a collection repo (several models), the family whose name is closest to
/// the repo's own name wins, and special-purpose models (inpainting, refiner, upscaler, control…) lose.
pub fn default_media_file(variants: &[MediaVariant], arch: &str, repo: &str) -> Option<String> {
    let mut fams: Vec<String> = variants.iter().map(|v| family_key(&v.file)).collect();
    fams.sort();
    fams.dedup();
    let pick_in = |pool: &[MediaVariant]| {
        pick_media_variant(pool, arch, 22.5).or_else(|| pick_media_variant(pool, arch, 40.0)).or_else(|| pick_media_variant(pool, arch, 96.0)).map(|(v, _)| v.file.clone())
    };
    if fams.len() <= 1 {
        return pick_in(variants);
    }
    let repo_l = repo.rsplit('/').next().unwrap_or(repo).to_ascii_lowercase();
    let repo_toks: Vec<String> = repo_l.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| t.len() >= 2).map(String::from).collect();
    const SPECIAL: &[&str] = &[
        "fill", "inpaint", "outpaint", "refiner", "sr", "upscale", "upscaler", "redux", "depth", "canny", "control", "controlnet",
        "vace", "fun", "humo", "animate", "s2v", "chrono", "camera", "flf2v", "lora", "edit", "kontext", "video2world", "e1",
        "union", "multitalk", "magref", "phantom", "audio", "ovi", "recammaster", "ip", "adapter", "infiniteyou", "pulid", "lightning", "turbo",
    ];
    const BASE: &[&str] = &["t2v", "t2i", "dev", "base"];
    let mut best: Option<(f64, String)> = None;
    for f in &fams {
        let toks: Vec<&str> = f.split(|c: char| !c.is_ascii_alphanumeric()).filter(|t| !t.is_empty()).collect();
        // "flux1" counts as "flux", "hunyuanvideo1" as "hunyuanvideo"
        let overlap = toks.iter().filter(|t| t.len() >= 3 && repo_toks.iter().any(|r| r.len() >= 3 && (t.starts_with(r.as_str()) || r.starts_with(*t)))).count() as f64;
        let special = toks.iter().filter(|t| SPECIAL.contains(t) && !repo_toks.iter().any(|r| r == *t)).count() as f64;
        let base = toks.iter().filter(|t| BASE.contains(t)).count() as f64;
        let pool: Vec<MediaVariant> = variants.iter().filter(|v| family_key(&v.file) == *f).cloned().collect();
        let Some(file) = pick_in(&pool) else { continue };
        // a model that also runs on the smaller GPUs is the better first proposal
        let fit = if pick_media_variant(&pool, arch, 15.0).is_some() { 1.5 } else if pick_media_variant(&pool, arch, 22.5).is_some() { 1.0 } else { 0.0 };
        let score = overlap * 2.0 - special * 3.0 + base * 0.5 + fit - toks.len() as f64 * 0.1;
        if best.as_ref().map(|b| score > b.0).unwrap_or(true) {
            best = Some((score, file));
        }
    }
    best.map(|b| b.1).or_else(|| pick_in(variants))
}

/// `media_per_gpu` limited to the family of `anchor` (the file the user picked).
pub fn media_per_gpu_for(variants: &[MediaVariant], arch: &str, anchor: &str) -> Vec<Value> {
    media_per_gpu(&same_family(variants, anchor), arch)
}

fn is_partial_shard(l: &str) -> bool {
    // "...-00001-of-00003.safetensors": one piece of a sharded checkpoint (a single "-of-00001" is whole)
    let Some(i) = l.find("-of-") else { return false };
    let total: String = l[i + 4..].chars().take_while(|c| c.is_ascii_digit()).collect();
    let before: String = l[..i].chars().rev().take_while(|c| c.is_ascii_digit()).collect();
    !total.is_empty() && !before.is_empty() && total.trim_start_matches('0') != "1"
}

pub fn unloadable_format(file: &str) -> Option<&'static str> {
    let l = file.to_ascii_lowercase();
    let has = |k: &str| l.contains(k);
    if has("torchao") {
        Some("formato torchao (solo per la libreria Diffusers): ComfyUI non lo carica")
    } else if has("-bnb") || has("_bnb") || has("bnb-") || has("bnb_") || has("bitsandbytes") {
        Some("formato bitsandbytes (NF4/INT8): ComfyUI non lo carica")
    } else if has("mlx") {
        Some("formato MLX per Mac Apple: sulle GPU Colab non si può usare")
    } else if (has("awq") || has("gptq")) && !["w4a8", "w4a4", "w6a8", "convrot", "nvfp4"].iter().any(|k| has(k)) {
        // ("…_w4a8_gptq" is ComfyUI's own format)
        Some("formato AWQ/GPTQ: ComfyUI non lo carica")
    } else if is_partial_shard(&l) {
        Some("è solo una parte di un modello diviso in più file (formato Diffusers): ComfyUI non lo carica da sola")
    } else {
        None
    }
}

/// Quantized formats ComfyUI can't load, from a `.safetensors` header (tensor names + metadata), whatever
/// the file is called. MLX and LoRA files are told apart by `weight_problem`.
pub fn header_unloadable(header: &Value) -> Option<&'static str> {
    let obj = header.as_object()?;
    let meta = obj.get("__metadata__").map(|m| m.to_string().to_ascii_lowercase()).unwrap_or_default();
    if meta.contains("torchao") || meta.contains("affinequantized") || meta.contains("float8tensor") {
        return Some("formato torchao (solo per la libreria Diffusers): ComfyUI non lo carica");
    }
    let keys: Vec<&String> = obj.keys().filter(|k| *k != "__metadata__").collect();
    let ends = |suf: &[&str]| keys.iter().any(|k| suf.iter().any(|s| k.ends_with(s)));
    if ends(&[".absmax", ".quant_map", ".nested_absmax", ".SCB", ".weight_format"]) || keys.iter().any(|k| k.contains("bitsandbytes")) {
        return Some("formato bitsandbytes (NF4/INT8): ComfyUI non lo carica");
    }
    if ends(&["._weight_scale"]) {
        return Some("formato FP8 per la libreria Diffusers: ComfyUI non lo carica");
    }
    if ends(&[".qweight", ".qzeros", ".g_idx"]) {
        return Some("formato AWQ/GPTQ: ComfyUI non lo carica");
    }
    None
}

/// Fixes variants saved by older versions: a file's format comes from its own name (a .safetensors file
/// next to GGUF files is not GGUF), and files ComfyUI can't load are marked so they are never picked.
pub fn sanitize_variants(variants: &mut [MediaVariant], fallback_packaging: &str) -> bool {
    let mut changed = false;
    for v in variants.iter_mut() {
        let l = v.file.to_ascii_lowercase();
        let want = if l.ends_with(".gguf") {
            "gguf".to_string()
        } else if v.packaging == "gguf" {
            if fallback_packaging.is_empty() || fallback_packaging == "gguf" { "unet".to_string() } else { fallback_packaging.to_string() }
        } else {
            v.packaging.clone()
        };
        if v.packaging != want {
            v.packaging = want;
            changed = true;
        }
        if !l.ends_with(".gguf") && v.dtype == "gguf" {
            v.dtype = "unknown".into();
            changed = true;
        }
        if let Some(why) = unloadable_format(&v.file) {
            if !v.incompatible_quant {
                v.incompatible_quant = true;
                v.warning = Some(why.to_string());
                changed = true;
            }
        }
    }
    changed
}

/// NVFP4 / FP4 weights need a Blackwell GPU (G4 on Colab); elsewhere ComfyUI can't run them well.
fn needs_blackwell(file: &str) -> bool {
    let l = file.to_ascii_lowercase();
    l.contains("nvfp4") || l.contains("mxfp4") || l.contains("-fp4") || l.contains("_fp4")
}

pub fn pick_media_variant<'a>(variants: &'a [MediaVariant], arch: &str, vram_gib: f64) -> Option<(&'a MediaVariant, Value)> {
    // first only files that fit the GPU without spilling into CPU RAM (much faster); then any that runs
    pick_media_variant_pass(variants, arch, vram_gib, false).or_else(|| pick_media_variant_pass(variants, arch, vram_gib, true))
}

/// The same weights written with twice the digits (fp32), where the fp16 file is there too: ComfyUI runs them in fp16 anyway. It is
/// twice the download for the same picture, and on a small GPU it does not fit whole: it was cut down to fp8, and came out worse.
fn is_double(v: &MediaVariant, variants: &[MediaVariant]) -> bool {
    matches!(v.dtype.as_str(), "fp32" | "unknown") && same_family(variants, &v.file).iter().any(|w| {
        matches!(w.dtype.as_str(), "fp16" | "bf16") && w.packaging == v.packaging && !w.incompatible_quant && unloadable_format(&w.file).is_none()
            && (1.85..2.15).contains(&(v.size as f64 / w.size.max(1) as f64))
    })
}

/// A file in full precision that on this GPU is cut down to fp8 while it is loaded, where one already made in 8 bits is there: that
/// one is half the download, and was cut down with more care.
fn is_cut_down(v: &MediaVariant, est: &Value, variants: &[MediaVariant], fits: &dyn Fn(&MediaVariant) -> bool) -> bool {
    matches!(v.dtype.as_str(), "fp16" | "bf16" | "fp32") && est.get("weightDtype").and_then(Value::as_str).is_some_and(|d| d.starts_with("fp8"))
        && same_family(variants, &v.file).iter().any(|w| matches!(w.dtype.as_str(), "fp8" | "int8") && w.packaging == v.packaging && w.size < v.size && !w.incompatible_quant && unloadable_format(&w.file).is_none() && !needs_blackwell(&w.file) && fits(w))
}

fn pick_media_variant_pass<'a>(variants: &'a [MediaVariant], arch: &str, vram_gib: f64, allow_offload: bool) -> Option<(&'a MediaVariant, Value)> {
    let mut best: Option<(&MediaVariant, Value, f64)> = None;
    for v in variants {
        if v.incompatible_quant || unloadable_format(&v.file).is_some() || (needs_blackwell(&v.file) && vram_gib < 90.0) || is_double(v, variants) {
            continue;
        }
        let est = estimate_media_vram(v.size, &v.dtype, arch, &v.packaging, vram_gib, None, None, None);
        if !est.get("fits").and_then(|x| x.as_bool()).unwrap_or(false) {
            continue;
        }
        if !allow_offload && est.get("cpuOffload").and_then(|x| x.as_bool()).unwrap_or(false) {
            continue;
        }
        let runs = |w: &MediaVariant| { let e = estimate_media_vram(w.size, &w.dtype, arch, &w.packaging, vram_gib, None, None, None); let is = |k: &str| e.get(k).and_then(Value::as_bool).unwrap_or(false); is("fits") && (allow_offload || !is("cpuOffload")) };
        if is_cut_down(v, &est, variants, &runs) { continue; }
        // Score prefers native precision (bf16/fp16) > fp8 > large GGUF > small GGUF, while fitting comfortably
        let dtype_bonus = match v.dtype.as_str() {
            "bf16" | "fp16" => 1.35,
            "fp8" => 1.20,
            "int8" => 1.10,
            "gguf" => 1.0,
            _ => 0.95,
        };
        let tight_penalty = if est.get("tight").and_then(|x| x.as_bool()).unwrap_or(false) { 0.85 } else { 1.0 };
        // a file that must spill into CPU RAM is much slower: a smaller one that fits the GPU wins
        let offload_penalty = if est.get("cpuOffload").and_then(|x| x.as_bool()).unwrap_or(false) { 0.45 } else { 1.0 };
        let size_gib = (v.size as f64 / GIB).max(0.5);
        let score = size_gib * dtype_bonus * tight_penalty * offload_penalty;
        if best.as_ref().map(|b| score > b.2).unwrap_or(true) {
            best = Some((v, est, score));
        }
    }
    best.map(|(v, est, _)| (v, est))
}

/// Builds the full per-GPU fit matrix for a media model across all 5 Colab GPUs.
pub fn media_per_gpu(variants: &[MediaVariant], arch: &str) -> Vec<Value> {
    GPUS.iter()
        .map(|(gpu, vram)| {
            if let Some((v, est)) = pick_media_variant(variants, arch, *vram) {
                json!({
                    "gpu": gpu,
                    "vramGiB": vram,
                    "fits": true,
                    "tight": est["tight"],
                    "variant": v.name,
                    "file": v.file,
                    "size": v.size,
                    "totalGiB": est["totalGiB"],
                    "weightDtype": est["weightDtype"],
                    "cpuOffload": est["cpuOffload"],
                    "vaeTiling": est["vaeTiling"],
                })
            } else {
                json!({
                    "gpu": gpu,
                    "vramGiB": vram,
                    "fits": false,
                    "tight": false,
                    "variant": Value::Null,
                    "file": Value::Null,
                    "size": Value::Null,
                })
            }
        })
        .collect()
}

/// Extracts all candidate media weight files (`.safetensors` + `.gguf`) from a HF file tree,
/// grouping Wan High-Noise / Low-Noise pairs if present and skipping companion files (VAE, CLIP, LoRA, etc.).
pub fn collect_media_variants(tree: &[Value], has_model_index: bool, repo: &str) -> Vec<MediaVariant> {
    let skip_dirs = [
        "vae", "text_encoder", "text_encoder_2", "text_encoder_3", "tokenizer", "tokenizer_2",
        "tokenizer_3", "scheduler", "safety_checker", "feature_extractor", "controlnet",
        "lora", "loras", "embeddings", "image_encoder", "clip_vision",
    ];
    let skip_words = [
        "vae", "clip_l", "clip_g", "t5xxl", "t5-v1", "umt5", "gemma", "llava",
        "mmproj", "imatrix", "controlnet", "ip-adapter", "ip_adapter", "embedding",
        "safety_checker", "upscale", "upscaler", "taesd", "taef", "taehv", "audio_vae",
        "textencoder", "text_encoder", "text-encoder",
        "qwen3vl", "qwen3_vl", "qwen_2.5_vl", "qwen2.5_7b", "_instruct", "-instruct", "llama_3", "llama-3", "siglip", "byt5",
        "qwen3.5_", "qwen35", "qwen_3_", "ministral", "mistral_3", "prompt_enhancer", "prompt-enhancer", "wav2vec",
    ];
    let min_bytes: u64 = 500 * 1024 * 1024; // 500 MB minimum for diffusion weights
    let max_bytes: u64 = 65 * 1024u64.pow(3); // up to 65 GiB (G4 96GB can hold huge BF16 models)

    let mut raw: Vec<(String, u64)> = Vec::new();
    for f in tree {
        if f.get("type").and_then(|t| t.as_str()) != Some("file") {
            continue;
        }
        let path = f.get("path").and_then(|p| p.as_str()).unwrap_or("");
        let size = f
            .pointer("/lfs/size")
            .and_then(|s| s.as_u64())
            .or_else(|| f.get("size").and_then(|s| s.as_u64()))
            .unwrap_or(0);
        let lower = path.to_ascii_lowercase();
        let is_st = lower.ends_with(".safetensors");
        let is_gguf = lower.ends_with(".gguf");
        if (!is_st && !is_gguf) || size < min_bytes || size > max_bytes {
            continue;
        }
        let parts: Vec<&str> = path.split('/').collect();
        // a companion folder anywhere in the path (e.g. split_files/text_encoders/…)
        if parts[..parts.len().saturating_sub(1)].iter().any(|d| {
            let d = d.to_ascii_lowercase();
            skip_dirs.contains(&d.as_str())
                || ["text_encoders", "clip", "audio_encoders", "audio_vae", "video_vae", "prompt_enhancer", "connector", "model_patches", "upscale_models", "latent_upscale_models", "style_models", "vae_approx"].contains(&d.as_str())
        }) {
            continue;
        }
        let fname = parts.last().copied().unwrap_or("").to_ascii_lowercase();
        // Skip diffusers sharded unet/transformer files when model_index.json exists
        if has_model_index
            && (fname.starts_with("diffusion_pytorch_model")
                || fname == "model.safetensors"
                || fname.contains("-of-000"))
        {
            continue;
        }
        // LoRA words: only for LoRA-sized files (a whole model can have one merged in: "…_lightx2v_4step-Q4_K_M.gguf")
        if size < 3 * 1024u64.pow(3) && !fname.contains("no_lora") && ["lora", "lycoris", "lightx2v", "rank"].iter().any(|w| fname.contains(w)) {
            continue;
        }
        if skip_words.iter().any(|w| fname.contains(w)) {
            continue;
        }
        raw.push((path.to_string(), size));
    }

    // Group Wan High/Low noise pairs if both exist with matching stem
    let mut low_map: BTreeMap<String, String> = BTreeMap::new();
    for (p, _) in &raw {
        let low = p.to_ascii_lowercase();
        if low.contains("low_noise") || low.contains("low-noise") || low.contains("lownoise") {
            let key = low
                .replace("low_noise", "{hl}")
                .replace("low-noise", "{hl}")
                .replace("lownoise", "{hl}");
            low_map.insert(key, p.clone());
        }
    }

    let mut variants = Vec::new();
    for (path, size) in raw {
        let low = path.to_ascii_lowercase();
        // Skip low-noise files that already paired with a high-noise counterpart
        if low.contains("low_noise") || low.contains("low-noise") || low.contains("lownoise") {
            let key = low
                .replace("low_noise", "{hl}")
                .replace("low-noise", "{hl}")
                .replace("lownoise", "{hl}");
            let has_high = low_map.contains_key(&key)
                && tree.iter().any(|f| {
                    let p = f.get("path").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
                    p.replace("high_noise", "{hl}")
                        .replace("high-noise", "{hl}")
                        .replace("highnoise", "{hl}")
                        == key
                        && (p.contains("high_noise") || p.contains("high-noise") || p.contains("highnoise"))
                });
            if has_high {
                continue;
            }
        }
        let low_pair = if low.contains("high_noise") || low.contains("high-noise") || low.contains("highnoise") {
            let key = low
                .replace("high_noise", "{hl}")
                .replace("high-noise", "{hl}")
                .replace("highnoise", "{hl}");
            low_map.get(&key).cloned()
        } else {
            None
        };

        let is_gguf = low.ends_with(".gguf");
        let base_name = path.rsplit('/').next().unwrap_or(&path);
        let label = base_name
            .trim_end_matches(".safetensors")
            .trim_end_matches(".gguf")
            .to_string();
        let dtype = if is_gguf {
            "gguf".to_string()
        } else if ["int8", "i8", "w4a8", "w6a8", "w4a4", "convrot", "nvfp4", "fp4"].iter().any(|k| low.contains(k)) {
            // already quantized by ComfyUI's tools: it can't be shrunk further
            "int8".to_string()
        } else if low.contains("fp8") || low.contains("e4m3") || low.contains("e5m2") {
            "fp8".to_string()
        } else if low.contains("bf16") {
            "bf16".to_string()
        } else if low.contains("fp16") || low.contains("f16") {
            "fp16".to_string()
        } else {
            "unknown".to_string()
        };

        let unloadable = unloadable_format(&path).map(String::from);
        variants.push(MediaVariant {
            name: label,
            file: path,
            size,
            packaging: if is_gguf { "gguf".into() } else { "unet".into() },
            dtype,
            low_noise_file: low_pair,
            civitai_url: None,
            incompatible_quant: unloadable.is_some(),
            warning: unloadable,
            low_noise_civitai_url: None,
        });
    }

    // If it's a pure diffusers multi-folder repo (has model_index.json and no standalone weights),
    // synthesize a Diffusers pipeline variant using total repo weights size.
    if has_model_index && variants.is_empty() {
        let total_size = diffusers_size(tree);
        variants.push(MediaVariant {
            name: format!("{} (Diffusers)", repo.rsplit('/').next().unwrap_or(repo)),
            file: "model_index.json".into(),
            size: total_size,
            packaging: "diffusers".into(),
            dtype: "bf16".into(),
            low_noise_file: None,
            civitai_url: None,
            warning: None,
            incompatible_quant: false,
            low_noise_civitai_url: None,
        });
    }

    variants.sort_by_key(|v| v.size);
    variants
}

/// What Diffusers really downloads of a repository: the weights inside each component folder ("vae/…"), in one format.
/// Not the loose files beside them, nor whole copies of the model left in a subfolder.
fn diffusers_size(tree: &[Value]) -> u64 {
    let files: Vec<(String, u64)> = tree
        .iter()
        .filter(|f| f.get("type").and_then(|t| t.as_str()) == Some("file"))
        .filter_map(|f| {
            let size = f.pointer("/lfs/size").and_then(|s| s.as_u64()).or_else(|| f.get("size").and_then(|s| s.as_u64()))?;
            Some((f.get("path")?.as_str()?.to_ascii_lowercase(), size))
        })
        .filter(|(p, _)| p.ends_with(".safetensors") || p.ends_with(".bin"))
        .collect();
    // "model.fp16.safetensors", "model.fp16-00001-of-00002.safetensors": a second copy, used only on request
    let is_variant = |p: &str| [".fp16", ".non_ema", ".bf16", ".fp8"].iter().any(|v| p.contains(v));
    let mut dirs: std::collections::BTreeMap<&str, Vec<&(String, u64)>> = Default::default();
    for f in &files {
        if let Some((dir, name)) = f.0.split_once('/') {
            if !name.contains('/') {
                dirs.entry(dir).or_default().push(f);
            }
        }
    }
    let sum: u64 = dirs
        .values()
        .map(|l| {
            let st = l.iter().any(|f| f.0.ends_with(".safetensors"));
            let of_format: Vec<_> = l.iter().filter(|f| !st || f.0.ends_with(".safetensors")).collect();
            let plain = of_format.iter().any(|f| !is_variant(&f.0));
            of_format.iter().filter(|f| !plain || !is_variant(&f.0)).map(|f| f.1).sum::<u64>()
        })
        .sum();
    if sum > 0 { sum } else { files.iter().map(|f| f.1).sum() }
}

/// Parses a CivitAI URL or shorthand (`civitai:12345`) into `(model_id, optional_version_id)`.
pub fn parse_civitai_ref(input: &str) -> Option<(u64, Option<u64>)> {
    let s = input.trim();
    if let Some(rest) = s.strip_prefix("civitai:") {
        let id = rest.trim().parse::<u64>().ok()?;
        return Some((id, None));
    }
    if !s.to_ascii_lowercase().contains("civitai.com") {
        return None;
    }
    let url = reqwest::Url::parse(s).ok()?;
    let segs: Vec<&str> = url.path_segments()?.collect();
    let idx = segs.iter().position(|x| x.eq_ignore_ascii_case("models"))?;
    let id = segs.get(idx + 1)?.parse::<u64>().ok()?;
    let ver = url
        .query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("modelVersionId"))
        .and_then(|(_, v)| v.parse::<u64>().ok());
    Some((id, ver))
}

/// First `n` bytes of a remote file. Hugging Face limits bursts (HTTP 429): waits and tries again.
async fn fetch_head(client: &reqwest::Client, url: &str, bearer: &str, n: usize) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for wait in [0u64, 3, 10] {
        if wait > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        }
        let mut req = client.get(url).header("Range", format!("bytes=0-{}", n - 1));
        if !bearer.is_empty() {
            req = req.bearer_auth(bearer);
        }
        let Ok(resp) = req.send().await else {
            last = "Impossibile leggere l'header del modello.".into();
            continue;
        };
        let st = resp.status();
        if st.is_success() {
            use futures_util::StreamExt;
            let mut out = Vec::with_capacity(n.min(2 << 20));
            let mut stream = resp.bytes_stream();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| "Lettura header interrotta.".to_string())?;
                let need = n.saturating_sub(out.len());
                if need == 0 {
                    break;
                }
                out.extend_from_slice(&chunk[..chunk.len().min(need)]);
                if out.len() >= n {
                    break;
                }
            }
            return Ok(out);
        }
        last = format!("Header HTTP {}", st.as_u16());
        if st.as_u16() != 429 && !st.is_server_error() {
            break;
        }
    }
    Err(last)
}

/// Header of a remote `.safetensors` or `.gguf` file (tensor names, shapes, metadata), read with HTTP Range.
/// The last few are kept in memory: the inspection looks at the same file more than once.
pub async fn fetch_model_header(client: &reqwest::Client, url: &str, bearer: &str) -> Result<Value, String> {
    use std::sync::Mutex;
    static CACHE: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
    let key = url.split("token=").next().unwrap_or(url).to_string();
    if let Some((_, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(u, _)| *u == key) {
        return Ok(v.clone());
    }
    let mut n = 262_144usize;
    let header = loop {
        let b = fetch_head(client, url, bearer, n).await?;
        if b.starts_with(b"GGUF") {
            match media_family::gguf_header(&b) {
                Ok(v) => break v,
                Err(e) => {
                    let arch = e.strip_prefix("TRUNCATED:").ok_or_else(|| e.clone())?;
                    let partial = json!({"__metadata__": {"general.architecture": arch}});
                    // a language model: its vocabulary alone is megabytes, and the answer is already known
                    if matches!(media_family::detect(&partial, ""), Found::NotModel(_)) {
                        break partial;
                    }
                    if b.len() < n || n >= 16 << 20 {
                        return Err("Header GGUF non leggibile.".into());
                    }
                    n *= 4;
                }
            }
        } else {
            match parse_safetensors_header(&b) {
                Ok((v, _)) => break v,
                Err(e) => match e.strip_prefix("TRUNCATED:").and_then(|x| x.parse::<usize>().ok()) {
                    Some(need) if need > n && need <= 24 << 20 => n = need,
                    _ => return Err(e),
                },
            }
        }
    };
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() >= 12 {
        c.remove(0);
    }
    c.push((key, header.clone()));
    Ok(header)
}

/// Minimal zero-copy GGUF KV scan for `general.architecture`.
pub fn parse_gguf_arch_bytes(b: &[u8]) -> Option<String> {
    if b.len() < 24 || &b[0..4] != b"GGUF" {
        return None;
    }
    let mut p = 4usize;
    let take = |p: &mut usize, n: usize| -> Option<&[u8]> {
        let end = p.checked_add(n)?;
        let s = b.get(*p..end)?;
        *p = end;
        Some(s)
    };
    let u32_le = |p: &mut usize| -> Option<u32> {
        Some(u32::from_le_bytes(take(p, 4)?.try_into().ok()?))
    };
    let u64_le = |p: &mut usize| -> Option<u64> {
        Some(u64::from_le_bytes(take(p, 8)?.try_into().ok()?))
    };
    let read_str = |p: &mut usize| -> Option<String> {
        let n = usize::try_from(u64_le(p)?).ok()?;
        if n > 1 << 20 {
            return None;
        }
        Some(String::from_utf8_lossy(take(p, n)?).into_owned())
    };
    fn skip_val(b: &[u8], p: &mut usize, t: u32, depth: u8) -> Option<()> {
        if depth > 8 {
            return None;
        }
        let adv = |p: &mut usize, n: usize| -> Option<&[u8]> {
            let end = p.checked_add(n)?;
            let s = b.get(*p..end)?;
            *p = end;
            Some(s)
        };
        match t {
            0 | 1 | 7 => { adv(p, 1)?; }
            2 | 3 => { adv(p, 2)?; }
            4..=6 => { adv(p, 4)?; }
            10..=12 => { adv(p, 8)?; }
            8 => {
                let n = usize::try_from(u64::from_le_bytes(adv(p, 8)?.try_into().ok()?)).ok()?;
                adv(p, n)?;
            }
            9 => {
                let et = u32::from_le_bytes(adv(p, 4)?.try_into().ok()?);
                let n = usize::try_from(u64::from_le_bytes(adv(p, 8)?.try_into().ok()?)).ok()?;
                if n > b.len().saturating_sub(*p) {
                    return None;
                }
                for _ in 0..n {
                    skip_val(b, p, et, depth + 1)?;
                }
            }
            _ => return None,
        }
        Some(())
    }

    let _ver = u32_le(&mut p)?;
    let _n_t = u64_le(&mut p)?;
    let n_kv = u64_le(&mut p)? as usize;
    for _ in 0..n_kv.min(256) {
        let k = read_str(&mut p)?;
        let t = u32_le(&mut p)?;
        if k == "general.architecture" && t == 8 {
            return read_str(&mut p);
        }
        skip_val(b, &mut p, t, 0)?;
    }
    None
}

/// LoRA "base" families: a LoRA works on every model of the same base (empty = unknown).
pub fn lora_base_from_text(text: &str) -> &'static str {
    let t = text.to_ascii_lowercase();
    if let Some(a) = new_family_from_text(&t).filter(|a| *a != "wan22_5b") {
        // "Flux 2 Klein" without a size fits only one of the two models: unknown, not a guess
        return if a == "flux2_klein4b" && !t.contains("4b") { "" } else { a };
    }
    if t.contains("minimax") {
        "minimax_h3"
    } else if t.contains("qwen") {
        "qwen_image"
    } else if t.contains("ltx") {
        if t.contains("ltx2") || t.contains("ltx-2") || t.contains("ltx 2") || t.contains("ltxv 2") || t.contains("ltxv2") || t.contains("ltx_2") { "ltx2" } else { "ltxv1" }
    } else if t.contains("wan") {
        if t.contains("5b") || t.contains("ti2v") { "wan5b" } else if t.contains("1.3b") || t.contains("1_3b") { "wan1_3b" } else { "wan14" }
    } else if t.contains("hunyuan") {
        "hunyuan_video"
    } else if t.contains("chroma") {
        "chroma"
    } else if t.contains("flux") {
        "flux"
    } else if t.contains("sd3") || t.contains("sd 3") || t.contains("stable-diffusion-3") {
        "sd3"
    } else if t.contains("lumina") {
        "lumina2"
    } else if t.contains("sdxl") || t.contains("pony") || t.contains("illustrious") || t.contains("noob") || t.contains("sd_xl") || t.contains("xl_base") || t.contains("xl 1.0") {
        "sdxl"
    } else if t.contains("sd 1") || t.contains("sd1") || t.contains("sd_v1") || t.contains("sd-v1") || t.contains("v1-5") {
        "sd15"
    } else {
        ""
    }
}

/// LoRA base from a `.safetensors` header: metadata first, then the tensor names.
pub fn lora_base_from_header(header: &Value) -> &'static str {
    let Some(obj) = header.as_object() else { return "" };
    if let Some(m) = obj.get("__metadata__").and_then(|m| m.as_object()) {
        for k in ["ss_base_model_version", "base_model", "modelspec.architecture", "ss_sd_model_name", "baseModel"] {
            if let Some(v) = m.get(k).and_then(|v| v.as_str()) {
                let b = lora_base_from_text(v);
                if !b.is_empty() {
                    return b;
                }
            }
        }
    }
    let keys: Vec<String> = obj.keys().filter(|k| *k != "__metadata__").map(|k| k.to_ascii_lowercase()).collect();
    let has = |p: &str| keys.iter().any(|k| k.contains(p));
    // two rows of blocks, double and single: Flux, and who is made like it (Chroma, HunyuanVideo), that have "img_mlp" too
    if has("double_blocks") || has("single_blocks") || has("single_transformer_blocks") {
        "flux"
    } else if has("img_mlp") || has("txt_mlp") || has("add_q_proj") && has("img_mod") {
        "qwen_image"
    } else if has("audio_attn") || has("audio_ff") || has("video_to_audio") || has("audio_to_video") {
        "ltx2"
    } else if has("cross_attn") && has("self_attn") && (has("blocks.") || has("blocks_")) {
        "wan14"
    } else if has("lora_te2") || has("input_blocks_4_1_transformer_blocks_1") || has("text_encoder_2") {
        "sdxl"
    } else if has("lora_unet_down_blocks") || has("lora_unet_input_blocks") || has("lora_te_text_model") {
        "sd15"
    } else {
        ""
    }
}

/// The family of a LoRA. The names of its tensors tell only the kind ("flux" also for Flux.2, "qwen_image" also for 2.1, "wan14" for
/// every Wan): what its page and its name say is more exact, and it is believed when it is of that kind.
pub fn lora_base(header: Option<&Value>, file: &str, of_page: &str, rest: &str) -> &'static str {
    let kind = |b: &str| match b {
        b if b.starts_with("flux") => "flux",
        b if b.starts_with("qwen_image") => "qwen",
        b if b.starts_with("wan") => "wan",
        b if b.starts_with("ltx") => "ltx",
        b if b.starts_with("minimax") => "minimax",
        "sdxl" | "sd15" | "sd20" => "sd",
        "chroma" | "chroma_radiance" | "hunyuan_video" | "hunyuan_video15" => "flux",
        _ => "",
    };
    let shape = header.map(lora_base_from_header).unwrap_or("");
    for text in [of_page, file, rest] {
        let b = lora_base_from_text(text);
        if !b.is_empty() && (shape.is_empty() || kind(b).is_empty() || kind(b) == kind(shape)) { return b; }
    }
    shape
}

/// LoRA base a model accepts, from its architecture (or its name when the architecture is unknown).
pub fn model_lora_base(image_model_env: &str, arch: &str, name: &str) -> &'static str {
    let _ = image_model_env; // built-in image/video engines no longer exist: only user models
    match arch {
        "sd15" => "sd15",
        "sdxl" | "sdxl_vpred" => "sdxl",
        "flux_dev" | "flux_schnell" => "flux",
        "chroma" => "chroma",
        "qwen_image" => "qwen_image",
        "sd3" => "sd3",
        "lumina2" => "lumina2",
        "hunyuan_video" => "hunyuan_video",
        "wan_t2v" | "wan_i2v" => {
            let n = name.to_ascii_lowercase();
            if n.contains("5b") || n.contains("ti2v") { "wan5b" } else if n.contains("1.3b") { "wan1_3b" } else { "wan14" }
        }
        "ltxv" => {
            let b = lora_base_from_text(name);
            if b == "ltxv1" { "ltxv1" } else { "ltx2" }
        }
        "ltx2" => "ltx2",
        "minimax_h3" => "minimax_h3",
        "wan22_5b" => "wan5b",
        _ => NEW_FAMILIES.iter().find(|a| **a == arch).copied().unwrap_or(""),
    }
}

/// Families where a LoRA belongs to exactly that model (the LoRA base has the same id).
const NEW_FAMILIES: &[&str] = &[
    "sd20", "qwen_image21", "z_image", "flux2_klein4b", "flux2_klein9b", "flux2_dev", "flux3", "krea2", "anima", "moss_image", "ideogram46",
    "ernie_image", "longcat_image", "chroma_radiance", "minimax_h3_image", "hunyuan_video15",
];

/// Can a LoRA trained on `lora` be applied to a model of base `model`? (Flux LoRAs mostly work on Chroma)
pub fn lora_compatible(lora: &str, model: &str) -> bool {
    !lora.is_empty() && !model.is_empty() && (lora == model || (model == "chroma" && lora == "flux"))
}

/// Readable name of a LoRA base.
pub fn lora_base_label(b: &str) -> &'static str {
    match b {
        "qwen_image" => "Qwen-Image",
        "ltx2" => "LTX-2",
        "minimax_h3" => "MiniMax H3",
        "ltxv1" => "LTX-Video 0.9",
        "wan14" => "Wan 2.x 14B",
        "wan5b" => "Wan 2.2 5B",
        "wan1_3b" => "Wan 2.1 1.3B",
        "hunyuan_video" => "HunyuanVideo",
        "chroma" => "Chroma",
        "flux" => "Flux",
        "sd3" => "SD 3.5",
        "lumina2" => "Lumina 2",
        "sdxl" => "SDXL / Pony / Illustrious",
        "sd15" => "SD 1.5",
        a if NEW_FAMILIES.contains(&a) => arch_label(NEW_FAMILIES.iter().find(|x| **x == a).unwrap()),
        _ => "modello sconosciuto",
    }
}

/// A weights file that is NOT a full image/video model (it would crash the generator).
#[derive(Debug, Clone, PartialEq)]
pub enum WeightProblem {
    /// LoRA / LyCORIS adapter: `base` = the base model it was trained for (from the file metadata)
    Lora { base: String },
    /// Apple MLX / mflux quantized weights (only runnable on Macs)
    Mlx,
}

/// Recognises LoRA adapters and MLX files from a `.safetensors` header (names + metadata only).
pub fn weight_problem(header: &Value) -> Option<WeightProblem> {
    let obj = header.as_object()?;
    let meta = obj.get("__metadata__").and_then(|m| m.as_object());
    let meta_get = |k: &str| meta.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut total = 0usize;
    let mut lora = 0usize;
    let mut scales = 0usize;
    let mut biases = 0usize;
    let mut u32s = 0usize;
    for (k, v) in obj {
        if k == "__metadata__" {
            continue;
        }
        total += 1;
        let kl = k.to_ascii_lowercase();
        if kl.contains("lora_a.") || kl.contains("lora_b.") || kl.contains("lora_up.") || kl.contains("lora_down.")
            || kl.contains(".lora.up") || kl.contains(".lora.down") || kl.contains("lokr_") || kl.contains("hada_")
            || kl.ends_with(".alpha") || kl.ends_with(".dora_scale")
        {
            lora += 1;
        }
        if kl.ends_with(".scales") {
            scales += 1;
        }
        if kl.ends_with(".biases") {
            biases += 1;
        }
        if v.get("dtype").and_then(|d| d.as_str()) == Some("U32") {
            u32s += 1;
        }
    }
    if !meta_get("mflux_version").is_empty() || (scales > 0 && biases > 0 && u32s > 0) {
        return Some(WeightProblem::Mlx);
    }
    let meta_says_lora = !meta_get("ss_network_module").is_empty()
        || meta_get("target_format").to_ascii_lowercase().contains("lora")
        || meta_get("source_format").to_ascii_lowercase().contains("lora");
    if total > 0 && (lora * 2 >= total || (meta_says_lora && lora > 0)) {
        let base = ["ss_base_model_version", "base_model", "modelspec.architecture", "ss_sd_model_name"]
            .iter()
            .map(|k| meta_get(k))
            .find(|v| !v.trim().is_empty())
            .unwrap_or_default();
        return Some(WeightProblem::Lora { base });
    }
    None
}

/// For a LoRA: (readable base model name, Studio family of a built-in model that can load it: none any more).
pub fn lora_target(base: &str, hint: &str) -> (String, Option<&'static str>) {
    let b = format!("{base} {hint}").to_ascii_lowercase();
    if let Some(a) = new_family_from_text(&b).filter(|a| *a != "wan22_5b") {
        return (arch_label(a).into(), None);
    }
    if b.contains("minimax") {
        ("MiniMax H3".into(), None)
    } else if b.contains("qwen") {
        ("Qwen-Image".into(), None)
    } else if b.contains("ltx") {
        ("LTX-Video".into(), None)
    } else if b.contains("wan") {
        ("Wan 2.x".into(), None)
    } else if b.contains("chroma") {
        ("Chroma".into(), None)
    } else if b.contains("flux") {
        ("Flux".into(), None)
    } else if b.contains("xl") || b.contains("pony") || b.contains("illustrious") {
        ("SDXL".into(), None)
    } else if b.contains("sd1") || b.contains("sd 1") || b.contains("1.5") {
        ("Stable Diffusion 1.5".into(), None)
    } else if base.trim().is_empty() {
        ("un altro modello".into(), None)
    } else {
        (base.trim().chars().take(60).collect(), None)
    }
}

/// User-facing explanation for a file that is not a full model.
pub fn problem_message(p: &WeightProblem, hint: &str) -> (String, Option<&'static str>, String) {
    match p {
        WeightProblem::Mlx => (
            "Questo file è nel formato MLX per Mac Apple (mflux): sulle GPU Colab non si può usare. Cerca una versione .safetensors (BF16/FP8) o .gguf dello stesso modello.".into(),
            None,
            String::new(),
        ),
        WeightProblem::Lora { base } => {
            let (label, fam) = lora_target(base, hint);
            let msg = match fam {
                Some(_) => format!("È un LoRA per {label}: l'ho messo tra i LoRA, lo scegli nello Studio quando usi {label}."),
                None if label == "un altro modello" => "È un LoRA (un'aggiunta per un altro modello, che la pagina non indica): l'ho messo tra i LoRA, lo scegli nello Studio quando usi il suo modello di base.".into(),
                None => format!("È un LoRA per {label}: l'ho messo tra i LoRA, lo scegli nello Studio quando usi un modello {label}."),
            };
            (msg, fam, label)
        }
    }
}

/// Wan 2.2 A14B ships as two experts (high-noise + low-noise). True for a HIGH file name.
pub fn wan_expert(file: &str) -> Option<bool> {
    let l = file.to_ascii_lowercase();
    let hi = l.contains("high_noise") || l.contains("high-noise") || l.contains("highnoise") || l.contains("-high_") || l.contains("_high_") || l.contains("-high-") || l.contains("_high.") || l.contains("-high.");
    let lo = l.contains("low_noise") || l.contains("low-noise") || l.contains("lownoise") || l.contains("-low_") || l.contains("_low_") || l.contains("-low-") || l.contains("_low.") || l.contains("-low.");
    match (hi, lo) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Key that is equal for the HIGH and LOW file of the same pair (also tolerates small typos like a missing bracket).
pub fn wan_pair_key(file: &str) -> String {
    let l = file.to_ascii_lowercase();
    let l = l.replace("high_noise", "").replace("low_noise", "").replace("highnoise", "").replace("lownoise", "");
    let l = l.replace("high", "").replace("low", "");
    l.chars().filter(|c| c.is_ascii_alphanumeric()).collect()
}

/// Folds separate HIGH / LOW Wan 2.2 variants into HIGH variants that carry their LOW partner.
/// Unpaired LOW files are dropped (they can't run alone); unpaired HIGH files get a warning.
pub fn pair_wan_variants(variants: Vec<MediaVariant>, low_urls: &mut BTreeMap<String, String>) -> Vec<MediaVariant> {
    let lows: Vec<MediaVariant> = variants.iter().filter(|v| wan_expert(&v.file) == Some(false)).cloned().collect();
    if lows.is_empty() && !variants.iter().any(|v| wan_expert(&v.file) == Some(true)) {
        return variants;
    }
    let mut out = Vec::new();
    for mut v in variants {
        match wan_expert(&v.file) {
            Some(false) => continue,
            Some(true) => {
                let key = wan_pair_key(&v.file);
                if let Some(lo) = lows.iter().find(|l| wan_pair_key(&l.file) == key) {
                    v.low_noise_file = Some(lo.file.clone());
                    if let Some(u) = &lo.civitai_url {
                        low_urls.insert(v.file.clone(), u.clone());
                        v.low_noise_civitai_url = Some(u.clone());
                    }
                    v.name = v.name.replace("HIGH", "HIGH+LOW").replace(" H ·", " H+L ·");
                } else if v.low_noise_file.is_none() {
                    v.warning = Some("Manca il file LOW abbinato: Wan 2.2 A14B ha bisogno di entrambi (HIGH + LOW).".into());
                }
                out.push(v);
            }
            None => out.push(v),
        }
    }
    out
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("media_meta::names", |s| { is_ltx2_text(s); new_family_from_text(s); is_partial_shard(s); needs_blackwell(s); lora_base_from_text(s); model_lora_base(s, s, s); lora_target(s, s); default_params_for(s, s, vec![s.to_string()]); }),
        ("media_meta::headers", |s| { let _ = parse_safetensors_header(s.as_bytes()); parse_gguf_arch_bytes(s.as_bytes()); let mut g = b"GGUF".to_vec(); g.extend(s.as_bytes()); parse_gguf_arch_bytes(&g); let _ = crate::media_family::gguf_header(&g); let mut t = 40u64.to_le_bytes().to_vec(); t.extend(s.as_bytes()); let _ = parse_safetensors_header(&t); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diffusers_size_counts_each_part_once() {
        let f = |p: &str, s: u64| json!({ "type": "file", "path": p, "size": s });
        let tree = [f("model_index.json", 1), f("whole-model-fp8.safetensors", 70), f("text_encoder/model-00001-of-00002.safetensors", 10),
            f("text_encoder/model-00002-of-00002.safetensors", 10), f("text_encoder/pytorch_model.bin", 20), f("transformer/diffusion_pytorch_model.safetensors", 30),
            f("transformer/diffusion_pytorch_model.fp16.safetensors", 15), f("vae/diffusion_pytorch_model.safetensors", 2), f("vae/transformer/diffusion_pytorch_model.safetensors", 30)];
        assert_eq!(diffusers_size(&tree), 52);
        assert_eq!(diffusers_size(&[f("model.safetensors", 9)]), 9);
    }


    fn tree(files: &[(&str, u64)]) -> Vec<Value> {
        files.iter().map(|(p, sz)| json!({"type": "file", "path": p, "size": sz, "lfs": {"size": sz}})).collect()
    }

    #[test]
    fn video_av_archs_are_recognized() {
        assert_eq!(guess_arch_from_text("MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M minimax-h3 text-to-video", ""), ("minimax_h3", "video"));
        assert_eq!(guess_arch_from_text("unsloth/LTX-2.3-GGUF", "").0, "ltx2");
        // something unknown that only says "text-to-video" still maps to the Diffusers family (blocked later without model_index.json)
        assert_eq!(guess_arch_from_text("someone/cool-model text-to-video", "").0, "diffusers_video");
        assert!(is_video_arch("ltx2") && is_video_arch("minimax_h3"));
        assert_eq!(model_lora_base("custom_media", "minimax_h3", ""), "minimax_h3");
        assert_eq!(lora_base_from_text("minimax_h3_fl2v_turbo_8step"), "minimax_h3");
    }

    #[test]
    fn minimax_bundle_uses_its_own_encoder_and_vaes() {
        let t = tree(&[
            ("Sakura-MiniMax-H3-TextEncoder-Uncensored-Q4_K_M-14.05GiB.gguf", 15_084_123_104),
            ("minimax_h3_fl2va_pruned-Q4_K_M.gguf", 11_420_663_904),
            ("vae/minimax_h3_audio_vae_fp32.safetensors", 605_254_808),
            ("vae/minimax_h3_video_vae_fp16.safetensors", 5_207_808_496),
        ]);
        let vars = collect_media_variants(&t, false, "MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M");
        assert_eq!(vars.len(), 1, "only the diffusion model is a variant: {vars:?}");
        assert_eq!(vars[0].file, "minimax_h3_fl2va_pruned-Q4_K_M.gguf");
        let c = companions_for("minimax_h3", "gguf", 22.5, "MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M", &t);
        let get = |r: &str| c.iter().find(|x| x.role == r).unwrap();
        assert_eq!(get("clip").loader, "CLIPLoaderGGUF");
        assert_eq!(get("clip").clip_type, "minimax");
        assert!(get("clip").file.starts_with("Sakura"));
        assert_eq!(get("vae").file, "vae/minimax_h3_video_vae_fp16.safetensors");
        assert_eq!(get("audio_vae").file, "vae/minimax_h3_audio_vae_fp32.safetensors");
    }

    #[test]
    fn ltx25_gets_gemma4_and_separate_vaes() {
        let t = tree(&[("ltx25_uncensored_v1.1-Q4_K_M.gguf", 14_179_508_672), ("ltx25_uncensored_audio_vae.safetensors", 364_866_540)]);
        let c = companions_for("ltx2", "gguf", 22.5, "someone/ltx25-uncensored", &t);
        let get = |r: &str| c.iter().find(|x| x.role == r).unwrap();
        assert!(get("clip").file.contains("Gemma-4"), "{:?}", get("clip"));
        assert_eq!(get("clip").clip_type, "ltxv");
        // the repo's audio VAE is the audio one, never the video one
        assert_eq!(get("audio_vae").file, "ltx25_uncensored_audio_vae.safetensors");
        assert_eq!(get("vae").file, "vae/ltx-2.5-video-vae-conv-bf16.safetensors");
        // LTX 2.3: Gemma 3 + embeddings connector
        let c23 = companions_for("ltx2", "gguf", 22.5, "unsloth/LTX-2.3-GGUF", &[]);
        assert!(c23.iter().any(|x| x.role == "clip2" && x.file.contains("connectors")));
    }

    #[test]
    fn family_ignores_precision_only() {
        let same = [
            ("split_files/diffusion_models/wan2.2_t2v_high_noise_14B_fp8_scaled.safetensors", "split_files/diffusion_models/wan2.2_t2v_high_noise_14B_fp16.safetensors"),
            ("qwen-image-2.1-step90000-Q8_0.gguf", "qwen-image-2.1-step90000-BF16/diffusion_pytorch_model.safetensors"),
            ("flux1-dev-Q4_K_M.gguf", "flux1-dev-Q8_0.gguf"),
            ("hidream-i1-full-Q4_K_M.gguf", "hidream-i1-full-F16.gguf"),
        ];
        for (a, b) in same {
            assert_eq!(family_key(a), family_key(b), "{a} / {b}");
        }
        let diff = [
            ("split_files/diffusion_models/wan2.2_t2v_high_noise_14B_fp8_scaled.safetensors", "split_files/diffusion_models/wan2.2_fun_vace_high_noise_14B_bf16.safetensors"),
            ("split_files/diffusion_models/hidream_i1_full_fp16.safetensors", "split_files/diffusion_models/hidream_e1_1_bf16.safetensors"),
        ];
        for (a, b) in diff {
            assert_ne!(family_key(a), family_key(b), "{a} / {b}");
        }
        assert!(unloadable_format("transformer/diffusion_pytorch_model-00001-of-00003.safetensors").is_some());
        assert!(unloadable_format("model-00001-of-00001.safetensors").is_none());
    }

    #[test]
    fn mixed_repo_never_loads_safetensors_as_gguf() {
        // chatrlabs/Qwen-Image-2.1-Uncensored-Omni-Quantized as saved by 1.0.78: every file marked "gguf"
        let files: [(&str, u64, &str); 8] = [
            ("qwen-image-2.1-step90000-NF4-bnb/diffusion_pytorch_model.safetensors", 3670960573, "unknown"),
            ("qwen-image-2.1-step90000-Q4_K_M.gguf", 4474346272, "gguf"),
            ("qwen-image-2.1-step90000-Q6_K.gguf", 5996878624, "gguf"),
            ("qwen-image-2.1-step90000-FP8-comfy.safetensors", 7116789419, "fp32"),
            ("qwen-image-2.1-step90000-FP8-torchao/diffusion_pytorch_model.safetensors", 7121232808, "fp8"),
            ("qwen-image-2.1-step90000-INT8-bnb/diffusion_pytorch_model.safetensors", 7121153192, "int8"),
            ("qwen-image-2.1-step90000-Q8_0.gguf", 7687183136, "gguf"),
            ("qwen-image-2.1-step90000-BF16.gguf", 14230297376, "gguf"),
        ];
        let mut vars: Vec<MediaVariant> = files.iter().map(|(f, sz, dt)| MediaVariant { name: f.to_string(), file: f.to_string(), size: *sz,
            packaging: "gguf".into(), dtype: dt.to_string(), low_noise_file: None, civitai_url: None, warning: None,
            incompatible_quant: false, low_noise_civitai_url: None }).collect();
        assert!(sanitize_variants(&mut vars, "unet"));
        for v in &vars {
            assert_eq!(v.packaging == "gguf", v.file.ends_with(".gguf"), "{}", v.file);
        }
        for vram in [15.0, 22.5, 40.0] {
            let (v, _) = pick_media_variant(&vars, "qwen_image", vram).expect("a usable file");
            assert!(unloadable_format(&v.file).is_none(), "{vram}: {}", v.file);
        }
    }

    #[test]
    fn each_fast_xl_has_settings_of_its_own() {
        let of = |n: &str| { let d = default_params_for("sdxl", n, vec![]); (d.width, d.steps, d.cfg, d.sampler) };
        assert_eq!(of("stabilityai/sdxl-turbo sd_xl_turbo_1.0_fp16"), (512, 4, 1.0, "euler_ancestral".into()));
        assert_eq!(of("RealVisXL Lightning 4step"), (1024, 4, 1.0, "euler".into()));
        assert_eq!(of("some-model-dmd2"), (1024, 8, 1.0, "lcm".into()));
        assert_eq!(of("DreamShaper XL v2 Turbo"), (1024, 7, 2.0, "dpmpp_sde".into()));
        assert_eq!(of("juggernaut xl"), (1024, 25, 6.5, "dpmpp_2m".into()));
        assert_eq!(default_params_for("sdxl_vpred", "noobai vpred", vec![]).sampler, "euler_ancestral");
    }

    /// Of the same weights the fp16 file is taken, not the one twice as big: it was cut to fp8 to fit a T4.
    #[test]
    fn the_double_of_a_file_is_not_downloaded() {
        let mk = |f: &str, gb: f64, d: &str| MediaVariant { name: f.into(), file: format!("{f}.safetensors"), size: (gb * 1e9) as u64, packaging: "checkpoint".into(), dtype: d.into(), low_noise_file: None, civitai_url: None, warning: None, incompatible_quant: false, low_noise_civitai_url: None };
        let two = [mk("sd_xl_turbo_1.0", 13.88, "unknown"), mk("sd_xl_turbo_1.0_fp16", 6.94, "fp16")];
        for g in [15.0, 22.5, 40.0] { let (v, est) = pick_media_variant(&two, "sdxl", g).unwrap(); assert_eq!(v.file, "sd_xl_turbo_1.0_fp16.safetensors", "{g}"); assert_ne!(est["weightDtype"], "fp8_e4m3fn", "{g}"); }
        assert_eq!(pick_media_variant(&two[..1], "sdxl", 40.0).unwrap().0.file, "sd_xl_turbo_1.0.safetensors", "alone, it is the one there is");
        let other = [mk("big-model", 13.88, "unknown"), mk("small-thing_fp16", 6.94, "fp16")];
        assert_eq!(pick_media_variant(&other, "sdxl", 40.0).unwrap().0.file, "big-model.safetensors", "another model is not its double");
    }

    #[test]
    fn recognises_lora_and_mlx_headers() {
        let lora = json!({"__metadata__": {"ss_base_model_version": "ltx2"},
            "diffusion_model.a.lora_A.weight": {"dtype": "BF16"}, "diffusion_model.a.lora_B.weight": {"dtype": "BF16"}});
        assert_eq!(weight_problem(&lora), Some(WeightProblem::Lora { base: "ltx2".into() }));
        let peft = json!({"__metadata__": {"target_format": "ComfyUI generic LoRA", "base_model": "example/other-model"},
            "diffusion_model.blocks.0.attn.alpha": {"dtype": "F32"}, "diffusion_model.blocks.0.attn.lora_down.weight": {"dtype": "BF16"}});
        assert!(matches!(weight_problem(&peft), Some(WeightProblem::Lora { .. })));
        let mlx = json!({"__metadata__": {"mflux_version": "0.24.0"}, "a.weight": {"dtype": "U32"}, "a.scales": {"dtype": "BF16"}, "a.biases": {"dtype": "BF16"}});
        assert_eq!(weight_problem(&mlx), Some(WeightProblem::Mlx));
        let full = json!({"model.diffusion_model.blocks.0.self_attn.q.weight": {"dtype": "BF16"}, "model.diffusion_model.blocks.0.self_attn.k.weight": {"dtype": "BF16"}});
        assert_eq!(weight_problem(&full), None);
        assert_eq!(lora_target("qwen_image_2", "").0, "Qwen-Image");
        assert_eq!(lora_target("ltx2", "").0, "LTX-Video");
        assert_eq!(lora_target("example/other-model", "").1, None);
    }

    #[test]
    fn what_would_be_cut_down_is_not_downloaded_whole() {
        let mk = |f: &str, gb: f64, d: &str| MediaVariant { name: f.into(), file: format!("{f}.safetensors"), size: (gb * 1e9) as u64, packaging: "unet".into(), dtype: d.into(), low_noise_file: Some("low.safetensors".into()), civitai_url: None, warning: None, incompatible_quant: false, low_noise_civitai_url: None };
        let (whole, cut) = (mk("wan2.2_i2v_high_noise_14B_fp16", 28.6, "fp16"), mk("wan2.2_i2v_high_noise_14B_fp8_scaled", 14.3, "fp8"));
        let pick = |v: &[MediaVariant], g: f64| pick_media_variant(v, "wan_i2v", g).map(|x| x.0.dtype.clone());
        let both = [whole.clone(), cut];
        assert_eq!((pick(&both, 22.5), pick(&both, 80.0)), (Some("fp8".into()), Some("fp16".into())));
        assert_eq!(pick(&[whole], 22.5), Some("fp16".into()), "alone it is still used");
    }
    #[test]
    fn a_lora_is_of_the_family_its_page_says() {
        let h = |k: &str| json!({ k: { "dtype": "F16" } });
        let (two, qwen, wan) = (h("diffusion_model.double_blocks.0.img_mlp.lora_A.weight"), h("transformer_blocks.0.img_mlp.net.lora_A.weight"), h("blocks.0.cross_attn.k.lora_A.weight x self_attn"));
        for (head, file, page, rest, is) in [
            (&two, "a.safetensors", "\"black-forest-labs/FLUX.2-klein-9B\"", "", "flux2_klein9b"), (&two, "a.safetensors", "\"black-forest-labs/FLUX.1-dev\"", "", "flux"),
            (&two, "a.safetensors", "\"tencent/HunyuanVideo\"", "", "hunyuan_video"), (&two, "x.safetensors", "", "someone/NiceThings_Chroma", "chroma"), (&two, "x.safetensors", "", "", "flux"),
            (&qwen, "a.safetensors", "\"Qwen/Qwen-Image-2.1\"", "", "qwen_image21"), (&qwen, "a.safetensors", "\"Qwen/Qwen-Image\"", "", "qwen_image"),
            // the page says another kind than the weights: the weights win
            (&qwen, "a.safetensors", "\"stabilityai/stable-diffusion-xl-base-1.0\"", "", "qwen_image"), (&wan, "a.safetensors", "\"Wan-AI/Wan2.2-TI2V-5B\"", "", "wan5b"),
        ] { assert_eq!(lora_base(Some(head), file, page, rest), is, "{file} {page} {rest}"); }
        assert_eq!(lora_base(None, "ltx-2-19b-lora.safetensors", "", ""), "ltx2");
    }
    #[test]
    fn lora_bases_match_models() {
        assert_eq!(lora_base_from_text("Wan Video 2.2 I2V-A14B"), "wan14");
        assert_eq!(lora_base_from_text("Wan Video 2.2 TI2V-5B"), "wan5b");
        assert_eq!(lora_base_from_text("ltx2"), "ltx2");
        assert_eq!(lora_base_from_text("LTXV"), "ltxv1");
        assert_eq!(lora_base_from_text("qwen_image_2"), "qwen_image");
        assert_eq!(lora_base_from_text("Illustrious"), "sdxl");
        assert_eq!(lora_base_from_text("SD 1.5"), "sd15");
        assert_eq!(lora_base_from_text("Flux.1 D"), "flux");
        assert_eq!(model_lora_base("", "wan_i2v", "Wan 2.2 I2V"), "wan14");
                assert_eq!(model_lora_base("custom_media", "ltxv", "LTX-2.3 22B"), "ltx2");
        assert!(lora_compatible("flux", "chroma"));
        assert!(!lora_compatible("chroma", "flux"));
        assert!(!lora_compatible("", "sdxl"));
        let wan = json!({"diffusion_model.blocks.0.cross_attn.k.lora_A.weight": {}, "diffusion_model.blocks.0.self_attn.q.lora_A.weight": {}});
        assert_eq!(lora_base_from_header(&wan), "wan14");
        let ltx = json!({"__metadata__": {"ss_base_model_version": "ltx2"}});
        assert_eq!(lora_base_from_header(&ltx), "ltx2");
    }

    #[test]
    fn pairs_wan_high_and_low_from_civitai() {
        let mk = |f: &str, u: &str| MediaVariant { name: f.into(), file: f.into(), size: 1, packaging: "gguf".into(), dtype: "gguf".into(),
            low_noise_file: None, civitai_url: Some(u.into()), warning: None, incompatible_quant: false, low_noise_civitai_url: None };
        let v = vec![
            mk("Wan2_2-I2V-A14B-example-HIGH_Q8(v2)V2.gguf", "u1"),
            mk("Wan2_2-I2V-A14B-example-LOW_Q8v2)V2.gguf", "u2"),
            mk("Wan2_2-I2V-A14B-example-HIGH_Q4KM(v2)V2.gguf", "u3"),
            mk("Wan2_2-I2V-A14B-example-LOW_Q4KM(v2)V2.gguf", "u4"),
        ];
        let mut urls = BTreeMap::new();
        let out = pair_wan_variants(v, &mut urls);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].low_noise_file.as_deref(), Some("Wan2_2-I2V-A14B-example-LOW_Q8v2)V2.gguf"));
        assert_eq!(urls.get(&out[0].file).map(|s| s.as_str()), Some("u2"));
        assert_eq!(urls.get(&out[1].file).map(|s| s.as_str()), Some("u4"));
    }


    fn mk_safetensors_bytes(header: Value) -> Vec<u8> {
        let json_bytes = serde_json::to_vec(&header).unwrap();
        let mut out = (json_bytes.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&[0u8; 32]);
        out
    }

    #[test]
    fn fingerprints_major_image_and_video_architectures() {
        // 1. Flux Dev standalone UNET (BF16)
        let flux_hdr = json!({
            "double_blocks.0.img_attn.qkv.weight": {"dtype": "BF16", "shape": [9216, 3072], "data_offsets": [0, 100]},
            "double_blocks.0.img_attn.norm.key_norm.scale": {"dtype": "BF16", "shape": [128], "data_offsets": [0, 100]},
            "img_in.weight": {"dtype": "BF16", "shape": [3072, 64], "data_offsets": [0, 100]},
            "guidance_in.in_layer.weight": {"dtype": "BF16", "shape": [3072, 256], "data_offsets": [100, 200]},
        });
        let raw = mk_safetensors_bytes(flux_hdr);
        let (parsed, _) = parse_safetensors_header(&raw).unwrap();
        let fp = fingerprint_safetensors(&parsed, "flux1-dev.safetensors");
        assert_eq!(fp.arch, "flux_dev");
        assert_eq!(fp.kind, "image");
        assert_eq!(fp.packaging, "unet");
        assert!(!fp.has_clip && !fp.has_vae);
        assert!(fp.incompatible_quant.is_none());

        // 2. Chroma with broken INT8 quant
        let chroma_int8 = json!({
            "double_blocks.0.img_attn.qkv.weight": {"dtype": "I8", "shape": [9216, 3072], "data_offsets": [0, 100]},
            "double_blocks.0.img_attn.qkv.comfy_quant": {"dtype": "U8", "shape": [16], "data_offsets": [100, 116]},
            "double_blocks.0.img_attn.norm.key_norm.scale": {"dtype": "BF16", "shape": [128], "data_offsets": [116, 200]},
            "img_in.weight": {"dtype": "BF16", "shape": [3072, 64], "data_offsets": [116, 200]},
            "distilled_guidance_layer.norms.0.scale": {"dtype": "BF16", "shape": [5120], "data_offsets": [116, 200]},
            "distilled_guidance_layer.in_proj.weight": {"dtype": "BF16", "shape": [3072, 256], "data_offsets": [116, 200]},
        });
        let fp_c = fingerprint_safetensors(&chroma_int8, "chroma_int8.safetensors");
        assert_eq!(fp_c.arch, "chroma");
        // INT8 written by ComfyUI's own tools loads; the same file without its marker does not
        assert!(fp_c.incompatible_quant.is_none());
        let mut plain = chroma_int8.clone();
        plain.as_object_mut().unwrap().remove("double_blocks.0.img_attn.qkv.comfy_quant");
        assert!(fingerprint_safetensors(&plain, "chroma_int8.safetensors").incompatible_quant.is_some());

        // 3. SDXL v-prediction full checkpoint
        let sdxl_vp = json!({
            "model.diffusion_model.input_blocks.0.0.weight": {"dtype": "F16", "shape": [320, 4, 3, 3]},
            "model.diffusion_model.input_blocks.4.1.transformer_blocks.0.attn2.to_k.weight": {"dtype": "F16", "shape": [640, 2048]},
            "conditioner.embedders.0.transformer.weight": {"dtype": "F16", "shape": [10, 10]},
            "first_stage_model.decoder.conv_out.weight": {"dtype": "F16", "shape": [3, 128, 3, 3]},
            "v_pred": {"dtype": "F16", "shape": [1]},
        });
        // a real checkpoint has hundreds of weights under that prefix (ComfyUI wants more than 5 to accept it)
        let fill = |mut h: Value| {
            for i in 0..8 {
                h[format!("model.diffusion_model.out.{i}.weight")] = json!({"dtype": "F16", "shape": [320]});
            }
            h
        };
        let sdxl_vp = fill(sdxl_vp);
        let fp_xl = fingerprint_safetensors(&sdxl_vp, "noobai_vpred.safetensors");
        assert_eq!(fp_xl.arch, "sdxl_vpred");
        assert_eq!(fp_xl.packaging, "checkpoint");
        assert!(fp_xl.vpred && fp_xl.has_clip && fp_xl.has_vae);

        // 4. SD 1.5 full checkpoint
        let sd15 = json!({
            "model.diffusion_model.input_blocks.0.0.weight": {"dtype": "F16", "shape": [320, 4, 3, 3]},
            "model.diffusion_model.input_blocks.1.1.transformer_blocks.0.attn2.to_k.weight": {"dtype": "F16", "shape": [320, 768]},
            "cond_stage_model.transformer.weight": {"dtype": "F16", "shape": [10, 10]},
            "first_stage_model.decoder.conv_out.weight": {"dtype": "F16", "shape": [3, 128, 3, 3]},
        });
        let sd15 = fill(sd15);
        let fp_15 = fingerprint_safetensors(&sd15, "dreamshaper.safetensors");
        assert_eq!(fp_15.arch, "sd15");
        assert_eq!(fp_15.packaging, "checkpoint");

        // 5. Wan I2V 3D patch embedding (36 input channels)
        let wan_i2v = json!({
            "patch_embedding.weight": {"dtype": "F8_E4M3", "shape": [5120, 36, 1, 2, 2]},
            "head.modulation": {"dtype": "F32", "shape": [1, 2, 5120]},
            "blocks.0.ffn.0.weight": {"dtype": "F8_E4M3", "shape": [13824, 5120]},
            "blocks.0.cross_attn.k_img.weight": {"dtype": "F8_E4M3", "shape": [5120, 5120]},
        });
        let fp_w = fingerprint_safetensors(&wan_i2v, "wan2.1_i2v_fp8.safetensors");
        assert_eq!(fp_w.arch, "wan_i2v");
        assert_eq!(fp_w.kind, "video");
        assert_eq!(fp_w.dtype, "fp8");
    }

    #[test]
    fn civitai_url_parsing_and_companion_pairing() {
        assert_eq!(
            parse_civitai_ref("https://civitai.com/models/133005/juggernaut-xl?modelVersionId=456194"),
            Some((133005, Some(456194)))
        );
        assert_eq!(parse_civitai_ref("civitai:999"), Some((999, None)));
        assert_eq!(parse_civitai_ref("black-forest-labs/FLUX.1-dev"), None);

        // Flux on T4 gets GGUF T5; on L4 gets FP8 T5
        let t4_comp = companions_for("flux_dev", "unet", 15.0, "a/b", &[]);
        assert!(t4_comp.iter().any(|c| c.role == "clip2" && c.file.ends_with(".gguf")));
        let l4_comp = companions_for("flux_dev", "unet", 22.5, "a/b", &[]);
        assert!(l4_comp.iter().any(|c| c.role == "clip2" && c.file.contains("fp8")));
    }

    #[test]
    fn vram_auto_fp8_and_variant_picking() {
        let gib = 1024u64.pow(3);
        let variants = vec![
            MediaVariant {
                name: "flux1-dev-Q4_K_S".into(),
                file: "flux1-dev-Q4_K_S.gguf".into(),
                size: 7 * gib,
                packaging: "gguf".into(),
                dtype: "gguf".into(),
                low_noise_file: None,
                civitai_url: None,
                warning: None,
                incompatible_quant: false, low_noise_civitai_url: None
            },
            MediaVariant {
                name: "flux1-dev-fp8".into(),
                file: "flux1-dev-fp8.safetensors".into(),
                size: 12 * gib,
                packaging: "unet".into(),
                dtype: "fp8".into(),
                low_noise_file: None,
                civitai_url: None,
                warning: None,
                incompatible_quant: false, low_noise_civitai_url: None
            },
            MediaVariant {
                name: "flux1-dev-bf16".into(),
                file: "flux1-dev-bf16.safetensors".into(),
                size: 23 * gib,
                packaging: "unet".into(),
                dtype: "bf16".into(),
                low_noise_file: None,
                civitai_url: None,
                warning: None,
                incompatible_quant: false, low_noise_civitai_url: None
            },
        ];
        // On T4 (15GB): picks Q4_K_S (7 GB)
        let (t4_v, _) = pick_media_variant(&variants, "flux_dev", 15.0).unwrap();
        assert_eq!(t4_v.name, "flux1-dev-Q4_K_S");
        // On A100 (40GB): picks bf16 (23 GB)
        let (a100_v, _) = pick_media_variant(&variants, "flux_dev", 40.0).unwrap();
        assert_eq!(a100_v.name, "flux1-dev-bf16");
    }
}
