//! Model browser ("Esplora modelli"): searches GGUF chat models on Hugging Face and keeps the user's own
//! catalog ("I miei modelli"). Nothing here is tuned by hand: for each GPU the quantization is picked from the
//! file sizes, and the VM (remote_start.py, CUSTOM_LLM) computes the context from the GGUF header and steps
//! down by itself when memory runs out.

use crate::catalog::{AiModelOption, ModelCategory};
use crate::media_family;
use crate::media_meta::{self, CompanionFile, MediaVariant};
use crate::AppController;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
use tauri::State;

/// Colab GPUs with the VRAM llama.cpp can really use (GiB).
pub const GPUS: &[(&str, f64)] = &[("T4", 15.0), ("L4", 22.5), ("A100", 40.0), ("H100", 80.0), ("G4", 96.0)];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quant {
    pub name: String,
    pub files: Vec<String>,
    pub size: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomModel {
    pub id: String,
    pub name: String,
    pub repo: String,
    pub quants: Vec<Quant>,
    #[serde(default)]
    pub mmproj: Option<String>,
    #[serde(default)]
    pub added_ts: i64,
    /// "" = chat model (GGUF), "image" = image model, "video" = video model
    #[serde(default)]
    pub kind: String,
    /// Image/video models: primary weight file inside `repo` (or "model_index.json" for diffusers)
    #[serde(default)]
    pub file: String,
    /// Image/video models: "sd15", "sdxl", "sdxl_vpred", "flux_dev", "flux_schnell", "chroma", "sd3",
    /// "qwen_image", "lumina2", "wan_t2v", "wan_i2v", "ltxv", "hunyuan_video", "diffusers_image", "diffusers_video"
    #[serde(default)]
    pub arch: String,
    /// "" / "hf" = Hugging Face, "civitai" = CivitAI
    #[serde(default)]
    pub source: String,
    /// "comfyui" (default) or "diffusers"
    #[serde(default)]
    pub backend: String,
    /// "checkpoint" | "unet" | "gguf" | "diffusers"
    #[serde(default)]
    pub packaging: String,
    /// Full auto-detected / user-confirmed media recipe (variants, companions, defaults, civitaiUrl, etc.)
    #[serde(default)]
    pub media_spec: Option<Value>,
}

pub const IMAGE_ID_PREFIX: &str = "customimg_";
pub const VIDEO_ID_PREFIX: &str = "customvid_";

static STORE: RwLock<Vec<CustomModel>> = RwLock::new(Vec::new());
static STORE_PATH: OnceLock<PathBuf> = OnceLock::new();

pub fn init(data_dir: &std::path::Path) {
    let p = data_dir.join("custom_models.json");
    if let Ok(s) = std::fs::read_to_string(&p) {
        if let Ok(mut v) = serde_json::from_str::<Vec<CustomModel>>(&s) {
            drop_patch_quants(&mut v);
            *STORE.write().unwrap_or_else(|e| e.into_inner()) = v;
        }
    }
    let _ = STORE_PATH.set(p);
}

fn save() -> Result<(), String> {
    static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Some(p) = STORE_PATH.get() else { return Ok(()) };
    let _g = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let data = serde_json::to_string_pretty(&*STORE.read().unwrap_or_else(|e| e.into_inner())).unwrap_or_else(|_| "[]".into());
    crate::storage::atomic_write_str(p, &data, false).map_err(|e| format!("Catalogo non salvato: {e}"))
}

/// Custom models as synced entries (`updatedAt` = when they were added, in ms).
pub fn sync_values() -> Vec<Value> {
    STORE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(|m| {
            let mut v = serde_json::to_value(m).ok()?;
            let t = if m.added_ts < 100_000_000_000 { m.added_ts * 1000 } else { m.added_ts };
            v["updatedAt"] = json!(t);
            Some(v)
        })
        .collect()
}

/// Replaces the catalogue with the merged one from the other devices (oldest first, like adding them).
pub fn sync_apply(list: &[Value]) {
    let mut models: Vec<CustomModel> = list.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect();
    drop_patch_quants(&mut models);
    models.sort_by_key(|m| m.added_ts);
    let same = {
        let cur = STORE.read().unwrap_or_else(|e| e.into_inner());
        serde_json::to_string(&*cur).ok() == serde_json::to_string(&models).ok()
    };
    if !same {
        *STORE.write().unwrap_or_else(|e| e.into_inner()) = models;
        let _ = save();
    }
}

/// Max weight size (GiB) that still leaves room for context and compute buffers. Same formula as the VM.
pub fn weight_budget_gib(vram_gib: f64) -> f64 {
    vram_gib * 0.8 - 1.0
}

fn is_unquantized(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    n == "F16" || n == "BF16" || n == "F32" || n.ends_with("-F16") || n.ends_with("-BF16") || n.ends_with("-F32")
}

/// Legacy formats (Q4_0, Q4_1, Q5_0, Q5_1) are worse than K/IQ ones of the same size: they only win when
/// clearly bigger. Same rule as remote_start.py.
fn quant_score(q: &Quant) -> u64 {
    let n = q.name.to_ascii_uppercase();
    let legacy = ["Q4_0", "Q4_1", "Q5_0", "Q5_1"].iter().any(|l| n == *l || n.ends_with(&format!("-{l}")));
    if legacy { q.size / 100 * 85 } else { q.size }
}

/// Biggest quantization that fits the budget; full-precision files only when nothing else exists.
pub fn pick_quant(quants: &[Quant], vram_gib: f64) -> Option<&Quant> {
    let budget = (weight_budget_gib(vram_gib) * 1024f64.powi(3)) as u64;
    let has_quantized = quants.iter().any(|q| !is_unquantized(&q.name));
    quants
        .iter()
        .filter(|q| q.size > 0 && q.size <= budget && (!has_quantized || !is_unquantized(&q.name)))
        .max_by_key(|q| quant_score(q))
}

/// Machine RAM of the Colab VM that comes with each GPU (GiB). The app asks for High-RAM machines; these are
/// conservative figures, the VM checks its real RAM at launch (a T4 that only gets Standard has ~12.7 GB).
pub fn host_ram_gib(gpu: &str) -> f64 {
    match gpu.to_ascii_uppercase().as_str() {
        "T4" => 51.0,
        "L4" => 53.0,
        "A100" | "H100" | "G4" => 83.0,
        _ => 12.7,
    }
}

/// Part of the machine RAM that can hold MoE experts ("use the RAM too"): the system, llama.cpp buffers and
/// the page cache keep the rest. Same formula as remote_start.py.
pub fn ram_offload_budget_gib(host_ram_gib: f64) -> f64 {
    // measured on a T4 High-RAM: 51 GiB total, 49.4 free at start; ~7 GB stay for the system and the engine's own buffers
    (host_ram_gib - 7.0).max(0.0)
}

/// Like `pick_quant`, but with "use the RAM too": the weights may also fill the RAM budget (MoE experts).
pub fn pick_quant_ram(quants: &[Quant], vram_gib: f64, ram_gib: f64) -> Option<&Quant> {
    let extra = ram_offload_budget_gib(ram_gib);
    // pick_quant's budget is vram*0.8-1: express the extra room in the same units
    pick_quant(quants, vram_gib + extra / 0.8)
}

/// FreeToken keeps EVERY expert in the machine RAM (the GPU only caches the most used ones): the version must
/// also fit there. Experts are ~90% of a MoE file. Same rule as remote_start.py.
pub fn pick_quant_freetoken(quants: &[Quant], vram_gib: f64, ram_gib: f64) -> Option<&Quant> {
    let ram_cap = (ram_offload_budget_gib(ram_gib) / 0.9 * 1024f64.powi(3)) as u64;
    let fits: Vec<Quant> = quants.iter().filter(|q| q.size <= ram_cap).cloned().collect();
    let best = pick_quant_ram(&fits, vram_gib, ram_gib)?.name.clone();
    quants.iter().find(|q| q.name == best)
}

/// NemoChonk for Strata: files prepared by its authors, never the GGUF. Best first, GiB; same table as remote_start.py.
const ST_NEMO: &[(&str, f64)] = &[("Ultra", 47.22), ("Compact", 35.53)];

/// The NemoChonk version Strata starts on a GPU: the best that fits in it and in the machine RAM.
pub fn strata_nemo(vram_gib: f64, ram_gib: f64) -> Option<(&'static str, f64)> {
    let room = weight_budget_gib(vram_gib) + ram_offload_budget_gib(ram_gib);
    ST_NEMO.iter().copied().find(|(_, gib)| *gib <= room)
}

/// The engine "Automatico" uses for a model on a GPU: "gpu" (llama.cpp, all on the GPU), "ram" (llama.cpp,
/// the experts that don't fit go to the machine RAM) or "freetoken". All on the GPU always comes first (fastest):
/// only a MoE with no version that fits the GPU goes to FreeToken when it can read the architecture, else to
/// llama.cpp + RAM.
/// `gpu_quants`: the versions with what stays on the GPU (without the Engram that goes to the RAM, see
/// `gguf::engram_less`); same as `quants` for a model without Engram.
pub fn auto_engine(quants: &[Quant], gpu_quants: &[Quant], vram_gib: f64, ram_gib: f64, moe: bool, arch: &str) -> &'static str {
    if !moe || pick_quant(gpu_quants, vram_gib).is_some() {
        return "gpu"; // a dense model in RAM runs at ~1 token/s
    }
    if crate::engines::freetoken_reads(arch) && pick_quant_freetoken(quants, vram_gib, ram_gib).is_some() {
        return "freetoken";
    }
    if pick_quant_ram(quants, vram_gib, ram_gib).is_some() { "ram" } else { "gpu" }
}

/// GPUs a custom LLM can't run on, with or without "use the RAM too".
pub fn excluded_gpus(quants: &[Quant], use_ram: bool) -> Vec<String> {
    GPUS.iter()
        .filter(|(g, v)| if use_ram { pick_quant_ram(quants, *v, host_ram_gib(g)).is_none() } else { pick_quant(quants, *v).is_none() })
        .map(|(g, _)| g.to_string())
        .collect()
}


/// For each Colab GPU: the quantization that would be used (None = does not fit).
pub fn per_gpu(quants: &[Quant]) -> Vec<Value> {
    GPUS.iter()
        .map(|(g, v)| {
            let q = pick_quant(quants, *v);
            json!({"gpu": g, "quant": q.map(|q| q.name.clone()), "size": q.map(|q| q.size)})
        })
        .collect()
}

/// For the Info card: on every GPU, the version the app would pick (GPU only / with the RAM) and, for each
/// version, whether it fits on the GPU ("ok"), only with the machine RAM ("ram") or not at all ("no").
pub fn gpu_fit(quants: &[Quant]) -> Vec<Value> {
    GPUS.iter()
        .map(|(g, v)| {
            let ram = host_ram_gib(g);
            let fits: serde_json::Map<String, Value> = quants
                .iter()
                .map(|q| {
                    let one = std::slice::from_ref(q);
                    let f = if pick_quant(one, *v).is_some() { "ok" } else if pick_quant_ram(one, *v, ram).is_some() { "ram" } else { "no" };
                    (q.name.clone(), json!(f))
                })
                .collect();
            json!({
                "gpu": g,
                "vram": v,
                "best": pick_quant(quants, *v).map(|q| q.name.clone()),
                "bestRam": pick_quant_ram(quants, *v, ram).map(|q| q.name.clone()),
                "fits": fits,
            })
        })
        .collect()
}

fn slug(repo: &str) -> String {
    let mut s: String = repo
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    s.truncate(60);
    format!("custom_{}", s.trim_matches('_'))
}

fn display_name(repo: &str) -> String {
    let n = repo.rsplit('/').next().unwrap_or(repo);
    let n = n.trim_end_matches("-GGUF").trim_end_matches("-gguf").trim_end_matches("_GGUF");
    n.replace('_', " ")
}

pub fn to_option(m: &CustomModel) -> AiModelOption {
    if m.kind == "image" || m.kind == "video" {
        let is_video = m.kind == "video";
        let is_civitai = m.source == "civitai";
        let use_universal = m.media_spec.is_some()
            || is_video
            || is_civitai
            || (!m.backend.is_empty() && m.backend != "checkpoint")
            || !matches!(m.arch.as_str(), "" | "sd15" | "sdxl");
        let excluded: Vec<String> = m
            .media_spec
            .as_ref()
            .and_then(|s| s.get("perGpu"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter(|g| g.get("fits").and_then(|f| f.as_bool()) == Some(false))
                    .filter_map(|g| g.get("gpu").and_then(|x| x.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        let tag_src = if is_civitai { "CivitAI" } else { "Hub" };
        let cat_lbl = if is_video { "Video" } else { "Immagini" };
        let badge_cat = if is_video { "VIDEO" } else { "IMMAGINI" };
        // LoRA / Mac-only files added as models: visibly marked in every model menu
        let warn = match m.media_spec.as_ref().filter(|s| s.get("problem").map(|p| !p.is_null()).unwrap_or(false)) {
            Some(s) => match s.get("loraLabel").and_then(|x| x.as_str()).filter(|l| !l.is_empty()) {
                Some(l) => format!(" · ⚠ LoRA per {l}, non avviabile"),
                None => " · ⚠ non avviabile su Colab".to_string(),
            },
            None => String::new(),
        };
        return AiModelOption {
            id: m.id.clone(),
            label: format!("{cat_lbl} · {} ({tag_src}){warn}", m.name),
            badge_tag: format!("{badge_cat} · {}", m.name.to_uppercase()),
            category: if is_video { ModelCategory::Video } else { ModelCategory::Image },
            alias: String::new(),
            image_model_env: if use_universal { "custom_media".into() } else { "checkpoint".into() },
            no_t4: excluded.iter().any(|g| g.eq_ignore_ascii_case("T4")),
            requires_civitai: is_civitai,
            supports_civitai_optional: !is_civitai,
            timeout_sec: if is_video { 2400 } else { 1800 },
            excluded_gpus: excluded,
            supports_vision: false,
            lora_base: media_meta::model_lora_base("", &m.arch, &format!("{} {} {}", m.name, m.repo, m.file)).to_string(),
        };
    }
    let excluded = excluded_gpus(&m.quants, false);
    AiModelOption {
        id: m.id.clone(),
        label: format!("LLM · {} (Hub)", m.name),
        badge_tag: format!("LLM · {}", m.name.to_uppercase()),
        category: ModelCategory::Llm,
        alias: m.id.clone(),
        image_model_env: String::new(),
        no_t4: false,
        requires_civitai: false,
        supports_civitai_optional: false,
        timeout_sec: 3600, // a brand-new architecture may need its llama.cpp built on the GPU machine
        excluded_gpus: excluded,
        supports_vision: m.mmproj.is_some(),
        lora_base: String::new(),
    }
}

pub fn custom_models() -> Vec<AiModelOption> {
    // LoRA / Mac-only files are not models: they never appear in the model menus
    STORE
        .read()
        .map(|v| {
            v.iter()
                .filter(|m| m.media_spec.as_ref().and_then(|s| s.get("problem")).map(|p| p.is_null()).unwrap_or(true))
                .map(to_option)
                .collect()
        })
        .unwrap_or_default()
}

pub fn custom_spec(id: &str) -> Option<CustomModel> {
    STORE.read().ok()?.iter().find(|m| m.id == id).cloned()
}

/// JSON handed to the VM in CHECKPOINT_SPEC (legacy single-file image models).
pub fn checkpoint_json(m: &CustomModel) -> String {
    json!({"id": m.id, "name": m.name, "repo": m.repo, "file": m.file, "arch": m.arch}).to_string()
}

/// The repo the files of a model really come from (its own, or the ComfyUI copy of an official model).
fn weights_repo(m: &CustomModel) -> &str {
    m.media_spec.as_ref().and_then(|s| s.get("weightsRepo")).and_then(|v| v.as_str()).filter(|r| !r.is_empty()).unwrap_or(&m.repo)
}

fn license_message(repo: &str) -> String {
    format!("Questo modello è protetto: apri huggingface.co/{repo}, accetta la licenza con lo stesso account del tuo token Hugging Face (inserito nell'app), poi aggiungilo di nuovo.")
}

/// Can this account download from the repo? None = Hugging Face did not answer.
pub async fn repo_access(repo: &str, token: &str) -> Option<bool> {
    if !repo.contains('/') || repo.starts_with("http") {
        return Some(true);
    }
    let mut req = http().get(format!("https://huggingface.co/api/models/{repo}/auth-check")).timeout(std::time::Duration::from_secs(8));
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    match req.send().await.ok()?.status().as_u16() {
        200 => Some(true),
        401 | 403 => Some(false),
        _ => None,
    }
}

#[tauri::command]
pub async fn hf_access(repo: String, ctrl: tauri::State<'_, std::sync::Arc<AppController>>) -> Result<bool, String> {
    let token = ctrl.auth.get_hf_token().await;
    repo_access(&repo, &token).await.ok_or_else(|| "Hugging Face non risponde.".into())
}

/// Before taking a GPU: a protected model would only fail there, minutes later.
pub async fn access_problem(model_id: &str, token: &str) -> Option<String> {
    let m = custom_spec(model_id)?;
    if m.source == "civitai" {
        return None;
    }
    let mut repos = vec![weights_repo(&m).to_string()];
    for c in m.media_spec.as_ref().and_then(|s| s.get("companions")).and_then(|v| v.as_array()).into_iter().flatten() {
        if let Some(r) = c.get("repo").and_then(|v| v.as_str()) {
            repos.push(r.to_string());
        }
    }
    repos.sort();
    repos.dedup();
    let seen = futures_util::future::join_all(repos.iter().map(|r| repo_access(r, token))).await;
    repos.iter().zip(seen).find(|(_, ok)| *ok == Some(false)).map(|(r, _)| license_message(r).replace(", poi aggiungilo di nuovo", ", poi riprova"))
}

/// JSON handed to the VM in CUSTOM_MEDIA_SPEC (universal image & video models).
pub fn custom_media_json(m: &CustomModel) -> String {
    let mut base = json!({
        "id": m.id,
        "name": m.name,
        "repo": m.repo,
        "kind": if m.kind.is_empty() { "image" } else { m.kind.as_str() },
        "source": if m.source.is_empty() { "hf" } else { m.source.as_str() },
        "arch": if m.arch.is_empty() { "sdxl" } else { m.arch.as_str() },
        "backend": if m.backend.is_empty() { "comfyui" } else { m.backend.as_str() },
        "packaging": if m.packaging.is_empty() { "checkpoint" } else { m.packaging.as_str() },
        "file": m.file,
    });
    // official weights prepared for ComfyUI in another repo: the files are downloaded from there
    base["repo"] = json!(weights_repo(m));
    if let Some(spec) = &m.media_spec {
        if let (Some(dst), Some(src)) = (base.as_object_mut(), spec.as_object()) {
            for (k, v) in src {
                dst.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
    }
    base.to_string()
}

/// JSON handed to the VM in CUSTOM_LLM.
pub fn launch_json(m: &CustomModel) -> String {
    json!({"alias": m.id, "name": m.name, "repo": m.repo, "quants": m.quants, "mmproj": m.mmproj}).to_string()
}

// ---------------------------------------------------------------------------------------------------------
// Hugging Face
// ---------------------------------------------------------------------------------------------------------

pub fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        crate::http_client_builder()
            .user_agent("colab-ai-server")
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .unwrap_or_default()
    })
}

async fn hf_get(url: &str, token: &str) -> Result<Value, String> {
    for wait in [2u64, 6, 15, 0] {
        let mut req = http().get(url);
        if !token.is_empty() {
            req = req.bearer_auth(token);
        }
        let resp = match req.send().await {
            Ok(r) => r,
            Err(_) if wait == 2 => {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                continue; // a dropped connection: one more try
            }
            Err(_) => return Err("Hugging Face non raggiungibile: controlla la connessione.".into()),
        };
        let status = resp.status();
        match status.as_u16() {
            // too many requests in a short time (or a momentary fault): wait and ask again
            429 | 500..=599 if wait > 0 => tokio::time::sleep(std::time::Duration::from_secs(wait)).await,
            429 => return Err("Hugging Face sta limitando le richieste: riprova tra qualche minuto.".into()),
            404 => return Err("Modello non trovato su Hugging Face.".into()),
            401 | 403 => return Err("Hugging Face nega l'accesso: il modello è privato o richiede di accettare la licenza (serve il token HF).".into()),
            _ if !status.is_success() => return Err(format!("Errore di Hugging Face (HTTP {}).", status.as_u16())),
            _ => return resp.json::<Value>().await.map_err(|_| "Risposta di Hugging Face non leggibile.".into()),
        }
    }
    Err("Hugging Face non risponde: riprova tra qualche minuto.".into())
}

fn split_suffix(path: &str) -> (String, bool) {
    // "Model-Q4_K_M-00001-of-00003.gguf" -> ("Model-Q4_K_M", true)
    let stem = path.trim_end_matches(".gguf");
    let re = regex_lite_split(stem);
    match re {
        Some(base) => (base, true),
        None => (stem.to_string(), false),
    }
}

fn regex_lite_split(stem: &str) -> Option<String> {
    // matches a trailing -NNNNN-of-NNNNN
    let idx = stem.rfind("-of-")?;
    let (head, tail) = stem.split_at(idx);
    let total = &tail[4..];
    if total.is_empty() || !total.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let dash = head.rfind('-')?;
    let part = &head[dash + 1..];
    if part.is_empty() || !part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(head[..dash].to_string())
}

/// Quantization label from a file stem, e.g. "Qwen3-8B-UD-Q4_K_XL" -> "UD-Q4_K_XL".
pub fn quant_label(stem: &str) -> String {
    let base = stem.rsplit('/').next().unwrap_or(stem);
    let upper = base.to_ascii_uppercase();
    let parts: Vec<&str> = base.split(['-', '.']).collect();
    let uparts: Vec<String> = upper.split(['-', '.']).map(|s| s.to_string()).collect();
    for i in (0..uparts.len()).rev() {
        let p = &uparts[i];
        let quantish = p.starts_with("IQ")
            || (p.starts_with('Q') && p.len() >= 2 && p.as_bytes()[1].is_ascii_digit())
            || p.starts_with("TQ")
            || p.starts_with("MXFP")
            || p.starts_with("NVFP")
            || p == "F16"
            || p == "BF16"
            || p == "F32";
        if quantish {
            let mut label = parts[i].to_string();
            if i > 0 && uparts[i - 1] == "UD" {
                label = format!("UD-{label}");
            }
            return label;
        }
    }
    // folder name (e.g. "Q4_K_M/model-00001-of-00002.gguf") or the stem itself
    stem.split('/').rev().nth(1).map(|s| s.to_string()).unwrap_or_else(|| base.to_string())
}

/// A GGUF that is only a patch for another model ("patch-unsloth-Q2/…-patch-Q2-1.gguf", "…-UD-IQ1_S-patch.gguf"):
/// it has no full model inside and must be applied by hand, so it is never offered as a version.
pub fn is_patch_file(path: &str) -> bool {
    path.to_ascii_lowercase().split(['/', '-', '_', '.', ' ']).any(|t| t == "patch" || t == "patches")
}

/// Removes one version from a downloaded model (found not to be a whole model). True if something changed.
pub fn drop_quant(model_id: &str, quant: &str) -> bool {
    let changed = {
        let mut st = STORE.write().unwrap_or_else(|e| e.into_inner());
        match st.iter_mut().find(|m| m.id == model_id) {
            Some(m) => {
                let before = m.quants.len();
                m.quants.retain(|q| q.name != quant);
                m.quants.len() != before
            }
            None => false,
        }
    };
    if changed {
        let _ = save();
    }
    changed
}

/// Drops the versions made of patch files from a model saved by an older version of the app.
fn drop_patch_quants(models: &mut [CustomModel]) {
    for m in models.iter_mut() {
        m.quants.retain(|q| !q.files.iter().any(|f| is_patch_file(f)));
        if m.kind.is_empty() || m.kind == "llm" {
            drop_helpers(&mut m.quants);
        }
    }
}

/// Groups the GGUF files of a repo into quantizations (split files summed) and finds the vision projector.
/// Removes from the versions what is not the model itself: helpers next to it (LoRA adapters, speculative drafts,
/// MTP heads, n-gram tables, steering vectors). They are much smaller, so on a small GPU they would even look like
/// "the version that fits". True if something was removed.
fn drop_helpers(quants: &mut Vec<Quant>) -> bool {
    const HELPERS: &[&str] = &["lora", "adapter", "draft", "mtp", "ple", "dflash", "dflash2", "eagle", "eagle3", "cvector", "direction"];
    let helper_words = |q: &Quant| -> Vec<String> {
        let low = q.files.first().map(|f| f.rsplit('/').next().unwrap_or("").to_ascii_lowercase()).unwrap_or_default();
        low.split(['-', '_', '.', ' ']).filter(|w| HELPERS.contains(w)).map(String::from).collect()
    };
    let before = quants.len();
    // the Engram tables that all the versions share (DeepSeek-V4.1): as big as a version, and alone they are nothing.
    // remote_start.py finds them by itself
    let tables = |q: &Quant| q.files.first().is_some_and(|f| f.rsplit('/').next().unwrap_or("").to_ascii_lowercase().split(['-', '_', '.', ' ']).any(|w| w == "engram"));
    if quants.iter().any(|q| !tables(q)) { quants.retain(|q| !tables(q)); }
    if let Some(big) = quants.iter().max_by_key(|q| q.size) {
        // a word the model itself has in its name ("…-MTP-Q8_0.gguf") does not make its small versions helpers;
        // below 1/25 of the full size not even a 1-bit version is possible, whatever the name says
        let (own, size) = (helper_words(big), big.size);
        quants.retain(|q| q.size >= size / 25 && (q.size >= size / 4 || helper_words(q).iter().all(|w| own.contains(w))));
    }
    quants.len() != before
}

/// "Model-00001-of-00003.gguf" -> Some(3)
fn split_total(path: &str) -> Option<usize> {
    let stem = path.trim_end_matches(".gguf");
    regex_lite_split(stem)?;
    stem.rsplit("-of-").next()?.parse().ok()
}

pub fn group_files(tree: &[Value]) -> (Vec<Quant>, Option<String>) {
    let mut ngrams: Vec<(String, u64)> = vec![];
    let mut groups: BTreeMap<String, Quant> = BTreeMap::new();
    let mut mmproj: Vec<(String, u64)> = vec![];
    for f in tree {
        if f.get("type").and_then(|t| t.as_str()) != Some("file") {
            continue;
        }
        let path = f.get("path").and_then(|p| p.as_str()).unwrap_or("");
        if !path.to_ascii_lowercase().ends_with(".gguf") {
            continue;
        }
        let size = f
            .get("lfs")
            .and_then(|l| l.get("size"))
            .and_then(|s| s.as_u64())
            .or_else(|| f.get("size").and_then(|s| s.as_u64()))
            .unwrap_or(0);
        let lower = path.to_ascii_lowercase();
        if lower.contains("mmproj") {
            mmproj.push((path.to_string(), size));
            continue;
        }
        // patches (to apply by hand over another model, e.g. abliteration deltas) are not models to start
        if is_patch_file(path) {
            continue;
        }
        // speculative drafts / imatrix helpers are not models to chat with
        if lower.contains("imatrix") || lower.contains("dspark") || lower.rsplit('/').next().unwrap_or("").starts_with("draft") {
            continue;
        }
        // Qwen4's shared n-gram table: the last part of every version, kept once in its own folder
        let words: Vec<&str> = lower.split(['/', '-', '_', '.', ' ']).collect();
        if words.contains(&"ngram") {
            ngrams.push((path.to_string(), size));
            continue;
        }
        let (base, split) = split_suffix(path);
        let label = quant_label(&base);
        // the same version can be there twice, whole and split: two different entries
        let key = if split { format!("{base}|{}", split_total(path).unwrap_or(0)) } else { base.clone() };
        let g = groups.entry(key).or_insert(Quant { name: label, files: vec![], size: 0 });
        g.files.push(path.to_string());
        g.size += size;
    }
    ngrams.sort_by_key(|(_, s)| *s);
    let mut quants: Vec<Quant> = groups
        .into_values()
        .filter_map(|mut q| {
            q.files.sort();
            if let Some(total) = split_total(&q.files[0]) {
                let has_first = q.files[0].contains("-00001-of-");
                if has_first && q.files.len() + 1 == total && !q.files.last()?.contains(&format!("-{total:05}-of-")) {
                    // the missing last part is the shared table (remote_start.py links it under the part's name)
                    if let Some((f, sz)) = ngrams.first() {
                        q.files.push(f.clone());
                        q.size += sz;
                    }
                }
                if !has_first || q.files.len() != total {
                    return None; // a piece is missing from the repo: llama.cpp can't open it
                }
            }
            Some(q)
        })
        .collect();
    drop_helpers(&mut quants);
    // same label twice (e.g. two variants): keep the names unique
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for q in quants.iter_mut() {
        let n = seen.entry(q.name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            q.name = format!("{} ({})", q.name, n);
        }
    }
    quants.sort_by_key(|q| q.size);
    // prefer the F16 projector (works everywhere), else the smallest one
    mmproj.sort_by_key(|(p, s)| (!p.to_ascii_uppercase().contains("F16") || p.to_ascii_uppercase().contains("BF16"), *s));
    (quants, mmproj.into_iter().next().map(|(p, _)| p))
}

fn valid_repo(repo: &str) -> Result<String, String> {
    let r = repo
        .trim()
        .trim_start_matches("https://huggingface.co/")
        .trim_start_matches("http://huggingface.co/")
        .trim_start_matches("hf.co/")
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_matches('/')
        .to_string();
    let parts: Vec<&str> = r.split('/').collect();
    if parts.len() < 2 {
        return Err("Scrivi il modello come autore/nome (es. unsloth/Qwen3-8B-GGUF) o incolla il link.".into());
    }
    let r = format!("{}/{}", parts[0], parts[1]);
    if !r.chars().all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c)) {
        return Err("Nome del modello non valido.".into());
    }
    Ok(r)
}

pub async fn inspect(repo: &str, token: &str) -> Result<(Value, Vec<Quant>, Option<String>), String> {
    let info = hf_get(&format!("https://huggingface.co/api/models/{repo}"), token).await?;
    let tree = hf_get(&format!("https://huggingface.co/api/models/{repo}/tree/main?recursive=true"), token).await?;
    let (quants, mmproj) = group_files(tree.as_array().map(|v| v.as_slice()).unwrap_or(&[]));
    Ok((info, quants, mmproj))
}

const FIT_GPUS: &[(&str, f64)] = &[
    ("T4", 15.0),
    ("L4", 22.5),
    ("A100", 40.0),
    ("A100 80", 80.0),
    ("H100", 80.0),
    ("G4", 96.0),
];

/// Rough per-GPU verdict from the parameter count alone (the exact one is computed from the real files when a
/// model is opened). Bytes per parameter: ~0.60 = Q4_K_M ("good"), ~0.31 = IQ2/Q2 ("tight": only a very
/// compressed version fits), bigger than that = does not fit.
fn estimate_fit(params: f64) -> Vec<Value> {
    FIT_GPUS
        .iter()
        .map(|(g, v)| {
            let budget = weight_budget_gib(*v) * 1024f64.powi(3);
            let verdict = if params * 0.60 <= budget {
                "ok"
            } else if params * 0.31 <= budget {
                "tight"
            } else {
                "no"
            };
            json!({"gpu": g, "fit": verdict})
        })
        .collect()
}

/// Rough per-GPU verdict for Image & Video models during search (exact VRAM is computed from file headers on inspect).
fn estimate_media_fit(arch_hint: &str, name_or_repo: &str, kind: &str) -> Vec<Value> {
    let low = format!("{} {}", arch_hint, name_or_repo).to_lowercase();
    // (comfortable_vram_gb, minimum_fp8_or_offload_vram_gb)
    let (ok_gb, tight_gb): (f64, f64) = if low.contains("ltx-2") || low.contains("ltx2") {
        (40.0, 38.0)
    } else if low.contains("hunyuan") || low.contains("mochi") {
        (36.0, 22.0)
    } else if low.contains("wan2.2") || low.contains("wan22") || low.contains("14b") {
        (32.0, 20.0)
    } else if low.contains("wan") || low.contains("ltx") || low.contains("cogvideo") || kind == "video" {
        (22.0, 14.5)
    } else if low.contains("flux") || low.contains("chroma") || low.contains("sd3") || low.contains("qwen") || low.contains("lumina") {
        (20.0, 14.0)
    } else if low.contains("sdxl") || low.contains("pony") || low.contains("illustrious") || low.contains("xl") {
        (12.0, 8.0)
    } else {
        (10.0, 6.0)
    };
    FIT_GPUS
        .iter()
        .map(|(g, v)| {
            let verdict = if *v >= ok_gb {
                "ok"
            } else if *v >= tight_gb {
                "tight"
            } else {
                "no"
            };
            json!({"gpu": g, "fit": verdict})
        })
        .collect()
}

/// Search Hugging Face or CivitAI. `cursor` is the next-page URL (HF) or page number (CivitAI).
/// What a page is, when it is not a model that makes pictures by itself: "lora", or a piece of a model ("controlnet", "adapter", "vae",
/// "encoder", "upscaler"). "both" = whole models and LoRAs together, "" = a model, "maybe" = a LoRA only by its tags. Told from the files it has, then from its name and from
/// what Hugging Face knows of it: nothing is opened.
pub fn add_on(id: &str, tags: &[&str], files: &[&str]) -> &'static str {
    fn named(text: &str) -> &'static str {
        let t = text.to_ascii_lowercase();
        let words: Vec<&str> = t.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
        let any = |f: &dyn Fn(&str) -> bool| words.iter().any(|w| f(w));
        if any(&|w| w.ends_with("lora") || w.ends_with("loras") || w.starts_with("lora") || matches!(w, "locon" | "lokr" | "lycoris" | "dora")) || t.contains("adapter_model") { "lora" }
        else if t.contains("controlnet") || t.contains("control_net") || t.contains("control-net") { "controlnet" }
        else if words.contains(&"adapter") || t.contains("ipadapter") || t.contains("animatediff") { "adapter" }
        else if t.contains("upscal") || t.contains("esrgan") { "upscaler" }
        else if any(&|w| w.ends_with("vae") && !w.contains("novae") && !w.contains("bakedvae")) && !any(&|w| matches!(w, "no" | "baked" | "with")) || words.contains(&"taesd") { "vae" }
        else { "" }
    }
    let of_file = |p: &str| -> &'static str {
        let n = named(p);
        if !n.is_empty() { return n; }
        let (dir, base) = p.rsplit_once('/').unwrap_or(("", p));
        let starts = ["t5", "umt5", "clip", "llava", "gemma", "qwen3vl", "qwen_3", "qwen2.5_vl", "qwen_2.5_vl", "mistral_3", "text_enc"];
        if dir.contains("text_encoder") || starts.iter().any(|s| base.to_ascii_lowercase().starts_with(s)) { "encoder" } else { "" }
    };
    let name = id.rsplit('/').next().unwrap_or(id);
    let weights: Vec<&str> = files.iter().copied().filter(|f| [".safetensors", ".gguf", ".ckpt", ".pt", ".pth", ".bin"].iter().any(|e| f.to_ascii_lowercase().ends_with(e))).collect();
    let kinds: Vec<&'static str> = weights.iter().map(|f| of_file(f)).collect();
    let (by_name, loras) = (named(name), kinds.contains(&"lora"));
    if !weights.is_empty() && !kinds.contains(&"") { return if loras { "lora" } else if by_name.is_empty() { kinds[0] } else { by_name }; }
    if !matches!(by_name, "" | "lora") { return by_name; }
    // a file that can only be a whole model
    let whole = files.contains(&"model_index.json") || weights.iter().zip(&kinds).any(|(f, k)| k.is_empty() && (f.ends_with(".gguf") || f.contains("-of-0") || f.split('/').any(|d| matches!(d, "transformer" | "unet" | "diffusion_models"))));
    if whole { return if loras || by_name == "lora" { "both" } else { "" }; }
    let of_another = tags.iter().any(|t| t.starts_with("base_model:adapter:"));
    if by_name == "lora" || loras && of_another { return "lora"; }
    if loras { return "both"; }
    if of_another || tags.contains(&"lora") && tags.iter().any(|t| t.starts_with("base_model:")) { "maybe" } else { "" }
}

/// Whole models are put among the LoRAs by who uploads them, now and then: the size of the file tells.
async fn is_big(id: &str, files: &[String], token: &str) -> bool {
    let Some(f) = files.iter().find(|f| f.to_ascii_lowercase().ends_with(".safetensors") && !f.to_ascii_lowercase().contains("vae")) else { return false };
    let mut q = http().head(format!("https://huggingface.co/{id}/resolve/main/{}", f.replace('%', "%25").replace('#', "%23").replace('?', "%3F"))).timeout(std::time::Duration::from_secs(6));
    if !token.is_empty() { q = q.bearer_auth(token); }
    let Ok(r) = q.send().await else { return false };
    r.status().is_success() && r.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse::<u64>().ok()).unwrap_or(0) > 4_500_000_000
}

/// The models a LoRA is for, by what its page says: (family, name to show).
fn lora_for(id: &str, tags: &[&str]) -> (String, String) {
    let of: Vec<&str> = tags.iter().filter_map(|t| t.strip_prefix("base_model:")).map(|t| t.split_once(':').map_or(t, |x| x.1)).collect();
    let b = media_meta::lora_base(None, id, &of.join(" "), "");
    let label = if b.is_empty() { of.first().map(|r| display_name(r)).unwrap_or_default() } else { media_meta::lora_base_label(b).to_string() };
    (b.to_string(), label)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // they are the choices of the page
pub async fn hub_search(
    query: String,
    sort: String,
    kind: Option<String>,
    cursor: Option<String>,
    source: Option<String>,
    uncensored: Option<bool>,
    // LoRAs and pieces of models instead of the models
    adds: Option<bool>,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    let kind = kind.unwrap_or_else(|| "llm".into());
    let media = kind == "image" || kind == "video";
    let adds = adds.unwrap_or(false) && media;
    let src = source.unwrap_or_else(|| "hf".into());
    let only_unc = uncensored.unwrap_or(false);
    if src == "civitai" && (kind == "image" || kind == "video") {
        return civitai_search(&query, &sort, &kind, cursor, adds, &ctrl).await;
    }
    let token = ctrl.auth.get_hf_token().await;
    let sort_key = match sort.as_str() {
        "trending" => "trendingScore",
        "recent" => "lastModified",
        "likes" => "likes",
        _ => "downloads",
    };
    let q: String = query.trim().chars().take(80).collect();
    let page_url = |search: &str, only: &str, pipeline: &str| {
        let mut url = reqwest::Url::parse("https://huggingface.co/api/models").unwrap();
        {
            let mut qp = url.query_pairs_mut();
            match kind.as_str() {
                _ if !pipeline.is_empty() => { qp.append_pair("pipeline_tag", pipeline); }
                "image" => { qp.append_pair("pipeline_tag", "text-to-image"); }
                "video" => {
                    let tag = if q.to_ascii_lowercase().contains("i2v") { "image-to-video" } else { "text-to-video" };
                    qp.append_pair("pipeline_tag", tag);
                }
                "vision" => { qp.append_pair("filter", "gguf"); qp.append_pair("pipeline_tag", "image-text-to-text"); }
                _ => { qp.append_pair("filter", "gguf"); }
            }
            if !only.is_empty() { qp.append_pair("filter", only); }
            if media { qp.append_pair("expand[]", "siblings"); }
            qp.append_pair("sort", sort_key);
            qp.append_pair("direction", "-1");
            qp.append_pair("limit", "60");
            for f in ["gguf", "downloads", "likes", "lastModified", "pipeline_tag", "gated", "tags", "trendingScore"] {
                qp.append_pair("expand[]", f);
            }
            if !search.is_empty() {
                qp.append_pair("search", search);
            }
        }
        url.to_string()
    };
    let build_url = |search: &str| page_url(search, "", "");
    let key = |m: &Value| -> f64 {
        match sort_key {
            "lastModified" => m.get("lastModified").and_then(|x| x.as_str()).and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok()).map(|d| d.timestamp() as f64).unwrap_or(0.0),
            k => m.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0),
        }
    };
    let (raw, next) = match cursor.filter(|c| !c.is_empty()) {
        Some(c) => {
            if !c.starts_with("https://huggingface.co/api/models?") {
                return Err("Pagina non valida.".into());
            }
            hf_models_page(&c, &token).await?
        }
        // the LoRAs, and among all the rest the pieces that are not LoRAs
        None if adds => {
            let urls = if kind == "video" { vec![page_url(&q, "lora", "text-to-video"), page_url(&q, "lora", "image-to-video"), build_url(&q)] } else { vec![page_url(&q, "lora", ""), build_url(&q)] };
            let mut pages = futures_util::future::join_all(urls.iter().map(|u| hf_models_page(u, &token))).await.into_iter();
            let (mut all, next) = pages.next().unwrap_or_else(|| Ok((vec![], None)))?;
            all.extend(pages.flatten().flat_map(|p| p.0));
            let mut seen = std::collections::HashSet::new();
            all.retain(|m| seen.insert(m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string()));
            all.sort_by(|a, b| key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal));
            (all, next)
        }
        // "Only uncensored" with no search words: ask Hugging Face for each usual name and merge
        None if only_unc && q.is_empty() => {
            let urls: Vec<String> = UNCENSORED_SEARCH.iter().map(|t| build_url(t)).collect();
            let pages = futures_util::future::join_all(urls.iter().map(|u| hf_models_page(u, &token))).await;
            let mut seen = std::collections::HashSet::new();
            let mut all: Vec<Value> = Vec::new();
            let mut last_err = None;
            for p in pages {
                match p {
                    Ok((items, _)) => {
                        for m in items {
                            let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                            if seen.insert(id) {
                                all.push(m);
                            }
                        }
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            if all.is_empty() {
                if let Some(e) = last_err {
                    return Err(e);
                }
            }
            all.sort_by(|a, b| key(b).partial_cmp(&key(a)).unwrap_or(std::cmp::Ordering::Equal));
            (all, None)
        }
        None => hf_models_page(&build_url(&q), &token).await?,
    };
    let added: Vec<String> = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.repo.clone()).collect();
    let role_of = |m: &Value| -> (String, Vec<String>, &'static str) {
        let list = |k: &str| m.get(k).and_then(|t| t.as_array()).cloned().unwrap_or_default();
        let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let files: Vec<String> = list("siblings").iter().filter_map(|f| f.get("rfilename")?.as_str().map(String::from)).collect();
        let r = add_on(&id, &list("tags").iter().filter_map(|t| t.as_str()).collect::<Vec<_>>(), &files.iter().map(String::as_str).collect::<Vec<_>>());
        (id, files, r)
    };
    let roles: std::collections::HashMap<String, &'static str> = if !media { Default::default() } else {
        let t = token.as_str();
        futures_util::future::join_all(raw.iter().map(|m| { let (id, files, r) = role_of(m); async move { let r = if r == "maybe" { if is_big(&id, &files, t).await { "" } else { "lora" } } else { r }; (id, r) } })).await.into_iter().collect()
    };
    let role = |m: &Value| -> &'static str { m.get("id").and_then(|x| x.as_str()).and_then(|id| roles.get(id)).copied().unwrap_or("") };
    let before = raw.len();
    let raw: Vec<Value> = raw.into_iter().filter(|m| { let r = role(m); r == "both" || adds != r.is_empty() }).collect();
    let left_out = before - raw.len();
    let items: Vec<Value> = raw
        .into_iter()
        .filter(|m| {
            if media {
                return true;
            }
            // chat/text models only: no embeddings, rerankers, TTS, diffusion
            let tag = m.get("pipeline_tag").and_then(|t| t.as_str()).unwrap_or("text-generation");
            matches!(tag, "text-generation" | "image-text-to-text" | "any-to-any" | "text2text-generation" | "")
        })
        .map(|m| {
            let id = m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let params = m.pointer("/gguf/total").and_then(|t| t.as_f64()).unwrap_or(0.0);
            let is_llm = kind == "llm" || kind == "vision";
            let tags: Vec<&str> = m.get("tags").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
            let what = match role(&m) { "both" if adds => "lora", "both" => "", r => r };
            let (base, base_label) = if what == "lora" { lora_for(&id, &tags) } else { Default::default() };
            json!({
                "repo": id,
                "source": "hf",
                "addOn": what,
                "loraBase": base,
                "forModel": base_label,
                "name": display_name(&id),
                "author": id.split('/').next().unwrap_or(""),
                "downloads": m.get("downloads"),
                "likes": m.get("likes"),
                "updated": m.get("lastModified"),
                "vision": m.get("pipeline_tag").and_then(|t| t.as_str()) == Some("image-text-to-text"),
                "gated": m.get("gated").map(|g| g != &json!(false)).unwrap_or(false),
                "uncensored": is_uncensored(&id, &tags),
                "added": added.contains(&id),
                "kind": kind,
                "params": if params > 0.0 { json!(params) } else { Value::Null },
                "ctx": m.pointer("/gguf/context_length"),
                "fit": if is_llm && params > 1e6 {
                    json!(estimate_fit(params))
                } else if !is_llm && !adds {
                    json!(estimate_media_fit("", &id, &kind))
                } else {
                    Value::Null
                },
            })
        })
        .collect();
    Ok(json!({"items": items, "next": next, "leftOut": left_out}))
}

/// Usual names of models with the refusals removed ("Solo uncensored" filter).
const UNCENSORED_SEARCH: [&str; 4] = ["abliterated", "uncensored", "heretic", "dolphin"];
const UNCENSORED_MARKS: [&str; 9] = ["uncensor", "abliterat", "heretic", "dolphin", "unfilter", "unalign", "derestrict", "amoral", "nsfw"];

/// A model without refusals: recognised by its name or Hugging Face tags.
pub fn is_uncensored(id: &str, tags: &[&str]) -> bool {
    let id = id.to_ascii_lowercase();
    UNCENSORED_MARKS.iter().any(|w| id.contains(w))
        || tags.iter().any(|t| {
            let t = t.to_ascii_lowercase();
            UNCENSORED_MARKS.iter().any(|w| t.contains(w))
        })
}

/// One page of the Hugging Face model list, with the `Link: rel="next"` cursor.
async fn hf_models_page(url: &str, token: &str) -> Result<(Vec<Value>, Option<String>), String> {
    let mut req = http().get(url);
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let resp = req.send().await.map_err(|_| "Hugging Face non raggiungibile: controlla la connessione.".to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Errore di Hugging Face (HTTP {}).", resp.status().as_u16()));
    }
    let next = resp
        .headers()
        .get("link")
        .and_then(|l| l.to_str().ok())
        .and_then(|l| l.split(',').find(|p| p.contains("rel=\"next\"")))
        .and_then(|p| p.split('<').nth(1))
        .and_then(|p| p.split('>').next())
        .map(String::from);
    let v: Value = resp.json().await.map_err(|_| "Risposta di Hugging Face non leggibile.".to_string())?;
    Ok((v.as_array().cloned().unwrap_or_default(), next))
}

async fn civitai_get(url: &str, token: &str) -> Result<Value, String> {
    let mut req = http().get(url);
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let resp = req.send().await.map_err(|_| "CivitAI non raggiungibile: controlla la connessione.".to_string())?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Err("Modello non trovato su CivitAI.".into());
    }
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err("CivitAI richiede il tuo token API (impostalo dal pulsante CivitAI in alto).".into());
    }
    if !status.is_success() {
        return Err(format!("Errore CivitAI (HTTP {}).", status.as_u16()));
    }
    resp.json::<Value>().await.map_err(|_| "Risposta di CivitAI non leggibile.".into())
}

async fn civitai_search(
    query: &str,
    sort: &str,
    kind: &str,
    cursor: Option<String>,
    adds: bool,
    ctrl: &AppController,
) -> Result<Value, String> {
    let token = ctrl.auth.get_civitai_token().await;
    let q: String = query.trim().chars().take(80).collect();
    let civ_sort = match sort {
        "downloads" => "Most Downloaded",
        "likes" => "Highest Rated",
        "recent" => "Newest",
        _ => "Most Downloaded",
    };
    let url = match cursor.filter(|c| !c.is_empty()) {
        Some(c) if c.starts_with("https://civitai.com/api/v1/models") => c,
        _ => {
            let mut u = reqwest::Url::parse("https://civitai.com/api/v1/models").unwrap();
            {
                let mut qp = u.query_pairs_mut();
                for t in if adds { &["LORA", "LoCon", "DoRA"][..] } else { &["Checkpoint"][..] } { qp.append_pair("types", t); }
                qp.append_pair("limit", "30");
                qp.append_pair("sort", civ_sort);
                qp.append_pair("nsfw", "true");
                if !q.is_empty() {
                    qp.append_pair("query", &q);
                } else if kind == "video" {
                    qp.append_pair("query", "wan ltx video");
                }
            }
            u.to_string()
        }
    };
    let v = civitai_get(&url, &token).await?;
    let added: Vec<String> = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.repo.clone()).collect();
    let next = v.pointer("/metadata/nextPage").and_then(|x| x.as_str()).map(String::from);
    let items: Vec<Value> = v
        .get("items")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(|x| x.as_u64())?;
            let name = m.get("name").and_then(|x| x.as_str()).unwrap_or("Modello CivitAI").to_string();
            let base = m
                .pointer("/modelVersions/0/baseModel")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let (arch, det_kind) = media_meta::arch_from_civitai_base(&base, &name);
            if kind == "video" && det_kind != "video" && q.is_empty() {
                return None;
            }
            let repo_id = format!("civitai:{id}");
            let lora_base = if adds { media_meta::lora_base_from_text(&base) } else { "" };
            let dl = m.pointer("/stats/downloadCount").and_then(|x| x.as_u64()).unwrap_or(0);
            let likes = m
                .pointer("/stats/thumbsUpCount")
                .and_then(|x| x.as_u64())
                .or_else(|| m.pointer("/stats/favoriteCount").and_then(|x| x.as_u64()))
                .unwrap_or(0);
            let updated = m
                .pointer("/modelVersions/0/updatedAt")
                .or_else(|| m.pointer("/modelVersions/0/publishedAt"))
                .cloned()
                .unwrap_or(Value::Null);
            let author = m.pointer("/creator/username").and_then(|x| x.as_str()).unwrap_or("CivitAI").to_string();
            Some(json!({
                "repo": repo_id,
                "source": "civitai",
                "name": name,
                "author": author,
                "downloads": dl,
                "likes": likes,
                "updated": updated,
                "baseModel": base,
                "addOn": if adds { "lora" } else { "" },
                "loraBase": lora_base,
                "forModel": if !adds { String::new() } else if lora_base.is_empty() { base.clone() } else { media_meta::lora_base_label(lora_base).to_string() },
                "arch": arch,
                "archLabel": media_meta::arch_label(&arch),
                "added": added.contains(&repo_id),
                "kind": det_kind,
                "gated": false,
                "nsfw": m.get("nsfw").and_then(|x| x.as_bool()).unwrap_or(false),
                "uncensored": m.get("nsfw").and_then(|x| x.as_bool()).unwrap_or(false),
                "fit": if adds { Value::Null } else { json!(estimate_media_fit(&arch, &name, &det_kind)) },
            }))
        })
        .collect();
    Ok(json!({"items": items, "next": next}))
}

fn looks_like_vision_llm(info: &Value, repo: &str) -> bool {
    let pipe = info.get("pipeline_tag").and_then(|x| x.as_str()).unwrap_or("");
    if matches!(pipe, "image-text-to-text" | "any-to-any") {
        return true;
    }
    let tags = info
        .get("tags")
        .and_then(|t| t.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let base = info.pointer("/cardData/base_model").map(|b| b.to_string()).unwrap_or_default();
    let all = format!("{repo} {tags} {base}").to_ascii_lowercase();
    [
        "-vl-", "-vl_", "/vl-", "qwen2-vl", "qwen2.5-vl", "qwen3-vl", "qwen3.5", "qwen4",
        "pixtral", "internvl", "llava", "minicpm-v", "vision", "molmo", "qvq", "kimi-vl",
        "mistral-small-3.1", "mistral-small-3.2", "gemma-3-4b", "gemma-3-12b", "gemma-3-27b",
        "llama-3.2-11b", "llama-3.2-90b", "llama-4-",
    ]
    .iter()
    .any(|k| all.contains(k))
        || all.ends_with("-vl")
        || all.contains("-vl-gguf")
}

/// Finds GGUF repositories on Hugging Face matching a base non-GGUF LLM repo (e.g. `Qwen/Qwen3-8B` -> `unsloth/Qwen3-8B-GGUF`).
async fn find_gguf_equivalents(base_repo: &str, token: &str) -> Vec<String> {
    let base_name = base_repo
        .rsplit('/')
        .next()
        .unwrap_or(base_repo)
        .trim_end_matches("-GGUF")
        .trim_end_matches("-gguf");
    if base_name.len() < 2 {
        return vec![];
    }
    let orig_author = base_repo.split('/').next().unwrap_or("").to_ascii_lowercase();
    let mut url = reqwest::Url::parse("https://huggingface.co/api/models").unwrap();
    {
        let mut qp = url.query_pairs_mut();
        qp.append_pair("filter", "gguf");
        qp.append_pair("search", base_name);
        qp.append_pair("sort", "downloads");
        qp.append_pair("direction", "-1");
        qp.append_pair("limit", "15");
    }
    let Ok(v) = hf_get(url.as_str(), token).await else {
        return vec![];
    };
    let norm = |s: &str| -> String {
        s.to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect()
    };
    let want = norm(base_name);
    let mut scored: Vec<(i64, String)> = v
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|m| {
            let id = m.get("id").and_then(|x| x.as_str())?.to_string();
            if id.eq_ignore_ascii_case(base_repo) {
                return None;
            }
            let rname = id.rsplit('/').next().unwrap_or(&id);
            let rn = norm(rname.trim_end_matches("-GGUF").trim_end_matches("-gguf").trim_end_matches("_GGUF"));
            if !rn.contains(&want) && !want.contains(&rn) {
                return None;
            }
            let author = id.split('/').next().unwrap_or("").to_ascii_lowercase();
            let dl = m.get("downloads").and_then(|x| x.as_i64()).unwrap_or(0);
            let trust = match author.as_str() {
                "unsloth" => 500_000,
                "bartowski" => 450_000,
                "ggml-org" => 420_000,
                "lmstudio-community" => 350_000,
                "mradermacher" => 200_000,
                a if a == orig_author => 480_000,
                _ => 0,
            };
            let exact_bonus = if rn == want { 300_000 } else { 0 };
            Some((dl + trust + exact_bonus, id))
        })
        .collect();
    scored.sort_by_key(|x| std::cmp::Reverse(x.0));
    scored.into_iter().take(5).map(|(_, id)| id).collect()
}

/// Auto-pairs an external `mmproj-*.gguf` from a sibling GGUF repo when a Vision LLM repo omitted its projector.
async fn find_companion_mmproj(repo: &str, info: &Value, token: &str) -> Option<String> {
    let base_hint = info
        .pointer("/cardData/base_model")
        .and_then(|b| {
            b.as_str()
                .map(String::from)
                .or_else(|| b.as_array().and_then(|a| a.first()).and_then(|x| x.as_str()).map(String::from))
        })
        .unwrap_or_else(|| repo.to_string());
    let sibs = find_gguf_equivalents(&base_hint, token).await;
    for sib in sibs.into_iter().filter(|s| !s.eq_ignore_ascii_case(repo)).take(3) {
        if let Ok(tree) = hf_get(&format!("https://huggingface.co/api/models/{sib}/tree/main?recursive=true"), token).await {
            let (_, mm) = group_files(tree.as_array().map(|v| v.as_slice()).unwrap_or(&[]));
            if let Some(mm_file) = mm {
                return Some(format!("{sib}|{mm_file}"));
            }
        }
    }
    None
}

#[tauri::command]
pub async fn hub_inspect(repo: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let orig_repo = valid_repo(&repo)?;
    let token = ctrl.auth.get_hf_token().await;
    let (mut info, mut quants, mut mmproj) = inspect(&orig_repo, &token).await?;
    let mut active_repo = orig_repo.clone();
    let mut resolved_from: Option<String> = None;
    let mut gguf_alternatives: Vec<String> = Vec::new();

    if quants.is_empty() {
        let alts = find_gguf_equivalents(&orig_repo, &token).await;
        for cand in &alts {
            if let Ok((ci, cq, cm)) = inspect(cand, &token).await {
                if !cq.is_empty() {
                    info = ci;
                    quants = cq;
                    mmproj = cm;
                    active_repo = cand.clone();
                    resolved_from = Some(orig_repo.clone());
                    gguf_alternatives = alts;
                    break;
                }
            }
        }
        if quants.is_empty() {
            return Err("In questo repository non ci sono file GGUF e non è stata trovata una conversione GGUF automatica: cerca la versione \"GGUF\" del modello.".into());
        }
    }

    let mut auto_paired_mmproj = false;
    if mmproj.is_none() && looks_like_vision_llm(&info, &active_repo) {
        if let Some(ext_mm) = find_companion_mmproj(&active_repo, &info, &token).await {
            mmproj = Some(ext_mm);
            auto_paired_mmproj = true;
        }
    }

    let existing = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().find(|m| m.repo == active_repo).cloned();
    if let Some(ref ex) = existing {
        if ex.mmproj.is_some() {
            mmproj = ex.mmproj.clone();
        }
    }
    let card = info.get("cardData").cloned().unwrap_or(json!({}));
    let (blocked, warning) = match llm_file_check(&active_repo, &quants, &token).await {
        Ok(w) => (None, w),
        Err(e) => (Some(e), None),
    };
    Ok(json!({
        "blocked": blocked,
        "warning": warning,
        "repo": active_repo,
        "resolvedFrom": resolved_from,
        "ggufAlternatives": gguf_alternatives,
        "name": display_name(&active_repo),
        "quants": quants,
        "mmproj": mmproj,
        "autoPairedMmproj": auto_paired_mmproj,
        "visionHint": looks_like_vision_llm(&info, &active_repo),
        "perGpu": per_gpu(&quants),
        "gpuFit": gpu_fit(&quants),
        "uncensored": is_uncensored(
            &active_repo,
            &info.get("tags").and_then(|t| t.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>()).unwrap_or_default(),
        ),
        "downloads": info.get("downloads"),
        "likes": info.get("likes"),
        "updated": info.get("lastModified"),
        "gated": info.get("gated").map(|g| g != &json!(false)).unwrap_or(false),
        "license": card.get("license"),
        "baseModel": card.get("base_model"),
        "tags": info.get("tags"),
        "added": existing.is_some(),
    }))
}

// ---------------------------------------------------------------------------------------------------------
// Image models: single-file checkpoints (SD 1.5 / SDXL / Illustrious / Pony ...)
// ---------------------------------------------------------------------------------------------------------

/// Root-level `.safetensors` files that look like a complete checkpoint (1-15 GiB), as (path, size).
pub fn image_candidates(tree: &[Value]) -> Vec<(String, u64)> {
    let skip_dirs = ["unet", "vae", "text_encoder", "text_encoder_2", "tokenizer", "tokenizer_2", "scheduler", "safety_checker",
                     "feature_extractor", "transformer", "controlnet", "lora", "loras", "embeddings", "image_encoder"];
    let skip_words = ["vae", "lora", "embedding", "controlnet", "refiner", "inpaint", "ip-adapter", "t5xxl", "clip_l", "clip_g"];
    let gib = 1024u64.pow(3);
    let mut v: Vec<(String, u64)> = tree
        .iter()
        .filter(|f| f.get("type").and_then(|t| t.as_str()) == Some("file"))
        .filter_map(|f| {
            let path = f.get("path").and_then(|p| p.as_str())?;
            let size = f.pointer("/lfs/size").and_then(|s| s.as_u64()).or_else(|| f.get("size").and_then(|s| s.as_u64())).unwrap_or(0);
            let lower = path.to_ascii_lowercase();
            if !lower.ends_with(".safetensors") {
                return None;
            }
            let parts: Vec<&str> = path.split('/').collect();
            if parts.len() > 2 || (parts.len() == 2 && skip_dirs.contains(&parts[0].to_ascii_lowercase().as_str())) {
                return None;
            }
            let name = parts.last().copied().unwrap_or("").to_ascii_lowercase();
            if name == "model.safetensors" || name.starts_with("diffusion_pytorch_model") || skip_words.iter().any(|w| name.contains(w)) {
                return None;
            }
            (size >= gib && size <= 15 * gib).then(|| (path.to_string(), size))
        })
        .collect();
    v.sort_by_key(|(_, s)| *s);
    v
}

/// ("sd15" | "sdxl", None) for a supported repo, (_, Some(reason)) when it is another family (Flux, SD3, ...).
pub fn image_arch(info: &Value, file: &str, size: u64) -> (&'static str, Option<String>) {
    let tags: Vec<String> = info
        .get("tags")
        .and_then(|t| t.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).map(|x| x.to_ascii_lowercase()).collect())
        .unwrap_or_default();
    let base = info.pointer("/cardData/base_model").map(|b| b.to_string().to_ascii_lowercase()).unwrap_or_default();
    let repo = info.get("id").and_then(|i| i.as_str()).unwrap_or("").to_ascii_lowercase();
    let fname = file.to_ascii_lowercase();
    let all = format!("{} {} {} {}", tags.join(" "), base, repo, fname);
    for (key, fam) in [("flux", "Flux"), ("sd3", "Stable Diffusion 3"), ("stable-diffusion-3", "Stable Diffusion 3"), ("pixart", "PixArt"),
                       ("kolors", "Kolors"), ("hunyuan", "HunyuanDiT"), ("lumina", "Lumina"), ("auraflow", "AuraFlow"), ("chroma", "Chroma"),
                       ("qwen-image", "Qwen-Image"), ("wan2", "Wan")] {
        if all.contains(key) {
            return ("sdxl", Some(format!("{fam} usa file separati (encoder e VAE): per ora si aggiungono solo checkpoint singoli Stable Diffusion 1.5 / SDXL (anche Illustrious, Pony)")));
        }
    }
    let sdxl_tag = tags.iter().any(|t| t.contains("stable-diffusion-xl") || t == "sdxl" || t.contains("stablediffusionxl"))
        || base.contains("xl")
        || fname.contains("xl")
        || fname.contains("illustrious")
        || fname.contains("pony");
    let sd15_tag = tags.iter().any(|t| t == "stable-diffusion" || t.contains("stablediffusionpipeline")) || base.contains("1.5") || base.contains("v1-5");
    if sdxl_tag {
        ("sdxl", None)
    } else if sd15_tag {
        ("sd15", None)
    } else if size > 5 * 1024u64.pow(3) {
        ("sdxl", None)
    } else {
        ("sd15", None)
    }
}

fn slug_image(repo: &str) -> String {
    format!("{IMAGE_ID_PREFIX}{}", slug(repo).trim_start_matches("custom_"))
}

fn slug_video(repo: &str) -> String {
    format!("{VIDEO_ID_PREFIX}{}", slug(repo).trim_start_matches("custom_"))
}

fn supported_archs_json() -> Value {
    const ARCHS: &[&str] = &[
        "sd15", "sd20", "sdxl", "sdxl_vpred", "flux_dev", "flux_schnell", "flux2_klein4b", "flux2_klein9b", "flux2_dev", "flux3", "chroma", "chroma_radiance",
        "sd3", "qwen_image", "qwen_image21", "z_image", "lumina2", "krea2", "anima", "moss_image", "ideogram46", "ernie_image", "longcat_image",
        "minimax_h3_image", "diffusers_image", "wan_t2v", "wan_i2v", "wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15", "diffusers_video",
    ];
    json!(ARCHS
        .iter()
        .map(|a| json!({"id": a, "label": media_meta::arch_label(a), "kind": if media_meta::is_video_arch(a) { "video" } else { "image" }}))
        .collect::<Vec<_>>())
}

/// Architectures that start with the llama.cpp of their authors (same list as ARCH_BUILDS in remote_start.py).
const AUTHOR_ARCHS: &[&str] = &["dory2"];

/// Architectures of llama.cpp (December 2026). One that is not here may still start: the GPU falls back to the
/// newest llama.cpp, so it is only a warning.
const LLAMA_ARCHS: &[&str] = &[
    "afmoe", "aion", "apertus", "arcee", "arctic", "arwkv7", "baichuan", "bailingmoe", "bailingmoe2", "bailingmoe3", "beam", "bert", "bienenelfe1",
    "bitnet", "bloom", "chameleon", "chatglm", "clef", "clef-omni", "clef2", "clover_moe", "codeshell", "cogvlm", "cohere2", "cohere2moe",
    "cohere_asr_v2", "command-r", "dbrx", "deci", "deepseek", "deepseek2", "deepseek2-ocr", "deepseek32", "deepseek4", "deepseek41", "dflash",
    "domynedge", "dots1", "dots3note", "dream", "eagle3", "ergo", "ernie4_5", "ernie4_5-moe", "eurobert", "exaone", "exaone-moe", "exaone4", "falcon",
    "falcon-h1", "flint", "gemma", "gemma-embedding", "gemma-embedding2", "gemma2", "gemma3", "gemma3n", "gemma4", "gemma4-assistant", "glm-dsa",
    "glm4", "glm4moe", "glm5-next", "gpt-oss", "gpt2", "gptj", "gptneox", "granite", "granite_swa", "granitehybrid", "granitemoe", "graniteswitch",
    "grok", "grovemoe", "hrm_text", "hunyuan-dense", "hunyuan-moe", "hunyuan_vl", "hy_v3", "hy_v4", "hy_v4_flash", "inkling2", "inkling2_loop",
    "internlm2", "jais", "jais2", "jamba", "jina-bert-v2", "jina-bert-v3", "k2-horizon", "kimi-k3", "kimi-k31", "kimi-linear", "kokoro", "kolibri1",
    "laguna", "lfm2", "lfm2moe", "lfm3", "limite", "llada", "llada-moe", "llama", "llama-embed", "llama4", "maincoder", "maion-coder", "mamba",
    "mamba2", "maple", "mellum", "metis16", "mimo2", "minicpm", "minicpm3", "minicpm5_moe", "minimax-01", "minimax-m2", "minimax-m3",
    "mistral-large4", "mistral3", "mistral4", "modern-bert", "moshi", "mpt", "muse-glimmer", "muse-spark", "nanbeige", "nemochonk", "nemotron",
    "nemotron_h", "nemotron_h_moe", "neo-bert", "nomic-bert", "nomic-bert-moe", "olmo", "olmo2", "olmoe", "openelm", "orion", "paddleocr",
    "pangu-embedded", "phi2", "phi3", "phimoe", "plamo", "plamo2", "plamo3", "plm", "pockettts", "quark", "qwen", "qwen2", "qwen2moe", "qwen2vl",
    "qwen3", "qwen35", "qwen35moe", "qwen3moe", "qwen3next", "qwen3tts", "qwen3vl", "qwen3vlmoe", "qwen4exp", "raon1", "refact", "ricursive", "rnd1",
    "rwkv6", "rwkv6qwen2", "rwkv7", "seed_oss", "sensenova_u1", "smallthinker", "smollm3", "spark2_5", "stablelm", "starcoder", "starcoder2",
    "step35", "t5", "t5encoder", "talkie", "tiny-voca", "vllm-decision2", "wavtokenizer-dec", "xing4_0", "xverse", "zaya1", "zonos3",
];

/// Reads the first bytes of an LLM file. Err = it can't be started (license not accepted, not a model);
/// Ok(Some) = a warning to show; Ok(None) = fine, or not checkable right now.
pub async fn llm_file_check(repo: &str, quants: &[Quant], token: &str) -> Result<Option<String>, String> {
    let Some(q) = quants.first() else { return Ok(None) };
    let mut req = http().get(format!("https://huggingface.co/{repo}/resolve/main/{}", q.files[0])).header("Range", "bytes=0-65535");
    if !token.is_empty() {
        req = req.bearer_auth(token);
    }
    let Ok(resp) = req.send().await else { return Ok(None) };
    match resp.status().as_u16() {
        401 | 403 => return Err(license_message(repo)),
        s if s >= 400 => return Ok(None),
        _ => {}
    }
    use futures_util::StreamExt;
    let mut b = Vec::with_capacity(65_536);
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else { return Ok(None) };
        let need = 65_536usize.saturating_sub(b.len());
        if need == 0 {
            break;
        }
        b.extend_from_slice(&chunk[..chunk.len().min(need)]);
        if b.len() >= 65_536 {
            break;
        }
    }
    if !b.starts_with(b"GGUF") {
        return Err("Il file di questo repository non è un vero GGUF: non si può avviare.".into());
    }
    Ok(match media_meta::parse_gguf_arch_bytes(&b).as_deref() {
        Some("controlvector" | "clip" | "imatrix" | "adapter") => return Err("Questo repository contiene solo un componente (non un modello con cui chattare).".into()),
        Some(a) => match not_a_chat_model(a) {
            Some(what) => return Err(format!("Questo è {what}: non può chattare.")),
            None if AUTHOR_ARCHS.contains(&a) => Some("Modello appena uscito: usa la llama.cpp dei suoi autori. Il primo avvio su ogni GPU nuova può richiedere parecchi minuti in più.".into()),
            None if !LLAMA_ARCHS.contains(&a) => Some(format!("Il tipo di modello «{a}» non è ancora in llama.cpp: potrebbe non partire.")),
            None => None,
        },
        None => None,
    })
}

/// Files that llama.cpp or other programs read, but that never write an answer in a chat.
fn not_a_chat_model(arch: &str) -> Option<&'static str> {
    let a = arch.to_ascii_lowercase().replace('_', "-");
    let any = |l: &[&str]| l.iter().any(|x| a == *x || a.starts_with(&format!("{x}-")));
    if a.contains("bert") || a.contains("embed") || a == "gemma-embedding2" || any(&["clef", "clef2"]) {
        return Some("un modello per cercare nei testi (embedding)");
    }
    if a.contains("tts") || a.contains("asr") || a.contains("voxtral") || a.contains("speech") || a.contains("transcribe")
        || any(&["whisper", "parakeet", "canary", "silero", "sortformer", "gigaam", "ecapa", "kokoro", "wavtokenizer", "omnivoice", "audiocpp", "moshi",
                 "tiny-voca", "zonos2", "zonos3", "mert2", "acestep", "yue2", "mm3", "funasr", "cohere-v2", "higgs", "drama3"])
    {
        return Some("un modello per la voce o l'audio");
    }
    if any(&["flux", "wan", "sdxl", "sd1", "sd3", "lumina2", "ltxv", "hyvid", "krea2", "ideogram", "cosmos", "seedvr", "pig", "qwen-image", "qwen-image21", "moss-image",
             "minimax-h3", "dinov3", "trellis2"]) {
        return Some("un modello per immagini o video (si aggiunge dalla sezione Immagini e video)");
    }
    if any(&["t5encoder", "umt5", "dflash", "gemma4-assistant"]) {
        return Some("solo una parte di un altro modello");
    }
    None
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("hub::names", |s| { is_unquantized(s); slug(s); display_name(s); split_suffix(s); quant_label(s); split_total(s); let _ = valid_repo(s); slug_image(s); slug_video(s); estimate_media_fit(s, s, "image"); }),
    ]
}

#[cfg(test)]
mod chat_model_tests {
    use super::*;

    #[test]
    fn only_chat_models_are_accepted() {
        for a in ["nomic-bert", "gemma-embedding", "qwen3tts", "qwen3_asr", "voxtral_realtime", "whisper", "wan", "qwen_image", "minimax_h3", "dinov3-vitl16", "t5encoder", "cohere_asr_v2"] {
            assert!(not_a_chat_model(a).is_some(), "{a}");
        }
        for a in ["llama", "qwen35moe", "gemma4", "t5", "minimax-m3", "cohere2", "flint", "raon1", "hunyuan_vl", "command-r", "sensenova_u1", "glm5-next"] {
            assert!(not_a_chat_model(a).is_none(), "{a}");
        }
    }
}

/// JSON returned by the inspection when the file is a LoRA / MLX file instead of a full model.
#[allow(clippy::too_many_arguments)]
fn problem_json(repo: &str, source: &str, external_url: &str, name: &str, kind: &str, p: &media_meta::WeightProblem, file: &str, lora_url: &str, added: bool) -> Value {
    let (msg, fam, label) = media_meta::problem_message(p, &format!("{repo} {name} {file}"));
    json!({
        "repo": repo,
        "source": source,
        "externalUrl": external_url,
        "name": name,
        "kind": kind,
        "arch": "",
        "archLabel": if matches!(p, media_meta::WeightProblem::Lora { .. }) { "LoRA" } else { "MLX (Mac)" },
        "backend": "comfyui",
        "packaging": "",
        "confidence": "high",
        "headerInspected": true,
        "supported": false,
        "reason": msg,
        "isLora": matches!(p, media_meta::WeightProblem::Lora { .. }),
        "loraFamily": fam,
        "loraLabel": label,
        "loraUrl": lora_url,
        "loraFile": file.rsplit('/').next().unwrap_or(file),
        "loraBase": match p {
            media_meta::WeightProblem::Lora { base } => {
                let b = media_meta::lora_base_from_text(base);
                if b.is_empty() { media_meta::lora_base_from_text(&format!("{repo} {name} {file}")) } else { b }
            }
            _ => "",
        },
        "added": added,
        "variants": [],
        "companions": [],
        "perGpu": [],
        "supportedArchs": supported_archs_json(),
    })
}

async fn inspect_civitai_media(model_id: u64, ver_hint: Option<u64>, ctrl: &AppController) -> Result<Value, String> {
    let token = ctrl.auth.get_civitai_token().await;
    let info = civitai_get(&format!("https://civitai.com/api/v1/models/{model_id}"), &token).await?;
    let name = info.get("name").and_then(|x| x.as_str()).unwrap_or("Modello CivitAI").to_string();
    let repo_id = format!("civitai:{model_id}");
    let versions = info.get("modelVersions").and_then(|x| x.as_array()).cloned().unwrap_or_default();
    if versions.is_empty() {
        return Err("Nessuna versione scaricabile trovata su CivitAI.".into());
    }
    let chosen_ver = ver_hint
        .and_then(|vid| versions.iter().find(|v| v.get("id").and_then(|x| x.as_u64()) == Some(vid)))
        .or_else(|| versions.first())
        .unwrap();
    let base_model = chosen_ver.get("baseModel").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let added_any = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m.repo == repo_id);
    // CivitAI says what the file is: adapters (LoRA, LyCORIS, DoRA...) are not full models
    let mtype = info.get("type").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
    if ["lora", "locon", "lycoris", "dora", "textualinversion", "hypernetwork", "controlnet", "vae", "upscaler", "motionmodule"].contains(&mtype.as_str()) {
        let vid = chosen_ver.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let file = chosen_ver.pointer("/files/0/name").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let p = media_meta::WeightProblem::Lora { base: base_model.clone() };
        let mut j = problem_json(&repo_id, "civitai", &format!("https://civitai.com/models/{model_id}"), &name, "image", &p, &file, &format!("https://civitai.com/api/download/models/{vid}"), added_any);
        if !mtype.contains("lo") && mtype != "dora" {
            j["reason"] = json!(format!("Su CivitAI questo file è di tipo \"{}\", non un modello completo: non si può avviare da solo.", info.get("type").and_then(|x| x.as_str()).unwrap_or("")));
            j["loraFamily"] = Value::Null;
            j["isLora"] = json!(false);
        }
        return Ok(j);
    }
    let trigger_words: Vec<String> = chosen_ver
        .get("trainedWords")
        .and_then(|x| x.as_array())
        .map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).filter(|s| !s.trim().is_empty()).collect())
        .unwrap_or_default();

    let mut variants: Vec<MediaVariant> = Vec::new();
    for ver in versions.iter().take(14) {
        let vid = ver.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let vname = ver.get("name").and_then(|x| x.as_str()).unwrap_or("v1");
        let files = ver.get("files").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        for f in files {
            let fname = f.get("name").and_then(|x| x.as_str()).unwrap_or("");
            let lower = fname.to_ascii_lowercase();
            if !lower.ends_with(".safetensors") && !lower.ends_with(".gguf") {
                continue;
            }
            let size = (f.get("sizeKB").and_then(|x| x.as_f64()).unwrap_or(0.0) * 1024.0) as u64;
            if size < 400 * 1024 * 1024 {
                continue;
            }
            let is_gguf = lower.ends_with(".gguf");
            let fp_meta = f.pointer("/metadata/fp").and_then(|x| x.as_str()).unwrap_or("").to_ascii_lowercase();
            let dtype = if is_gguf {
                "gguf".into()
            } else if fp_meta.contains("fp8") || lower.contains("fp8") {
                "fp8".into()
            } else if fp_meta.contains("bf16") || lower.contains("bf16") {
                "bf16".into()
            } else if fp_meta.contains("fp16") || lower.contains("fp16") {
                "fp16".into()
            } else if lower.contains("int8") {
                "int8".into()
            } else {
                "fp16".into()
            };
            let dl_url = f
                .get("downloadUrl")
                .and_then(|x| x.as_str())
                .map(String::from)
                .unwrap_or_else(|| format!("https://civitai.com/api/download/models/{vid}"));
            let label = if versions.len() > 1 {
                format!("{vname} · {}", fname.trim_end_matches(".safetensors").trim_end_matches(".gguf"))
            } else {
                fname.trim_end_matches(".safetensors").trim_end_matches(".gguf").to_string()
            };
            variants.push(MediaVariant {
                name: label,
                file: fname.to_string(),
                size,
                packaging: if is_gguf { "gguf".into() } else { "checkpoint".into() },
                dtype,
                low_noise_file: None,
                civitai_url: Some(dl_url),
                warning: None,
                incompatible_quant: false,
                low_noise_civitai_url: None,
            });
        }
    }

    let (mut arch, mut kind) = media_meta::arch_from_civitai_base(&base_model, &name);
    // Wan 2.2 A14B: HIGH and LOW are separate CivitAI versions, the generator needs both
    if arch.starts_with("wan") || variants.iter().any(|v| media_meta::wan_expert(&v.file).is_some()) {
        let mut low_urls = BTreeMap::new();
        variants = media_meta::pair_wan_variants(variants, &mut low_urls);
    }
    if variants.len() > 6 {
        variants.truncate(6);
    }
    let mut packaging = variants.first().map(|v| v.packaging.clone()).unwrap_or_else(|| "checkpoint".into());
    let mut confidence = "medium".to_string();
    let mut header_inspected = false;

    // Best-effort Range header peek on the primary CivitAI file (if token present or public download)
    if let Some(first) = variants.first_mut() {
        if let Some(url) = first.civitai_url.clone() {
            {
                let probe_url = if !token.is_empty() && !url.contains("token=") {
                    format!("{url}{}token={token}", if url.contains('?') { "&" } else { "?" })
                } else {
                    url
                };
                if let Ok(hdr) = media_meta::fetch_model_header(http(), &probe_url, "").await {
                    if let Some(p) = media_meta::weight_problem(&hdr) {
                        let lora_url = first.civitai_url.clone().unwrap_or_default();
                        return Ok(problem_json(&repo_id, "civitai", &format!("https://civitai.com/models/{model_id}"), &name, &kind, &p, &first.file, &lora_url, added_any));
                    }
                    let fp = media_meta::fingerprint_safetensors(&hdr, &format!("{name} {} {base_model}", first.file));
                    if let Some(why) = fp.problem {
                        let p = media_meta::WeightProblem::Lora { base: String::new() };
                        let mut j = problem_json(&repo_id, "civitai", &format!("https://civitai.com/models/{model_id}"), &name, &kind, &p, &first.file, "", added_any);
                        j["reason"] = json!(why);
                        j["archLabel"] = json!("");
                        for k in ["loraFamily", "loraLabel", "loraUrl", "loraFile", "loraBase"] {
                            j[k] = Value::Null;
                        }
                        j["isLora"] = json!(false);
                        return Ok(j);
                    }
                    if !media_family::same_group(&arch, &fp.arch) || fp.arch == "sdxl_vpred" {
                        arch = fp.arch;
                    }
                    kind = fp.kind;
                    if first.packaging != "gguf" {
                        first.packaging = fp.packaging;
                    }
                    packaging = first.packaging.clone();
                    if fp.dtype != "unknown" {
                        first.dtype = fp.dtype;
                    }
                    if let Some(w) = fp.incompatible_quant {
                        first.warning = Some(w);
                        first.incompatible_quant = true;
                    }
                    confidence = fp.confidence;
                    header_inspected = true;
                }
            }
        }
    }
    // header not readable (no CivitAI key): only Stable Diffusion files are full checkpoints by habit
    if !header_inspected && packaging == "checkpoint" && !["sd15", "sd20", "sdxl", "sdxl_vpred"].contains(&arch.as_str()) {
        packaging = "unet".into();
    }
    // Synchronize detected packaging across non-gguf variants
    for v in variants.iter_mut() {
        if v.packaging != "gguf" && packaging != "gguf" {
            v.packaging = packaging.clone();
        }
    }

    let companions_l4 = media_meta::companions_for(&arch, &packaging, 22.5, &repo_id, &[]);
    let companions_t4 = media_meta::companions_for(&arch, &packaging, 15.0, &repo_id, &[]);
    let defaults = media_meta::default_params_for(&arch, &name, trigger_words);
    let per_gpu = media_meta::media_per_gpu(&variants, &arch);
    let added = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m.repo == repo_id);
    let default_file = media_meta::pick_media_variant(&variants, &arch, 22.5)
        .or_else(|| media_meta::pick_media_variant(&variants, &arch, 40.0))
        .map(|(v, _)| v.file.clone())
        .or_else(|| variants.first().map(|v| v.file.clone()))
        .unwrap_or_default();

    Ok(json!({
        "repo": repo_id,
        "source": "civitai",
        "externalUrl": format!("https://civitai.com/models/{model_id}"),
        "name": name,
        "kind": kind,
        "arch": arch,
        "archLabel": media_meta::arch_label(&arch),
        "backend": "comfyui",
        "packaging": packaging,
        "confidence": confidence,
        "headerInspected": header_inspected,
        "supported": !variants.is_empty(),
        "requiresCivitai": true,
        "hasCivitaiToken": !token.is_empty(),
        "added": added,
        "gated": false,
        "baseModel": base_model,
        "downloads": info.pointer("/stats/downloadCount"),
        "likes": info.pointer("/stats/thumbsUpCount"),
        "updated": chosen_ver.get("updatedAt"),
        "defaultFile": default_file,
        "variants": variants,
        "companions": companions_l4,
        "companionsT4": companions_t4,
        "defaults": defaults,
        "perGpu": per_gpu,
        "supportedArchs": supported_archs_json(),
    }))
}

/// Universal zero-download inspection for any Image or Video model on Hugging Face or CivitAI.
/// Never dead-ends: if a repo is ambiguous, returns `confidence: "manual"` with all candidate files
/// so the user can select file + architecture in the assisted setup UI.
#[tauri::command]
pub async fn hub_inspect_media(
    repo: String,
    kind_hint: Option<String>,
    source: Option<String>,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    if source.as_deref() == Some("civitai") || media_meta::parse_civitai_ref(&repo).is_some() {
        let (mid, vid) = media_meta::parse_civitai_ref(&repo)
            .ok_or_else(|| "Link o ID CivitAI non valido (es. https://civitai.com/models/133005).".to_string())?;
        return inspect_civitai_media(mid, vid, &ctrl).await;
    }

    let token = ctrl.auth.get_hf_token().await;
    inspect_hf_media(&repo, kind_hint, &token).await
}

/// Hugging Face part of the media inspection (also used to re-check models added with older versions).
pub async fn inspect_hf_media(repo: &str, kind_hint: Option<String>, token: &str) -> Result<Value, String> {
    let repo = valid_repo(repo)?;
    let token = token.to_string();
    let info = hf_get(&format!("https://huggingface.co/api/models/{repo}"), &token).await?;
    let gated = info.get("gated").map(|g| g != &json!(false)).unwrap_or(false);
    let tree_of = |r: String| {
        let token = token.clone();
        async move { hf_get(&format!("https://huggingface.co/api/models/{r}/tree/main?recursive=true"), &token).await }
    };
    // Official repos keep the weights split in many files, which ComfyUI can't load: take the same weights
    // from the copy prepared for ComfyUI. (Never for a model behind a license page.)
    let mut src = repo.clone();
    let mut tree_val = Value::Null;
    let mut variants: Vec<MediaVariant> = vec![];
    if let Some((copy, family)) = media_family::comfy_copy(&repo).filter(|_| !gated) {
        if let Ok(t) = tree_of(copy.to_string()).await {
            variants = media_meta::collect_media_variants(t.as_array().map(|v| v.as_slice()).unwrap_or(&[]), false, copy);
            variants.retain(|v| media_meta::family_key(&v.file) == family);
            if !variants.is_empty() {
                src = copy.to_string();
                tree_val = t;
            }
        }
    }
    if variants.is_empty() {
        tree_val = tree_of(repo.clone()).await?;
    }
    let tree = tree_val.as_array().map(|v| v.as_slice()).unwrap_or(&[]);
    let has_model_index = src == repo && tree.iter().any(|f| f.get("path").and_then(|p| p.as_str()) == Some("model_index.json"));
    if variants.is_empty() {
        variants = media_meta::collect_media_variants(tree, has_model_index, &repo);
    }

    let card = info.get("cardData").cloned().unwrap_or(json!({}));
    let tags_str = info
        .get("tags")
        .and_then(|t| t.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let pipe_tag = info.get("pipeline_tag").and_then(|x| x.as_str()).unwrap_or("");
    let hint_text = format!("{} {} {} {}", repo, tags_str, pipe_tag, card.get("base_model").unwrap_or(&Value::Null));

    // Extract trigger words / instance prompt if present in model card
    let mut trigger_words: Vec<String> = Vec::new();
    if let Some(ip) = card.get("instance_prompt").and_then(|x| x.as_str()) {
        if !ip.trim().is_empty() {
            trigger_words.push(ip.trim().to_string());
        }
    }

    let mut arch = String::new();
    let mut kind = kind_hint.unwrap_or_else(|| {
        if pipe_tag.contains("video") { "video".into() } else { "image".into() }
    });
    let mut packaging = String::new();
    let mut backend = "comfyui".to_string();
    let mut confidence = "manual".to_string();
    let mut header_inspected = false;
    let mut diffusers_class = String::new();
    let mut access_denied = false;
    let mut reason: Option<String> = None;
    let mut default_file = String::new();

    if variants.first().map(|v| v.packaging == "diffusers").unwrap_or(false) {
        let mi = hf_get(&format!("https://huggingface.co/{repo}/raw/main/model_index.json"), &token).await.ok();
        let sc = hf_get(&format!("https://huggingface.co/{repo}/raw/main/scheduler/scheduler_config.json"), &token).await.ok();
        if let Some(ref miv) = mi {
            diffusers_class = miv.get("_class_name").and_then(|x| x.as_str()).unwrap_or("").to_string();
            let (a, k, p, _vp) = media_meta::fingerprint_diffusers(miv, sc.as_ref(), &hint_text);
            arch = a;
            kind = k;
            packaging = p;
            backend = "diffusers".into();
            confidence = "high".into();
            header_inspected = true;
        }
        // the license may cover the weights only: ask for the first bytes of the biggest file, as the GPU will do
        let biggest = tree
            .iter()
            .filter_map(|f| Some((f.pointer("/lfs/size").or_else(|| f.get("size"))?.as_u64()?, f.get("path")?.as_str()?)))
            .filter(|(_, p)| p.ends_with(".safetensors"))
            .max();
        if let Some((_, f)) = biggest.filter(|_| gated) {
            let r = media_meta::fetch_model_header(http(), &format!("https://huggingface.co/{repo}/resolve/main/{f}"), &token).await;
            access_denied = matches!(&r, Err(e) if e.contains("401") || e.contains("403"));
        }
        default_file = "model_index.json".into();
    } else if !variants.is_empty() {
        // What each model in the repo really is, from the header of one of its files (a repo can hold several
        // models, and components that look like models: encoders, VAE, ControlNet…).
        let guess = media_meta::guess_arch_from_text(&hint_text, "").0;
        let first = media_meta::default_media_file(&variants, guess, &repo).unwrap_or_default();
        let mut fams: Vec<String> = vec![media_meta::family_key(&first)];
        for v in &variants {
            let k = media_meta::family_key(&v.file);
            if !fams.contains(&k) {
                fams.push(k);
            }
        }
        fams.truncate(12);
        let probes = fams.iter().filter_map(|fam| {
            let files: Vec<&MediaVariant> = variants.iter().filter(|v| media_meta::family_key(&v.file) == *fam && !v.incompatible_quant).collect();
            let v = files.iter().find(|v| v.packaging != "gguf").or_else(|| files.first())?;
            let (fam, file, token, src) = (fam.clone(), v.file.clone(), token.clone(), src.clone());
            Some(async move {
                let h = media_meta::fetch_model_header(http(), &format!("https://huggingface.co/{src}/resolve/main/{file}"), &token).await;
                (fam, file, h)
            })
        });
        let read: Vec<(String, String, Result<Value, String>)> = {
            use futures_util::StreamExt;
            futures_util::stream::iter(probes.collect::<Vec<_>>()).buffered(3).collect().await
        };
        let mut loras: Vec<(String, media_meta::WeightProblem)> = vec![];
        let mut found: BTreeMap<String, media_meta::SafetensorsFingerprint> = BTreeMap::new();
        let mut why_not: Option<String> = None;
        for (fam, file, res) in read {
            let of_fam = |v: &MediaVariant| media_meta::family_key(&v.file) == fam;
            match res {
                Ok(h) => {
                    header_inspected = true;
                    if let Some(p) = media_meta::weight_problem(&h) {
                        variants.retain(|v| !of_fam(v));
                        loras.push((file, p));
                        continue;
                    }
                    let mut fp = media_meta::fingerprint_safetensors(&h, &format!("{hint_text} {file}"));
                    if let Some(why) = fp.problem.take() {
                        // a component is dropped; a real model the app can't run stays visible, with the reason
                        if matches!(media_family::detect(&h, ""), media_family::Found::NotModel(_)) {
                            variants.retain(|v| !of_fam(v));
                        } else {
                            for v in variants.iter_mut().filter(|v| of_fam(v)) {
                                v.incompatible_quant = true;
                                v.warning = Some(media_meta::header_unloadable(&h).map(String::from).unwrap_or_else(|| why.clone()));
                            }
                        }
                        why_not.get_or_insert(why);
                        continue;
                    }
                    for v in variants.iter_mut().filter(|v| of_fam(v)) {
                        if v.packaging != "gguf" {
                            v.packaging = fp.packaging.clone();
                        }
                        if v.file == file && v.packaging != "gguf" {
                            if fp.dtype != "unknown" {
                                v.dtype = fp.dtype.clone();
                            }
                            if let Some(w) = fp.incompatible_quant.take() {
                                v.warning = Some(w);
                                v.incompatible_quant = true;
                            }
                        }
                    }
                    found.insert(fam, fp);
                }
                Err(e) if e.contains("401") || e.contains("403") => access_denied = true,
                Err(_) => {}
            }
        }
        if found.is_empty() && !loras.is_empty() && why_not.is_none() {
            let (file, p) = loras.remove(0);
            let added = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m.repo == repo);
            return Ok(problem_json(&repo, "hf", &format!("https://huggingface.co/{repo}"), &display_name(&repo), &kind, &p, &file, &format!("{repo}::{file}"), added));
        }
        media_meta::sanitize_variants(&mut variants, "unet");
        if variants.iter().any(|v| media_meta::wan_expert(&v.file) == Some(true) && v.low_noise_file.is_none()) && found.values().any(|f| f.arch.starts_with("wan")) {
            // HIGH/LOW files in different folders (the tree grouping only matches same-stem pairs)
            variants = media_meta::pair_wan_variants(variants, &mut BTreeMap::new());
        }
        // propose the model the repo is about, among those that were recognised
        let known: Vec<MediaVariant> = variants.iter().filter(|v| !v.incompatible_quant && found.contains_key(&media_meta::family_key(&v.file))).cloned().collect();
        let pool = if known.is_empty() { &variants } else { &known };
        let anchor = media_meta::default_media_file(pool, guess, &repo).or_else(|| pool.first().map(|v| v.file.clone())).unwrap_or_default();
        if let Some(fp) = found.get(&media_meta::family_key(&anchor)) {
            arch = fp.arch.clone();
            kind = fp.kind.clone();
            packaging = variants.iter().find(|v| v.file == anchor).map(|v| v.packaging.clone()).unwrap_or_else(|| fp.packaging.clone());
            confidence = "high".into();
        } else if !header_inspected && !access_denied {
            // headers not readable now: the name is all there is, the user confirms by hand
            arch = if guess.starts_with("diffusers_") { String::new() } else { guess.to_string() };
            packaging = variants.first().map(|v| v.packaging.clone()).unwrap_or_default();
        }
        if !arch.is_empty() {
            verify_media_picks(&src, &token, &arch, &mut variants, &anchor).await;
        }
        default_file = media_meta::default_media_file(&variants.iter().filter(|v| media_meta::family_key(&v.file) == media_meta::family_key(&anchor)).cloned().collect::<Vec<_>>(), &arch, &repo).unwrap_or(anchor);
        if !variants.iter().any(|v| !v.incompatible_quant) {
            let split = variants.iter().filter_map(|v| v.warning.clone()).find(|w| w.contains("diviso in più file"));
            reason = Some(match split {
                Some(_) => "I pesi di questo modello sono divisi in più file (formato originale), che ComfyUI non carica: cerca lo stesso modello in versione ComfyUI o GGUF.".into(),
                None => why_not
                    .or_else(|| variants.iter().find_map(|v| v.warning.clone()).map(|w| format!("Nessun file utilizzabile: {w}.")))
                    .unwrap_or_else(|| "In questo repository non c'è un modello che si può avviare.".into()),
            });
        }
    }
    if media_meta::is_video_arch(&arch) {
        kind = "video".into();
    }

    let supported = !variants.is_empty() && !access_denied && reason.is_none();
    let companions = |vram: f64| if backend == "diffusers" { vec![] } else { media_meta::companions_for(&arch, &packaging, vram, &src, tree) };
    let defaults = own_defaults(&arch, &repo, &default_file, &variants, &trigger_words)
        .unwrap_or_else(|| media_meta::default_params_for(&arch, &format!("{hint_text} {default_file}"), trigger_words));
    let per_gpu = media_meta::media_per_gpu_for(&variants, &arch, &default_file);
    let added = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().any(|m| m.repo == repo);

    Ok(json!({
        "repo": repo,
        "weightsRepo": if src != repo { json!(src) } else { Value::Null },
        "source": "hf",
        "externalUrl": format!("https://huggingface.co/{repo}"),
        "name": display_name(&repo),
        "kind": kind,
        "arch": arch,
        "archLabel": media_meta::arch_label(&arch),
        "backend": backend,
        "packaging": packaging,
        "diffusersClass": diffusers_class,
        "confidence": confidence,
        "headerInspected": header_inspected,
        "supported": supported,
        "reason": if access_denied { Some(license_message(&repo)) }
            else if variants.is_empty() && reason.is_none() {
                let any = tree.iter().filter_map(|f| f.get("path").and_then(|p| p.as_str())).any(|p| p.ends_with(".safetensors") || p.ends_with(".gguf"));
                Some(if any {
                    "In questo repository non c'è un modello completo: contiene solo LoRA o componenti (encoder, VAE…).".to_string()
                } else {
                    "Nessun modello in un formato supportato (.safetensors, .gguf o Diffusers) in questo repository.".to_string()
                })
            }
            else { reason },
        "requiresCivitai": false,
        "added": added,
        "gated": gated,
        "license": card.get("license"),
        "baseModel": card.get("base_model"),
        "downloads": info.get("downloads"),
        "likes": info.get("likes"),
        "updated": info.get("lastModified"),
        "defaultFile": default_file,
        "variants": variants,
        "companions": companions(22.5),
        "companionsT4": companions(15.0),
        "defaults": defaults,
        "perGpu": per_gpu,
        "supportedArchs": supported_archs_json(),
    }))
}


/// Adds a custom Image or Video model (auto-detected or manually adjusted) to "I miei modelli".
#[tauri::command]
pub async fn hub_add_media(spec: Value, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let m = add_media(spec, &ctrl.auth.get_hf_token().await).await?;
    Ok(json!({"model": to_option(&m), "models": crate::catalog::all_models()}))
}

pub async fn add_media(spec: Value, token: &str) -> Result<CustomModel, String> {
    if spec.get("isLora").and_then(|x| x.as_bool()) == Some(true) || spec.get("supported").and_then(|x| x.as_bool()) == Some(false) {
        return Err(spec.get("reason").and_then(|x| x.as_str()).unwrap_or("Questo file non è un modello completo.").to_string());
    }
    let repo = spec.get("repo").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if repo.is_empty() {
        return Err("Repository del modello mancante.".into());
    }
    let source = spec.get("source").and_then(|x| x.as_str()).unwrap_or("hf").to_string();
    let mut arch = spec.get("arch").and_then(|x| x.as_str()).unwrap_or("").to_string();
    // the chosen file decides (a repo can hold several models): same reading ComfyUI will do on the GPU
    let mut read_packaging: Option<String> = None;
    let mut arch_corrected = false;
    let weights = spec.get("weightsRepo").and_then(|x| x.as_str()).filter(|r| !r.is_empty()).unwrap_or(&repo).to_string();
    let main_file = spec.get("file").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let main_low = main_file.to_ascii_lowercase();
    if source != "civitai" && (main_low.ends_with(".safetensors") || main_low.ends_with(".gguf")) {
        match media_meta::fetch_model_header(http(), &format!("https://huggingface.co/{weights}/resolve/main/{main_file}"), token).await {
            Ok(h) => {
                let fp = media_meta::fingerprint_safetensors(&h, &format!("{repo} {main_file}"));
                if let Some(why) = media_meta::header_unloadable(&h).map(String::from).or(fp.problem) {
                    return Err(why);
                }
                if !media_family::same_group(&arch, &fp.arch) {
                    arch = fp.arch;
                    arch_corrected = true;
                }
                read_packaging = Some(if main_low.ends_with(".gguf") { "gguf".into() } else { fp.packaging });
            }
            Err(e) if e.contains("401") || e.contains("403") => return Err(license_message(&weights)),
            Err(_) => {} // offline: keep what the inspection found
        }
    }
    if arch.is_empty() {
        return Err("Scegli l'architettura del modello nella configurazione manuale.".into());
    }
    if arch.starts_with("diffusers_") && spec.get("backend").and_then(|x| x.as_str()) != Some("diffusers") && source != "civitai" {
        return Err("Questo modello non è una pipeline Diffusers (manca model_index.json): scegli l'architettura giusta nella configurazione manuale.".into());
    }
    let kind = if media_meta::is_video_arch(&arch) || spec.get("kind").and_then(|x| x.as_str()) == Some("video") {
        "video".to_string()
    } else {
        "image".to_string()
    };
    let backend = if read_packaging.is_none() && (arch.starts_with("diffusers_") || spec.get("backend").and_then(|x| x.as_str()) == Some("diffusers")) {
        "diffusers".to_string()
    } else {
        "comfyui".to_string()
    };
    let file = spec.get("file").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let variants: Vec<MediaVariant> = spec
        .get("variants")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    let chosen_v = variants.iter().find(|v| v.file == file).or_else(|| variants.first());
    let packaging = read_packaging
        .or_else(|| spec.get("packaging").and_then(|x| x.as_str()).filter(|s| !s.is_empty()).map(String::from))
        .or_else(|| chosen_v.map(|v| v.packaging.clone()))
        .unwrap_or_else(|| if backend == "diffusers" { "diffusers".into() } else { "checkpoint".into() });
    let name = spec
        .get("name")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| display_name(&repo));

    // Recompute companions & perGpu for the confirmed arch/packaging/variants so overrides stay consistent
    let companions: Vec<CompanionFile> = spec
        .get("companions")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .filter(|c: &Vec<CompanionFile>| !c.is_empty() && !arch_corrected)
        .unwrap_or_else(|| {
            if backend == "diffusers" { vec![] } else { media_meta::companions_for(&arch, &packaging, 22.5, &weights, &[]) }
        });
    let companions_t4: Vec<CompanionFile> = if backend == "diffusers" {
        vec![]
    } else {
        spec.get("companionsT4")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .filter(|c: &Vec<CompanionFile>| !c.is_empty() && !arch_corrected && spec.get("companions").and_then(|x| x.as_array()).map(|a| !a.is_empty()).unwrap_or(false))
            .unwrap_or_else(|| media_meta::companions_for(&arch, &packaging, 15.0, &weights, &[]))
    };
    let words: Vec<String> = spec.pointer("/defaults/triggerWords").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    let defaults = own_defaults(&arch, &repo, &main_file, &variants, &words)
        .map(|d| json!(d))
        .or_else(|| spec.get("defaults").cloned())
        .filter(|v| v.is_object() && !arch_corrected)
        .unwrap_or_else(|| serde_json::to_value(media_meta::default_params_for(&arch, &format!("{repo} {main_file}"), vec![])).unwrap_or(json!({})));
    // the GPUs only switch between files of the model the user picked (collections hold several models)
    let anchor_file = if !file.is_empty() { file.clone() } else { chosen_v.map(|v| v.file.clone()).unwrap_or_default() };
    let per_gpu = media_meta::media_per_gpu_for(&variants, &arch, &anchor_file);
    let size = chosen_v.map(|v| v.size).unwrap_or(0);
    let civitai_url = chosen_v
        .and_then(|v| v.civitai_url.clone())
        .or_else(|| spec.get("civitaiUrl").and_then(|x| x.as_str()).map(String::from));

    let media_spec = json!({
        "variants": variants,
        "companions": companions,
        "companionsT4": companions_t4,
        "defaults": defaults,
        "perGpu": per_gpu,
        "civitaiUrl": civitai_url,
        "customEncoder": spec.get("customEncoder").cloned().unwrap_or(Value::Null),
        "customVae": spec.get("customVae").cloned().unwrap_or(Value::Null),
        "externalUrl": spec.get("externalUrl").cloned().unwrap_or(Value::Null),
        "weightsRepo": if weights != repo { json!(weights) } else { Value::Null },
        "checked": if source == "civitai" { json!(MEDIA_CHECK_VERSION - 1) } else { json!(MEDIA_CHECK_VERSION) },
        "defaultsRev": DEFAULTS_REV,
    });

    let id = if kind == "video" { slug_video(&repo) } else { slug_image(&repo) };
    let quants = if !variants.is_empty() {
        variants
            .iter()
            .map(|v| Quant { name: v.name.clone(), files: vec![v.file.clone()], size: v.size })
            .collect()
    } else {
        vec![Quant { name: name.clone(), files: vec![file.clone()], size }]
    };

    let m = CustomModel {
        id,
        name,
        repo: repo.clone(),
        quants,
        mmproj: None,
        added_ts: chrono::Utc::now().timestamp(),
        kind,
        file: if !file.is_empty() { file } else { chosen_v.map(|v| v.file.clone()).unwrap_or_default() },
        arch,
        source,
        backend,
        packaging,
        media_spec: Some(media_spec),
    };
    {
        let mut st = STORE.write().unwrap_or_else(|e| e.into_inner());
        st.retain(|x| x.repo != repo && x.id != m.id);
        st.insert(0, m.clone());
    }
    save()?;
    Ok(m)
}

/// Returns architecture, variants, companions, defaults, and per-GPU VRAM estimates for any
/// Image or Video model (from Hugging Face / CivitAI) to power `⚙ Impostazioni del modello`.
#[tauri::command]
pub async fn media_model_profile(model_id: String) -> Result<Value, String> {
    let Some(m) = custom_spec(&model_id) else {
        return Err("Modello multimediale non trovato.".into());
    };
    let arch = if m.arch.is_empty() { "sdxl".into() } else { m.arch.clone() };
    let packaging = if m.packaging.is_empty() { "checkpoint".into() } else { m.packaging.clone() };
    let backend = if m.backend.is_empty() { "comfyui".into() } else { m.backend.clone() };
    let variants: Vec<MediaVariant> = m
        .media_spec
        .as_ref()
        .and_then(|s| s.get("variants"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_else(|| {
            let sz = m.quants.first().map(|q| q.size).unwrap_or(0);
            vec![MediaVariant {
                name: m.file.rsplit('/').next().unwrap_or(&m.name).trim_end_matches(".safetensors").to_string(),
                file: m.file.clone(),
                size: sz,
                packaging: packaging.clone(),
                dtype: "fp16".into(),
                low_noise_file: None,
                civitai_url: None,
                warning: None,
                incompatible_quant: false, low_noise_civitai_url: None
            }]
        });
    let chosen = variants.iter().find(|v| v.file == m.file).or_else(|| variants.first());
    let size_bytes = chosen.map(|v| v.size).unwrap_or(0);
    let dtype = chosen.map(|v| v.dtype.clone()).unwrap_or_else(|| "fp16".into());
    let companions = m
        .media_spec
        .as_ref()
        .and_then(|s| s.get("companions"))
        .cloned()
        .unwrap_or_else(|| json!(media_meta::companions_for(&arch, &packaging, 22.5, &m.repo, &[])));
    let defaults = m
        .media_spec
        .as_ref()
        .and_then(|s| s.get("defaults"))
        .cloned()
        .unwrap_or_else(|| serde_json::to_value(media_meta::default_params_for(&arch, &m.name, vec![])).unwrap_or(json!({})));
    let family = media_meta::same_family(&variants, &m.file);
    let per_gpu: Vec<Value> = GPUS
        .iter()
        .map(|(g, v)| {
            let (pick_sz, pick_dt, pick_pkg, pick_name) = media_meta::pick_media_variant(&family, &arch, *v)
                .map(|(mv, _)| (mv.size, mv.dtype.as_str(), mv.packaging.as_str(), mv.name.clone()))
                .unwrap_or((size_bytes, dtype.as_str(), packaging.as_str(), chosen.map(|c| c.name.clone()).unwrap_or_default()));
            let est = media_meta::estimate_media_vram(pick_sz, pick_dt, &arch, pick_pkg, *v, None, None, None);
            json!({ "gpu": g, "vramGiB": v, "variant": pick_name, "estimate": est })
        })
        .collect();

    Ok(json!({
        "id": m.id,
        "name": m.name,
        "repo": m.repo,
        "source": if m.source.is_empty() { "hf" } else { m.source.as_str() },
        "builtin": false,
        "kind": if m.kind.is_empty() { "image" } else { m.kind.as_str() },
        "arch": arch,
        "archLabel": media_meta::arch_label(&arch),
        "backend": backend,
        "packaging": packaging,
        "file": m.file,
        "sizeBytes": size_bytes,
        "dtype": dtype,
        "variants": variants,
        "companions": companions,
        "defaults": defaults,
        "perGpu": per_gpu,
        "supportedArchs": supported_archs_json(),
    }))
}

/// Reads the repo on Hugging Face and stores it in "I miei modelli" (also used by the live test tool).
pub async fn add_repo(repo: &str, token: &str) -> Result<CustomModel, String> {
    add_repo_with_mmproj(repo, token, None).await
}

pub async fn add_repo_with_mmproj(repo: &str, token: &str, mmproj_override: Option<String>) -> Result<CustomModel, String> {
    let mut repo = valid_repo(repo)?;
    let (mut info, mut quants, mut mmproj) = inspect(&repo, token).await?;
    if quants.is_empty() {
        for cand in find_gguf_equivalents(&repo, token).await {
            if let Ok((ci, cq, cm)) = inspect(&cand, token).await {
                if !cq.is_empty() {
                    repo = cand;
                    info = ci;
                    quants = cq;
                    mmproj = cm;
                    break;
                }
            }
        }
    }
    if quants.is_empty() {
        return Err("In questo repository non ci sono file GGUF completi.".into());
    }
    llm_file_check(&repo, &quants, token).await?;
    // big MoE models may still run with the experts in the machine RAM ("use the RAM too" / FreeToken)
    if GPUS.iter().all(|(g, v)| pick_quant_ram(&quants, *v, host_ram_gib(g)).is_none()) {
        return Err("Questo modello è troppo grande anche per le GPU più potenti di Colab.".into());
    }
    if let Some(ov) = mmproj_override {
        let trimmed = ov.trim();
        if trimmed.eq_ignore_ascii_case("none") || trimmed.eq_ignore_ascii_case("off") {
            mmproj = None;
        } else if !trimmed.is_empty() {
            mmproj = Some(trimmed.to_string());
        }
    } else if mmproj.is_none() && looks_like_vision_llm(&info, &repo) {
        mmproj = find_companion_mmproj(&repo, &info, token).await;
    }
    let m = CustomModel {
        id: slug(&repo),
        name: display_name(&repo),
        repo: repo.clone(),
        quants,
        mmproj,
        added_ts: chrono::Utc::now().timestamp(),
        ..Default::default()
    };
    {
        let mut st = STORE.write().unwrap_or_else(|e| e.into_inner());
        st.retain(|x| x.repo != repo && x.id != m.id);
        st.insert(0, m.clone());
    }
    save()?;
    Ok(m)
}

#[tauri::command]
pub async fn hub_add(
    repo: String,
    mmproj_override: Option<String>,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    let token = ctrl.auth.get_hf_token().await;
    let m = add_repo_with_mmproj(&repo, &token, mmproj_override).await?;
    Ok(json!({"model": to_option(&m), "models": crate::catalog::all_models()}))
}

const MEDIA_CHECK_VERSION: i64 = 6;

/// Video models added before LTX-2 / MiniMax H3 support were filed under the wrong engine
/// (Diffusers -> "404 model_index.json", or LTX-Video 0.9 -> T5 encoder and the audio VAE used as video VAE).
fn needs_arch_fix(m: &CustomModel) -> bool {
    m.arch.starts_with("diffusers_") || m.backend == "diffusers"
}

/// v6: reads the model's own file again with ComfyUI's rules. Corrects family, packaging and settings when they
/// were wrong, and always refreshes encoders and VAE (some old ones are no longer downloadable).
/// Err = why the file can't be started.
fn recheck_file(m: &mut CustomModel, spec: &mut Value, header: &Value) -> Result<(), String> {
    let fp = media_meta::fingerprint_safetensors(header, &format!("{} {} {}", m.repo, m.name, m.file));
    if let Some(why) = media_meta::header_unloadable(header).map(String::from).or(fp.problem) {
        return Err(why);
    }
    let changed = !media_family::same_group(&m.arch, &fp.arch);
    if changed {
        m.arch = fp.arch;
        m.kind = fp.kind;
        spec["defaults"] = json!(media_meta::default_params_for(&m.arch, &format!("{} {} {}", m.repo, m.name, m.file), vec![]));
    }
    if !m.file.to_ascii_lowercase().ends_with(".gguf") {
        m.packaging = fp.packaging;
    }
    // LTX and MiniMax H3 bundles bring their own encoders: those stay as they were found
    if changed || !matches!(m.arch.as_str(), "ltxv" | "ltx2" | "minimax_h3") {
        let src = weights_repo(m).to_string();
        spec["companions"] = json!(media_meta::companions_for(&m.arch, &m.packaging, 22.5, &src, &[]));
        spec["companionsT4"] = json!(media_meta::companions_for(&m.arch, &m.packaging, 15.0, &src, &[]));
    }
    let vars: Vec<MediaVariant> = spec.get("variants").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    if !vars.is_empty() {
        spec["perGpu"] = json!(media_meta::media_per_gpu_for(&vars, &m.arch, &m.file));
    }
    Ok(())
}

/// Takes architecture, engine, companions and defaults from a fresh inspection when it found a better match.
fn apply_arch_fix(m: &mut CustomModel, spec: &mut Value, d: &Value) {
    let new_arch = d.get("arch").and_then(|x| x.as_str()).unwrap_or("");
    let was_diffusers = m.arch.starts_with("diffusers_");
    if new_arch.is_empty() {
        if was_diffusers && d.get("backend").and_then(|x| x.as_str()) != Some("diffusers") {
            spec["problem"] = d.get("reason").cloned().unwrap_or_else(|| json!("Tipo di modello non riconosciuto: riaggiungilo scegliendo l'architettura."));
        }
        return;
    }
    let new_backend = d.get("backend").and_then(|x| x.as_str()).unwrap_or("comfyui");
    if new_arch == m.arch && new_backend == m.backend {
        return;
    }
    m.arch = new_arch.to_string();
    m.kind = if media_meta::is_video_arch(new_arch) { "video".into() } else { d.get("kind").and_then(|x| x.as_str()).unwrap_or("image").to_string() };
    m.backend = d.get("backend").and_then(|x| x.as_str()).unwrap_or("comfyui").to_string();
    if let Some(p) = d.get("packaging").and_then(|x| x.as_str()).filter(|p| !p.is_empty()) {
        m.packaging = p.to_string();
    }
    for k in ["companions", "companionsT4", "defaults", "perGpu", "weightsRepo"] {
        if let Some(v) = d.get(k) {
            spec[k] = v.clone();
        }
    }
    let vars: Vec<MediaVariant> = d.get("variants").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
    if !vars.is_empty() {
        if !vars.iter().any(|v| v.file == m.file) {
            m.file = d.get("defaultFile").and_then(|x| x.as_str()).map(String::from).unwrap_or_else(|| vars[0].file.clone());
        }
        m.quants = vars.iter().map(|v| Quant { name: v.name.clone(), files: vec![v.file.clone()], size: v.size }).collect();
        spec["variants"] = json!(vars);
    }
    spec["problem"] = Value::Null;
}

/// Reads the header of each file the GPUs would use (HTTP Range, a few KB): a file that turns out unusable
/// for ComfyUI (torchao, bitsandbytes, AWQ/GPTQ, MLX, a LoRA…) whatever its name says is marked, so the
/// next best file of the model is chosen instead. At most 8 reads.
pub async fn verify_media_picks(repo: &str, token: &str, arch: &str, variants: &mut [MediaVariant], anchor: &str) -> bool {
    let mut checked: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut changed = false;
    for _ in 0..8 {
        let next = GPUS
            .iter()
            .filter_map(|(_, vram)| {
                let pool = media_meta::same_family(variants, anchor);
                media_meta::pick_media_variant(&pool, arch, *vram).map(|(v, _)| v.file.clone())
            })
            .find(|f| !checked.contains(f));
        let Some(f) = next else { break };
        checked.insert(f.clone());
        let url = format!("https://huggingface.co/{repo}/resolve/main/{f}");
        let Ok(hdr) = media_meta::fetch_model_header(http(), &url, token).await else { continue };
        let why = media_meta::header_unloadable(&hdr)
            .map(String::from)
            .or_else(|| media_meta::weight_problem(&hdr).map(|p| media_meta::problem_message(&p, &f).0))
            .or_else(|| {
                let fp = media_meta::fingerprint_safetensors(&hdr, &f);
                fp.problem.or(fp.incompatible_quant)
            });
        if let Some(w) = why {
            if let Some(v) = variants.iter_mut().find(|v| v.file == f) {
                v.incompatible_quant = true;
                v.warning = Some(w);
                changed = true;
            }
        }
    }
    changed
}

/// The settings of a file in a repository that holds several versions (the quick one next to the whole one): its own name says
/// which it is, the tags of the page name them all. None = every file here wants the same settings.
fn own_defaults(arch: &str, repo: &str, file: &str, variants: &[MediaVariant], words: &[String]) -> Option<media_meta::MediaDefaults> {
    let of = |f: &str| media_meta::default_params_for(arch, &format!("{} {f}", repo.rsplit('/').next().unwrap_or(repo)), words.to_vec());
    let mine = of(file);
    variants.iter().map(|v| of(&v.file)).any(|d| (d.steps, d.distilled) != (mine.steps, mine.distilled)).then_some(mine)
}

/// The advised settings get better (the makers' own values): the models added before have them too. The settings chosen by
/// the user are kept elsewhere and always win.
const DEFAULTS_REV: i64 = 2;

fn fresh_defaults(m: &mut CustomModel) -> bool {
    let name = format!("{} {} {}", m.repo, m.name, m.file);
    let Some(spec) = m.media_spec.as_mut().filter(|s| s["defaultsRev"].as_i64().unwrap_or(0) < DEFAULTS_REV) else { return false };
    let old = spec["defaults"].clone();
    let words: Vec<String> = serde_json::from_value(old["triggerWords"].clone()).unwrap_or_default();
    let variants: Vec<MediaVariant> = serde_json::from_value(spec["variants"].clone()).unwrap_or_default();
    if let Some(d) = own_defaults(&m.arch, &m.repo, &m.file, &variants, &words) {
        spec["defaults"] = json!(d);
    } else {
        let new = media_meta::default_params_for(&m.arch, &name, words);
        // the page of the model may have said more than its name (a distilled model with a plain name)
        if new.distilled || old["distilled"] != json!(true) {
            spec["defaults"] = json!(new);
        }
    }
    spec["defaultsRev"] = json!(DEFAULTS_REV);
    true
}

/// Re-checks image/video models added before LoRA/MLX detection and Wan HIGH/LOW pairing existed:
/// flags non-models (with the reason and, for LoRAs, where they can be used) and gives CivitAI Wan
/// models their LOW partner. Runs once per model (result stored and synced with the model).
pub async fn check_media_models(ctrl: &AppController) -> usize {
    let renewed = STORE.write().unwrap_or_else(|e| e.into_inner()).iter_mut().filter(|m| m.kind == "image" || m.kind == "video").map(fresh_defaults).filter(|x| *x).count();
    if renewed > 0 {
        let _ = save();
    }
    let todo: Vec<CustomModel> = STORE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|m| (m.kind == "image" || m.kind == "video") && m.media_spec.as_ref().and_then(|s| s.get("checked")).and_then(|v| v.as_i64()).unwrap_or(0) < MEDIA_CHECK_VERSION)
        .cloned()
        .collect();
    if todo.is_empty() {
        return 0;
    }
    let hf_tok = ctrl.auth.get_hf_token().await;
    let mut updated: Vec<CustomModel> = Vec::new();
    for mut m in todo {
        let before = serde_json::to_string(&m).unwrap_or_default();
        let mut version = MEDIA_CHECK_VERSION;
        let mut spec = m.media_spec.clone().unwrap_or_else(|| json!({}));
        let mut problem: Option<(media_meta::WeightProblem, String)> = None;
        // v5: per-file format and files ComfyUI can't load (torchao, bnb…), no network needed
        let mut vars: Vec<MediaVariant> = spec.get("variants").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        // v6: INT8 files made for ComfyUI were refused by older versions: judged again from their header
        for v in vars.iter_mut().filter(|v| v.incompatible_quant && v.warning.as_deref().unwrap_or("").contains("INT8")) {
            v.incompatible_quant = false;
            v.warning = None;
        }
        let mut fixed = !vars.is_empty() && media_meta::sanitize_variants(&mut vars, "unet");
        if !vars.is_empty() && m.source != "civitai" && m.backend != "diffusers" {
            let src = weights_repo(&m).to_string();
            fixed |= verify_media_picks(&src, &hf_tok, &m.arch, &mut vars, &m.file).await;
        }
        if fixed {
            if media_meta::unloadable_format(&m.file).is_some() || !vars.iter().any(|v| v.file == m.file && !v.incompatible_quant) {
                if let Some((v, _)) = media_meta::pick_media_variant(&vars, &m.arch, 22.5).or_else(|| media_meta::pick_media_variant(&vars, &m.arch, 40.0)) {
                    m.file = v.file.clone();
                }
            }
            spec["perGpu"] = json!(media_meta::media_per_gpu_for(&vars, &m.arch, &m.file));
            if m.packaging == "gguf" && !m.file.to_ascii_lowercase().ends_with(".gguf") {
                m.packaging = "unet".into();
            }
            spec["variants"] = json!(vars);
        }
        if m.source == "civitai" {
            if let Some((mid, _)) = media_meta::parse_civitai_ref(&m.repo) {
                match inspect_civitai_media(mid, None, ctrl).await {
                    Ok(d) if d.get("supported").and_then(|x| x.as_bool()) == Some(false) => {
                        for k in ["reason", "loraFamily", "loraLabel", "loraUrl", "loraFile"] {
                            spec[if k == "reason" { "problem" } else { k }] = d.get(k).cloned().unwrap_or(Value::Null);
                        }
                    }
                    Ok(d) => {
                        if d["headerInspected"] == true && !media_family::same_group(&m.arch, d["arch"].as_str().unwrap_or("")) {
                            apply_arch_fix(&mut m, &mut spec, &d);
                        } else {
                            for (k, v) in [("companions", 22.5), ("companionsT4", 15.0)] {
                                if !matches!(m.arch.as_str(), "ltxv" | "ltx2" | "minimax_h3") {
                                    spec[k] = json!(media_meta::companions_for(&m.arch, &m.packaging, v, &m.repo, &[]));
                                }
                            }
                        }
                        // Wan: take the paired variant of the file the user picked (or the best one)
                        let vars: Vec<MediaVariant> = d.get("variants").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
                        if vars.iter().any(|v| v.low_noise_file.is_some()) {
                            let key = media_meta::wan_pair_key(&m.file);
                            let pick = vars
                                .iter()
                                .find(|v| v.file == m.file)
                                .or_else(|| vars.iter().find(|v| media_meta::wan_pair_key(&v.file) == key))
                                .cloned();
                            if let Some(v) = pick {
                                m.file = v.file.clone();
                            }
                            spec["variants"] = json!(vars);
                            spec["perGpu"] = json!(media_meta::media_per_gpu_for(&vars, &m.arch, &m.file));
                            m.quants = vars.iter().map(|v| Quant { name: v.name.clone(), files: vec![v.file.clone()], size: v.size }).collect();
                            if let Some(u) = vars.iter().find(|v| v.file == m.file).and_then(|v| v.civitai_url.clone()) {
                                spec["civitaiUrl"] = json!(u);
                            }
                        }
                        spec["problem"] = Value::Null;
                    }
                    Err(_) => continue, // offline: try again next time
                }
            }
        } else if needs_arch_fix(&m) {
            match inspect_hf_media(&m.repo, Some(m.kind.clone()), &hf_tok).await {
                Ok(d) => apply_arch_fix(&mut m, &mut spec, &d),
                Err(_) => continue, // offline: try again next time
            }
        } else if m.backend != "diffusers" && !m.file.is_empty() {
            let url = format!("https://huggingface.co/{}/resolve/main/{}", weights_repo(&m), m.file);
            match media_meta::fetch_model_header(http(), &url, &hf_tok).await {
                Ok(h) => {
                    if let Some(p) = media_meta::weight_problem(&h) {
                        problem = Some((p, format!("{}::{}", m.repo, m.file)));
                    } else {
                        spec["problem"] = recheck_file(&mut m, &mut spec, &h).err().map(|why| json!(why)).unwrap_or(Value::Null);
                    }
                }
                Err(e) if e.contains("401") || e.contains("403") => {
                    // license not accepted yet: the name corrects at least the recent families, the file is read
                    // again at the next start
                    if let Some(a) = media_meta::new_family_from_text(&format!("{} {}", m.repo, m.file)).filter(|a| !media_family::same_group(&m.arch, a)) {
                        m.arch = a.into();
                        m.kind = if media_meta::is_video_arch(a) { "video" } else { "image" }.into();
                        if m.packaging == "checkpoint" {
                            m.packaging = "unet".into();
                        }
                        spec["defaults"] = json!(media_meta::default_params_for(a, &format!("{} {}", m.repo, m.file), vec![]));
                        spec["companions"] = json!(media_meta::companions_for(a, &m.packaging, 22.5, &m.repo, &[]));
                        spec["companionsT4"] = json!(media_meta::companions_for(a, &m.packaging, 15.0, &m.repo, &[]));
                        let vars: Vec<MediaVariant> = spec.get("variants").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
                        spec["perGpu"] = json!(media_meta::media_per_gpu_for(&vars, a, &m.file));
                    }
                    version -= 1;
                }
                Err(_) => continue,
            }
        } else if m.backend == "diffusers" && m.file.to_ascii_lowercase().ends_with(".safetensors") {
            // a single .safetensors file can't be a Diffusers pipeline: check what it really is
            let url = format!("https://huggingface.co/{}/resolve/main/{}", m.repo, m.file);
            if let Ok(h) = media_meta::fetch_model_header(http(), &url, &hf_tok).await {
                if let Some(p) = media_meta::weight_problem(&h) {
                    problem = Some((p, format!("{}::{}", m.repo, m.file)));
                }
            }
        }
        if let Some((p, lora_url)) = problem {
            let (msg, fam, label) = media_meta::problem_message(&p, &format!("{} {} {}", m.repo, m.name, m.file));
            spec["problem"] = json!(msg);
            spec["loraFamily"] = json!(fam);
            spec["loraLabel"] = json!(label);
            spec["loraUrl"] = json!(lora_url);
            spec["loraFile"] = json!(m.file.rsplit('/').next().unwrap_or(&m.file));
        }
        spec["checked"] = json!(version);
        m.media_spec = Some(spec);
        if serde_json::to_string(&m).unwrap_or_default() != before {
            updated.push(m);
        }
    }
    if updated.is_empty() {
        return 0;
    }
    let n = updated.len();
    let mut moved: Vec<String> = Vec::new();
    for u in &updated {
        let Some(s) = u.media_spec.as_ref() else { continue };
        let url = s.get("loraUrl").and_then(|x| x.as_str()).unwrap_or("");
        let is_lora = s.get("problem").map(|p| !p.is_null()).unwrap_or(false) && !s.get("loraLabel").and_then(|x| x.as_str()).unwrap_or("").is_empty();
        if is_lora && !url.is_empty() {
            let fam = s.get("loraFamily").and_then(|x| x.as_str()).map(String::from).unwrap_or_else(|| {
                // same id rule as the UI: "none:" + label, lowercase, non-alphanumerics -> "_"
                let l = s.get("loraLabel").and_then(|x| x.as_str()).unwrap_or("lora").to_ascii_lowercase();
                let mut out = String::new();
                for c in l.chars() {
                    if c.is_ascii_alphanumeric() { out.push(c) } else if !out.ends_with('_') { out.push('_') }
                }
                format!("none:{out}")
            });
            crate::sync::lora_library_add(ctrl, json!({
                "id": format!("{fam}|{url}"),
                "url": url,
                "file": s.get("loraFile").cloned().unwrap_or(Value::Null),
                "family": fam,
                "label": s.get("loraLabel").cloned().unwrap_or(Value::Null),
                "name": u.name,
                "source": if u.source.is_empty() { "hf" } else { u.source.as_str() },
            }));
            moved.push(u.id.clone());
        }
    }
    {
        let mut st = STORE.write().unwrap_or_else(|e| e.into_inner());
        for u in updated {
            if let Some(x) = st.iter_mut().find(|x| x.id == u.id) {
                *x = u;
            }
        }
        st.retain(|m| !moved.contains(&m.id));
    }
    let _ = save();
    for id in &moved {
        crate::sync::add_tombstone(ctrl, id);
    }
    n
}

/// What a link to a LoRA leads to.
#[derive(Debug, Default)]
pub struct LoraLook {
    /// The family of models it is for ("" = it does not say)
    pub base: String,
    pub is_lora: Option<bool>,
    pub name: String,
    /// The link to keep: the very file, when it is known which one
    pub url: String,
    /// The LoRAs of a page with more than one: (file, bytes). The first is the one looked at
    pub files: Vec<(String, u64)>,
    /// The words its author says to write
    pub words: String,
    /// There are only LoRAs there, no whole model
    pub only: bool,
}

/// "owner/name", "owner/name::file", a page, a folder or a file of Hugging Face: (repository, file, folder). None = another site.
fn hf_place(u: &str) -> Option<(String, String, String)> {
    if let Some((r, f)) = u.split_once("::") { return Some((r.trim().into(), f.trim().into(), String::new())); }
    let u = u.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let rest = ["https://", "http://", ""].iter().find_map(|p| u.strip_prefix(p)).unwrap_or(u);
    let rest = ["www.huggingface.co/", "huggingface.co/", "hf.co/"].iter().find_map(|h| rest.strip_prefix(h));
    let parts: Vec<String> = match rest {
        Some(r) => r.split('/').map(|p| url::form_urlencoded::parse(format!("x={}", p.replace('+', "%2B").replace('&', "%26")).as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default()).collect(),
        None if u.split('/').count() == 2 && !u.contains([' ', ':']) && !u.split('/').next().unwrap_or("").contains('.') => u.split('/').map(String::from).collect(),
        None => return None,
    };
    if parts.len() < 2 || parts.iter().take(2).any(|p| p.is_empty()) { return None; }
    let (repo, end) = (format!("{}/{}", parts[0], parts[1]), if parts.len() > 4 { parts[4..].join("/") } else { String::new() });
    Some(match parts.get(2).map(String::as_str) {
        Some("blob" | "resolve") => (repo, end, String::new()),
        Some("tree") => (repo, String::new(), end),
        _ => (repo, String::new(), String::new()),
    })
}

/// The LoRAs among the files of a repository, the most likely one first. The two halves of a pair (high and low noise) are one.
fn loras_among(tree: &Value, folder: &str) -> Vec<(String, u64)> {
    let low = |p: &str| p.to_ascii_lowercase();
    let part = |p: &str| low(p).split('/').rev().skip(1).any(|d| ["transformer", "transformer_2", "unet", "vae", "tokenizer", "vocoder", "connectors"].contains(&d) || d.starts_with("text_encoder") || d.ends_with("_vae"));
    let mut l: Vec<(String, u64)> = tree.as_array().into_iter().flatten().filter_map(|f| {
        let p = f.get("path")?.as_str()?;
        let n = f.pointer("/lfs/size").or_else(|| f.get("size")).and_then(Value::as_u64).unwrap_or(0);
        let good = low(p).ends_with(".safetensors") && (100_000..8_000_000_000).contains(&n) && !part(p) && !low(p).contains("-of-0") && (folder.is_empty() || p.starts_with(&format!("{folder}/")));
        good.then(|| (p.to_string(), n))
    }).collect();
    // next to whole models the ones that say what they are; what comes from a training is for who goes on training
    for keep in [&(|p: &str| p.contains("lora") || p.contains("locon") || p.contains("lokr")) as &dyn Fn(&str) -> bool, &|p: &str| !p.contains("adapter_model"), &|p: &str| !p.contains("checkpoint-")] {
        if l.iter().any(|(p, _)| keep(&low(p))) { l.retain(|(p, _)| keep(&low(p))); }
    }
    let highs: Vec<String> = l.iter().filter(|(p, _)| media_meta::wan_expert(p) == Some(true)).map(|(p, _)| media_meta::wan_pair_key(p)).collect();
    l.retain(|(p, _)| media_meta::wan_expert(p) != Some(false) || !highs.contains(&media_meta::wan_pair_key(p)));
    // the form ComfyUI reads before the others, then the newest: "v0.10" comes before "v0.9"
    let key = |p: &str| { let mut out = String::new(); let mut num = String::new(); for c in low(p).chars().chain(['/']) { if c.is_ascii_digit() { num.push(c); } else { if !num.is_empty() { out.push_str(&format!("{num:0>8}")); num.clear(); } out.push(c); } } out };
    l.sort_by(|a, b| low(&b.0).contains("comfy").cmp(&low(&a.0).contains("comfy")).then(key(&b.0).cmp(&key(&a.0))));
    l
}

/// The words to write, when they are words: an example of a whole sentence is not.
fn lora_words(v: Option<&Value>) -> String {
    let one = v.and_then(|v| v.as_str().or_else(|| v.as_array().and_then(|l| l.first()).and_then(Value::as_str))).unwrap_or("").trim().trim_matches(',');
    if one.chars().count() <= 60 && !one.contains(['<', '\n', '[']) && !matches!(one.to_ascii_lowercase().as_str(), "null" | "none" | "-") { one.to_string() } else { String::new() }
}

/// What a LoRA link points to: its base model family (what its page and its header say), and which files there are to choose from.
pub async fn lora_look(url: &str, civ: &str, hf: &str) -> Option<LoraLook> {
    let u = url.trim();
    // CivitAI: version id, download link or model page
    let vid = if u.chars().all(|c| c.is_ascii_digit()) && !u.is_empty() {
        u.parse::<u64>().ok()
    } else if let Some(rest) = u.split("/api/download/models/").nth(1) {
        rest.split(|c: char| !c.is_ascii_digit()).next().and_then(|x| x.parse().ok())
    } else {
        None
    };
    let s = |j: &Value, p: &str| j.pointer(p).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let civ_info = if let Some(v) = vid {
        civitai_get(&format!("https://civitai.com/api/v1/model-versions/{v}"), civ).await.ok()
            .map(|j| (s(&j, "/baseModel"), s(&j, "/model/type"), s(&j, "/model/name"), lora_words(j.get("trainedWords"))))
    } else if let Some((mid, ver)) = media_meta::parse_civitai_ref(u) {
        let j = civitai_get(&format!("https://civitai.com/api/v1/models/{mid}"), civ).await.ok()?;
        let vers = j.get("modelVersions").and_then(|x| x.as_array()).cloned().unwrap_or_default();
        let v = ver.and_then(|id| vers.iter().find(|x| x.get("id").and_then(|i| i.as_u64()) == Some(id)).cloned()).or_else(|| vers.first().cloned()).unwrap_or(json!({}));
        Some((s(&v, "/baseModel"), s(&j, "/type"), s(&j, "/name"), lora_words(v.get("trainedWords"))))
    } else {
        None
    };
    if let Some((base, typ, name, words)) = civ_info {
        let t = typ.to_ascii_lowercase();
        let is_lora = if t.is_empty() { None } else { Some(["lora", "locon", "lycoris", "dora"].contains(&t.as_str())) };
        // what the site says is the truth; the name only when it says nothing known
        let mut b = media_meta::lora_base_from_text(&base);
        if b.is_empty() { b = media_meta::lora_base_from_text(&format!("{base} {name}")); }
        return Some(LoraLook { base: b.into(), is_lora, name, url: u.into(), files: vec![], words, only: is_lora == Some(true) });
    }
    let (repo, mut file, folder) = hf_place(u)?;
    let mut files = vec![];
    if file.is_empty() {
        let tree = hf_get(&format!("https://huggingface.co/api/models/{repo}/tree/main?recursive=true"), hf).await.ok()?;
        files = loras_among(&tree, &folder);
        file = files.first()?.0.clone();
    }
    let info = hf_get(&format!("https://huggingface.co/api/models/{repo}"), hf).await.ok().unwrap_or_default();
    let hdr = media_meta::fetch_model_header(http(), &format!("https://huggingface.co/{repo}/resolve/main/{}", file.replace('%', "%25").replace('#', "%23").replace('?', "%3F")), hf).await.ok();
    let is_lora = hdr.as_ref().map(|h| matches!(media_meta::weight_problem(h), Some(media_meta::WeightProblem::Lora { .. })));
    let of_page = info.pointer("/cardData/base_model").map(|v| v.to_string()).unwrap_or_default();
    let tags = info.get("tags").map(|t| t.to_string()).unwrap_or_default();
    let base = media_meta::lora_base(hdr.as_ref(), &file, &of_page, &format!("{repo} {tags}"));
    let list = |k: &str| info.get(k).and_then(|t| t.as_array()).cloned().unwrap_or_default();
    let (all_tags, all_files) = (list("tags"), list("siblings"));
    let what = add_on(&repo, &all_tags.iter().filter_map(|t| t.as_str()).collect::<Vec<_>>(), &all_files.iter().filter_map(|f| f.get("rfilename")?.as_str()).collect::<Vec<_>>());
    let only = is_lora == Some(true) && (matches!(what, "lora" | "maybe") || u.contains(".safetensors"));
    // the link that was given stays, when it is of another version of the repository
    let other = ["/blob/", "/resolve/"].iter().any(|k| u.split_once(k).is_some_and(|(_, r)| !r.starts_with("main/")));
    Some(LoraLook { base: base.into(), is_lora, name: repo.rsplit('/').next().unwrap_or(&repo).to_string(), url: if other { u.into() } else { format!("{repo}::{file}") }, files, words: lora_words(info.pointer("/cardData/instance_prompt")), only })
}

async fn lora_probe(url: &str, ctrl: &AppController) -> Option<LoraLook> {
    lora_look(url, &ctrl.auth.get_civitai_token().await, &ctrl.auth.get_hf_token().await).await
}

/// Studio: checks a LoRA link before downloading it. `base` = its family ("" = unknown); `files` = to choose from, when there is more than one.
#[tauri::command]
pub async fn lora_inspect(url: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let l = lora_probe(&url, &ctrl).await.unwrap_or_default();
    let files: Vec<Value> = if l.files.len() > 1 { l.files.iter().map(|(f, n)| json!({ "file": f, "size": n, "base": media_meta::lora_base_from_text(f), "url": format!("{}::{f}", l.url.split("::").next().unwrap_or("")) })).collect() } else { vec![] };
    let label = if l.base.is_empty() { "" } else { media_meta::lora_base_label(&l.base) };
    Ok(json!({"base": l.base, "label": label, "isLora": l.is_lora, "name": l.name, "url": if l.url.is_empty() { url } else { l.url }, "files": files, "words": l.words, "only": l.only}))
}

/// Gives every saved LoRA its base family (older entries only knew the model they were added with).
pub async fn classify_loras(ctrl: &AppController) -> usize {
    let todo: Vec<Value> = crate::sync::lora_library_list(ctrl)
        .into_iter()
        .filter(|e| !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false) && e.get("base").is_none())
        .collect();
    let mut n = 0;
    for mut e in todo {
        let url = e.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let fam = e.get("family").and_then(|x| x.as_str()).unwrap_or("").to_string();
        let mut base = lora_probe(&url, ctrl).await.map(|x| x.base).unwrap_or_default();
        if base.is_empty() {
            // fall back to the model it was added with
            base = if let Some(m) = custom_spec(&fam) {
                media_meta::model_lora_base("", &m.arch, &format!("{} {} {}", m.name, m.repo, m.file)).to_string()
            } else if let Some(l) = fam.strip_prefix("none:") {
                media_meta::lora_base_from_text(l).to_string()
            } else {
                media_meta::model_lora_base(&fam, "", "").to_string()
            };
        }
        e["base"] = json!(base);
        crate::sync::lora_library_add(ctrl, e);
        n += 1;
    }
    n
}

/// Problem of a custom image/video model (None = it is a real, runnable model).
pub fn media_problem(id: &str) -> Option<String> {
    custom_spec(id)?.media_spec?.get("problem")?.as_str().map(String::from)
}

#[tauri::command]
pub async fn hub_check_media(ctrl: State<'_, Arc<AppController>>) -> Result<usize, String> {
    let n = check_media_models(&ctrl).await;
    Ok(n + classify_loras(&ctrl).await)
}

#[tauri::command]
pub async fn hub_list() -> Result<Vec<Value>, String> {
    Ok(STORE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|m| {
            let kind = if m.kind.is_empty() { "llm" } else { m.kind.as_str() };
            let media_per_gpu = m.media_spec.as_ref().and_then(|s| s.get("perGpu")).cloned();
            json!({
                "id": m.id,
                "name": m.name,
                "repo": m.repo,
                "source": if m.source.is_empty() { "hf" } else { m.source.as_str() },
                "mmproj": m.mmproj.is_some(),
                "kind": kind,
                "arch": m.arch,
                "archLabel": if m.arch.is_empty() { "" } else { media_meta::arch_label(&m.arch) },
                "backend": if m.backend.is_empty() { "comfyui" } else { m.backend.as_str() },
                "packaging": m.packaging,
                "size": m.quants.first().map(|q| q.size),
                "perGpu": per_gpu(&m.quants),
                "mediaPerGpu": media_per_gpu,
                "addedTs": m.added_ts,
                "problem": m.media_spec.as_ref().and_then(|s| s.get("problem")).cloned().unwrap_or(Value::Null),
                "loraFamily": m.media_spec.as_ref().and_then(|s| s.get("loraFamily")).cloned().unwrap_or(Value::Null),
                "loraLabel": m.media_spec.as_ref().and_then(|s| s.get("loraLabel")).cloned().unwrap_or(Value::Null),
                "loraUrl": m.media_spec.as_ref().and_then(|s| s.get("loraUrl")).cloned().unwrap_or(Value::Null),
                "loraFile": m.media_spec.as_ref().and_then(|s| s.get("loraFile")).cloned().unwrap_or(Value::Null),
            })
        })
        .collect())
}

/// A model the user takes away stays in the bin with all that is needed to put it back: a preference, so on every device.
pub const BIN: &str = "gone:";
const BIN_KEEPS: usize = 60;

fn to_bin(m: &CustomModel) -> Result<(), String> {
    crate::providers::put_pref(json!({ "id": format!("{BIN}{}", m.id), "name": m.name, "kind": m.kind, "repo": m.repo, "source": m.source, "at": chrono::Utc::now().timestamp_millis(), "model": m }))?;
    let mut old: Vec<Value> = crate::providers::read_prefs().into_iter().filter(|p| p["id"].as_str().is_some_and(|i| i.starts_with(BIN)) && p["deleted"] != true).collect();
    old.sort_by_key(|p| std::cmp::Reverse(p["at"].as_i64().unwrap_or(0)));
    for p in old.iter().skip(BIN_KEEPS) { crate::providers::put_pref(json!({ "id": p["id"], "deleted": true }))?; }
    Ok(())
}

/// What is in the bin, the last one first. The models taken away before there was one left only their name: they can be
/// looked for again.
fn in_bin(prefs: &[Value], deleted: &std::collections::HashMap<String, i64>, here: &std::collections::HashSet<String>) -> Vec<Value> {
    let binned = |p: &Value| p["id"].as_str().and_then(|i| i.strip_prefix(BIN)).map(String::from);
    let known: std::collections::HashSet<String> = prefs.iter().filter_map(binned).collect();
    let mut l: Vec<Value> = prefs.iter().filter(|p| p["deleted"] != true && p["model"].is_object()).filter_map(|p| {
        let id = binned(p).filter(|i| !here.contains(i))?;
        Some(json!({ "id": id, "name": p["name"], "kind": p["kind"], "repo": p["repo"], "source": p["source"], "at": p["at"], "whole": true }))
    }).collect();
    for (id, at) in deleted {
        let Some((kind, words)) = [("image", IMAGE_ID_PREFIX), ("video", VIDEO_ID_PREFIX), ("", "custom_")].iter().find_map(|(k, p)| id.strip_prefix(p).map(|w| (*k, w))) else { continue };
        if known.contains(id) || here.contains(id) || words.is_empty() { continue; }
        let model = words.strip_prefix("civitai_").and_then(|w| w.split('_').next()).filter(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()));
        let name = match model { Some(n) => format!("CivitAI {n}"), None => words.replace('_', " ").trim_end_matches(" gguf").to_string() };
        let find = match model { Some(n) => format!("https://civitai.com/models/{n}"), None => name.clone() };
        l.push(json!({ "id": id, "name": name, "kind": kind, "at": at, "find": find, "whole": false }));
    }
    l.sort_by_key(|p| std::cmp::Reverse(p["at"].as_i64().unwrap_or(0)));
    l
}

#[tauri::command]
pub async fn hub_bin(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    let here = STORE.read().unwrap_or_else(|e| e.into_inner()).iter().map(|m| m.id.clone()).collect();
    Ok(in_bin(&crate::providers::read_prefs(), &crate::sync::read_tombstones(&ctrl), &here))
}

/// Back from the bin, as it was.
#[tauri::command]
pub async fn hub_restore(id: String) -> Result<Value, String> {
    let entry = crate::providers::read_prefs().into_iter().find(|p| p["id"] == format!("{BIN}{id}") && p["deleted"] != true).ok_or("Questo modello non è più tra gli eliminati.")?;
    let mut m: CustomModel = serde_json::from_value(entry["model"].clone()).map_err(|_| "I dati di questo modello non si leggono più: cercalo di nuovo in Esplora.")?;
    m.added_ts = chrono::Utc::now().timestamp_millis(); // newer than when it was taken away: the other devices put it back too
    {
        let mut l = STORE.write().unwrap_or_else(|e| e.into_inner());
        l.retain(|x| x.id != m.id);
        l.push(m);
    }
    save()?;
    crate::providers::put_pref(json!({ "id": format!("{BIN}{id}"), "deleted": true }))?;
    Ok(json!({"models": crate::catalog::all_models()}))
}

/// Not even in the bin.
#[tauri::command]
pub async fn hub_forget(id: String) -> Result<(), String> {
    crate::providers::put_pref(json!({ "id": format!("{BIN}{id}"), "deleted": true }))
}

#[tauri::command]
pub async fn hub_remove(id: String, bin: Option<bool>, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    {
        let st = ctrl.inner.lock().await;
        if st.snapshot.active_model_id == id && (st.snapshot.is_running || st.snapshot.is_starting) {
            return Err("Questo modello è acceso adesso: spegnilo prima di toglierlo.".into());
        }
    }
    if let Some(m) = ctrl.media_slot() {
        let st = m.inner.lock().await;
        if st.snapshot.active_model_id == id && (st.snapshot.is_running || st.snapshot.is_starting) {
            return Err("Questo modello è acceso adesso: spegnilo prima di toglierlo.".into());
        }
    }
    if let Some(m) = custom_spec(&id).filter(|_| bin != Some(false)) { to_bin(&m)?; }
    STORE.write().unwrap_or_else(|e| e.into_inner()).retain(|m| m.id != id);
    save()?;
    crate::sync::add_tombstone(&ctrl, &id);
    Ok(json!({"models": crate::catalog::all_models()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_a_link_to_a_lora_leads() {
        let p = |u: &str| hf_place(u).map(|(r, f, d)| format!("{r}|{f}|{d}")).unwrap_or_default();
        for u in ["https://huggingface.co/a-b/c.d", "huggingface.co/a-b/c.d/", "https://hf.co/a-b/c.d?x=1", "a-b/c.d", "https://huggingface.co/a-b/c.d/tree/main", "https://huggingface.co/a-b/c.d#use"] { assert_eq!(p(u), "a-b/c.d||", "{u}"); }
        assert_eq!(p("https://huggingface.co/a/b/blob/main/x/y%20(1).safetensors?download=true"), "a/b|x/y (1).safetensors|");
        assert_eq!(p("a/b::x/y.safetensors"), "a/b|x/y.safetensors|");
        assert_eq!(p("https://huggingface.co/a/b/tree/main/style"), "a/b||style");
        for u in ["https://example.com/a/b", "example.com/a", "civitai.com/models/12", "12", "https://huggingface.co/a", "two words/x"] { assert_eq!(p(u), "", "{u}"); }
    }

    #[test]
    fn what_is_not_a_model_is_told_apart() {
        let none: &[&str] = &[];
        for (id, tags, files, is) in [
            ("a/Moon-XL", none, &["moon.safetensors", "README.md"][..], ""), ("a/Moon-GGUF", none, &["moon-Q4.gguf"], ""), ("a/Moon_noVAE", none, &["Moon_noVAE.safetensors"], ""),
            ("a/Moon", none, &["model_index.json", "vae/diffusion_pytorch_model.safetensors", "transformer/diffusion_pytorch_model.safetensors", "text_encoder/model.safetensors"], ""),
            ("a/Moon", none, &["split_files/diffusion_models/moon.safetensors", "split_files/vae/moon_vae.safetensors", "split_files/loras/moon_lora.safetensors"], "both"),
            ("a/night-style", &["base_model:x/Moon", "base_model:adapter:x/Moon"], &["night.safetensors"], "maybe"), ("a/Night-LoRA", none, &["night.safetensors"], "lora"), ("a/night", none, &["pytorch_lora_weights.safetensors"], "lora"),
            ("a/night", &["lora", "base_model:x/Moon"], &["night.safetensors"], "maybe"), ("a/night", &["base_model:adapter:x/Moon"], &["night.safetensors", "night_lora.safetensors"], "lora"), ("a/Moon-merge", &["lora"], &["moon.safetensors"], ""), ("a/Explorations", none, &["x.safetensors"], ""),
            ("a/turbo", &["base_model:adapter:x/Moon"], &["turbo-int8.gguf", "turbo-lora-r64.safetensors"], "both"),
            ("a/controlnet-pose", none, &["diffusion_pytorch_model.safetensors"], "controlnet"), ("a/IP-Adapter-Face", none, &["ip-adapter-face_sd15.bin"], "adapter"), ("a/Moon-CrispVAE", none, &["moon_crispvae_bf16.safetensors"], "vae"),
            ("a/Moon_Upscaler4x", none, &["up.safetensors"], "upscaler"), ("a/Gemma4-for-Moon", none, &["gemma4_12b_bf16.safetensors"], "encoder"),
        ] { assert_eq!(add_on(id, tags, files), is, "{id} {files:?}"); }
        assert_eq!(lora_for("a/x", &["lora", "base_model:black-forest-labs/FLUX.2-klein-9B", "base_model:adapter:black-forest-labs/FLUX.2-klein-9B"]).0, "flux2_klein9b");
        assert_eq!(lora_for("a/x", &["base_model:adapter:someone/Moon-XQ"]), ("".into(), display_name("someone/Moon-XQ")));
    }

    #[test]
    fn the_loras_of_a_page() {
        let of = |l: &[(&str, u64)], d: &str| loras_among(&json!(l.iter().map(|(p, n)| json!({ "path": p, "size": 130, "lfs": { "size": n } })).collect::<Vec<_>>()), d).into_iter().map(|x| x.0).collect::<Vec<_>>();
        // whole models next to the LoRAs, and what is left of the training
        assert_eq!(of(&[("v0.9-lora-r128.safetensors", 7e8 as u64), ("v0.10-lora-r128.safetensors", 7e8 as u64), ("v0.10-int8.safetensors", 7e9 as u64), ("transformer/diffusion_pytorch_model.safetensors", 7e9 as u64), ("peft/adapter_model.safetensors", 7e8 as u64), ("x.gguf", 7e8 as u64)], ""), ["v0.10-lora-r128.safetensors", "v0.9-lora-r128.safetensors"]);
        // a pair is one
        assert_eq!(of(&[("orbit_low_noise.safetensors", 153_000_000), ("orbit_high_noise.safetensors", 153_000_000), ("only_low_noise.safetensors", 153_000_000)], ""), ["orbit_high_noise.safetensors", "only_low_noise.safetensors"]);
        assert_eq!(of(&[("pytorch_lora_weights.safetensors", 325_000_000), ("pytorch_lora_weights.comfyui.safetensors", 325_000_000)], ""), ["pytorch_lora_weights.comfyui.safetensors", "pytorch_lora_weights.safetensors"]);
        assert_eq!(of(&[("a/x.safetensors", 200_000), ("b/y.safetensors", 200_000), ("b/small.safetensors", 90)], "b"), ["b/y.safetensors"]);
    }

    #[test]
    fn words_to_write_for_a_lora() {
        for (v, is) in [(json!("pixel art"), "pixel art"), (json!(["a", "b"]), "a"), (json!(null), ""), (json!("None"), ""), (json!("<lora:x:1> y"), ""), (json!("a very long sentence that is an example of all that one could ask to the model"), "")] { assert_eq!(lora_words(Some(&v)), is, "{v}"); }
    }


    #[test]
    fn what_was_taken_away_is_in_the_bin() {
        let m = CustomModel { id: "custom_a_nuovo_gguf".into(), name: "Nuovo".into(), repo: "a/Nuovo-GGUF".into(), ..Default::default() };
        let prefs = [
            json!({ "id": "gone:custom_a_nuovo_gguf", "name": "Nuovo", "kind": "", "repo": "a/Nuovo-GGUF", "source": "", "at": 50, "model": m }),
            json!({ "id": "gone:custom_rimesso", "at": 60, "deleted": true }),
            json!({ "id": "gone:custom_di_nuovo_qui", "name": "Qui", "at": 70, "model": m }),
            json!({ "id": "hidden:qwen4", "hidden": true }),
        ];
        let deleted = [("custom_a_nuovo_gguf", 50), ("custom_rimesso", 60), ("custom_unsloth_qwen3_8b_gguf", 90), ("customimg_civitai_12345_flux", 20), ("gal:foto.png", 99), ("c-17", 98)].iter().map(|(a, b)| (a.to_string(), *b as i64)).collect();
        let l = in_bin(&prefs, &deleted, &["custom_di_nuovo_qui".to_string()].into());
        let seen: Vec<(&str, &str, bool)> = l.iter().map(|v| (v["name"].as_str().unwrap(), v["kind"].as_str().unwrap(), v["whole"] == true)).collect();
        assert_eq!(seen, [("unsloth qwen3 8b", "", false), ("Nuovo", "", true), ("CivitAI 12345", "image", false)]);
        assert_eq!(l[2]["find"], "https://civitai.com/models/12345");
        assert!(l.iter().all(|v| v.get("model").is_none()), "the page needs only what it shows");
        let back: CustomModel = serde_json::from_value(prefs[0]["model"].clone()).unwrap();
        assert_eq!((back.id, back.repo), (m.id, m.repo));
    }

    /// Network: the real MiniMax H3 bundle from Hugging Face is no longer filed as "Diffusers".
    /// What the app would set up for many picture and video models (MEDIA_LIST = file with one repo per line,
    /// MEDIA_SHARD = "0/4", MEDIA_OUT = JSON lines).
    #[tokio::test]
    #[ignore = "network"]
    async fn live_media_many() {
        let list = std::fs::read_to_string(std::env::var("MEDIA_LIST").expect("MEDIA_LIST")).unwrap();
        let shard = std::env::var("MEDIA_SHARD").unwrap_or("0/1".into());
        let (n, of) = shard.split_once('/').map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())).unwrap();
        let mut out = std::fs::File::create(std::env::var("MEDIA_OUT").expect("MEDIA_OUT")).unwrap();
        for (i, repo) in list.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate() {
            if i % of != n {
                continue;
            }
            let v = match tokio::time::timeout(std::time::Duration::from_secs(60), inspect_hf_media(repo, None, "")).await {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => json!({ "error": e }),
                Err(_) => json!({ "error": "oltre 60 secondi" }),
            };
            use std::io::Write;
            writeln!(out, "{}", json!({ "repo": repo, "r": v })).unwrap();
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_minimax_bundle_inspection() {
        let d = inspect_hf_media("MobiusDevelopment/MiniMax-H3-Uncensored-Q4_K_M", None, "").await.unwrap();
        println!("{}", serde_json::to_string_pretty(&json!({"arch": d["arch"], "backend": d["backend"], "packaging": d["packaging"], "defaultFile": d["defaultFile"], "companions": d["companions"], "defaults": d["defaults"]})).unwrap());
        assert_eq!(d["arch"], "minimax_h3");
        assert_eq!(d["backend"], "comfyui");
        assert_eq!(d["defaultFile"], "minimax_h3_fl2va_pruned-Q4_K_M.gguf");
    }

    #[test]
    fn older_models_get_the_better_settings() {
        let model = |arch: &str, name: &str, d: Value| -> CustomModel {
            let mut m: CustomModel = serde_json::from_value(json!({"id": "x", "name": name, "repo": format!("someone/{name}"), "quants": [], "file": "model.safetensors", "kind": "image", "arch": arch})).unwrap();
            m.media_spec = Some(json!({"defaults": d}));
            m
        };
        let mut m = model("flux_dev", "FLUX.1-Kontext-dev", json!({"steps": 24, "cfg": 3.5, "triggerWords": ["zkw"]}));
        assert!(fresh_defaults(&mut m));
        let d = m.media_spec.clone().unwrap()["defaults"].clone();
        assert_eq!((&d["steps"], &d["cfg"], &d["triggerWords"]), (&json!(20), &json!(2.5), &json!(["zkw"])));
        assert!(!fresh_defaults(&mut m), "once");
        // distilled, but only its file says so
        let mut m = model("z_image", "plain-name", json!({"steps": 8, "cfg": 1.0, "distilled": true}));
        assert!(fresh_defaults(&mut m));
        assert_eq!(m.media_spec.unwrap()["defaults"]["steps"], 8);
    }

    #[test]
    fn the_quick_version_next_to_the_whole_one() {
        let v = |f: &str| -> MediaVariant { serde_json::from_value(json!({"name": f, "file": f, "size": 1, "packaging": "unet", "dtype": "bf16"})).unwrap() };
        let both = [v("diffusion_models/flux-2-klein-4b.safetensors"), v("diffusion_models/flux-2-klein-base-4b.safetensors")];
        let of = |f: &str| own_defaults("flux2_klein4b", "Comfy-Org/flux2-klein-4B", f, &both, &[]).map(|d| (d.steps, d.cfg));
        assert_eq!((of(&both[0].file), of(&both[1].file)), (Some((4, 1.0)), Some((20, 5.0))));
        assert!(own_defaults("krea2", "x/krea2", "krea2-Q4.gguf", &[v("krea2-Q4.gguf"), v("krea2-Q8.gguf")], &[]).is_none(), "one model in several sizes");
    }

    #[test]
    fn settings_of_the_makers() {
        let d = |a, n: &str| { let d = crate::media_meta::default_params_for(a, n, vec![]); (d.steps, d.cfg, d.width) };
        assert_eq!(d("hunyuan_video", "hunyuan_video_720"), (20, 6.0, 848));
        assert_eq!(d("flux3", "flux3-image-klein-base-int8"), (50, 3.5, 1024));
        assert_eq!(d("flux3", "flux3-image-klein-int8"), (16, 1.0, 1024));
        assert_eq!(d("qwen_image", "qwen_image_edit_2511"), (40, 4.0, 1024));
        assert_eq!(d("qwen_image", "Qwen-Image-Edit-2511-Lightning-4steps"), (8, 1.0, 1328));
        assert_eq!(d("qwen_image21", "qwen-image-2.1").2, 2048);
    }

    #[test]
    fn patch_files_are_not_versions() {
        assert!(is_patch_file("patch-unsloth-Q2/patch-unsloth-Q2_2/Huihui-DeepSeek-V4.1-Flash-1017-patch-Q2-2-3.gguf"));
        assert!(is_patch_file("unsloth/patch-UD-IQ1_S/DeepSeek-V4.1-Flash-1017-UD-IQ1_S-patch.gguf"));
        assert!(!is_patch_file("UD-IQ1_S/DeepSeek-V4.1-Flash-1017-UD-IQ1_S-00001-of-00005.gguf"));
        assert!(!is_patch_file("Qwen3-8B-Q4_K_M.gguf"));
        let tree = vec![
            json!({"type": "file", "path": "patch-unsloth-Q2/x-patch-Q2-1.gguf", "size": 3}),
            json!({"type": "file", "path": "UD-IQ1_S/m-UD-IQ1_S-00001-of-00002.gguf", "size": 5}),
            json!({"type": "file", "path": "UD-IQ1_S/m-UD-IQ1_S-00002-of-00002.gguf", "size": 5}),
        ];
        let (q, _) = group_files(&tree);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].size, 10);
    }

    #[test]
    fn uncensored_models_are_recognised() {
        assert!(is_uncensored("huihui-ai/Qwen3-30B-A3B-abliterated-GGUF", &[]));
        assert!(is_uncensored("x/Some-Model-GGUF", &["uncensored", "gguf"]));
        assert!(is_uncensored("x/Dolphin3.0-Llama3.1-8B-GGUF", &[]));
        assert!(!is_uncensored("Qwen/Qwen3-8B-GGUF", &["gguf", "text-generation"]));
    }

    #[test]
    fn auto_engine_picks_the_fastest_that_fits() {
        let g = 1024u64.pow(3);
        let q = |n: &str, gb: f64| Quant { name: n.into(), size: (gb * g as f64) as u64, files: vec![format!("{n}.gguf")] };
        // Qwen4-35B-A3B Uncensored: no version fits a 22.5 GB L4 with room for context
        let qwen = vec![q("IQ2_XXS", 21.6), q("IQ3_S", 29.0), q("Q4_K_M", 35.9), q("Q6_K", 50.4), q("Q8_0", 55.9)];
        assert_eq!(auto_engine(&qwen, &qwen, 22.5, host_ram_gib("L4"), true, "qwen4exp"), "freetoken");
        assert_eq!(auto_engine(&qwen, &qwen, 15.0, host_ram_gib("T4"), true, "qwen4exp"), "freetoken");
        assert_eq!(auto_engine(&qwen, &qwen, 22.5, host_ram_gib("L4"), true, "nemochonk"), "ram");
        // some version fits the GPU: all on the GPU first, even if the RAM would allow a bigger one
        assert_eq!(auto_engine(&qwen, &qwen, 40.0, host_ram_gib("A100"), true, "qwen4exp"), "gpu");
        let small = vec![q("Q2_K", 8.0), q("Q8_0", 21.0)];
        assert_eq!(auto_engine(&small, &small, 15.0, host_ram_gib("T4"), true, "gpt-oss"), "gpu");
        // a dense model never goes to RAM
        assert_eq!(auto_engine(&qwen, &qwen, 22.5, host_ram_gib("L4"), false, "llama"), "gpu");
        // Strata's own NemoChonk files: the bigger one wherever GPU and RAM hold it
        assert_eq!(strata_nemo(22.5, host_ram_gib("L4")), Some(("Ultra", 47.22)));
        assert_eq!(strata_nemo(22.5, 32.0), Some(("Compact", 35.53)));
        assert_eq!(strata_nemo(15.0, 12.7), None);
        // with its 10.7 GB of Engram in RAM, the 2-bit versions fit the L4 and the T4: all on the GPU first
        let less = vec![q("IQ2_XXS", 10.9), q("IQ3_S", 18.3), q("Q4_K_M", 23.0), q("Q6_K", 32.4), q("Q8_0", 36.0)];
        assert_eq!(auto_engine(&qwen, &less, 22.5, host_ram_gib("L4"), true, "qwen4exp"), "gpu");
        assert_eq!(auto_engine(&qwen, &less, 15.0, host_ram_gib("T4"), true, "qwen4exp"), "gpu");
    }

    #[test]
    fn use_ram_lets_big_moe_fit_small_gpus() {
        let gib = 1024u64.pow(3);
        let qs: Vec<Quant> = [("Q2_K", 28u64), ("Q4_K_M", 46), ("Q8_0", 80)]
            .iter()
            .map(|(n, g)| Quant { name: n.to_string(), files: vec![format!("{n}.gguf")], size: g * gib })
            .collect();
        // GPU only: nothing fits a T4 or an L4
        assert!(pick_quant(&qs, 15.0).is_none());
        let only_gpu = excluded_gpus(&qs, false);
        assert!(only_gpu.contains(&"T4".to_string()) && only_gpu.contains(&"L4".to_string()));
        // GPU + High-RAM machine: the T4 takes Q4_K_M (11 GB GPU budget + 44 GB RAM), the L4 too
        assert_eq!(pick_quant_ram(&qs, 15.0, host_ram_gib("T4")).map(|q| q.name.as_str()), Some("Q4_K_M"));
        assert_eq!(pick_quant_ram(&qs, 22.5, host_ram_gib("L4")).map(|q| q.name.as_str()), Some("Q4_K_M"));
        assert!(excluded_gpus(&qs, true).is_empty());
        // a Standard T4 (12.7 GB RAM) has almost no room for experts
        assert!(pick_quant_ram(&qs, 15.0, 12.7).is_none());
        // FreeToken: every expert in RAM, so on a T4 (44 GB of RAM for experts) a 49.7 GB file is too big,
        // while llama.cpp + RAM (the fallback) still runs it
        let big = vec![Quant { name: "MXFP4_MOE".into(), files: vec!["m.gguf".into()], size: (49.7 * gib as f64) as u64 }];
        assert!(pick_quant_freetoken(&big, 15.0, host_ram_gib("T4")).is_none());
        assert!(pick_quant_ram(&big, 15.0, host_ram_gib("T4")).is_some());
        assert_eq!(pick_quant_freetoken(&qs, 40.0, host_ram_gib("A100")).map(|q| q.name.as_str()), Some("Q8_0"));
    }

    fn f(path: &str, gib: f64) -> Value {
        json!({"type": "file", "path": path, "size": 100, "lfs": {"size": (gib * 1024f64.powi(3)) as u64}})
    }

    fn sf(path: &str, gib: f64) -> Value {
        json!({"type": "file", "path": path, "size": 100, "lfs": {"size": (gib * 1024f64.powi(3)) as u64}})
    }

    #[test]
    fn image_candidates_keep_only_full_checkpoints() {
        let tree = vec![
            sf("dreamshaper_8.safetensors", 2.0),
            sf("dreamshaper_8_pruned.safetensors", 4.0),
            sf("vae/diffusion_pytorch_model.safetensors", 0.3),
            sf("unet/diffusion_pytorch_model.safetensors", 3.4),
            sf("model.safetensors", 1.2),
            sf("sdxl_vae.safetensors", 0.3),
            sf("detail_lora.safetensors", 1.1),
            sf("checkpoints/other.safetensors", 6.5),
            sf("flux1-dev.safetensors", 23.0),
            sf("tiny.safetensors", 0.2),
            sf("README.md", 0.0),
        ];
        let c = image_candidates(&tree);
        let names: Vec<&str> = c.iter().map(|(f, _)| f.as_str()).collect();
        assert_eq!(names, vec!["dreamshaper_8.safetensors", "dreamshaper_8_pruned.safetensors", "checkpoints/other.safetensors"]);
    }

    #[test]
    fn image_arch_detection() {
        let gib = 1024u64.pow(3);
        let sdxl = json!({"id": "a/b", "tags": ["diffusers", "stable-diffusion-xl", "text-to-image"]});
        assert_eq!(image_arch(&sdxl, "m.safetensors", 7 * gib), ("sdxl", None));
        let sd15 = json!({"id": "a/b", "tags": ["stable-diffusion", "text-to-image"]});
        assert_eq!(image_arch(&sd15, "m.safetensors", 2 * gib), ("sd15", None));
        let plain = json!({"id": "a/b", "tags": []});
        assert_eq!(image_arch(&plain, "m.safetensors", 2 * gib).0, "sd15");
        assert_eq!(image_arch(&plain, "m.safetensors", 6 * gib).0, "sdxl");
        assert_eq!(image_arch(&plain, "Illustrious-v1.safetensors", 2 * gib).0, "sdxl");
        let flux = json!({"id": "black-forest-labs/FLUX.1-dev", "tags": ["flux"]});
        assert!(image_arch(&flux, "flux1-dev.safetensors", 12 * gib).1.is_some());
    }

    #[test]
    fn image_models_keep_their_kind() {
        let m = CustomModel { id: "customimg_x".into(), name: "X".into(), repo: "a/b".into(), kind: "image".into(), file: "x.safetensors".into(), arch: "sdxl".into(), ..Default::default() };
        let o = to_option(&m);
        assert_eq!(o.category, ModelCategory::Image);
        assert_eq!(o.image_model_env, "checkpoint");
        assert!(o.excluded_gpus.is_empty());
        let j: serde_json::Value = serde_json::from_str(&checkpoint_json(&m)).unwrap();
        assert_eq!(j["file"], "x.safetensors");
        // an old catalogue entry without the new fields still loads as a chat model
        let old: CustomModel = serde_json::from_str(r#"{"id":"custom_a","name":"A","repo":"u/a","quants":[]}"#).unwrap();
        assert_eq!(old.kind, "");
        // universal video & flux custom models map to custom_media + excluded GPUs
        let vid = CustomModel {
            id: "customvid_wan".into(),
            name: "Wan 2.1 I2V".into(),
            repo: "Wan-AI/Wan2.1-I2V".into(),
            kind: "video".into(),
            arch: "wan_i2v".into(),
            source: "hf".into(),
            backend: "comfyui".into(),
            packaging: "unet".into(),
            file: "wan_i2v_fp8.safetensors".into(),
            media_spec: Some(json!({
                "perGpu": [
                    {"gpu": "T4", "fits": false},
                    {"gpu": "L4", "fits": true},
                    {"gpu": "A100", "fits": true}
                ]
            })),
            ..Default::default()
        };
        let vo = to_option(&vid);
        assert_eq!(vo.category, ModelCategory::Video);
        assert_eq!(vo.image_model_env, "custom_media");
        assert!(vo.gpu_incompatible("T4") && !vo.gpu_incompatible("L4"));
        let cmj: serde_json::Value = serde_json::from_str(&custom_media_json(&vid)).unwrap();
        assert_eq!(cmj["arch"], "wan_i2v");
        assert_eq!(cmj["backend"], "comfyui");
    }

    #[test]
    fn groups_split_files_and_mmproj() {
        let tree = vec![
            f("Qwen3-32B-Q4_K_M.gguf", 19.8),
            f("Qwen3-32B-Q4_1.gguf", 20.5),
            f("Qwen3-32B-Q8_0-00001-of-00002.gguf", 17.0),
            f("Qwen3-32B-Q8_0-00002-of-00002.gguf", 17.0),
            f("UD-Q2_K_XL/Qwen3-32B-UD-Q2_K_XL.gguf", 12.0),
            f("Qwen3-32B-BF16-00001-of-00002.gguf", 32.0),
            f("Qwen3-32B-BF16-00002-of-00002.gguf", 32.0),
            f("mmproj-BF16.gguf", 1.2),
            f("mmproj-F16.gguf", 1.2),
            json!({"type": "file", "path": "README.md", "size": 10}),
        ];
        let (q, mm) = group_files(&tree);
        let names: Vec<_> = q.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, vec!["UD-Q2_K_XL", "Q4_K_M", "Q4_1", "Q8_0", "BF16"]);
        assert_eq!(q[3].files.len(), 2);
        assert_eq!(mm.as_deref(), Some("mmproj-F16.gguf"));
        // T4: only the 12 GiB fits? budget 11 -> nothing; L4 budget 17 -> Q2; A100 budget 31 -> Q4_K_M (Q8 is 34)
        assert!(pick_quant(&q, 15.0).is_none());
        assert_eq!(pick_quant(&q, 22.5).unwrap().name, "UD-Q2_K_XL");
        assert_eq!(pick_quant(&q, 40.0).unwrap().name, "Q4_K_M");
        // H100 budget 63: Q8 (34) fits, BF16 (64) is skipped anyway
        assert_eq!(pick_quant(&q, 80.0).unwrap().name, "Q8_0");
        let o = to_option(&CustomModel { id: "custom_x".into(), name: "X".into(), repo: "a/b".into(), quants: q, ..Default::default() });
        assert!(o.gpu_incompatible("T4") && !o.gpu_incompatible("L4"));
    }

    #[test]
    fn split_files_must_be_complete() {
        let tree = vec![
            f("M-Q4_K_M.gguf", 30.0),
            f("M-Q4_K_M-00001-of-00002.gguf", 20.0),
            f("M-Q4_K_M-00002-of-00002.gguf", 10.0),
            f("M-Q8_0-00001-of-00003.gguf", 20.0),
            f("M-LoRA.gguf", 0.1),
            f("M-MTP-draft.gguf", 1.0),
        ];
        let (q, _) = group_files(&tree);
        assert_eq!(q.iter().map(|x| x.files.len()).collect::<Vec<_>>(), vec![1, 2], "{q:?}");
        // small versions of a model whose own name has such a word stay
        let (q, _) = group_files(&[f("M-MTP-Q2_K.gguf", 5.0), f("M-MTP-BF16.gguf", 60.0), f("mtp-M-Q4_0.gguf", 1.0)]);
        assert_eq!(q.len(), 2, "{q:?}");
        let (q, _) = group_files(&[f("M-Q2_K.gguf", 35.0), f("mtp-M-Q4_0.gguf", 2.0), f("DFlash2/M-DFlash2-Q4_K_M.gguf", 0.6)]);
        assert_eq!(q.len(), 1, "{q:?}");
        // the Engram tables beside the versions are not one of them, however big; a model with that name stays
        let (q, _) = group_files(&[f("D-IQ1_S-00001-of-00002.gguf", 0.1), f("D-IQ1_S-00002-of-00002.gguf", 97.0), f("D-Engram-IQ4_NL.gguf", 103.0), f("dspark-D-MXFP4.gguf", 8.0)]);
        assert_eq!(q.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["IQ1_S"]);
        assert_eq!(group_files(&[f("X-Engram-Q4_K_M.gguf", 9.0), f("X-Engram-Q8_0.gguf", 16.0)]).0.len(), 2);
        // the last part is the table shared by all versions
        let shared = vec![
            f("M-IQ2_S-00001-of-00002.gguf", 12.0),
            f("ngram/M-ngram-BF16.gguf", 38.0),
            f("ngram/M-ngram-Q8_0.gguf", 20.0),
        ];
        let (q, _) = group_files(&shared);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].files, vec!["M-IQ2_S-00001-of-00002.gguf", "ngram/M-ngram-Q8_0.gguf"]);
        assert_eq!(q[0].size, 32 * 1024u64.pow(3));
    }

    #[test]
    fn repo_and_labels() {
        assert_eq!(valid_repo("https://huggingface.co/unsloth/Qwen3-8B-GGUF/tree/main").unwrap(), "unsloth/Qwen3-8B-GGUF");
        assert!(valid_repo("solo-nome").is_err());
        assert_eq!(quant_label("gemma-3-27b-it-IQ4_XS"), "IQ4_XS");
        assert_eq!(quant_label("Q5_K_M/model"), "Q5_K_M");
        assert_eq!(slug("unsloth/Qwen3-8B-GGUF"), "custom_unsloth_qwen3_8b_gguf");
        assert_eq!(display_name("unsloth/Qwen3-8B-GGUF"), "Qwen3-8B");
    }

    #[test]
    fn vision_llm_detection_and_unsynced_model_fallback() {
        assert!(looks_like_vision_llm(&json!({"pipeline_tag": "image-text-to-text"}), "bartowski/Qwen2.5-VL-7B-GGUF"));
        assert!(looks_like_vision_llm(&json!({"pipeline_tag": "text-generation"}), "bartowski/google_gemma-3-12b-it-GGUF"));
        assert!(looks_like_vision_llm(&json!({"pipeline_tag": "text-generation"}), "unsloth/Mistral-Small-3.1-24B-Instruct-2503-GGUF"));
        assert!(!looks_like_vision_llm(&json!({"pipeline_tag": "text-generation"}), "unsloth/Qwen3-8B-GGUF"));

        let vid_fb = crate::catalog::model_by_id("customvid_wan_ai_wan2_1_t2v");
        assert_eq!(vid_fb.category, ModelCategory::Video);
        assert_eq!(vid_fb.image_model_env, "custom_media");

        let img_fb = crate::catalog::model_by_id("customimg_flux_dev");
        assert_eq!(img_fb.category, ModelCategory::Image);

        let llm_fb = crate::catalog::model_by_id("custom_unsloth_qwen3_8b_gguf");
        assert_eq!(llm_fb.category, ModelCategory::Llm);
    }
}
