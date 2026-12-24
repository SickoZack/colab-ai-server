use serde::{Deserialize, Serialize};

/// Key that protects the user's GPU servers (LLM API, image/video API). Generated on first start and
/// shared by all the user's devices through the synced preferences (`prefs.json`, id "server_key").
/// The oldest key wins the sync (`updatedAt` decreases with age), so devices always converge on one key.
static KEY_DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
static KEY_CACHE: std::sync::Mutex<(Option<std::time::SystemTime>, String)> = std::sync::Mutex::new((None, String::new()));
const KEY_PREF: &str = "server_key";
const KEY_EPOCH_MS: i64 = 8_000_000_000_000;

fn read_key(dir: &std::path::Path) -> Option<String> {
    key_in(&crate::storage::read_list(&dir.join("prefs.json")))
}

fn key_in(prefs: &[serde_json::Value]) -> Option<String> {
    prefs
        .iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(KEY_PREF) && !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false))
        .and_then(|e| e.get("key").and_then(|v| v.as_str()))
        .filter(|k| k.len() >= 24)
        .map(String::from)
}

/// Loads (or creates, on the very first start) the server key in `dir`.
pub fn init_api_key(dir: &std::path::Path) {
    let _ = KEY_DIR.set(dir.to_path_buf());
    if read_key(dir).is_some() {
        return;
    }
    use rand::Rng;
    let bytes: [u8; 24] = rand::thread_rng().gen();
    let key = format!("sk-colab-{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let now = chrono::Utc::now().timestamp_millis();
    let _ = crate::storage::update_list(&dir.join("prefs.json"), |prefs| {
        if key_in(prefs).is_none() {
            prefs.retain(|e| e["id"] != KEY_PREF);
            prefs.push(serde_json::json!({"id": KEY_PREF, "key": key, "createdAt": now, "updatedAt": KEY_EPOCH_MS - now}));
        }
        Ok(())
    });
}

/// The current server key (re-read when the synced preferences change).
pub fn api_key() -> String {
    let Some(dir) = KEY_DIR.get() else {
        return std::env::var("COLAB_SERVER_KEY").unwrap_or_default();
    };
    let mtime = std::fs::metadata(dir.join("prefs.json")).and_then(|m| m.modified()).ok();
    let mut c = KEY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.0 != mtime || c.1.is_empty() {
        if let Some(k) = read_key(dir) {
            *c = (mtime, k);
        }
    }
    c.1.clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModelCategory {
    Llm,
    Image,
    Video,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelOption {
    pub id: String,
    pub label: String,
    pub badge_tag: String,
    pub category: ModelCategory,
    pub alias: String,
    pub image_model_env: String,
    pub no_t4: bool,
    pub requires_civitai: bool,
    pub supports_civitai_optional: bool,
    pub timeout_sec: u64,
    /// GPUs this model does not fit on (user-added models: computed from the GGUF sizes)
    #[serde(default)]
    pub excluded_gpus: Vec<String>,
    /// True when the model loads a vision encoder (`mmproj`) and accepts images in chat.
    #[serde(default)]
    pub supports_vision: bool,
    /// Which LoRAs this model accepts (see media_meta::lora_base_from_text); empty for LLMs
    #[serde(default)]
    pub lora_base: String,
}

impl AiModelOption {
    pub fn is_llm(&self) -> bool {
        self.category == ModelCategory::Llm
    }
    pub fn is_image_or_video(&self) -> bool {
        self.category != ModelCategory::Llm
    }
    /// True when this model cannot run on the given Colab accelerator.
    pub fn gpu_incompatible(&self, accel: &str) -> bool {
        (self.no_t4 && accel.eq_ignore_ascii_case("T4"))
            || self.excluded_gpus.iter().any(|g| g.eq_ignore_ascii_case(accel))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuOption {
    /// Its name for the page, which remembers the choice: the place in the list changes
    pub id: String,
    pub label: String,
    pub gpus: Vec<String>,
    pub parallel: bool,
    /// "Scelgo io": the user decides about each GPU that arrives
    #[serde(default)]
    pub choose: bool,
    /// `Some(true)` = force High-RAM (`shape=hm`), `Some(false)` = force Standard RAM, `None` = try High-RAM then fallback.
    #[serde(default)]
    pub high_mem: Option<bool>,
}

pub fn gpu_rank(acc: &str) -> usize {
    match acc.to_uppercase().as_str() {
        "B200" => 0,
        "G4" => 1,
        "H100" => 2,
        "A100" => 3,
        "L4" => 4,
        "V100" => 5,
        "T4" => 6,
        _ => 99,
    }
}

/// Chats a model answers at the same time on this GPU, unless the user chose a number: same tiers as
/// `parallel_slots_for` in remote_start.py. For the engines that do not say it (FreeToken).
pub fn chats_on(acc: &str) -> usize {
    match acc.to_uppercase().as_str() {
        "T4" | "V100" => 2,
        "L4" => 3,
        _ => 4,
    }
}

pub fn builtin_models() -> Vec<AiModelOption> {
    vec![
        AiModelOption {
            id: "qwen4".into(),
            label: "LLM · Qwen4-35B-A3B MoE (Contesto 512k/1M + MTP)".into(),
            badge_tag: "LLM · QWEN4 35B".into(),
            category: ModelCategory::Llm,
            alias: "qwen4-35b-a3b".into(),
            image_model_env: String::new(),
            no_t4: false,
            requires_civitai: false,
            supports_civitai_optional: false,
            timeout_sec: 1800,
            excluded_gpus: vec![],
            supports_vision: true,
            lora_base: String::new(),
        },
    ]
}

pub fn all_gpus() -> Vec<GpuOption> {
    vec![
        GpuOption {
            id: "auto".into(),
            label: "Auto (migliore disponibile)".into(),
            gpus: vec!["B200".into(), "G4".into(), "H100".into(), "A100".into(), "L4".into(), "V100".into(), "T4".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "together".into(),
            label: "Auto parallelo (tutte insieme)".into(),
            gpus: vec!["B200".into(), "G4".into(), "H100".into(), "A100".into(), "L4".into(), "V100".into(), "T4".into()],
            parallel: true,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "choose".into(),
            label: "Scelgo io · mostra cosa si libera".into(),
            gpus: vec!["B200".into(), "G4".into(), "H100".into(), "A100".into(), "L4".into(), "V100".into(), "T4".into()],
            parallel: true,
            choose: true,
            high_mem: None,
        },
        GpuOption {
            id: "fast".into(),
            label: "Auto veloce (L4 → T4)".into(),
            gpus: vec!["L4".into(), "T4".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "B200".into(),
            label: "B200 (180 GB VRAM)".into(),
            gpus: vec!["B200".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "G4".into(),
            label: "G4 (96 GB VRAM · RTX PRO 6000)".into(),
            gpus: vec!["G4".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "H100".into(),
            label: "H100 (80 GB VRAM)".into(),
            gpus: vec!["H100".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "A100-80".into(),
            label: "A100 80 GB (High-RAM)".into(),
            gpus: vec!["A100".into()],
            parallel: false,
            choose: false,
            high_mem: Some(true),
        },
        GpuOption {
            id: "A100-40".into(),
            label: "A100 40 GB (Standard)".into(),
            gpus: vec!["A100".into()],
            parallel: false,
            choose: false,
            high_mem: Some(false),
        },
        GpuOption {
            id: "L4".into(),
            label: "L4 (24 GB VRAM)".into(),
            gpus: vec!["L4".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "V100".into(),
            label: "V100 (16 GB VRAM)".into(),
            gpus: vec!["V100".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
        GpuOption {
            id: "T4".into(),
            label: "T4 (16 GB VRAM · ottimizzata)".into(),
            gpus: vec!["T4".into()],
            parallel: false,
            choose: false,
            high_mem: None,
        },
    ]
}

/// Built-in models followed by the ones the user added from the model browser (hub.rs).
pub fn all_models() -> Vec<AiModelOption> {
    let mut v = builtin_models();
    let mut custom_llms = Vec::new();
    let mut custom_imgs = Vec::new();
    let mut custom_vids = Vec::new();
    for m in crate::hub::custom_models() {
        match m.category {
            ModelCategory::Llm => custom_llms.push(m),
            ModelCategory::Image => custom_imgs.push(m),
            ModelCategory::Video => custom_vids.push(m),
        }
    }
    let llm_at = v.iter().rposition(|m| m.category == ModelCategory::Llm).map(|i| i + 1).unwrap_or(0);
    v.splice(llm_at..llm_at, custom_llms);
    let img_at = v.iter().rposition(|m| m.category == ModelCategory::Image).map(|i| i + 1).unwrap_or(v.len());
    v.splice(img_at..img_at, custom_imgs);
    let vid_at = v.iter().rposition(|m| m.category == ModelCategory::Video).map(|i| i + 1).unwrap_or(v.len());
    v.splice(vid_at..vid_at, custom_vids);
    for m in v.iter_mut().filter(|m| m.lora_base.is_empty() && m.category != ModelCategory::Llm) {
        m.lora_base = crate::media_meta::model_lora_base(&m.image_model_env, "", &m.label).to_string();
    }
    v
}

/// The name of a language model alone, as its makers write it: "LLM · Qwen4-35B-A3B MoE (Contesto…)" → "Qwen4-35B-A3B".
/// `alias`: how the server or the provider calls it.
pub fn model_name(alias: &str) -> String {
    let label = all_models().into_iter().find(|m| m.is_llm() && m.alias == alias).map(|m| m.label).unwrap_or_else(|| alias.to_string());
    label.trim_start_matches("LLM · ").split(" (").next().unwrap_or("").trim_end_matches(" MoE").trim().to_string()
}

pub fn model_by_id(id: &str) -> AiModelOption {
    if let Some(m) = all_models().into_iter().find(|m| m.id == id) {
        return m;
    }
    // A model from "I miei modelli" running on the GPU but not saved on this device (added from the phone,
    // or removed meanwhile): keep its exact category (LLM / Image / Video), never mistaking it for qwen4.
    if let Some(slug) = id.strip_prefix(crate::hub::VIDEO_ID_PREFIX) {
        return crate::hub::to_option(&crate::hub::CustomModel {
            id: id.to_string(),
            name: slug.replace('_', " "),
            kind: "video".into(),
            arch: "wan_t2v".into(),
            ..Default::default()
        });
    }
    // An image/video engine running without a known model id (e.g. started by an older app version)
    if id == "comfyui" {
        return crate::hub::to_option(&crate::hub::CustomModel {
            id: id.to_string(),
            name: "Modello immagini".into(),
            kind: "image".into(),
            ..Default::default()
        });
    }
    if let Some(slug) = id.strip_prefix(crate::hub::IMAGE_ID_PREFIX) {
        return crate::hub::to_option(&crate::hub::CustomModel {
            id: id.to_string(),
            name: slug.replace('_', " "),
            kind: "image".into(),
            ..Default::default()
        });
    }
    if let Some(slug) = id.strip_prefix("custom_") {
        let mut m = crate::hub::to_option(&crate::hub::CustomModel {
            id: id.to_string(),
            name: slug.replace('_', " "),
            repo: String::new(),
            ..Default::default()
        });
        m.excluded_gpus.clear();
        return m;
    }
    all_models().remove(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareMetrics {
    pub vram_used_mb: Option<i64>,
    pub vram_total_mb: Option<i64>,
    pub gpu_util: Option<i64>,
    pub gpu_temp_c: Option<i64>,
    pub cpu_pct: Option<f64>,
    pub ram_used_gb: Option<f64>,
    pub ram_total_gb: Option<f64>,
    pub disk_used_gb: Option<f64>,
    pub disk_total_gb: Option<f64>,
    pub disk_pct: Option<f64>,
    #[serde(default)]
    pub disk_read_mbs: Option<f64>,
    #[serde(default)]
    pub disk_write_mbs: Option<f64>,
    #[serde(default)]
    pub disk_busy_pct: Option<f64>,
    pub gen_active: bool,
    pub gen_pct: i64,
    pub gen_stage: String,
    pub gen_eta_sec: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageInfo {
    pub balance: Option<f64>,
    pub rate: Option<f64>,
    pub active_assignments: Option<i64>,
    pub eligible_gpus: Vec<String>,
    #[serde(default)]
    pub ineligible_gpus: Vec<String>,
}

impl UsageInfo {
    pub fn summary_text(&self) -> String {
        match self.balance {
            None => "N/D".into(),
            Some(bal) => {
                let r = self
                    .rate
                    .map(|v| format!("{v:.2}/hr"))
                    .unwrap_or_else(|| "0.00/hr".into());
                let a = self.active_assignments.unwrap_or(0);
                format!("{bal:.2} unità · {r} · {a} attive")
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColabAssignment {
    pub endpoint: String,
    pub accelerator: String,
    pub shape: String,
    pub proxy_url: String,
    pub proxy_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub id: String,
    pub role: String,
    pub content: String,
    pub reasoning: String,
    pub is_streaming: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BadgeStyle {
    Idle,
    Warn,
    Running,
}

/// "Scelgo io": the search for a GPU as the page shows it (gpu_pick.rs). Times in milliseconds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuSearch {
    pub round: u32,
    pub since: i64,
    /// When it asks again (0: it is asking now)
    pub again: i64,
    pub tiles: Vec<GpuTile>,
    /// The one that has arrived: it is on, and waits for an answer until `until`
    pub arrived: String,
    pub size: String,
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuTile {
    pub gpu: String,
    /// "" not asked yet · "busy" · "error" (see `note`) · "free" nearly always free (T4) · "left" let go by the user
    pub state: String,
    pub note: String,
    pub at: i64,
    /// Requests on their way
    pub asking: i32,
    /// Given / asked in the last days, and units per hour from / to (0 = not known)
    pub given: u32,
    pub asked: u32,
    pub rate: (f64, f64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerSnapshot {
    pub is_signed_in: bool,
    pub is_running: bool,
    pub is_starting: bool,
    pub is_stopping: bool,
    pub selected_model_id: String,
    pub active_model_id: String,
    pub selected_gpu_index: usize,
    pub active_hardware: String,
    pub active_endpoint: String,
    pub active_url: String,
    pub active_ctx: i64,
    pub badge_text: String,
    pub badge_style: BadgeStyle,
    pub usage_summary: String,
    pub session_cost_text: String,
    pub stop_btn_label: String,
    pub metrics: HardwareMetrics,
    pub has_civitai_token: bool,
    pub has_hf_token: bool,
    pub reasoning_effort: String,
    /// The chats at work now (chat_runs.rs)
    pub chat_runs: Vec<crate::chat_runs::RunInfo>,
    /// How many chats the model in use answers at the same time; 0 = no model
    pub chat_places: usize,
    pub platform: String,
    pub has_dsh: bool,
    #[serde(default)]
    pub eligible_gpus: Vec<String>,
    #[serde(default)]
    pub ineligible_gpus: Vec<String>,
    #[serde(default)]
    pub gpu_search: Option<GpuSearch>,
}

impl Default for ServerSnapshot {
    fn default() -> Self {
        let platform = if cfg!(target_os = "android") {
            "android".into()
        } else if cfg!(windows) {
            "windows".into()
        } else {
            "linux".into()
        };
        Self {
            is_signed_in: false,
            is_running: false,
            is_starting: false,
            is_stopping: false,
            selected_model_id: "qwen4".into(),
            active_model_id: "qwen4".into(),
            selected_gpu_index: 0,
            active_hardware: String::new(),
            active_endpoint: String::new(),
            active_url: String::new(),
            active_ctx: 0,
            badge_text: "● CONTROLLO IN CORSO...".into(),
            badge_style: BadgeStyle::Idle,
            usage_summary: "N/D".into(),
            session_cost_text: String::new(),
            stop_btn_label: "SPEGNI SERVER (0 crediti)".into(),
            metrics: HardwareMetrics {
                gen_stage: "In attesa".into(),
                ..Default::default()
            },
            has_civitai_token: false,
            has_hf_token: false,
            reasoning_effort: "medium".into(),
            chat_runs: Vec::new(),
            chat_places: 0,
            platform,
            has_dsh: false,
            eligible_gpus: Vec::new(),
            ineligible_gpus: Vec::new(),
            gpu_search: None,
        }
    }
}
