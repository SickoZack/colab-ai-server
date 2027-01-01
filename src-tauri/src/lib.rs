pub mod asr;
pub mod tts;
pub mod auth;
pub mod bot;
pub mod catalog;
pub mod chat;
pub mod chat_runs;
pub mod colab_api;
pub mod colab_public;
pub mod desktop_hooks;
pub mod harness;
pub mod journal;
pub mod lint;
pub mod makers;
pub mod mcp;
pub mod shell;
pub mod skills;
pub mod steplog;
#[cfg(test)]
mod agent_e2e;
#[cfg(test)]
mod fuzz;
pub mod gguf;
pub mod hub;
pub mod sync;
pub mod live;
pub mod agent_tools;
pub mod jupyter;
pub mod media;
pub mod media_family;
pub mod media_meta;
pub mod permissions;
pub mod places;
pub mod preview;
pub mod engines;
pub mod fence;
pub mod gitguard;
pub mod guard;
pub mod trust;
pub mod web_guidance;
pub mod tailscale;
pub mod tray;
pub mod storage;
pub mod update;
pub mod visuals;
#[cfg(test)]
mod pretend;
pub mod providers;
pub mod refresh;
#[cfg(target_os = "linux")]
mod screen;
mod screen_panel;
pub mod adblock;
pub mod compact;
pub mod recall;
pub mod gpu_pick;
pub mod image_api;

use crate::auth::ColabAuth;
use crate::catalog::{
    all_gpus, all_models, gpu_rank, model_by_id, AiModelOption, BadgeStyle, ColabAssignment,
    GpuOption, HardwareMetrics, ServerSnapshot, UsageInfo, api_key,
};
use crate::chat::{ChatDeltaEvent, LlmChatClient, WireMessage};
use crate::colab_api::{parse_metrics_json, ColabApiClient};
use crate::jupyter::ColabJupyterClient;
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{watch, Mutex};

// remote_tailscale.py (optional Tailscale link) is injected in front of every VM script.
const SCRIPT_REMOTE_START: &str = concat!(include_str!("../scripts/remote_tailscale.py"), include_str!("../scripts/remote_start.py"));
// The server of images and videos is kept in its own files (what each model can do, the pieces of the graphs, the server) and
// injected in front of the launcher script: none of them may contain a triple single quote.
const SCRIPT_REMOTE_COMFYUI: &str = concat!(
    include_str!("../scripts/remote_tailscale.py"),
    "GRADIO_UI_CODE = r\'\'\'",
    include_str!("../scripts/media_caps.py"),
    include_str!("../scripts/media_tools.py"),
    include_str!("../scripts/gradio_ui.py"),
    "\'\'\'\n",
    "COLAB_NODES_CODE = r\'\'\'",
    include_str!("../scripts/colab_nodes.py"),
    "\'\'\'\n",
    include_str!("../scripts/remote_comfyui.py")
);
const SCRIPT_REMOTE_HEARTBEAT: &str = concat!(include_str!("../scripts/remote_tailscale.py"), include_str!("../scripts/remote_heartbeat.py"));

const SCRIPT_REMOTE_DISCOVER: &str = concat!(include_str!("../scripts/remote_tailscale.py"), r#"
import json, os, re, shutil, subprocess, time, urllib.request

def _disk_io(metrics):
    """Disk activity since the previous sample (state kept in /tmp so one-shot scripts work too)."""
    try:
        import json as _j, re as _r, time as _t
        rd = wr = busy = 0
        with open("/proc/diskstats", encoding="utf-8") as f:
            for ln in f:
                p = ln.split()
                if len(p) > 12 and _r.match(r"^(sd[a-z]+|vd[a-z]+|xvd[a-z]+|nvme\d+n\d+)$", p[2]):
                    rd += int(p[5]); wr += int(p[9]); busy = max(busy, int(p[12]))
        now = _t.time()
        prev = None
        try:
            with open("/tmp/.colab_io_prev", encoding="utf-8") as f:
                prev = _j.load(f)
        except Exception:
            pass
        with open("/tmp/.colab_io_prev", "w", encoding="utf-8") as f:
            _j.dump({"t": now, "rd": rd, "wr": wr, "busy": busy}, f)
        if prev and 0.3 < now - prev["t"] < 120:
            dt = now - prev["t"]
            metrics["disk_read_mbs"] = round(max(0, rd - prev["rd"]) * 512 / dt / 1e6, 1)
            metrics["disk_write_mbs"] = round(max(0, wr - prev["wr"]) * 512 / dt / 1e6, 1)
            metrics["disk_busy_pct"] = round(min(100.0, max(0, busy - prev["busy"]) / (dt * 10.0)), 1)
    except Exception:
        pass


def hw():
    m = {}
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu", "--format=csv,noheader,nounits"],
            text=True, timeout=3
        ).splitlines()[0]
        g, vu, vt, gt = [int(float(x.strip())) for x in out.split(",")]
        m.update({"gpu_util": g, "vram_used_mb": vu, "vram_total_mb": vt, "gpu_temp_c": gt})
    except Exception:
        pass
    try:
        with open("/proc/meminfo", encoding="utf-8") as f:
            mem = {}
            for ln in f:
                k, v = ln.split(":", 1)
                if k in ("MemTotal", "MemAvailable"):
                    mem[k] = int(v.strip().split()[0])
        if "MemTotal" in mem and "MemAvailable" in mem:
            m["ram_total_gb"] = round(mem["MemTotal"] / (1024 * 1024), 1)
            m["ram_used_gb"] = round((mem["MemTotal"] - mem["MemAvailable"]) / (1024 * 1024), 1)
    except Exception:
        pass
    try:
        du = shutil.disk_usage("/content")
        m["disk_total_gb"] = round(du.total / (1024 ** 3), 1)
        m["disk_used_gb"] = round(du.used / (1024 ** 3), 1)
        m["disk_pct"] = round(100.0 * du.used / max(1, du.total), 1)
        _disk_io(m)
    except Exception:
        pass
    return m

def probe(url, headers=None):
    try:
        req = urllib.request.Request(url, headers=headers or {})
        with urllib.request.urlopen(req, timeout=3) as r:
            return r.status, r.read().decode("utf-8", errors="replace")
    except Exception:
        return 0, ""

url = ""
cf_alive = subprocess.run(["pgrep", "-f", "cloudflared"], capture_output=True).returncode == 0
if cf_alive and os.path.exists("/content/cf.log"):
    txt = open("/content/cf.log", encoding="utf-8", errors="replace").read()
    ms = re.findall(r"https://[a-zA-Z0-9-]+\.trycloudflare\.com", txt)
    if ms:
        url = ms[-1]

api_key = os.environ.get("COLAB_API_KEY", "")
mode = ""
ctx = 0
alive = False

st_llm, body_h = probe("http://127.0.0.1:11435/health")
if st_llm == 200:
    alive = True
    mode = "qwen4"
    try:
        ctx = int(json.loads(body_h).get("max_context") or 0)  # Strata says it here
    except Exception:
        pass
    st_m, body_m = probe("http://127.0.0.1:11435/v1/models", {"Authorization": f"Bearer {api_key}"})
    if st_m == 200:
        try:
            jm = json.loads(body_m)
            # Strata lists a name of its own first, then the one the app gave
            for mid in [str(d.get("id") or "") for d in jm.get("data") or []]:
                if mid.startswith("custom_"):
                    mode = mid
                    break
        except Exception:
            pass
    try:
        ps_out = subprocess.check_output(["pgrep", "-af", "llama-server|ftenv/bin/ft"], text=True, timeout=2)
        cm = re.search(r"(?:--ctx-size|-c|--max-seq-len-override)\s+(\d+)", ps_out)
        if cm:
            ctx = int(cm.group(1))
    except Exception:
        pass
else:
    st_ui, _ = probe("http://127.0.0.1:7860/")
    if st_ui == 200:
        alive = True
        mode = "comfyui"
        if os.path.exists("/content/comfy_runtime.json"):
            try:
                rt = json.load(open("/content/comfy_runtime.json", encoding="utf-8"))
                fam = rt.get("model_family") or rt.get("mode") or ""
                if fam in ("checkpoint", "custom_media") and rt.get("custom_id"):
                    mode = rt["custom_id"]
                media_rt = {"backend": rt.get("backend") or "", "arch": rt.get("arch") or ""}
            except Exception:
                pass

print("METRICS_JSON=" + json.dumps(hw()), flush=True)
launcher = {}
try:
    with open("/content/launcher_state.json", encoding="utf-8") as lf:
        launcher = json.load(lf)
    pid = int(launcher.get("pid") or 0)
    launcher["pid_alive"] = bool(pid) and os.path.exists(f"/proc/{pid}")
except Exception:
    launcher = {}
starting = False
if launcher.get("status") == "running" and launcher.get("pid_alive"):
    starting = True
if not alive and not starting:
    try:
        ps = subprocess.check_output(["pgrep", "-af", "llama-server|ftenv/bin/ft|/content/strata/|ComfyUI/main\\.py|gradio_qwen_ui\\.py"], text=True, timeout=2)
        lines = [ln for ln in ps.splitlines() if ln.strip() and "pgrep" not in ln]
        if lines:
            starting = True
    except Exception:
        pass
# A launcher still running means whatever answers on the ports belongs to the PREVIOUS model
if starting and launcher.get("status") == "running":
    alive = False
print("DISCOVER_JSON=" + json.dumps({"alive": alive, "starting": starting, "mode": mode, "url": url, "ctx": ctx,
    "media": globals().get("media_rt") or {},
    "ts_url": ts_url("11435" if st_llm == 200 else "7860") if alive else "",
    "launcher": {k: launcher.get(k) for k in ("status", "model", "msg", "pid_alive")}}), flush=True)
"#);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogResponse {
    pub models: Vec<AiModelOption>,
    pub gpus: Vec<GpuOption>,
    pub api_key: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialStateResponse {
    pub snapshot: ServerSnapshot,
    pub logs: Vec<String>,
}

#[derive(Default)]
struct RuntimeInternals {
    snapshot: ServerSnapshot,
    logs: Vec<String>,
    active_assignment: Option<ColabAssignment>,
    session_start_ms: Option<i64>,
    session_start_balance: Option<f64>,
    last_usage: UsageInfo,
    cancel_start_tx: Option<watch::Sender<bool>>,
    cancel_bg_tx: Option<watch::Sender<bool>>,
    /// The number of the last start
    start_seq: u64,
    /// "Scelgo io" is searching: what the user says goes here
    gpu_picks: Option<tokio::sync::mpsc::UnboundedSender<gpu_pick::Pick>>,
}

impl RuntimeInternals {
    /// Start number `seq` failed or was cancelled: the server is off again, or the GPU is on without a model. Not if
    /// another start began after it: a cancelled one ends only when its last request to Colab comes back, and it must
    /// not touch the state (nor the "ANNULLA" button) of the new one.
    fn start_ended(&mut self, seq: u64) -> bool {
        if self.start_seq != seq {
            return false;
        }
        self.cancel_start_tx = None;
        self.gpu_picks = None;
        let s = &mut self.snapshot;
        s.gpu_search = None;
        s.is_starting = false;
        if !s.is_running && self.active_assignment.is_some() {
            s.badge_text = format!("● GPU ATTIVA: {} · ERRORE AVVIO", s.active_hardware);
            s.badge_style = BadgeStyle::Warn;
        } else if !s.is_running {
            s.badge_text = "● SERVER SPENTO".into();
            s.badge_style = BadgeStyle::Idle;
        }
        s.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
        true
    }
}

/// Windows: programs started by the app don't flash a console window.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Requests for a GPU that Colab has not answered yet, and GPUs being switched off: the app does not close under them.
static IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct InFlight;
impl InFlight {
    fn new() -> Self {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        Self
    }
}
impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The user's own Colab, for gpu_pick.rs.
#[derive(Clone)]
struct AccountColab {
    ctrl: Arc<AppController>,
    app: AppHandle,
}

impl gpu_pick::Colab for AccountColab {
    async fn ask(&self, gpu: String, high_mem: bool) -> Result<ColabAssignment, colab_api::ColabError> {
        let (mut tell, answer) = tokio::sync::oneshot::channel();
        let me = self.clone();
        // on its own: if nobody waits for it any more, what arrives all the same is switched off
        tokio::spawn(async move {
            let _flying = InFlight::new();
            let r = me.ctrl.api.assign_gpu(&gpu, high_mem, tell.closed()).await;
            match &r {
                Ok(_) => gpu_pick::note_answer(&me.ctrl.data_dir, &gpu, true),
                Err(e) if e.code == 503 => gpu_pick::note_answer(&me.ctrl.data_dir, &gpu, false),
                Err(_) => {}
            }
            if let Err(Ok(late)) = tell.send(r) {
                me.release(late).await;
            }
        });
        answer.await.unwrap_or_else(|_| Err(colab_api::ColabError { code: 0, message: INTERNAL_ERROR.into() }))
    }

    async fn release(&self, gpu: ColabAssignment) {
        let _flying = InFlight::new();
        let (ctrl, app) = (&self.ctrl, &self.app);
        ctrl.append_log(app, format!("Rilascio GPU {} ({})...", gpu.accelerator, gpu.endpoint)).await;
        for attempt in 1..=4 {
            match ctrl.api.unassign(&gpu.endpoint).await {
                Ok(()) => break,
                Err(e) if attempt == 4 => ctrl.append_log(app, format!("⚠ Non riesco a spegnere la {}: {e}. Controlla che non resti accesa.", gpu.accelerator)).await,
                Err(_) => tokio::time::sleep(std::time::Duration::from_secs(3)).await,
            }
        }
        // the status check may have taken it for the one in use
        let mut st = ctrl.inner.lock().await;
        if st.active_assignment.as_ref().is_some_and(|a| a.endpoint == gpu.endpoint) {
            st.active_assignment = None;
            st.snapshot.active_endpoint.clear();
            st.snapshot.active_hardware.clear();
        }
    }
}

pub struct AppController {
    data_dir: std::path::PathBuf,
    workspace_dir: Mutex<std::path::PathBuf>,
    auth: Arc<ColabAuth>,
    api: Arc<ColabApiClient>,
    jupyter: Arc<ColabJupyterClient>,
    chat: Arc<LlmChatClient>,
    inner: Arc<Mutex<RuntimeInternals>>,
    gpu_active_flag: Arc<AtomicBool>,
    allow_close_flag: Arc<AtomicBool>,
    /// The chats at work, on any of the two sessions or on an API model
    runs: Arc<chat_runs::Runs>,
    /// Second GPU session (e.g. images/video while the LLM keeps running): same code, own Colab runtime
    is_media: bool,
    peer: std::sync::OnceLock<std::sync::Weak<AppController>>,
    media: std::sync::OnceLock<Arc<AppController>>,
}

pub fn http_client_builder() -> reqwest::ClientBuilder {
    static CUSTOM_CA: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    let mut builder = reqwest::Client::builder();
    let pem = CUSTOM_CA.get_or_init(|| {
        std::env::var("SSL_CERT_FILE").ok().and_then(|p| std::fs::read(p).ok())
    });
    if let Some(pem) = pem {
        if let Ok(cert) = reqwest::Certificate::from_pem(pem) {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder
}

pub fn compute_session_spent(
    start_balance: Option<f64>,
    current_balance: Option<f64>,
    hourly_rate: Option<f64>,
    elapsed_sec: i64,
) -> f64 {
    let measured = match (start_balance, current_balance) {
        (Some(s), Some(cur)) => (s - cur).max(0.0),
        _ => 0.0,
    };
    let estimated = hourly_rate.unwrap_or(0.0).max(0.0) * (elapsed_sec.max(0) as f64 / 3600.0);
    measured.max(estimated)
}

/// Where the agent works until the user chooses. Who starts now: a folder of its own inside Documents, so that their
/// documents are not under its hands. Who was already working in Documents stays there.
fn first_workspace(data_dir: &std::path::Path, main: bool) -> std::path::PathBuf {
    if data_dir.starts_with(std::env::temp_dir()) {
        // the self-test never has a folder of the user, not even at the beginning
        let ws = std::env::temp_dir().join("colab-ai-selftest-ws");
        let _ = std::fs::create_dir_all(&ws);
        return ws;
    }
    let docs = harness::default_workspace_dir(data_dir);
    let known = data_dir.join("chats_store.json").exists();
    if cfg!(target_os = "android") || !main || known {
        return docs;
    }
    let own = harness::own_folder(&docs);
    if std::fs::create_dir_all(&own).is_err() || std::fs::write(data_dir.join("workspace_path.txt"), own.to_string_lossy().as_bytes()).is_err() {
        return docs;
    }
    own
}

/// What holds the agent on this device, for the Settings and the menu of its folder. `wide`: it works in a folder full of
/// other things of the user (the home, Documents, the desktop); `own`: the one it could have for itself.
#[tauri::command]
async fn agent_safety(ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let ws = ctrl.workspace_dir.lock().await.clone();
    let docs = harness::default_workspace_dir(&ctrl.data_dir);
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let wide = !cfg!(target_os = "android") && (ws == docs && ws != harness::own_folder(&docs) || home.starts_with(&ws) || ws.parent() == Some(&home) && ["Desktop", "Scrivania", "Downloads", "Download", "Scaricati", "Pictures", "Immagini"].iter().any(|n| ws.ends_with(n)));
    #[cfg(target_os = "linux")]
    let room = fence::room();
    #[cfg(not(target_os = "linux"))]
    let room = false;
    Ok(serde_json::json!({ "fence": fence::available(), "room": room, "system": std::env::consts::OS, "wide": wide, "own": harness::own_folder(&docs).to_string_lossy() }))
}

impl AppController {
    pub fn new(data_dir: std::path::PathBuf) -> Self {
        storage::init_logging(&data_dir);
        storage::make_folder_private(&data_dir);
        web_guidance::set_dir(&data_dir);
        tailscale::set_dir(&data_dir);
        catalog::init_api_key(&data_dir);
        Self::new_slot(data_dir, None)
    }

    /// `shared` = the main controller: the media slot reuses its login, API client and chat engine
    pub fn new_slot(data_dir: std::path::PathBuf, shared: Option<&AppController>) -> Self {
        let _ = std::fs::create_dir_all(&data_dir);
        let saved_ws = std::fs::read_to_string(data_dir.join("workspace_path.txt"))
            .ok()
            .map(|s| std::path::PathBuf::from(s.trim()))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| first_workspace(&data_dir, shared.is_none()));
        let (auth, api, chat, runs) = match shared {
            Some(m) => (Arc::clone(&m.auth), Arc::clone(&m.api), Arc::clone(&m.chat), Arc::clone(&m.runs)),
            None => {
                hub::init(&data_dir);
                providers::init(&data_dir);
                adblock::init(&data_dir);
                tauri::async_runtime::spawn(adblock::refresh_if_old());
                let auth = Arc::new(ColabAuth::new(data_dir.clone()));
                let api = Arc::new(ColabApiClient::new(Arc::clone(&auth)));
                (auth, api, Arc::new(LlmChatClient::new()), Default::default())
            }
        };
        let jupyter = Arc::new(ColabJupyterClient::new());
        Self {
            data_dir,
            workspace_dir: Mutex::new(saved_ws),
            auth,
            api,
            jupyter,
            chat,
            inner: Default::default(),
            gpu_active_flag: Arc::new(AtomicBool::new(false)),
            allow_close_flag: Arc::new(AtomicBool::new(false)),
            runs,
            is_media: shared.is_some(),
            peer: std::sync::OnceLock::new(),
            media: std::sync::OnceLock::new(),
        }
    }

    /// Where the model answers, for the bot of a phone with the app closed.
    fn server_is(&self, url: &str, model: &AiModelOption) {
        if model.is_llm() { bot::server_ready(&self.data_dir, url, &model.id); }
    }

    /// The controller for a UI slot ("media" = second session)
    pub fn slot(self: &Arc<Self>, slot: Option<&str>) -> Arc<AppController> {
        match (slot, self.media.get()) {
            (Some("media"), Some(m)) => Arc::clone(m),
            _ => Arc::clone(self),
        }
    }

    pub fn media_slot(&self) -> Option<Arc<AppController>> {
        self.media.get().cloned()
    }

    fn media_ep_path(&self) -> std::path::PathBuf {
        self.data_dir.join("media_session_endpoint.txt")
    }

    fn media_endpoint(&self) -> Option<String> {
        std::fs::read_to_string(self.media_ep_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    fn set_media_endpoint(&self, ep: Option<&str>) {
        match ep {
            Some(e) => { let _ = std::fs::write(self.media_ep_path(), e); }
            None => { let _ = std::fs::remove_file(self.media_ep_path()); }
        }
    }

    async fn peer_active_endpoint(&self) -> Option<String> {
        let peer = if self.is_media {
            self.peer.get().and_then(|w| w.upgrade())
        } else {
            self.media_slot()
        };
        match peer {
            Some(p) => p.inner.lock().await.active_assignment.as_ref().map(|a| a.endpoint.clone()),
            None => None,
        }
    }

    /// Colab runtimes that belong to THIS slot: the main session never sees (or stops) the media
    /// session's runtime and vice versa.
    /// "Scelgo io": the search goes on, and shows itself, until the user takes a GPU.
    async fn let_the_user_choose(self: &Arc<Self>, app: &AppHandle, gpus: &[String], colab: &AccountColab, stop: &watch::Receiver<bool>, seq: u64) -> gpu_pick::Chosen {
        let (tx, picks) = tokio::sync::mpsc::unbounded_channel();
        let (out, mut seen) = tokio::sync::mpsc::unbounded_channel::<catalog::GpuSearch>();
        self.inner.lock().await.gpu_picks = Some(tx);
        self.append_log(app, format!("Cerco una GPU tra {}: ti avviso appena ne arriva una.", gpus.join(", "))).await;
        let (me, app2) = (Arc::clone(self), app.clone());
        let show = tokio::spawn(async move {
            let (mut told, mut round) = (String::new(), 0);
            while let Some(mut s) = seen.recv().await {
                while let Ok(newer) = seen.try_recv() {
                    s = newer;
                }
                for t in &mut s.tiles {
                    let (given, asked, lo, hi) = gpu_pick::known(&me.data_dir, &t.gpu);
                    (t.given, t.asked, t.rate) = (given, asked, (lo, hi));
                }
                if s.arrived != told && !s.arrived.is_empty() {
                    me.append_log(&app2, format!("È arrivata una {}: resta accesa 2 minuti mentre scegli.", s.arrived)).await;
                    storage::notify_desktop(&format!("È arrivata una {}", s.arrived), "Scegli entro 2 minuti se usarla: poi parte da sola.");
                }
                told = s.arrived.clone();
                if s.again > 0 && s.round != round {
                    round = s.round;
                    let of = |state: &str| s.tiles.iter().filter(|t| t.state == state).map(|t| t.gpu.as_str()).collect::<Vec<_>>().join(", ");
                    if let Some(t) = s.tiles.iter().find(|t| t.state == "error") {
                        me.append_log(&app2, format!("{} non disponibile ({}).", t.gpu, t.note)).await;
                    } else {
                        me.append_log(&app2, format!("Giro {round}: occupate {}.", of("busy"))).await;
                    }
                }
                {
                    let mut st = me.inner.lock().await;
                    if st.start_seq != seq || !st.snapshot.is_starting {
                        break;
                    }
                    st.snapshot.badge_text = match s.arrived.is_empty() {
                        true => format!("● CERCO UNA GPU (GIRO {})...", s.round.max(1)),
                        false => format!("● È ARRIVATA UNA {}: SCEGLI", s.arrived),
                    };
                    st.snapshot.gpu_search = Some(s);
                }
                me.emit_snapshot(&app2).await;
            }
        });
        let chosen = gpu_pick::choose(gpus, colab, picks, stop, out).await;
        show.abort(); // what still comes from Colab is not to be shown
        let _ = show.await;
        let mut st = self.inner.lock().await;
        if st.start_seq == seq {
            st.gpu_picks = None;
            st.snapshot.gpu_search = None;
        }
        chosen
    }

    async fn my_list(&self) -> Result<Vec<ColabAssignment>, String> {
        let list = self.api.list_assignments().await.map_err(|e| e.to_string())?;
        let media_ep = self.media_endpoint();
        let own_ep = self.inner.lock().await.active_assignment.as_ref().map(|a| a.endpoint.clone());
        let peer_ep = self.peer_active_endpoint().await;
        if self.is_media {
            Ok(list
                .into_iter()
                .filter(|a| {
                    Some(&a.endpoint) != peer_ep.as_ref()
                        && (media_ep.as_deref() == Some(a.endpoint.as_str())
                            || own_ep.as_deref() == Some(a.endpoint.as_str()))
                })
                .collect())
        } else {
            Ok(list
                .into_iter()
                .filter(|a| Some(&a.endpoint) != media_ep.as_ref() && Some(&a.endpoint) != peer_ep.as_ref())
                .collect())
        }
    }

    async fn append_log(&self, app: &AppHandle, msg: impl Into<String>) {
        let raw = msg.into();
        let lvl = if raw.contains("Errore") || raw.contains("⚠") || raw.contains("fallito") || raw.contains("TERMINATO") {
            "WARN"
        } else {
            "INFO"
        };
        storage::log_event(lvl, if self.is_media { "media" } else { "server" }, &raw);
        let now = chrono::Local::now().format("%H:%M:%S");
        let line = format!("[{now}] {raw}");
        {
            let mut st = self.inner.lock().await;
            st.logs.push(line.clone());
            if st.logs.len() > 400 {
                let excess = st.logs.len() - 400;
                st.logs.drain(0..excess);
            }
        }
        let _ = app.emit("log", if self.is_media { format!("[2ª sessione] {line}") } else { line });
    }

    async fn emit_snapshot(&self, app: &AppHandle) {
        let mut snap = {
            let st = self.inner.lock().await;
            let active = st.snapshot.is_running || st.snapshot.is_starting || st.active_assignment.is_some();
            self.gpu_active_flag.store(active, Ordering::SeqCst);
            st.snapshot.clone()
        };
        self.fill_chats(&mut snap).await;
        let _ = app.emit(if self.is_media { "media-state-update" } else { "state-update" }, snap);
    }

    /// The chats at work and how many the model in use answers together: the page gets them with the rest.
    async fn fill_chats(&self, snap: &mut ServerSnapshot) {
        if !self.is_media {
            snap.chat_runs = self.runs.list();
            snap.chat_places = chat_endpoint(self).await.map(|m| m.places()).unwrap_or(0);
        }
    }

    async fn stop_background_loops(&self) {
        let mut st = self.inner.lock().await;
        if let Some(tx) = st.cancel_bg_tx.take() {
            let _ = tx.send(true);
        }
    }

    /// Runs the lightweight discovery script on the GPU VM and returns its DISCOVER_JSON payload
    /// (also stores fresh hardware metrics in the snapshot).
    async fn discover_once(&self, asg: &ColabAssignment) -> Option<Value> {
        let (metrics, disc) = ask_machine(&self.jupyter, asg).await;
        if let Some(m) = metrics {
            let mut st = self.inner.lock().await;
            st.snapshot.metrics = parse_metrics_json(&m);
        }
        disc
    }

    async fn run_heartbeat(
        &self,
        app: &AppHandle,
        asg: &ColabAssignment,
        model: &AiModelOption,
        down_streak: &std::sync::atomic::AtomicU32,
        tunnel_fail_streak: &std::sync::atomic::AtomicU32,
        force_cf: bool,
    ) {
        let cur_url_pre = self.inner.lock().await.snapshot.active_url.clone();
        let is_streaming = self.runs.on(&cur_url_pre);
        // a chat that failed on an old address: the link may have been replaced meanwhile and work already
        if force_cf && model.is_llm() && !cur_url_pre.is_empty() && self.api.probe_llm_models(&cur_url_pre).await {
            return;
        }
        let mut need_cf_restart = force_cf || cur_url_pre.is_empty();
        // a working Tailscale link must never be swapped for a Cloudflare one (nor mid-answer)
        let mut cur_ok = is_streaming;
        if !need_cf_restart && !is_streaming {
            let reachable = if model.is_llm() {
                self.api.probe_llm_models(&cur_url_pre).await
            } else {
                self.api.fetch_comfy_metrics(&cur_url_pre).await.is_some()
            };
            if reachable {
                cur_ok = true;
                tunnel_fail_streak.store(0, Ordering::SeqCst);
            } else {
                let fails = tunnel_fail_streak.fetch_add(1, Ordering::SeqCst) + 1;
                // Wait for 3 consecutive failures (~75s > Cloudflare's 60s SOA negative-cache TTL)
                // before rotating the tunnel so a transient spike never kills an active tunnel.
                if fails >= 3 {
                    need_cf_restart = true;
                    tunnel_fail_streak.store(0, Ordering::SeqCst);
                    self.append_log(
                        app,
                        format!("Tunnel Cloudflare non raggiungibile ({cur_url_pre}): riavvio automatico del tunnel in corso..."),
                    )
                    .await;
                }
            }
        }
        let mut env = heartbeat_env(model);
        tailscale::add_env(&mut env, &asg.accelerator);
        if need_cf_restart {
            env.insert("FORCE_CF_RESTART".into(), "1".into());
        }
        let lines: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let lines_cb = Arc::clone(&lines);
        let res = self
            .jupyter
            .execute_python_side(&asg.proxy_url, &asg.proxy_token, SCRIPT_REMOTE_HEARTBEAT, &env, 75, move |l| {
                lines_cb.lock().unwrap_or_else(|e| e.into_inner()).push(l);
            })
            .await;
        let lines = lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if res.is_err() || !lines.iter().any(|l| l.trim() == "HEARTBEAT_OK") {
            return; // transient Jupyter/WebSocket problem: never change state on partial output
        }
        // Results are only valid if nothing was switched/stopped meanwhile
        let (still_same, cur_url) = {
            let st = self.inner.lock().await;
            (
                st.snapshot.is_running
                    && !st.snapshot.is_starting
                    && st.snapshot.active_model_id == model.id
                    && st.active_assignment.as_ref().map(|a| a.endpoint == asg.endpoint).unwrap_or(false),
                st.snapshot.active_url.clone(),
            )
        };
        if !still_same {
            return;
        }
        for l in &lines {
            if let Some(pos) = l.find("METRICS_JSON=") {
                if !model.is_llm() {
                    continue; // image/video metrics come from /colab-stats with live generation progress
                }
                if let Ok(j) = serde_json::from_str::<Value>(l[pos + "METRICS_JSON=".len()..].trim()) {
                    self.inner.lock().await.snapshot.metrics = parse_metrics_json(&j);
                }
            }
        }
        for l in &lines {
            if let Some(svc) = l.trim().strip_prefix("WATCHDOG_RESTARTED=") {
                self.append_log(app, format!("♻ Watchdog: {} riavviato automaticamente su Colab dopo crash.", svc.trim())).await;
            }
        }
        let backend_down = lines.iter().any(|l| l.trim() == "BACKEND_DOWN");
        if backend_down {
            let n = down_streak.fetch_add(1, Ordering::SeqCst) + 1;
            if n >= 2 {
                {
                    let mut st = self.inner.lock().await;
                    st.snapshot.is_running = false;
                    st.snapshot.badge_text = "● MODELLO TERMINATO SU GPU · PREMI AVVIA SERVER".into();
                    st.snapshot.badge_style = BadgeStyle::Warn;
                }
                let what = if model.is_llm() { "Il server LLM (llama-server)" } else { "Il generatore ComfyUI/Gradio" };
                self.append_log(
                    app,
                    format!("⚠ {what} si è arrestato sulla GPU Colab (possibile OOM). Premi «Avvia» per riavviarlo senza perdere la GPU."),
                )
                .await;
            }
        } else {
            down_streak.store(0, Ordering::SeqCst);
        }
        let cf_new = lines.iter().find_map(|l| {
            let t = l.trim();
            t.strip_prefix("NEW_URL=").or_else(|| t.strip_prefix("ALIVE_URL=")).map(|u| u.trim().to_string())
        });
        let ts_new = lines.iter().find_map(|l| l.trim().strip_prefix("TS_URL=").map(|u| u.trim().to_string()));
        for l in &lines {
            if let Some(m) = l.trim().strip_prefix("TS_LOG=") {
                if let Some(u) = m.trim().strip_prefix("TS_LOGIN_URL=") {
                    if tailscale::ask_login(app, u) {
                        self.append_log(app, format!("Tailscale: approva la GPU da questa pagina: {}", u.trim())).await;
                    }
                } else {
                    self.append_log(app, m.to_string()).await;
                }
            }
            if let Some(u) = l.trim().strip_prefix("TS_LOGIN_URL=") {
                if tailscale::ask_login(app, u) {
                    self.append_log(app, format!("Tailscale: approva la GPU da questa pagina: {}", u.trim())).await;
                }
            }
        }
        let ts_back = tailscale::is_ts(&cur_url)
            && !cur_ok
            && ts_new.as_deref() == Some(cur_url.as_str())
            && !tailscale::pick("", &cur_url, model.is_llm()).await.is_empty();
        let new_url = if tailscale::is_ts(&cur_url) && (cur_ok || ts_back) {
            None // Tailscale works (again): keep it
        } else if let Some(t) = ts_new.filter(|t| *t != cur_url && !t.is_empty()) {
            // Tailscale (re)connected and reachable from here: switch to it, else Cloudflare
            let picked = tailscale::pick("", &t, model.is_llm()).await;
            if picked.is_empty() { cf_new } else { Some(picked) }
        } else {
            cf_new
        };
        if let Some(u) = new_url.filter(|u| !u.is_empty() && *u != cur_url) {
            {
                let mut st = self.inner.lock().await;
                st.snapshot.active_url = u.clone();
                self.server_is(&u, model);
                // keep the badge in step with the link in use
                let base = st.snapshot.badge_text.trim_end_matches(" · Tailscale").to_string();
                if base.contains(" ATTIVO · ") {
                    st.snapshot.badge_text = format!("{base}{}", tailscale::label(&u));
                }
            }
            if model.is_llm() {
                let ctx = self.inner.lock().await.snapshot.active_ctx;
                let mut hook_logs = Vec::new();
                let reasoning = self.chat.reasoning(&u, &model.alias).await;
                desktop_hooks::sync_local_desktop_harness(&u, model, ctx, &reasoning, &mut |m| hook_logs.push(m));
                for hl in hook_logs {
                    self.append_log(app, hl).await;
                }
            }
            self.append_log(
                app,
                if tailscale::is_ts(&u) {
                    format!("Collegamento via Tailscale: {u}")
                } else {
                    format!("Tunnel Cloudflare aggiornato automaticamente: {u}")
                },
            )
            .await;
        }
        self.emit_snapshot(app).await;
    }

    async fn refresh_usage_internal(&self, app: &AppHandle) -> Option<UsageInfo> {
        if let Ok(usage) = self.api.get_usage().await {
            let mut st = self.inner.lock().await;
            st.last_usage = usage.clone();
            st.snapshot.usage_summary = usage.summary_text();
            st.snapshot.eligible_gpus = usage.eligible_gpus.clone();
            st.snapshot.ineligible_gpus = usage.ineligible_gpus.clone();
            // only one on: the rate is its own
            if let (Some(1), Some(rate), Some(a)) = (usage.active_assignments, usage.rate, &st.active_assignment) {
                gpu_pick::note_rate(&self.data_dir, &a.accelerator, &a.shape, rate);
            }
            if st.session_start_balance.is_none() && st.snapshot.is_running {
                st.session_start_balance = usage.balance;
            }
            drop(st);
            self.emit_snapshot(app).await;
            return Some(usage);
        }
        None
    }

    pub fn spawn_idle_sync_watcher(self: &Arc<Self>, app: AppHandle) {
        let (ctrl, ctrl2, app2) = (Arc::clone(self), Arc::clone(self), app.clone());
        let watch = async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(6));
            // Skip immediate tick 0 because init() calls refresh_status right away
            interval.tick().await;
            loop {
                interval.tick().await;
                if !ctrl.auth.is_signed_in().await {
                    continue;
                }
                let busy = {
                    let st = ctrl.inner.lock().await;
                    st.snapshot.is_running || st.snapshot.is_starting || st.snapshot.is_stopping
                };
                if busy {
                    continue;
                }
                ctrl.sync_from_colab_once(&app, true).await;
            }
        };
        tauri::async_runtime::spawn(async move {
            if guarded(watch).await.is_none() {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                ctrl2.spawn_idle_sync_watcher(app2);
            }
        });
    }

    async fn sync_from_colab_once(self: &Arc<Self>, app: &AppHandle, silent: bool) {
        if !self.auth.is_signed_in().await {
            if !silent {
                let mut st = self.inner.lock().await;
                st.snapshot.is_signed_in = false;
                st.snapshot.badge_text = "● LOGIN GOOGLE RICHIESTO".into();
                st.snapshot.badge_style = BadgeStyle::Warn;
                drop(st);
                self.emit_snapshot(app).await;
            }
            return;
        }

        if self.is_media && self.media_endpoint().is_none() {
            return; // no second session started from this app
        }
        if !silent {
            self.refresh_usage_internal(app).await;
        }

        match self.my_list().await {
            Ok(list) => {
                if let Some(asg) = list.first().cloned() {
                    let hw = format!("{} ({})", asg.accelerator, asg.shape);
                    let (should_discover, was_known) = {
                        let mut st = self.inner.lock().await;
                        let known = st
                            .active_assignment
                            .as_ref()
                            .map(|a| a.endpoint == asg.endpoint)
                            .unwrap_or(false);
                        st.active_assignment = Some(asg.clone());
                        st.snapshot.active_endpoint = asg.endpoint.clone();
                        st.snapshot.active_hardware = hw.clone();
                        if !st.snapshot.is_running && !st.snapshot.is_starting {
                            if !known {
                                st.snapshot.badge_text = format!("● GPU ATTIVA: {hw} · RILEVAMENTO SERVIZIO...");
                                st.snapshot.badge_style = BadgeStyle::Warn;
                            }
                            st.snapshot.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
                            (true, known)
                        } else {
                            (false, known)
                        }
                    };
                    if !was_known {
                        self.refresh_usage_internal(app).await;
                        self.emit_snapshot(app).await;
                    }

                    if should_discover {
                        if !was_known {
                            self.append_log(
                                app,
                                format!("Rilevata GPU attiva su Colab ({hw}): sincronizzazione automatica..."),
                            )
                            .await;
                        }
                        let discovered = self.discover_once(&asg).await;
                        self.emit_snapshot(app).await;
                        // The user may have pressed AVVIA/SPEGNI while the remote discovery was running:
                        // in that case its result describes the OLD state and must be discarded.
                        let still_idle = {
                            let st = self.inner.lock().await;
                            !st.snapshot.is_running
                                && !st.snapshot.is_starting
                                && !st.snapshot.is_stopping
                                && st.active_assignment.as_ref().map(|a| a.endpoint == asg.endpoint).unwrap_or(false)
                        };
                        if !still_idle {
                            return;
                        }
                        if let Some(j) = discovered {
                            let (alive, starting, mut url, mode_str, ctx) = parse_discover(&j);
                            if alive {
                                let ts = j.get("ts_url").and_then(|v| v.as_str()).unwrap_or("");
                                url = tailscale::pick(&url, ts, model_by_id(&mode_str).is_llm()).await;
                            }

                            if alive && url.is_empty() {
                                // Model is already loaded in VRAM, only cloudflared stopped (e.g. temporary 429):
                                // reopen ONLY the tunnel without reloading the model or saying "nessun modello".
                                let model = model_by_id(&mode_str);
                                {
                                    let mut st = self.inner.lock().await;
                                    if st.snapshot.is_running || st.snapshot.is_starting || st.snapshot.is_stopping {
                                        return;
                                    }
                                    st.snapshot.active_model_id = model.id.clone();
                                    st.snapshot.selected_model_id = model.id.clone();
                                    st.snapshot.active_ctx = ctx;
                                    st.snapshot.badge_text = format!(
                                        "● {} ATTIVO SU {} · RIAPERTURA TUNNEL...",
                                        model.badge_tag, asg.accelerator
                                    );
                                    st.snapshot.badge_style = BadgeStyle::Warn;
                                }
                                if !silent || !was_known {
                                    self.append_log(
                                        app,
                                        format!(
                                            "Modello già caricato in VRAM ({}) su {hw}, ma il tunnel Cloudflare è chiuso: riapro solo il tunnel senza ricaricare il modello...",
                                            model.badge_tag
                                        ),
                                    )
                                    .await;
                                }
                                self.emit_snapshot(app).await;

                                let mut env = heartbeat_env(&model);
                                tailscale::add_env(&mut env, &asg.accelerator);
                                env.insert("FORCE_CF_RESTART".into(), "1".into());
                                let lines: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
                                let lines_cb = Arc::clone(&lines);
                                let _ = self
                                    .jupyter
                                    .execute_python_side(&asg.proxy_url, &asg.proxy_token, SCRIPT_REMOTE_HEARTBEAT, &env, 75, move |l| {
                                        lines_cb.lock().unwrap_or_else(|e| e.into_inner()).push(l);
                                    })
                                    .await;
                                let out_lines = lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                for l in &out_lines {
                                    if let Some(u) = l.trim().strip_prefix("TS_LOGIN_URL=") {
                                        if tailscale::ask_login(app, u) {
                                            self.append_log(app, format!("Tailscale: approva la GPU da questa pagina: {}", u.trim())).await;
                                        }
                                    }
                                }
                                let ts_new = out_lines.iter().find_map(|l| l.trim().strip_prefix("TS_URL=").map(|u| u.trim().to_string()));
                                let ts_pick = match ts_new {
                                    Some(t) => tailscale::pick("", &t, model.is_llm()).await,
                                    None => String::new(),
                                };
                                if !ts_pick.is_empty() {
                                    url = ts_pick;
                                } else if let Some(new_u) = out_lines.iter().find_map(|l| {
                                    let t = l.trim();
                                    t.strip_prefix("NEW_URL=")
                                        .or_else(|| t.strip_prefix("ALIVE_URL="))
                                        .map(|u| u.trim().to_string())
                                        .filter(|u| !u.is_empty())
                                }) {
                                    url = new_u;
                                } else {
                                    let is_429 = out_lines.iter().any(|l| l.contains("CF_RATE_LIMIT=429"));
                                    let retry_in = out_lines
                                        .iter()
                                        .find_map(|l| l.trim().strip_prefix("CF_RETRY_IN=").and_then(|v| v.trim().parse::<u64>().ok()))
                                        .unwrap_or(30);
                                    {
                                        let mut st = self.inner.lock().await;
                                        if !st.snapshot.is_running && !st.snapshot.is_starting {
                                            st.snapshot.badge_text = if is_429 {
                                                format!(
                                                    "● {} ATTIVO SU {} · CLOUDFLARE LIMITA I TUNNEL, RIPROVO TRA {}S...",
                                                    model.badge_tag, asg.accelerator, retry_in
                                                )
                                            } else {
                                                format!(
                                                    "● {} ATTIVO SU {} · TUNNEL IN RIPRISTINO...",
                                                    model.badge_tag, asg.accelerator
                                                )
                                            };
                                            st.snapshot.badge_style = BadgeStyle::Warn;
                                        }
                                    }
                                    if !silent || !was_known {
                                        self.append_log(
                                            app,
                                            if is_429 {
                                                format!("Modello {} ancora carico in VRAM, ma Cloudflare sta limitando temporaneamente i nuovi tunnel (HTTP 429): aspetto {retry_in}s prima di riprovare (ogni tentativo anticipato allunga il blocco). Il modello resta caricato.", model.badge_tag)
                                            } else {
                                                format!("Modello {} ancora carico in VRAM, in attesa che il tunnel Cloudflare si riapra...", model.badge_tag)
                                            },
                                        )
                                        .await;
                                    }
                                    self.emit_snapshot(app).await;
                                    return;
                                }
                            }

                            if alive && !url.is_empty() {
                                let model = model_by_id(&mode_str);
                                {
                                    let mut st = self.inner.lock().await;
                                    if st.snapshot.is_running || st.snapshot.is_starting || st.snapshot.is_stopping {
                                        return;
                                    }
                                    st.snapshot.is_running = true;
                                    st.snapshot.active_model_id = model.id.clone();
                                    st.snapshot.selected_model_id = model.id.clone();
                                    st.snapshot.active_url = url.clone();
                                    self.server_is(&url, &model);
                                    st.snapshot.active_ctx = ctx;
                                    if st.session_start_ms.is_none() {
                                        st.session_start_ms = Some(chrono::Utc::now().timestamp_millis());
                                    }
                                    let ctx_str = if ctx > 0 {
                                        format!(" · {}k ctx", ctx / 1024)
                                    } else {
                                        String::new()
                                    };
                                    st.snapshot.badge_text = format!(
                                        "● {} ATTIVO · {}{}{}",
                                        model.badge_tag, asg.accelerator, ctx_str, tailscale::label(&url)
                                    );
                                    st.snapshot.badge_style = BadgeStyle::Running;
                                }
                                self.append_log(
                                    app,
                                    format!("Sessione agganciata automaticamente: {} su {url}", model.badge_tag),
                                )
                                .await;
                                // a video/image session started by an older app version may run the model with the
                                // wrong engine (e.g. Diffusers -> "404 model_index.json"): say so instead of failing later
                                if let Some(cm) = hub::custom_spec(&model.id) {
                                    let rt_backend = j.pointer("/media/backend").and_then(|v| v.as_str()).unwrap_or("");
                                    let rt_arch = j.pointer("/media/arch").and_then(|v| v.as_str()).unwrap_or("");
                                    let want_backend = if cm.backend.is_empty() { "comfyui" } else { cm.backend.as_str() };
                                    if (!rt_backend.is_empty() && rt_backend != want_backend) || (!rt_arch.is_empty() && !cm.arch.is_empty() && rt_arch != cm.arch) {
                                        self.append_log(
                                            app,
                                            format!(
                                                "Attenzione: questo modello sulla GPU è stato avviato con una versione vecchia dell'app ({rt_backend} · {rt_arch}, ora serve {want_backend} · {}). Riavvialo dalla scheda Server per usare la configurazione corretta.",
                                                cm.arch
                                            ),
                                        )
                                        .await;
                                        let mut st = self.inner.lock().await;
                                        st.snapshot.badge_text = format!("● {} ATTIVO CON CONFIGURAZIONE VECCHIA · RIAVVIA IL MODELLO", model.badge_tag);
                                        st.snapshot.badge_style = BadgeStyle::Warn;
                                    }
                                }
                                if model.is_llm() {
                                    let mut hook_logs = Vec::new();
                                    crate::chat::forget_server(&url);
                                    let reasoning = self.chat.reasoning(&url, &model.alias).await;
                                    desktop_hooks::sync_local_desktop_harness(&url, &model, ctx, &reasoning, &mut |m| hook_logs.push(m));
                                    for hl in hook_logs {
                                        self.append_log(app, hl).await;
                                    }
                                }
                                self.refresh_usage_internal(app).await;
                                self.emit_snapshot(app).await;
                                self.spawn_background_monitors(app.clone());
                                return;
                            }

                            if starting {
                                let launching = j
                                    .get("launcher")
                                    .and_then(|l| l.get("model"))
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(|s| format!(" ({})", s.to_uppercase()))
                                    .unwrap_or_default();
                                {
                                    let mut st = self.inner.lock().await;
                                    if !st.snapshot.is_running && !st.snapshot.is_starting {
                                        st.snapshot.badge_text = format!(
                                            "● AVVIO MODELLO{launching} IN CORSO SU {}...",
                                            asg.accelerator
                                        );
                                        st.snapshot.badge_style = BadgeStyle::Warn;
                                    }
                                }
                                if !silent {
                                    self.append_log(
                                        app,
                                        format!("Caricamento modello già in corso su {hw}: sincronizzazione automatica attiva..."),
                                    )
                                    .await;
                                }
                                self.emit_snapshot(app).await;
                                return;
                            }
                        } else {
                            // Transient discovery timeout: never misreport "no model loaded" when we couldn't inspect the VM.
                            {
                                let mut st = self.inner.lock().await;
                                if !st.snapshot.is_running && !st.snapshot.is_starting {
                                    st.snapshot.badge_text = format!("● GPU ATTIVA: {hw} · RILEVAMENTO SERVIZIO...");
                                    st.snapshot.badge_style = BadgeStyle::Warn;
                                }
                            }
                            if !silent {
                                self.append_log(
                                    app,
                                    format!("GPU {hw} attiva ma controllo remoto temporaneamente occupato: riprovo automaticamente..."),
                                )
                                .await;
                            }
                            self.emit_snapshot(app).await;
                            return;
                        }

                        {
                            let mut st = self.inner.lock().await;
                            if !st.snapshot.is_running && !st.snapshot.is_starting {
                                st.snapshot.badge_text = format!("● GPU ATTIVA: {hw} · PREMI AVVIA SERVER");
                                st.snapshot.badge_style = BadgeStyle::Warn;
                            }
                        }
                        if !silent {
                            self.append_log(
                                app,
                                format!("GPU {hw} attiva ma nessun modello è caricato: premi «Avvia» per avviarlo."),
                            )
                            .await;
                        }
                        self.emit_snapshot(app).await;
                    }
                } else {
                    let changed = {
                        let mut st = self.inner.lock().await;
                        if !st.snapshot.is_starting
                            && (st.active_assignment.is_some() || st.snapshot.is_running || !silent)
                        {
                            st.active_assignment = None;
                            if self.is_media {
                                self.set_media_endpoint(None);
                            }
                            st.session_start_ms = None;
                            st.session_start_balance = None;
                            st.snapshot.is_running = false;
                            st.snapshot.active_endpoint.clear();
                            st.snapshot.active_hardware.clear();
                            st.snapshot.active_url.clear();
                            st.snapshot.badge_text = "● SERVER SPENTO".into();
                            st.snapshot.badge_style = BadgeStyle::Idle;
                            st.snapshot.session_cost_text.clear();
                            st.snapshot.metrics = HardwareMetrics {
                                gen_stage: "In attesa".into(),
                                ..Default::default()
                            };
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        self.emit_snapshot(app).await;
                    }
                }
            }
            Err(e) => {
                if !silent {
                    self.append_log(app, format!("Controllo stato Colab fallito: {e}")).await;
                }
            }
        }
    }

    async fn update_session_cost_internal(&self, app: &AppHandle) {
        let mut changed = false;
        {
            let mut st = self.inner.lock().await;
            if let Some(start_ms) = st.session_start_ms {
                let elapsed_sec = ((chrono::Utc::now().timestamp_millis() - start_ms) / 1000).max(0);
                let mins = elapsed_sec / 60;
                let secs = elapsed_sec % 60;
                let spent = compute_session_spent(
                    st.session_start_balance,
                    st.last_usage.balance,
                    st.last_usage.rate,
                    elapsed_sec,
                );
                st.snapshot.session_cost_text = format!("Sessione: {mins:02}m {secs:02}s · ~{spent:.3} unità");
                changed = true;
            }
        }
        if changed {
            self.emit_snapshot(app).await;
        }
    }

    fn spawn_background_monitors(self: &Arc<Self>, app: AppHandle) {
        let (ctrl, ctrl2, app2) = (Arc::clone(self), Arc::clone(self), app.clone());
        let monitor = async move {
            let (tx, mut rx) = watch::channel(false);
            {
                let mut st = ctrl.inner.lock().await;
                if let Some(old) = st.cancel_bg_tx.take() {
                    let _ = old.send(true);
                }
                st.cancel_bg_tx = Some(tx);
            }

            let mut tick_count: u64 = 0;
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let hb_in_flight = Arc::new(AtomicBool::new(false));
            let hb_down_streak = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let hb_tunnel_fails = Arc::new(std::sync::atomic::AtomicU32::new(0));
            let mut idle_since = std::time::Instant::now();
            let mut idle_warned = false;

            loop {
                tokio::select! {
                    _ = rx.changed() => {
                        if *rx.borrow() {
                            break;
                        }
                    }
                    _ = interval.tick() => {
                        tick_count += 1;
                        let (is_running, is_image, is_streaming, gpu_util, gen_active, url, assignment, model_id) = {
                            let st = ctrl.inner.lock().await;
                            let m = model_by_id(&st.snapshot.active_model_id);
                            (
                                st.snapshot.is_running,
                                m.is_image_or_video(),
                                ctrl.runs.on(&st.snapshot.active_url),
                                st.snapshot.metrics.gpu_util,
                                st.snapshot.metrics.gen_active,
                                st.snapshot.active_url.clone(),
                                st.active_assignment.clone(),
                                st.snapshot.active_model_id.clone(),
                            )
                        };

                        if !is_running {
                            break;
                        }

                        // Track real GPU/chat/media activity for optional idle credit-saver auto-shutdown
                        let active_now = is_streaming
                            || gen_active
                            || gpu_util.unwrap_or(0) >= 8;
                        if active_now {
                            idle_since = std::time::Instant::now();
                            idle_warned = false;
                        }
                        if tick_count.is_multiple_of(15) {
                            let limit_min = read_idle_shutdown_minutes(&ctrl.data_dir);
                            if limit_min > 0 {
                                let idle_secs = idle_since.elapsed().as_secs();
                                let limit_s = limit_min * 60;
                                if !idle_warned && limit_s > 120 && idle_secs >= limit_s - 120 && idle_secs < limit_s {
                                    idle_warned = true;
                                    let msg = format!("Inattività GPU: spegnimento automatico tra 2 minuti (limite {limit_min} min) per risparmiare crediti Colab.");
                                    ctrl.append_log(&app, msg.clone()).await;
                                    storage::notify_desktop("Prometio · Inattività", &msg);
                                } else if idle_secs >= limit_s {
                                    if let Some(ref asg) = assignment {
                                        let msg = format!("GPU inattiva da {limit_min} minuti: spegnimento automatico per risparmiare crediti Colab.");
                                        ctrl.append_log(&app, msg.clone()).await;
                                        storage::notify_desktop("Prometio · GPU spenta", &msg);
                                        let _ = ctrl.api.unassign(&asg.endpoint).await;
                                        {
                                            let mut st = ctrl.inner.lock().await;
                                            st.active_assignment = None;
                                            if ctrl.is_media { ctrl.set_media_endpoint(None); }
                                            st.session_start_ms = None;
                                            st.session_start_balance = None;
                                            st.snapshot.is_running = false;
                                            st.snapshot.active_url.clear();
                                            st.snapshot.active_endpoint.clear();
                                            st.snapshot.active_hardware.clear();
                                            st.snapshot.active_ctx = 0;
                                            st.snapshot.session_cost_text.clear();
                                            st.snapshot.badge_text = "● SERVER SPENTO PER INATTIVITÀ".into();
                                            st.snapshot.badge_style = BadgeStyle::Idle;
                                            st.snapshot.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
                                            st.snapshot.metrics = HardwareMetrics { gen_stage: "In attesa".into(), ..Default::default() };
                                        }
                                        ctrl.refresh_usage_internal(&app).await;
                                        ctrl.emit_snapshot(&app).await;
                                        break;
                                    }
                                }
                            }
                        }

                        // Every 1s: session cost timer
                        ctrl.update_session_cost_internal(&app).await;

                        // Every 1s for Image/Video: live /colab-stats HTTP telemetry
                        if is_image && !url.is_empty() {
                            if let Some(metrics) = ctrl.api.fetch_comfy_metrics(&url).await {
                                {
                                    let mut st = ctrl.inner.lock().await;
                                    st.snapshot.metrics = metrics;
                                }
                                ctrl.emit_snapshot(&app).await;
                            }
                        }

                        // Every 25s: Colab usage + detect remote shutdown + LLM heartbeat
                        if tick_count.is_multiple_of(25) {
                            let mut slot_gone = false;
                            if let Some(u) = ctrl.refresh_usage_internal(&app).await {
                                if u.active_assignments == Some(0) {
                                    slot_gone = true;
                                }
                            }
                            if !slot_gone {
                                if let Some(ref asg) = assignment {
                                    if let Ok(list) = ctrl.api.list_assignments().await {
                                        if !list.iter().any(|a| a.endpoint == asg.endpoint) {
                                            slot_gone = true;
                                        }
                                    }
                                }
                            }
                            if slot_gone {
                                // GPU was shut down from another device (PC/Android)
                                {
                                    let mut st = ctrl.inner.lock().await;
                                    st.active_assignment = None;
                                    if ctrl.is_media {
                                        ctrl.set_media_endpoint(None);
                                    }
                                    st.session_start_ms = None;
                                    st.session_start_balance = None;
                                    st.snapshot.is_running = false;
                                    st.snapshot.active_url.clear();
                                    st.snapshot.active_endpoint.clear();
                                    st.snapshot.active_hardware.clear();
                                    st.snapshot.active_ctx = 0;
                                    st.snapshot.session_cost_text.clear();
                                    st.snapshot.badge_text = "● SERVER SPENTO".into();
                                    st.snapshot.badge_style = BadgeStyle::Idle;
                                    st.snapshot.metrics = HardwareMetrics {
                                        gen_stage: "In attesa".into(),
                                        ..Default::default()
                                    };
                                }
                                ctrl.append_log(&app, "GPU spenta da un altro dispositivo. Stato aggiornato.").await;
                                ctrl.emit_snapshot(&app).await;
                                break;
                            }
                            // Heartbeat on the VM (LLM and image/video): detects a crashed backend and a dead
                            // Cloudflare tunnel (and restarts it). Runs in its own task so the 1 s loop
                            // (session cost, live generation metrics) never stalls behind Jupyter.
                            if let Some(asg) = assignment {
                                if !hb_in_flight.swap(true, Ordering::SeqCst) {
                                    let ctrl_hb = Arc::clone(&ctrl);
                                    let app_hb = app.clone();
                                    let flag = Arc::clone(&hb_in_flight);
                                    let down_streak = Arc::clone(&hb_down_streak);
                                    let tunnel_fails = Arc::clone(&hb_tunnel_fails);
                                    let model_hb = model_by_id(&model_id);
                                    tokio::spawn(async move {
                                        guarded(ctrl_hb.run_heartbeat(&app_hb, &asg, &model_hb, &down_streak, &tunnel_fails, false)).await;
                                        flag.store(false, Ordering::SeqCst);
                                    });
                                }
                            }
                        }
                    }
                }
            }
        };
        // it also switches off a forgotten GPU: after an internal error it starts again
        tokio::spawn(async move {
            if guarded(monitor).await.is_none() {
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                ctrl2.spawn_background_monitors(app2);
            }
        });
    }
}

#[tauri::command]
fn get_catalog() -> CatalogResponse {
    CatalogResponse {
        models: all_models(),
        gpus: all_gpus(),
        api_key: api_key(),
    }
}

#[tauri::command]
async fn get_initial_state(ctrl: State<'_, Arc<AppController>>) -> Result<InitialStateResponse, String> {
    let signed_in = ctrl.auth.is_signed_in().await;
    let has_civitai = !ctrl.auth.get_civitai_token().await.is_empty();
    let has_hf = !ctrl.auth.get_hf_token().await.is_empty();
    let has_dsh = desktop_hooks::has_dsh_installed();
    let mut chats = ServerSnapshot::default();
    ctrl.fill_chats(&mut chats).await;
    let mut st = ctrl.inner.lock().await;
    (st.snapshot.chat_runs, st.snapshot.chat_places) = (chats.chat_runs, chats.chat_places);
    st.snapshot.is_signed_in = signed_in;
    st.snapshot.has_civitai_token = has_civitai;
    st.snapshot.has_hf_token = has_hf;
    st.snapshot.has_dsh = has_dsh;
    if !signed_in && !st.snapshot.is_running && !st.snapshot.is_starting {
        st.snapshot.badge_text = "● LOGIN GOOGLE RICHIESTO".into();
        st.snapshot.badge_style = BadgeStyle::Warn;
    }
    Ok(InitialStateResponse {
        snapshot: st.snapshot.clone(),
        logs: st.logs.clone(),
    })
}

#[tauri::command]
async fn set_selected_model(
    model_id: String,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.selected_model_id = model_id;
    }
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
async fn set_selected_gpu(
    index: usize,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.selected_gpu_index = index.min(all_gpus().len().saturating_sub(1));
    }
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
async fn set_reasoning_effort(
    effort: String,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.reasoning_effort = effort;
    }
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

/// How the active chat model reasons: `levels` it declares, in its template or in its provider's list (empty = not
/// said), whether it can be switched `off`, and `reasons` = false for a model that never does.
#[tauri::command]
async fn model_reasoning_levels(ctrl: State<'_, Arc<AppController>>) -> Result<serde_json::Value, String> {
    let Some(ChatModel { url, alias, .. }) = chat_endpoint(&ctrl).await else {
        return Ok(serde_json::Value::Null);
    };
    let known = if providers::is_external(&url) { Some((providers::thinking_for(&url, &alias), false)) } else { ctrl.chat.choices(&url, &alias).await };
    Ok(known.map_or(serde_json::Value::Null, |(t, limits)| serde_json::json!({ "levels": t.levels, "off": t.off, "reasons": !t.no, "limits": limits })))
}

#[tauri::command]
async fn set_hf_token(token: String, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    ctrl.auth.set_hf_token(token).await;
    let has = !ctrl.auth.get_hf_token().await.is_empty();
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.has_hf_token = has;
    }
    ctrl.append_log(&app, if has { "Token Hugging Face salvato." } else { "Token Hugging Face rimosso." }).await;
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
async fn set_search_api_key(key: String, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<bool, String> {
    ctrl.auth.set_search_api_key(key).await;
    let has = !ctrl.auth.get_search_api_key().await.is_empty();
    ctrl.append_log(&app, if has { "Chiave Brave Search salvata: la chat usa la ricerca ufficiale." } else { "Chiave Brave Search rimossa: la chat usa le fonti gratuite." }).await;
    Ok(has)
}

#[tauri::command]
async fn has_search_api_key(ctrl: State<'_, Arc<AppController>>) -> Result<bool, String> {
    Ok(!ctrl.auth.get_search_api_key().await.is_empty())
}

#[tauri::command]
async fn set_civitai_token(
    token: String,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    ctrl.auth.set_civitai_token(token).await;
    let has = !ctrl.auth.get_civitai_token().await.is_empty();
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.has_civitai_token = has;
    }
    ctrl.append_log(&app, if has { "Token CivitAI salvato." } else { "Token CivitAI rimosso." }).await;
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

#[tauri::command]
async fn start_oauth(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    Ok(ctrl.auth.build_auth_url().await)
}

#[tauri::command]
async fn finish_oauth(
    code: String,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    ctrl.auth.exchange_auth_code(&code).await?;
    {
        let mut st = ctrl.inner.lock().await;
        st.snapshot.is_signed_in = true;
    }
    ctrl.append_log(&app, "Accesso Google Colab completato!").await;
    refresh_status(app, ctrl).await
}

#[tauri::command]
async fn sign_out(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    ctrl.auth.sign_out().await;
    ctrl.stop_background_loops().await;
    ctrl.jupyter.cancel_active().await;
    if let Some(m) = ctrl.media_slot() {
        m.stop_background_loops().await;
        m.jupyter.cancel_active().await;
        m.set_media_endpoint(None);
        {
            let mut st = m.inner.lock().await;
            if let Some(tx) = st.cancel_start_tx.take() {
                let _ = tx.send(true);
            }
            st.snapshot.is_signed_in = false;
            st.snapshot.is_running = false;
            st.snapshot.is_starting = false;
            st.snapshot.is_stopping = false;
            st.snapshot.active_url.clear();
            st.snapshot.active_endpoint.clear();
            st.snapshot.active_hardware.clear();
            st.snapshot.session_cost_text.clear();
            st.snapshot.badge_text = "Spenta".into();
            st.snapshot.badge_style = BadgeStyle::Idle;
            st.active_assignment = None;
        }
        m.emit_snapshot(&app).await;
    }
    {
        let mut st = ctrl.inner.lock().await;
        if let Some(tx) = st.cancel_start_tx.take() {
            let _ = tx.send(true);
        }
        st.snapshot.is_starting = false;
        st.snapshot.is_stopping = false;
        st.snapshot.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
        st.snapshot.session_cost_text.clear();
        st.session_start_ms = None;
        st.session_start_balance = None;
        st.snapshot.is_signed_in = false;
        st.snapshot.is_running = false;
        st.snapshot.active_url.clear();
        st.snapshot.active_endpoint.clear();
        st.snapshot.active_hardware.clear();
        st.snapshot.badge_text = "● LOGIN GOOGLE RICHIESTO".into();
        st.snapshot.badge_style = BadgeStyle::Warn;
        st.snapshot.usage_summary = "N/D".into();
        st.active_assignment = None;
    }
    ctrl.append_log(&app, "Disconnesso dall'account Google.").await;
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

/// Release channel shown in the app and in the file names ("beta 1.1.0"); the number is the Cargo version.
pub const RELEASE_CHANNEL: &str = "beta";
/// Not an error: the start ends because the user asked so.
const START_CANCELLED: &str = "Avvio annullato dall'utente.";
/// Colab answers HTTP 412 to /assign when the account already has as many GPUs on as it may.
const GPU_BLOCKED_MSG: &str = "Google ha fermato le richieste di GPU da questo account, di solito per troppi tentativi ravvicinati. Prometio non riprova: aspetta qualche ora, poi prova dalla pagina di Colab. Se resta bloccato, scrivi a Google da lì (Guida → Invia feedback).";
const GPU_LIMIT_MSG: &str = "Il tuo account Colab tiene accesa una sola GPU alla volta e ne hai già una accesa. Spegni l'altra sessione, oppure genera le immagini via API (Impostazioni → Immagini via API).";

#[tauri::command]
fn app_version() -> String {
    format!("{RELEASE_CHANNEL} {}", env!("CARGO_PKG_VERSION"))
}

#[tauri::command]
async fn refresh_status(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    ctrl.sync_from_colab_once(&app, false).await;
    Ok(())
}

/// Environment variables + script for the remote Colab launcher of `model`.
/// Shared by the app and by the live test tool so both run exactly the same remote code.
/// Private Hugging Face repo holding llama.cpp builds with native kernels for T4 (sm_75) and A100 (sm_80):
/// the official release only ships PTX for them, which the driver recompiles on every new VM (~6 min on T4).
/// Last automatic configuration that started fine, per "<GPU>|<model>" (launch_hints.json in the app data dir).
/// The ones without "auto" are from versions that also kept starts with settings chosen by hand: a small context
/// chosen once would have stayed for ever.
fn launch_hint_get(dir: &std::path::Path, key: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("launch_hints.json")).ok()?).ok()?;
    v.get(key).filter(|h| h["auto"] == true).cloned()
}

fn launch_hint_put(dir: &std::path::Path, key: &str, mut hint: Value) {
    static LOCK: std::sync::LazyLock<std::sync::Mutex<()>> = std::sync::LazyLock::new(|| std::sync::Mutex::new(()));
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    hint["updatedAt"] = serde_json::json!(chrono::Utc::now().timestamp_millis());
    let p = dir.join("launch_hints.json");
    let mut v: Value = storage::read_json_with_backup(&p).unwrap_or(Value::Object(Default::default()));
    if let Some(o) = v.as_object_mut() {
        o.insert(key.to_string(), hint);
    }
    let _ = storage::atomic_write_str(&p, &v.to_string(), false);
}

pub const PREBUILT_LLAMA_REPO: &str = "SickoZack/colab-ai-llamacpp";

pub fn remote_launch_spec(
    model: &AiModelOption,
    civitai_tok: &str,
    hf_tok: &str,
) -> (HashMap<String, String>, &'static str) {
    let mut env_vars = HashMap::new();
    env_vars.insert("COLAB_API_KEY".into(), api_key());
    if model.is_llm() {
        env_vars.insert("PREBUILT_LLAMA_REPO".into(), PREBUILT_LLAMA_REPO.into());
        env_vars.insert("HF_TOKEN".into(), hf_tok.to_string());
        env_vars.insert("LLM_MODEL".into(), model.id.clone());
        env_vars.insert("COLAB_LLM_MODE".into(), model.id.clone());
        // models added from the model browser: repo + quantizations, the VM picks and tunes by itself
        env_vars.insert(
            "CUSTOM_LLM".into(),
            hub::custom_spec(&model.id).map(|m| hub::launch_json(&m)).unwrap_or_default(),
        );
        // Never let a stale image-model selection from a previous run leak into this kernel
        env_vars.insert("COLAB_IMAGE_MODEL".into(), String::new());
        // The kernel keeps the variables of the previous start: with automatic settings an old MODEL_SETTINGS
        // (another model's engine, version, context) would come back. Cleared here, set again by the start.
        for k in ["MODEL_SETTINGS", "AUTO_ENGINE", "LAUNCH_HINT", "ENGINE_HINTS"] {
            env_vars.insert(k.into(), String::new());
        }
        (env_vars, SCRIPT_REMOTE_START)
    } else {
        env_vars.insert("COLAB_IMAGE_MODEL".into(), model.image_model_env.clone());
        env_vars.insert("CIVITAI_TOKEN".into(), civitai_tok.to_string());
        env_vars.insert("HF_TOKEN".into(), hf_tok.to_string());
        // legacy single-file checkpoint image models
        env_vars.insert(
            "CHECKPOINT_SPEC".into(),
            hub::custom_spec(&model.id)
                .filter(|m| m.kind == "image" && model.image_model_env == "checkpoint")
                .map(|m| hub::checkpoint_json(&m))
                .unwrap_or_default(),
        );
        // universal image & video models (HF safetensors / GGUF / Diffusers / CivitAI)
        env_vars.insert(
            "CUSTOM_MEDIA_SPEC".into(),
            hub::custom_spec(&model.id)
                .filter(|m| m.kind == "image" || m.kind == "video")
                .map(|m| hub::custom_media_json(&m))
                .unwrap_or_default(),
        );
        (env_vars, SCRIPT_REMOTE_COMFYUI)
    }
}

/// Remote scripts, exposed for the live test tool (examples/live_probe.rs).
pub fn remote_scripts() -> (&'static str, &'static str) {
    (SCRIPT_REMOTE_DISCOVER, SCRIPT_REMOTE_HEARTBEAT)
}

pub fn heartbeat_env(model: &AiModelOption) -> HashMap<String, String> {
    let mut env = HashMap::new();
    env.insert("COLAB_API_KEY".into(), api_key());
    env.insert(
        "SERVICE_MODE".into(),
        if model.is_llm() { "llm".into() } else { "ui".into() },
    );
    env.insert("FORCE_CF_RESTART".into(), "0".into());
    env
}

/// What a machine of Colab says of itself: how it is doing, and the server that runs on it.
async fn ask_machine(jupyter: &ColabJupyterClient, asg: &ColabAssignment) -> (Option<Value>, Option<Value>) {
    let env = HashMap::from([("COLAB_API_KEY".to_string(), api_key())]);
    let (mut metrics, mut disc) = (None, None);
    let _ = jupyter
        .execute_python_side(&asg.proxy_url, &asg.proxy_token, SCRIPT_REMOTE_DISCOVER, &env, 20, |line| {
            for (marker, slot) in [("METRICS_JSON=", &mut metrics), ("DISCOVER_JSON=", &mut disc)] {
                if let Some(j) = line.find(marker).and_then(|p| serde_json::from_str::<Value>(line[p + marker.len()..].trim()).ok()) { *slot = Some(j); }
            }
        })
        .await;
    (metrics, disc)
}

/// Parses the `DISCOVER_JSON=` payload printed by SCRIPT_REMOTE_DISCOVER.
pub fn parse_discover(j: &Value) -> (bool, bool, String, String, i64) {
    (
        j.get("alive").and_then(|v| v.as_bool()).unwrap_or(false),
        j.get("starting").and_then(|v| v.as_bool()).unwrap_or(false),
        j.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        j.get("mode").and_then(|v| v.as_str()).unwrap_or("qwen4").to_string(),
        j.get("ctx").and_then(|v| v.as_i64()).unwrap_or(0),
    )
}

#[tauri::command]
async fn start_or_switch_server(
    model_id: Option<String>,
    gpu_index: Option<usize>,
    gpus: Option<Vec<String>>, // with "Auto": only these (the buttons under the selector)
    slot: Option<String>,
    app: AppHandle,
    ctrl_main: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    let ctrl_state: Arc<AppController> = ctrl_main.slot(slot.as_deref());
    if !ctrl_state.auth.is_signed_in().await {
        return Err("Effettua prima il login con Google.".into());
    }

    let (selected_model_id, selected_gpu_idx, already_starting, existing_asg) = {
        let mut st = ctrl_state.inner.lock().await;
        // The UI sends what the user actually sees in the selectors: it always wins over the
        // snapshot, which can be stale (1 Hz metric snapshots raced the dropdown change).
        if let Some(mid) = model_id.filter(|m| all_models().iter().any(|x| &x.id == m)) {
            st.snapshot.selected_model_id = mid;
        }
        if let Some(gi) = gpu_index {
            st.snapshot.selected_gpu_index = gi.min(all_gpus().len().saturating_sub(1));
        }
        (
            st.snapshot.selected_model_id.clone(),
            st.snapshot.selected_gpu_index,
            st.snapshot.is_starting || st.snapshot.is_stopping,
            st.active_assignment.clone(),
        )
    };
    if already_starting {
        return Err("Avvio o spegnimento già in corso.".into());
    }

    let mut model = model_by_id(&selected_model_id);
    let ms = sync::model_settings_for(&ctrl_state, &model.id);
    let engine = ms.as_ref().and_then(|s| s.get("engine").and_then(|v| v.as_str())).unwrap_or("").to_string();
    if model.is_llm() && engine == "strata" {
        model.timeout_sec = 4500; // the first start prepares the model's files; if it fails, llama.cpp starts after it
    }
    // "Use the RAM too" or an engine made for it (model settings): MoE experts may go to the machine RAM, so more GPUs can run it
    if model.is_llm() && model.id.starts_with("custom_") {
        let use_ram = ms.as_ref().and_then(|s| s.get("useRam").and_then(|v| v.as_bool())).unwrap_or(false);
        // "Solo GPU" keeps the GPU-only list; GPU + RAM, FreeToken and Strata (llama.cpp + RAM takes over) and Automatico
        // (picks the RAM when the GPU alone is not enough) may use the machine RAM
        if let Some(cm) = hub::custom_spec(&model.id) {
            if engine != "gpu" && (use_ram || !engine.is_empty() || ms.as_ref().is_none_or(|s| s.get("cpuMoe").is_none())) {
                model.excluded_gpus = hub::excluded_gpus(&cm.quants, true);
            } else {
                // all on the GPU: a model with Engram keeps it in RAM, only the rest has to fit
                let tok = ctrl_state.auth.get_hf_token().await;
                if let Some(f) = gguf::start_facts(&ctrl_state.data_dir, &model.id, "T4", &tok).await.filter(|f| !f.engram.is_empty()) {
                    model.excluded_gpus = hub::excluded_gpus(&f.gpu_quants, false);
                }
            }
        }
    }
    // A LoRA / Mac-only file added as an image/video model would only fail on the GPU: say it before paying for one
    if model.id.starts_with(hub::IMAGE_ID_PREFIX) || model.id.starts_with(hub::VIDEO_ID_PREFIX) {
        hub::check_media_models(&ctrl_state).await;
        if let Some(p) = hub::media_problem(&model.id) {
            return Err(format!("{p} (scheda Modelli → I miei modelli)"));
        }
    }
    let hf_tok = ctrl_state.auth.get_hf_token().await;
    if let Some(p) = hub::access_problem(&model.id, &hf_tok).await {
        return Err(p);
    }
    let civitai_tok = ctrl_state.auth.get_civitai_token().await;
    if model.requires_civitai && civitai_tok.is_empty() {
        return Err("Questo modello richiede un token CivitAI. Impostalo dal pulsante CivitAI.".into());
    }

    // Stop any running background monitors / heartbeats BEFORE switching or starting,
    // so they never race or block the Jupyter kernel while the new model boots!
    ctrl_state.stop_background_loops().await;
    ctrl_state.jupyter.cancel_active().await;

    let ctrl = Arc::clone(&ctrl_state);
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let seq = {
        let mut st = ctrl.inner.lock().await;
        st.start_seq += 1;
        st.cancel_start_tx = Some(cancel_tx);
        st.snapshot.is_starting = true;
        st.snapshot.is_running = false;
        st.snapshot.is_stopping = false;
        st.snapshot.active_url.clear();
        st.snapshot.badge_text = if existing_asg.is_some() {
            format!("● CAMBIO MODELLO → {}...", model.badge_tag)
        } else {
            "● RICHIESTA GPU COLAB...".into()
        };
        st.snapshot.badge_style = BadgeStyle::Warn;
        st.snapshot.stop_btn_label = "ANNULLA AVVIO".into();
        st.start_seq
    };
    ctrl.emit_snapshot(&app).await;

    tokio::spawn(async move {
        let start = async {
            // 1. Obtain or reuse GPU assignment (always refreshing proxy_token from Colab!)
            let mut reused_existing_gpu = false;
            let existing_asg = match existing_asg {
                None => None,
                Some(asg) => match ctrl.api.list_assignments().await {
                    // fresh from the list: its key is never an old one
                    Ok(list) => {
                        let fresh = list.into_iter().find(|a| a.endpoint == asg.endpoint);
                        if fresh.is_none() {
                            ctrl.append_log(&app, "La GPU di prima non è più accesa: ne chiedo una nuova...").await;
                        }
                        fresh
                    }
                    Err(_) => Some(asg), // no network for a moment: it says nothing on the GPU
                },
            };
            let assignment = if let Some(active_asg) = existing_asg {
                if model.gpu_incompatible(&active_asg.accelerator) {
                    return Err(format!(
                        "{} non entra nella GPU {} attuale. Spegni il server e richiedi una GPU più grande.",
                        model.badge_tag,
                        active_asg.accelerator
                    ));
                }
                ctrl.append_log(
                    &app,
                    format!(
                        "Riutilizzo GPU attiva {} ({}) per cambio modello in-place → {}...",
                        active_asg.accelerator, active_asg.shape, model.badge_tag
                    ),
                )
                .await;
                reused_existing_gpu = true;
                active_asg
            } else {
                // Check if Colab already has an active assignment
                let current_list = if ctrl.is_media { vec![] } else { ctrl.my_list().await.unwrap_or_default() };
                if let Some(first) = current_list.first().cloned() {
                    if model.gpu_incompatible(&first.accelerator) {
                        return Err(format!("È già attiva una {} su Colab, incompatibile con questo modello. Spegni prima il server.", first.accelerator));
                    }
                    ctrl.append_log(
                        &app,
                        format!("Trovata GPU già attiva su Colab: {} ({})", first.accelerator, first.shape),
                    )
                    .await;
                    reused_existing_gpu = true;
                    first
                } else {
                    let gpus_list = all_gpus();
                    let gpu_opt = gpus_list.get(selected_gpu_idx).cloned().unwrap_or_else(|| gpus_list[0].clone());
                    let mut candidates: Vec<String> = gpu_opt.gpus;
                    let wanted = gpus.filter(|g| candidates.len() > 1 && !g.is_empty());
                    if let Some(w) = &wanted {
                        candidates.retain(|g| w.iter().any(|x| x.eq_ignore_ascii_case(g)));
                    }
                    if model.no_t4 || !model.excluded_gpus.is_empty() {
                        candidates.retain(|g| !model.gpu_incompatible(g));
                        if candidates.is_empty() {
                            return Err(match wanted {
                                Some(w) => format!("Questo modello non entra nelle GPU che accetti ({}): accendine altre sotto «Auto».", w.join(", ")),
                                None => "Questo modello non entra nella GPU scelta. Seleziona Auto o una GPU più grande.".into(),
                            });
                        }
                    }

                    // Check plan eligibility via ccu-info: block single unavailable GPU, filter Auto modes
                    let eligible = ctrl
                        .refresh_usage_internal(&app)
                        .await
                        .map(|u| u.eligible_gpus)
                        .unwrap_or_default();
                    if !eligible.is_empty() {
                        let filtered: Vec<String> = candidates
                            .iter()
                            .filter(|g| eligible.iter().any(|e| e.eq_ignore_ascii_case(g)))
                            .cloned()
                            .collect();
                        if filtered.is_empty() {
                            return Err(format!(
                                "La GPU {} non è disponibile nel tuo piano Colab attuale (abilitate: {}).",
                                candidates.join("/"),
                                eligible.join(", ")
                            ));
                        }
                        if candidates.len() > 1 && filtered.len() < candidates.len() {
                            ctrl.append_log(
                                &app,
                                format!("GPU abilitate sul tuo account: {}", filtered.join(" → ")),
                            )
                            .await;
                        }
                        candidates = filtered;
                    }

                    let is_parallel = gpu_opt.parallel;
                    let preexisting_eps: std::collections::HashSet<String> = ctrl
                        .api
                        .list_assignments()
                        .await
                        .unwrap_or_default()
                        .into_iter()
                        .map(|a| a.endpoint)
                        .collect();
                    let mut attempt: u32 = 0;
                    let colab = AccountColab { ctrl: Arc::clone(&ctrl), app: app.clone() };
                    if !ctrl.api.public_ready() {
                        ctrl.append_log(&app, "Preparo la nuova interfaccia di Colab (solo la prima volta)...").await;
                        let ready = tokio::select! {
                            _ = gpu_pick::cancelled(&mut cancel_rx) => return Err(START_CANCELLED.into()),
                            r = ctrl.api.open_public(true) => r,
                        };
                        ctrl.append_log(&app, if ready { "Nuova interfaccia di Colab attiva: le GPU più forti ora hanno il tempo di arrivare." } else { "Uso la vecchia interfaccia di Colab, che spesso non fa in tempo a dare le GPU più forti. Per quella nuova serve un progetto Google Cloud (gratis, senza carta): si crea da console.cloud.google.com." }).await;
                    }

                    let (assignment, used_parallel) = if gpu_opt.choose && !ctrl.is_media {
                        match ctrl.let_the_user_choose(&app, &candidates, &colab, &cancel_rx, seq).await {
                            gpu_pick::Chosen::Gpu(g) => (g, false),
                            gpu_pick::Chosen::Cancelled => return Err(START_CANCELLED.into()),
                            gpu_pick::Chosen::Full => return Err(GPU_LIMIT_MSG.into()),
                            gpu_pick::Chosen::Blocked => return Err(GPU_BLOCKED_MSG.into()),
                        }
                    } else { loop {
                        if *cancel_rx.borrow() {
                            return Err(START_CANCELLED.into());
                        }
                        attempt += 1;

                        // Reconcile on retries: check if a slow-booting GPU from a previous attempt (or another device) is now active!
                        if attempt > 1 {
                            let candidates_now = if ctrl.is_media {
                                let peer_ep = ctrl.peer_active_endpoint().await;
                                ctrl.api
                                    .list_assignments()
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .filter(|a| !preexisting_eps.contains(&a.endpoint) && Some(&a.endpoint) != peer_ep.as_ref())
                                    .collect()
                            } else {
                                ctrl.my_list().await.unwrap_or_default()
                            };
                            if let Some(first) = candidates_now.into_iter().next() {
                                if !model.gpu_incompatible(&first.accelerator) {
                                    ctrl.append_log(
                                        &app,
                                        format!(
                                            "GPU {} ({}) ora attiva su Colab! Aggancio immediato.",
                                            first.accelerator, first.shape
                                        ),
                                    )
                                    .await;
                                    break (first, is_parallel);
                                }
                            }
                        }

                        let mut acquired: Option<ColabAssignment> = None;
                        // HTTP 412 on /assign = too many GPUs on at once for this account (as in Google's own client)
                        let mut only_412 = true;
                        let mut any_fail = false;
                        let mut blocked = false;

                        if is_parallel {
                            ctrl.append_log(
                                &app,
                                match candidates.iter().map(|g| g.as_str()).partition::<Vec<&str>, _>(|g| *g != "T4") {
                                    (strong, last) if !strong.is_empty() && !last.is_empty() => {
                                        format!("Chiedo insieme {}; la T4 solo se sono occupate (tentativo #{attempt})...", strong.join(", "))
                                    }
                                    _ => format!("Chiedo insieme {} (tentativo #{attempt})...", candidates.join(", ")),
                                },
                            )
                            .await;
                            let asked = gpu_pick::ask_together(&candidates, &colab, &cancel_rx).await;
                            acquired = asked.best;
                            if acquired.is_none() && *cancel_rx.borrow() {
                                return Err(START_CANCELLED.into());
                            }
                            any_fail |= !asked.refused.is_empty();
                            only_412 &= asked.refused.iter().all(|(_, e)| e.code == 412);
                            blocked |= asked.refused.iter().any(|(_, e)| e.code == colab_api::BLOCKED);
                            if acquired.is_none() {
                                // one given while the connection broke, or that needed longer than the answer
                                let mut on = if ctrl.is_media {
                                    let peer_ep = ctrl.peer_active_endpoint().await;
                                    ctrl.api
                                        .list_assignments()
                                        .await
                                        .unwrap_or_default()
                                        .into_iter()
                                        .filter(|a| !preexisting_eps.contains(&a.endpoint) && Some(&a.endpoint) != peer_ep.as_ref())
                                        .collect()
                                } else {
                                    ctrl.my_list().await.unwrap_or_default()
                                };
                                on.retain(|a| !model.gpu_incompatible(&a.accelerator));
                                acquired = on.into_iter().min_by_key(|a| gpu_rank(&a.accelerator));
                            }
                            if acquired.is_none() && any_fail {
                                let mut why: Vec<String> = asked.refused.iter().map(|(g, e)| format!("{g}: {e}")).collect();
                                why.dedup();
                                ctrl.append_log(&app, format!("Tentativo #{attempt}: {}", why.join(" | "))).await;
                            }
                        } else {
                            for gpu in &candidates {
                                if *cancel_rx.borrow() {
                                    return Err(START_CANCELLED.into());
                                }
                                let req_hm = gpu_opt.high_mem.unwrap_or(true);
                                let allow_std_fallback = gpu_opt.high_mem.is_none();
                                let shape_hint = match gpu_opt.high_mem {
                                    Some(true) => " (High-RAM / 80 GB)",
                                    Some(false) => " (Standard / 40 GB)",
                                    None => "",
                                };
                                ctrl.append_log(&app, format!("Richiesta GPU {gpu}{shape_hint}...")).await;
                                let answer = tokio::select! {
                                    biased;
                                    _ = gpu_pick::cancelled(&mut cancel_rx) => return Err(START_CANCELLED.into()),
                                    r = gpu_pick::Colab::ask(&colab, gpu.clone(), req_hm) => r,
                                };
                                match answer {
                                    Ok(asg) => {
                                        acquired = Some(asg);
                                        break;
                                    }
                                    Err(e) => {
                                        any_fail = true;
                                        blocked |= e.code == colab_api::BLOCKED;
                                        if e.code != 412 {
                                            only_412 = false;
                                        }
                                        if e.code == 412 {
                                            // Session limit hit -> check if a GPU is already active!
                                            let recovered = if ctrl.is_media {
                                                let peer_ep = ctrl.peer_active_endpoint().await;
                                                ctrl.api
                                                    .list_assignments()
                                                    .await
                                                    .unwrap_or_default()
                                                    .into_iter()
                                                    .filter(|a| !preexisting_eps.contains(&a.endpoint) && Some(&a.endpoint) != peer_ep.as_ref())
                                                    .collect()
                                            } else {
                                                ctrl.my_list().await.unwrap_or_default()
                                            };
                                            if let Some(first) = recovered.into_iter().next() {
                                                if !model.gpu_incompatible(&first.accelerator) {
                                                    acquired = Some(first);
                                                    break;
                                                }
                                            }
                                        }
                                        // Fallback to Standard RAM only when high_mem was not explicitly forced
                                        if allow_std_fallback && colab_api::should_send_high_mem_param(gpu, true) && !matches!(e.code, 412 | colab_api::BLOCKED) {
                                            let answer = tokio::select! {
                                                biased;
                                                _ = gpu_pick::cancelled(&mut cancel_rx) => return Err(START_CANCELLED.into()),
                                                r = gpu_pick::Colab::ask(&colab, gpu.clone(), false) => r,
                                            };
                                            match answer {
                                                Ok(asg) => {
                                                    acquired = Some(asg);
                                                    break;
                                                }
                                                Err(e2) => {
                                                    ctrl.append_log(&app, format!("{gpu} non disponibile ({e2}).")).await;
                                                }
                                            }
                                        } else {
                                            ctrl.append_log(&app, format!("{gpu}{shape_hint} non disponibile ({e}).")).await;
                                        }
                                    }
                                }
                            }
                        }

                        if let Some(asg) = acquired {
                            break (asg, is_parallel);
                        }
                        if *cancel_rx.borrow() {
                            return Err(START_CANCELLED.into());
                        }

                        if blocked {
                            return Err(GPU_BLOCKED_MSG.into());
                        }
                        // Waiting is pointless while another GPU of the account is on: say so at once
                        if any_fail && only_412 && !ctrl.api.list_assignments().await.unwrap_or_default().is_empty() {
                            return Err(GPU_LIMIT_MSG.into());
                        }

                        // In line, with longer and longer rests (Auto, Auto veloce, Auto parallelo, or a single GPU)
                        let pause = gpu_pick::rest(attempt);
                        let label = if is_parallel {
                            "AUTO PARALLELO".to_string()
                        } else if candidates.len() == 1 {
                            candidates[0].clone()
                        } else {
                            candidates.join("/")
                        };
                        ctrl.append_log(
                            &app,
                            format!("In coda per {label} (tentativo #{attempt}): riprovo tra {}...", if pause.as_secs() < 120 { format!("{} s", pause.as_secs()) } else { format!("{} min", pause.as_secs() / 60) }),
                        )
                        .await;
                        {
                            let mut st = ctrl.inner.lock().await;
                            st.snapshot.badge_text = format!("● IN CODA {label} (#{attempt})...");
                        }
                        ctrl.emit_snapshot(&app).await;

                        tokio::select! {
                            _ = cancel_rx.changed() => {
                                if *cancel_rx.borrow() {
                                    return Err("Coda GPU annullata dall'utente.".into());
                                }
                            }
                            _ = tokio::time::sleep(pause) => {}
                        }
                    } };
                    // Parallel requests that were aborted client-side may still complete on Colab's side a few
                    // seconds later: sweep and release any extra GPU so only one keeps consuming credits.
                    if used_parallel {
                        let api_sweep = Arc::clone(&ctrl.api);
                        let keep = assignment.endpoint.clone();
                        let ctrl_sweep = Arc::clone(&ctrl);
                        let app_sweep = app.clone();
                        let preexisting_sweep = preexisting_eps.clone();
                        tokio::spawn(async move {
                            for delay in [8u64, 25, 60] {
                                tokio::time::sleep(std::time::Duration::from_secs(delay)).await;
                                let still_ours = {
                                    let st = ctrl_sweep.inner.lock().await;
                                    st.active_assignment.as_ref().map(|a| a.endpoint == keep).unwrap_or(false)
                                };
                                if !still_ours {
                                    return;
                                }
                                let peer_ep = ctrl_sweep.peer_active_endpoint().await;
                                if let Ok(list) = ctrl_sweep.api.list_assignments().await {
                                    for extra in list.into_iter().filter(|a| {
                                        a.endpoint != keep
                                            && !preexisting_sweep.contains(&a.endpoint)
                                            && Some(&a.endpoint) != peer_ep.as_ref()
                                    }) {
                                        ctrl_sweep
                                            .append_log(&app_sweep, format!("Rilascio GPU extra rimasta attiva: {} ({})", extra.accelerator, extra.endpoint))
                                            .await;
                                        let _ = api_sweep.unassign(&extra.endpoint).await;
                                    }
                                }
                            }
                        });
                    }
                    assignment
                }
            };

            // The user may have pressed "ANNULLA" while the assign request was in flight: never keep
            // (and pay for) a GPU nobody wants anymore.
            if *cancel_rx.borrow() {
                if !reused_existing_gpu {
                    ctrl.append_log(&app, format!("Avvio annullato: rilascio GPU {} appena assegnata...", assignment.accelerator)).await;
                    let _ = ctrl.api.unassign(&assignment.endpoint).await;
                }
                return Err(START_CANCELLED.into());
            }

            let hw_label = format!("{} ({})", assignment.accelerator, assignment.shape);
            {
                let mut st = ctrl.inner.lock().await;
                st.active_assignment = Some(assignment.clone());
                if ctrl.is_media {
                    ctrl.set_media_endpoint(Some(&assignment.endpoint));
                }
                st.snapshot.active_endpoint = assignment.endpoint.clone();
                st.snapshot.active_hardware = hw_label.clone();
                st.snapshot.badge_text = format!("● AVVIO {} SU {}...", model.badge_tag, assignment.accelerator);
                if st.session_start_ms.is_none() {
                    st.session_start_ms = Some(chrono::Utc::now().timestamp_millis());
                }
            }
            ctrl.emit_snapshot(&app).await;
            if reused_existing_gpu {
                ctrl.append_log(&app, "Sblocco kernel Jupyter Colab prima del cambio modello...").await;
                ctrl.jupyter
                    .interrupt_kernel(&assignment.proxy_url, &assignment.proxy_token)
                    .await;
                tokio::time::sleep(std::time::Duration::from_millis(600)).await;
            }
            ctrl.append_log(&app, format!("GPU pronta: {hw_label} · Avvio script remoto...")).await;

            // 2. Build environment variables & choose script
            let hf_tok = ctrl.auth.get_hf_token().await;
            let (mut env_vars, script) = remote_launch_spec(&model, &civitai_tok, &hf_tok);
            tailscale::add_env(&mut env_vars, &assignment.accelerator);
            if tailscale::enabled() {
                ctrl.append_log(&app, "Tailscale attivo: collego la GPU anche alla tua rete privata (Cloudflare resta di riserva).").await;
            }
            // Configuration that worked last time on this GPU type + model (slots, vision placement, context)
            let hint_key = format!("{}|{}", assignment.accelerator, model.id);
            let saved_ms = sync::model_settings_for(&ctrl, &model.id);
            // Motore «Automatico» (no engine chosen): the app picks all on the GPU, GPU + RAM or FreeToken for this GPU
            if model.is_llm() && model.id.starts_with("custom_") {
                let chosen = saved_ms.as_ref().is_some_and(|s| {
                    s.get("engine").and_then(|v| v.as_str()).is_some_and(|e| !e.is_empty())
                        || s.get("useRam").and_then(|v| v.as_bool()).unwrap_or(false)
                        || s.get("cpuMoe").and_then(|v| v.as_u64()).unwrap_or(0) > 0
                });
                let facts = gguf::start_facts(&ctrl.data_dir, &model.id, &assignment.accelerator, &hf_tok).await;
                // the architecture (which engines can read it) and the Engram of each version: the VM keeps it in RAM
                // and leaves it out when it picks the version
                if let Some(f) = facts.as_ref() {
                    if let Ok(mut spec) = serde_json::from_str::<serde_json::Value>(env_vars.get("CUSTOM_LLM").map(|s| s.as_str()).unwrap_or("")) {
                        spec["engram"] = serde_json::json!(f.engram);
                        spec["arch"] = serde_json::json!(f.arch);
                        env_vars.insert("CUSTOM_LLM".into(), spec.to_string());
                    }
                }
                if !chosen {
                    if let Some(eng) = facts.as_ref().map(|f| f.auto_engine) {
                        env_vars.insert("AUTO_ENGINE".into(), eng.into());
                        let what = match eng {
                            "freetoken" => "FreeToken (esperti nella RAM, i più usati in cache sulla GPU)",
                            "ram" => "llama.cpp con GPU + RAM (gli esperti che non entrano vanno nella RAM)",
                            _ => "llama.cpp tutto sulla GPU",
                        };
                        ctrl.append_log(&app, format!("Motore automatico su {}: {what}.", assignment.accelerator)).await;
                    }
                }
            }
            let automatic = saved_ms.is_none();
            if model.is_llm() { env_vars.insert("ENGINE_HINTS".into(), engines::hints(&ctrl.data_dir, &assignment.accelerator, &model.id).to_string()); }
            if let Some(ms) = saved_ms {
                env_vars.insert("MODEL_SETTINGS".into(), ms.to_string());
                ctrl.append_log(&app, "Uso le tue impostazioni manuali per questo modello.").await;
            } else if model.is_llm() {
                if let Some(h) = launch_hint_get(&ctrl.data_dir, &hint_key) {
                    env_vars.insert("LAUNCH_HINT".into(), h.to_string());
                }
            }
            ctrl.append_log(
                &app,
                format!(
                    "Modello richiesto: {} ({})",
                    model.label,
                    if model.is_llm() { model.alias.clone() } else { model.image_model_env.clone() }
                ),
            )
            .await;

            let ready: Arc<std::sync::Mutex<(String, i64, String)>> =
                Arc::new(std::sync::Mutex::new((String::new(), 0, String::new())));
            let ready_cb = Arc::clone(&ready);
            let hint_dir_cb = ctrl.data_dir.clone();
            let hint_key_cb = hint_key.clone();
            let remote_failed = Arc::new(AtomicBool::new(false));
            let remote_failed_cb = Arc::clone(&remote_failed);
            let ctrl_cb = Arc::clone(&ctrl);
            let app_cb = app.clone();
            // One ordered consumer for remote log lines (spawning a task per line shuffled the log)
            let (log_tx, mut log_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let log_ctrl = Arc::clone(&ctrl);
            let log_app = app.clone();
            let log_task = tokio::spawn(async move {
                while let Some(l) = log_rx.recv().await {
                    if let Some(u) = l.trim().strip_prefix("TS_LOGIN_URL=") {
                        if tailscale::ask_login(&log_app, u) {
                            log_ctrl.append_log(&log_app, format!("Tailscale: approva la GPU da questa pagina: {} Intanto il modello continua a caricarsi.", u.trim())).await;
                        }
                        continue;
                    }
                    log_ctrl.append_log(&log_app, l).await;
                }
            });

            let ok = ctrl
                .jupyter
                .execute_python(
                    &assignment.proxy_url,
                    &assignment.proxy_token,
                    script,
                    &env_vars,
                    model.timeout_sec,
                    move |line| {
                        if let Some(pos) = line.find("METRICS_JSON=") {
                            let rest = &line[pos + "METRICS_JSON=".len()..];
                            if let Ok(j) = serde_json::from_str::<Value>(rest.trim()) {
                                let m = parse_metrics_json(&j);
                                let c2 = Arc::clone(&ctrl_cb);
                                let a2 = app_cb.clone();
                                tokio::spawn(async move {
                                    {
                                        let mut st = c2.inner.lock().await;
                                        st.snapshot.metrics = m;
                                    }
                                    c2.emit_snapshot(&a2).await;
                                });
                            }
                            return;
                        }
                        if let Some(pos) = line.find("READY_JSON=") {
                            let rest = &line[pos + "READY_JSON=".len()..];
                            if let Ok(j) = serde_json::from_str::<Value>(rest.trim()) {
                                let url = j.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                let ctx = j.get("ctx").and_then(|v| v.as_i64()).unwrap_or(0);
                                if automatic && ctx > 0 && j.get("slots").is_some() {
                                    launch_hint_put(&hint_dir_cb, &hint_key_cb, serde_json::json!({
                                        "auto": true,
                                        "ctx": ctx,
                                        "slots": j.get("slots").cloned().unwrap_or(Value::Null),
                                        "mm_cpu": j.get("mm_cpu").cloned().unwrap_or(Value::Bool(false)),
                                    }));
                                }
                                let ts = j.get("ts_url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                for (k, v) in hint_key_cb.split_once('|').map(|(g, m)| engines::remember(g, m, &j["engines"])).unwrap_or_default() { launch_hint_put(&hint_dir_cb, &k, v); }
                                *ready_cb.lock().unwrap_or_else(|e| e.into_inner()) = (url, ctx, ts);
                            }
                            return;
                        }
                        if line.starts_with("ERRORE REMOTO:") || line.starts_with("Kernel Colab terminato") {
                            remote_failed_cb.store(true, Ordering::SeqCst);
                        }
                        if !line.trim().is_empty() {
                            let _ = log_tx.send(line);
                        }
                    },
                )
                .await;
            let _ = log_task.await;
            let ok = ok?;

            if *cancel_rx.borrow() {
                return Err("Avvio annullato.".into());
            }

            let (mut final_url, mut final_ctx, ready_ts) = ready.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if !ready_ts.is_empty() {
                if !final_url.is_empty() && tailscale::surely_off() {
                    ctrl.append_log(&app, "Su questo dispositivo Tailscale è spento: uso Cloudflare.").await;
                } else if tailscale::reachable_at_start(&ready_ts, model.is_llm()).await {
                    ctrl.append_log(&app, format!("Collegamento via Tailscale: {ready_ts}")).await;
                    final_url = ready_ts.clone();
                } else if final_url.is_empty() {
                    return Err("La GPU è raggiungibile solo via Tailscale (Cloudflare non disponibile), ma da questo dispositivo Tailscale non risponde: accendi l'app Tailscale e riprova. Il modello resta caricato.".into());
                } else {
                    ctrl.append_log(&app, "Tailscale non risponde ancora da questo dispositivo: provo anche Cloudflare.").await;
                }
            }

            if final_url.is_empty() && !remote_failed.load(Ordering::SeqCst) {
                // The WebSocket to Colab dropped (or our wait timed out) but the launcher keeps running
                // inside the Jupyter kernel: follow it with lightweight discovery instead of failing.
                ctrl.append_log(
                    &app,
                    "Connessione allo script remoto interrotta: continuo a seguire l'avvio direttamente sulla GPU...",
                )
                .await;
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(model.timeout_sec.max(600));
                let mut idle_checks = 0u32;
                let mut missing = 0;
                while tokio::time::Instant::now() < deadline {
                    if *cancel_rx.borrow() {
                        return Err("Avvio annullato.".into());
                    }
                    // a phone changes network while one walks: no answer says nothing on the GPU, and it is off only when Colab
                    // has said so twice
                    let fresh = match ctrl.api.list_assignments().await {
                        Ok(l) => l.into_iter().find(|a| a.endpoint == assignment.endpoint),
                        Err(_) => {
                            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                            continue;
                        }
                    };
                    let Some(fresh) = fresh else {
                        missing += 1;
                        if missing > 1 {
                            return Err("La GPU è stata spenta da Colab o da un altro dispositivo durante l'avvio.".into());
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        continue;
                    };
                    missing = 0;
                    if let Some(j) = ctrl.discover_once(&fresh).await {
                        ctrl.emit_snapshot(&app).await;
                        let (alive, starting, url, mode, ctx) = parse_discover(&j);
                        let ts = j.get("ts_url").and_then(|v| v.as_str()).unwrap_or("");
                        let url = if alive { tailscale::pick(&url, ts, model.is_llm()).await } else { url };
                        let launcher = j.get("launcher").cloned().unwrap_or(Value::Null);
                        if launcher.get("status").and_then(|v| v.as_str()) == Some("error") {
                            let msg = launcher.get("msg").and_then(|v| v.as_str()).unwrap_or("errore sconosciuto");
                            return Err(format!("Lo script remoto è fallito: {msg}"));
                        }
                        if alive && !url.is_empty() && model_by_id(&mode).id == model.id {
                            final_url = url;
                            final_ctx = ctx;
                            break;
                        }
                        if alive && !url.is_empty() {
                            return Err(format!(
                                "Sulla GPU risulta attivo un modello diverso ({mode}) da quello richiesto ({}).",
                                model.id
                            ));
                        }
                        if !starting {
                            idle_checks += 1;
                            // The launcher may be between steps (downloads run as children of the kernel
                            // and are not matched by `starting`): give it a few minutes before giving up.
                            if idle_checks >= 30 {
                                return Err("Lo script remoto si è fermato senza avviare il modello (controlla i log sopra).".into());
                            }
                        } else {
                            idle_checks = 0;
                        }
                    }
                    tokio::select! {
                        _ = cancel_rx.changed() => {}
                        _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
                    }
                }
            }

            if final_url.is_empty() {
                return Err(if remote_failed.load(Ordering::SeqCst) || !ok {
                    "Lo script remoto è fallito: leggi l'errore nelle righe di log qui sopra.".into()
                } else {
                    "Lo script remoto non ha restituito un URL Cloudflare valido.".into()
                });
            }

            // 3. For LLM: wait for Cloudflare DNS propagation; if Cloudflare hands out a dead quick-tunnel
            // subdomain (NXDOMAIN), automatically rotate cloudflared without losing the loaded model.
            if model.is_llm() {
                let mut dns_ok = false;
                for cf_rot in 0..3 {
                    ctrl.append_log(
                        &app,
                        if tailscale::is_ts(&final_url) {
                            format!("Collegamento Tailscale pronto ({final_url}). Verifica del server...")
                        } else {
                            format!("Tunnel pronto ({final_url}). Verifica DNS Cloudflare...")
                        },
                    )
                    .await;
                    for _ in 0..7 {
                        if *cancel_rx.borrow() {
                            return Err("Avvio annullato.".into());
                        }
                        if ctrl.api.probe_llm_models(&final_url).await {
                            dns_ok = true;
                            break;
                        }
                        // Tailscale may answer later than the first try: it is better than any tunnel
                        if !tailscale::is_ts(&final_url) && !tailscale::pick("", &ready_ts, true).await.is_empty() {
                            ctrl.append_log(&app, format!("Collegamento via Tailscale: {ready_ts}")).await;
                            final_url = ready_ts.clone();
                            dns_ok = ctrl.api.probe_llm_models(&final_url).await;
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    }
                    if dns_ok || cf_rot == 2 || tailscale::is_ts(&final_url) {
                        break;
                    }
                    ctrl.append_log(
                        &app,
                        format!("DNS Cloudflare non propagato per {final_url}: richiedo un nuovo tunnel..."),
                    )
                    .await;
                    let mut rot_env = heartbeat_env(&model);
                    tailscale::add_env(&mut rot_env, &assignment.accelerator);
                    rot_env.insert("FORCE_CF_RESTART".into(), "1".into());
                    let rot_lines: Arc<std::sync::Mutex<Vec<String>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
                    let rot_cb = Arc::clone(&rot_lines);
                    let _ = ctrl
                        .jupyter
                        .execute_python_side(&assignment.proxy_url, &assignment.proxy_token, SCRIPT_REMOTE_HEARTBEAT, &rot_env, 75, move |l| {
                            rot_cb.lock().unwrap_or_else(|e| e.into_inner()).push(l);
                        })
                        .await;
                    let new_u = rot_lines.lock().unwrap_or_else(|e| e.into_inner()).iter().find_map(|l| {
                        let t = l.trim();
                        t.strip_prefix("NEW_URL=").map(|u| u.trim().to_string())
                    });
                    if let Some(u) = new_u.filter(|u| !u.is_empty()) {
                        final_url = u;
                    }
                }
                if dns_ok {
                    ctrl.append_log(&app, "Endpoint OpenAI /v1/models verificato e raggiungibile!").await;
                } else {
                    ctrl.append_log(&app, "Avviso: DNS Cloudflare ancora in propagazione, l'heartbeat continuerà a verificarlo automaticamente.").await;
                }

                // Optional Linux desktop DeepSeek Harness sync
                let mut hook_logs = Vec::new();
                crate::chat::forget_server(&final_url);
                let reasoning = ctrl.chat.reasoning(&final_url, &model.alias).await;
                desktop_hooks::sync_local_desktop_harness(&final_url, &model, final_ctx, &reasoning, &mut |m| {
                    hook_logs.push(m);
                });
                for hl in hook_logs {
                    ctrl.append_log(&app, hl).await;
                }
            } else {
                ctrl.append_log(&app, format!("Interfaccia pronta su: {final_url}")).await;
            }

            // 4. Mark running & start background monitor
            {
                let mut st = ctrl.inner.lock().await;
                st.snapshot.is_starting = false;
                st.snapshot.is_running = true;
                st.snapshot.active_model_id = model.id.clone();
                st.snapshot.active_url = final_url.clone();
                ctrl.server_is(&final_url, &model);
                st.snapshot.active_ctx = final_ctx;
                let ctx_str = if final_ctx > 0 {
                    format!(" · {}k ctx", final_ctx / 1024)
                } else {
                    String::new()
                };
                st.snapshot.badge_text = format!(
                    "● {} ATTIVO · {}{}{}",
                    model.badge_tag, assignment.accelerator, ctx_str, tailscale::label(&final_url)
                );
                st.snapshot.badge_style = BadgeStyle::Running;
                st.snapshot.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
                st.cancel_start_tx = None;
            }
            ctrl.emit_snapshot(&app).await;
            ctrl.refresh_usage_internal(&app).await;
            ctrl.spawn_background_monitors(app.clone());
            storage::notify_desktop(
                "Prometio pronto",
                &format!("{} attivo su {}", model.badge_tag, assignment.accelerator),
            );
            Ok(())
        };
        let result: Result<(), String> = guarded(start).await.unwrap_or_else(|| Err(INTERNAL_ERROR.into()));

        if let Err(err) = result {
            // stopped by the user: not an error
            let line = if err.contains("annullat") { err } else { format!("Errore avvio: {err}") };
            ctrl.append_log(&app, line).await;
            if ctrl.inner.lock().await.start_ended(seq) {
                ctrl.emit_snapshot(&app).await;
            }
        }
    });

    Ok(())
}

#[tauri::command]
async fn stop_server(slot: Option<String>, app: AppHandle, ctrl_main: State<'_, Arc<AppController>>) -> Result<(), String> {
    let ctrl: Arc<AppController> = ctrl_main.slot(slot.as_deref());
    ctrl.stop_background_loops().await;
    ctrl.jupyter.cancel_active().await;

    let had_active = ctrl.inner.lock().await.active_assignment.is_some();
    let (was_starting, cancelled_ep) = {
        let mut st = ctrl.inner.lock().await;
        if let Some(tx) = st.cancel_start_tx.take() {
            let _ = tx.send(true);
        }
        let ws = st.snapshot.is_starting;
        st.snapshot.is_starting = false;
        st.snapshot.is_stopping = true;
        st.snapshot.badge_text = "● SPEGNIMENTO GPU IN CORSO...".into();
        st.snapshot.badge_style = BadgeStyle::Warn;
        (ws, st.active_assignment.as_ref().map(|a| a.endpoint.clone()))
    };
    ctrl.emit_snapshot(&app).await;

    if was_starting {
        ctrl.append_log(&app, "Annullamento avvio in corso...").await;
    }

    // Unassign this session's Colab endpoints to guarantee 0 credits burned
    let nothing_to_stop = ctrl.is_media && ctrl.media_endpoint().is_none() && cancelled_ep.is_none() && !had_active;
    if !nothing_to_stop {
        if let Ok(list) = ctrl.my_list().await {
            for asg in list {
                ctrl.append_log(&app, format!("Rilascio GPU {} ({})...", asg.accelerator, asg.endpoint)).await;
                if let Err(e) = ctrl.api.unassign(&asg.endpoint).await {
                    ctrl.append_log(&app, format!("Avviso unassign {}: {e}", asg.endpoint)).await;
                }
            }
        }
    }

    {
        let mut st = ctrl.inner.lock().await;
        st.active_assignment = None;
        if ctrl.is_media {
            ctrl.set_media_endpoint(None);
        }
        st.session_start_ms = None;
        st.session_start_balance = None;
        st.snapshot.is_running = false;
        st.snapshot.is_stopping = false;
        st.snapshot.active_url.clear();
        st.snapshot.active_endpoint.clear();
        st.snapshot.active_hardware.clear();
        st.snapshot.active_ctx = 0;
        st.snapshot.session_cost_text.clear();
        st.snapshot.badge_text = "● SERVER SPENTO".into();
        st.snapshot.badge_style = BadgeStyle::Idle;
        st.snapshot.stop_btn_label = "SPEGNI SERVER (0 crediti)".into();
        st.snapshot.metrics = HardwareMetrics {
            gen_stage: "In attesa".into(),
            ..Default::default()
        };
    }
    ctrl.append_log(&app, "Server spento. Consumo crediti Colab = 0.").await;
    ctrl.refresh_usage_internal(&app).await;
    ctrl.emit_snapshot(&app).await;
    Ok(())
}

/// Who answers the chats now.
struct ChatModel {
    url: String,
    alias: String,
    /// The Colab GPU it runs on; None = an API model
    gpu: Option<String>,
    /// The choice of the user it comes from (`model_of`)
    target: String,
}

impl ChatModel {
    /// The line its chats wait in: one for each GPU model, one for each API provider.
    fn line(&self) -> String {
        if self.gpu.is_some() { format!("gpu|{}", self.alias) } else { self.url.clone() }
    }
    /// How many chats it answers at the same time.
    fn places(&self) -> usize {
        match &self.gpu {
            None => chat_runs::API_PLACES,
            Some(g) => crate::chat::slots_of(&self.url, &self.alias).unwrap_or_else(|| catalog::chats_on(g)),
        }
    }
}

/// The LLM running on a Colab session.
async fn llm_on(c: &AppController, target: &str) -> Option<ChatModel> {
    let st = c.inner.lock().await;
    let model = model_by_id(&st.snapshot.active_model_id);
    if !st.snapshot.is_running || st.snapshot.active_url.is_empty() || !model.is_llm() {
        return None;
    }
    let gpu = st.active_assignment.as_ref().map(|a| a.accelerator.clone()).unwrap_or_default();
    Some(ChatModel { url: st.snapshot.active_url.clone(), alias: model.alias, gpu: Some(gpu), target: target.to_string() })
}

/// The model behind a choice of the user: "" = the LLM on the GPU (the main session, else the second one), "gpu" and
/// "gpu2" = that session, "<provider id>|<model>" = an API model. None = it is not on.
async fn model_of(ctrl: &AppController, target: &str) -> Option<ChatModel> {
    if let Some((url, alias)) = providers::api_of(target) {
        return Some(ChatModel { url, alias, gpu: None, target: target.to_string() });
    }
    if target != "gpu2" {
        if let Some(m) = llm_on(ctrl, target).await { return Some(m); }
        if target == "gpu" { return None; }
    }
    llm_on(&*ctrl.media_slot()?, target).await
}

impl ChatModel {
    /// The same choice when the turn of a chat comes: while it was in line the GPU may have got another address, or
    /// another model.
    async fn now(self, ctrl: &AppController) -> Option<ChatModel> {
        if self.gpu.is_some() { model_of(ctrl, &self.target).await } else { Some(self) }
    }
    /// The name people know it by.
    fn name(&self) -> String {
        if self.gpu.is_some() { catalog::model_name(&self.alias) } else { self.alias.rsplit('/').next().unwrap_or(&self.alias).trim_end_matches(":free").to_string() }
    }
}

/// The model chosen for the chats.
async fn chat_endpoint(ctrl: &AppController) -> Option<ChatModel> {
    model_of(ctrl, &providers::target()).await
}

/// Who answers in a chat: the model chosen for all of them, an API or the GPU. (The one of the bot has its own: bot.rs.)
async fn chat_model(ctrl: &Arc<AppController>) -> Result<ChatModel, String> {
    chat_endpoint(ctrl).await.ok_or_else(|| NO_CHAT_MODEL.into())
}

/// The model of reserve, when it is another one and can answer now.
async fn spare(ctrl: &AppController, url: &str, alias: &str) -> Option<crate::chat::Spare> {
    let t = Some(providers::backup()).filter(|t| !t.is_empty())?;
    let m = model_of(ctrl, &t).await.filter(|m| m.url != url || m.alias != alias)?;
    Some(crate::chat::Spare { name: m.name(), url: m.url, alias: m.alias })
}

/// The models that work for the one of the chat, and the names of the ones that are off now.
async fn team_of(ctrl: &AppController) -> (Vec<crate::chat::team::Helper>, Vec<String>) {
    let (mut team, mut off): (Vec<crate::chat::team::Helper>, Vec<String>) = Default::default();
    for t in providers::team() {
        let Some(m) = model_of(ctrl, &t).await else {
            off.push(match t.as_str() { "gpu2" => "la seconda sessione GPU".into(), "gpu" => "la GPU Colab".into(), _ => t.rsplit(['|', '/']).next().unwrap_or(&t).to_string() });
            continue;
        };
        let same = team.iter().filter(|h| h.name == m.name() || h.name.starts_with(&format!("{} #", m.name()))).count();
        let ctx = providers::ctx_for(&m.url, &m.alias).map(|n| format!(", context {}k", n / 1000)).unwrap_or_default();
        let places = if m.gpu.is_some() { m.places() } else { 3 };
        let about = match &m.gpu {
            Some(_) => format!("on the user's own GPU, {places} job{} at a time", if places == 1 { "" } else { "s" }),
            None => format!("API{}{ctx}", if m.alias.ends_with(":free") { ", free, with limits" } else { "" }),
        };
        team.push(crate::chat::team::Helper { name: if same == 0 { m.name() } else { format!("{} #{}", m.name(), same + 1) }, url: m.url, alias: m.alias, about, places });
    }
    (team, off)
}

/// The conversation and the choices of the page. The same for an answer and for a compaction, whose request must
/// start like the answers' (chat/memory.rs).
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatRequest {
    history: Vec<WireMessage>,
    web_search: Option<bool>,
    agent_mode: Option<bool>,
    system_prompt: Option<String>,
    /// None = the one the model is made for
    temperature: Option<f64>,
    goal: Option<String>,
    subagents: Option<bool>,
    deep_research: Option<bool>,
    search_focus: Option<String>,
}

impl ChatRequest {
    fn web(&self) -> bool {
        self.web_search.unwrap_or(false) || self.deep_research.unwrap_or(false)
    }
    fn agent(&self) -> bool {
        self.agent_mode.unwrap_or(true)
    }
    /// Gives the client of this answer the tools and the options of the request. Returns the work folder.
    async fn ready(&mut self, app: &AppHandle, ctrl: &Arc<AppController>, run: &chat_runs::Run, url: &str, alias: &str) -> std::path::PathBuf {
        let ws_dir = ctrl.workspace_dir.lock().await.clone();
        run.client.set_search_key(&ctrl.auth.get_search_api_key().await);
        let mut host = agent_tools::build_host(app.into(), ctrl, &run.chat, ws_dir.clone(), self.agent(), self.web()).await;
        // "remind me at six" works in every chat, once the bot is on
        if self.agent() && bot::settings(&ctrl.data_dir).on {
            host = Some(Arc::new(bot::Tools { computer: bot::Computer::Here, dir: ctrl.data_dir.clone(), inner: host, makes: true, less: Default::default() }));
        }
        run.client.set_options(crate::chat::ChatOptions {
            said: String::new(),
            chat: run.chat.clone(),
            subagents: self.subagents.unwrap_or(false),
            team: if self.agent() { team_of(ctrl).await.0 } else { vec![] },
            hurry: false,
            goal: self.goal.clone().unwrap_or_default(),
            focus: String::new(),
            deep_research: self.deep_research.unwrap_or(false),
            search_focus: self.search_focus.clone().unwrap_or_else(|| "all".into()),
            data_dir: Some(ctrl.data_dir.clone()),
            host,
            model_name: catalog::model_name(alias),
            alone: false,
            wait: None,
            spare: spare(ctrl, url, alias).await,
        });
        ws_dir
    }
}

const NO_CHAT_MODEL: &str = "Avvia prima un modello LLM nella tab Server GPU, oppure scegli un modello API nella chat.";

/// What a chat in line reads. Short: it is one line on the phone.
fn queue_label(places: usize, ahead: usize) -> String {
    match (ahead, places) {
        (0, 1) => "In coda: c'è già una chat al lavoro".into(),
        (0, n) => format!("In coda: lavorano già {n} chat"),
        (1, _) => "In coda: prima c'è un'altra chat".into(),
        (n, _) => format!("In coda: prima ci sono altre {n} chat"),
    }
}

fn chat_send_lock(chat_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>>> =
        std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
    let mut map = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, v| v.strong_count() > 0);
    if let Some(existing) = map.get(chat_id).and_then(|w| w.upgrade()) {
        return existing;
    }
    let m = Arc::new(tokio::sync::Mutex::new(()));
    map.insert(chat_id.to_string(), Arc::downgrade(&m));
    m
}

#[tauri::command]
async fn send_chat_message(request: ChatRequest, chat_id: String, message_id: String, app: AppHandle, ctrl_state: State<'_, Arc<AppController>>) -> Result<(), String> {
    let ctrl = Arc::clone(&ctrl_state);
    let effort = ctrl.inner.lock().await.snapshot.reasoning_effort.clone();
    let model = chat_model(&ctrl).await?;
    let send_guard = chat_send_lock(&chat_id);
    let _chat_turn = send_guard.lock().await;
    finish_previous_answer(&app, &ctrl, &chat_id).await;
    let run = ctrl.runs.add(&chat_id, &message_id, ctrl.chat.for_answer(), &model.line(), model.places());
    drop(_chat_turn);
    ctrl.emit_snapshot(&app).await;
    let mine = Arc::clone(&run);
    let task = tokio::spawn(async move {
        let unreachable = guarded(answer_chat(&app, &ctrl, &mine, request, &effort, model)).await.unwrap_or(false);
        agent_tools::browser_free(&app, &mine.chat);
        ctrl.runs.end(&mine);
        ctrl.emit_snapshot(&app).await;
        if unreachable {
            check_link(&app, &ctrl).await;
        }
    });
    run.set_task(task.abort_handle());
    Ok(())
}

/// Coalesces ultra-rapid per-token `chat-delta` bursts (>120 Hz) before dispatching them to the WebView so
/// fast GPUs (150-300+ tok/s) or multi-agent swarms never saturate GTK/WebView2 IPC and starve keyboard input,
/// while adding zero latency at normal token rates and zero idle timer wakeups.
/// Structural events (`tool_step`, `replace_content`, `sources`, `created_files`, `done`, `error`) flush immediately.
struct DeltaCoalescer {
    app: AppHandle,
    run: Arc<chat_runs::Run>,
    state: std::sync::Mutex<(Option<ChatDeltaEvent>, std::time::Instant, bool)>,
}

impl DeltaCoalescer {
    /// On a phone every message wakes the thread that draws, and the letters flow by themselves all the same (`smoothText`)
    const WINDOW: std::time::Duration = std::time::Duration::from_millis(if cfg!(target_os = "android") { 32 } else { 8 });

    fn new(app: AppHandle, run: Arc<chat_runs::Run>) -> Self {
        let past = std::time::Instant::now()
            .checked_sub(std::time::Duration::from_millis(50))
            .unwrap_or_else(std::time::Instant::now);
        Self { app, run, state: std::sync::Mutex::new((None, past, false)) }
    }

    fn is_plain_delta(ev: &ChatDeltaEvent) -> bool {
        !ev.done
            && ev.error.is_none()
            && ev.tool_step.is_none()
            && ev.replace_content.is_none()
            && ev.sources.is_none()
            && ev.created_files.is_none()
            && ev.cache_use.is_none()
            && ev.think_tokens.is_none()
            && ev.written.is_none()
    }

    fn push(self: &Arc<Self>, ev: ChatDeltaEvent) {
        self.run.state.lock().unwrap_or_else(|e| e.into_inner()).apply(&ev);
        let plain = Self::is_plain_delta(&ev);
        let now = std::time::Instant::now();
        let (emit_first, emit_second, spawn_wait): (Option<ChatDeltaEvent>, Option<ChatDeltaEvent>, Option<std::time::Duration>) = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !plain {
                let pending = guard.0.take();
                guard.1 = now;
                (pending, Some(ev), None)
            } else if guard.0.is_none() && now.duration_since(guard.1) >= Self::WINDOW {
                // Fast path: nothing buffered and outside the 8 ms burst window -> emit with zero latency
                guard.1 = now;
                (Some(ev), None, None)
            } else {
                let mut prev_out = None;
                match &mut guard.0 {
                    Some(p) if p.message_id == ev.message_id => {
                        p.content_delta.push_str(&ev.content_delta);
                        p.reasoning_delta.push_str(&ev.reasoning_delta);
                        if ev.tokens_per_sec.is_some() { p.tokens_per_sec = ev.tokens_per_sec; }
                        if ev.total_tokens.is_some() { p.total_tokens = ev.total_tokens; }
                        if ev.prompt_tokens.is_some() { p.prompt_tokens = ev.prompt_tokens; }
                    }
                    Some(p) => {
                        prev_out = Some(std::mem::replace(p, ev));
                        guard.1 = now;
                    }
                    None => {
                        guard.0 = Some(ev);
                    }
                }
                let mut flush_out = None;
                let mut wait_out = None;
                if now.duration_since(guard.1) >= Self::WINDOW {
                    if let Some(pending) = guard.0.take() {
                        flush_out = Some(pending);
                        guard.1 = now;
                    }
                } else if guard.0.is_some() && !guard.2 {
                    guard.2 = true;
                    wait_out = Some(Self::WINDOW.saturating_sub(now.duration_since(guard.1)));
                }
                (prev_out, flush_out, wait_out)
            }
        };
        if let Some(first) = emit_first {
            let _ = self.app.emit("chat-delta", first);
        }
        if let Some(second) = emit_second {
            let _ = self.app.emit("chat-delta", second);
        }
        if let Some(wait) = spawn_wait {
            let c = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                c.flush_timer();
            });
        }
    }

    fn flush_timer(&self) {
        let pending = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            guard.2 = false;
            let p = guard.0.take();
            if p.is_some() {
                guard.1 = std::time::Instant::now();
            }
            p
        };
        if let Some(pending) = pending {
            let _ = self.app.emit("chat-delta", pending);
        }
    }

    fn flush(&self) {
        let pending = {
            let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let p = guard.0.take();
            if p.is_some() {
                guard.1 = std::time::Instant::now();
            }
            p
        };
        if let Some(pending) = pending {
            let _ = self.app.emit("chat-delta", pending);
        }
    }
}

impl Drop for DeltaCoalescer {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Waits for the turn of this chat, then writes its answer. True = the GPU could not be reached.
async fn answer_chat(app: &AppHandle, ctrl: &Arc<AppController>, run: &Arc<chat_runs::Run>, mut request: ChatRequest, effort: &str, model: ChatModel) -> bool {
    let coalescer = Arc::new(DeltaCoalescer::new(app.clone(), Arc::clone(run)));
    let send = {
        let c = Arc::clone(&coalescer);
        move |ev: ChatDeltaEvent| c.push(ev)
    };
    let since = std::time::Instant::now();
    let mut queued = false;
    let in_line = |label: String, done: bool| {
        let why = match run.places() {
            1 => "Questo modello segue una chat alla volta: questa comincia da sola appena l'altra finisce.".into(),
            n => format!("Questo modello segue {n} chat insieme: questa comincia da sola appena una finisce."),
        };
        crate::chat::step_event(&run.message, "queue", "wait", label, Some(why), done, None)
    };
    let turn = ctrl.runs.turn(run, |ahead| {
        queued = true;
        send(in_line(queue_label(run.places(), ahead), false));
    }).await;
    if queued {
        let s = since.elapsed().as_secs();
        send(in_line(if s < 60 { format!("In coda per {s} s") } else { format!("In coda per {} min", s / 60) }, true));
        ctrl.emit_snapshot(app).await;
    }
    if !turn {
        send(ChatDeltaEvent::end(&run.message, None)); // stopped while it waited
        return false;
    }
    let Some(ChatModel { url, alias, gpu, .. }) = model.now(ctrl).await else {
        send(ChatDeltaEvent::end(&run.message, Some(NO_CHAT_MODEL.into())));
        return false;
    };
    run.set_url(&url);
    let work = async {
        let ws_dir = request.ready(app, ctrl, run, &url, &alias).await;
        let (web, agent, temperature) = (request.web(), request.agent(), request.temperature);
        if agent {
            let (_, off) = team_of(ctrl).await;
            if !off.is_empty() {
                send(crate::chat::step_event(&run.message, "team_off", "wait", format!("Squadra: manca {}", off.join(", ")), Some("Non è acceso, quindi il suo lavoro passa agli altri. Accendilo dalla pagina Server, oppure cambia la squadra dal menu del modello.".into()), true, None));
            }
        }
        run.client
            .stream_chat(&url, &alias, request.history, effort, web, agent, ws_dir, request.system_prompt, temperature, run.message.clone(), send.clone())
            .await;
        #[cfg(any(target_os = "linux", windows))]
        shell::answer_ends(&run.chat).await;
    };
    if guarded(journal::for_answer(&run.message, work)).await.is_none() {
        // the text written so far stays; the chat says why it stopped
        send(ChatDeltaEvent::end(&run.message, Some(INTERNAL_ERROR.into())));
    }
    let err = run.state.lock().unwrap_or_else(|e| e.into_inner()).error.clone().unwrap_or_default().to_ascii_lowercase();
    let no_link = ["errore rete", "dns", "lookup", "502", "503", "530", "1033", "timeout"].iter().any(|x| err.contains(x));
    gpu.is_some() && no_link && !ctrl.api.probe_llm_models(&url).await
}

/// A chat did not reach the GPU: checks the link and opens a new one if needed. Once, also when more chats fail together.
async fn check_link(app: &AppHandle, ctrl: &Arc<AppController>) {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_one) = ONE.try_lock() else { return };
    let (model, asg) = {
        let st = ctrl.inner.lock().await;
        (model_by_id(&st.snapshot.active_model_id), st.active_assignment.clone())
    };
    let Some(asg) = asg else { return };
    ctrl.append_log(
        app,
        "La chat non raggiunge la GPU: controllo il collegamento e, se serve, ne apro uno nuovo senza ricaricare il modello...",
    )
    .await;
    let ds = std::sync::atomic::AtomicU32::new(0);
    let tf = std::sync::atomic::AtomicU32::new(0);
    ctrl.run_heartbeat(app, &asg, &model, &ds, &tf, true).await;
}

/// Everything written so far by the chats at work and by the last answers that ended: the page catches up after it was
/// in the background (Android screen off) and missed streaming events.
#[tauri::command]
async fn get_chat_states(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<crate::chat::ChatStreamState>, String> {
    Ok(ctrl.runs.states())
}

#[tauri::command]
async fn compact_chat_context(mut request: ChatRequest, chat_id: String, used: Option<usize>, focus: Option<String>, app: AppHandle, ctrl_state: State<'_, Arc<AppController>>) -> Result<crate::chat::Compacted, String> {
    let ctrl = Arc::clone(&ctrl_state);
    let effort = ctrl.inner.lock().await.snapshot.reasoning_effort.clone();
    let model = chat_model(&ctrl).await?;
    finish_previous_answer(&app, &ctrl, &chat_id).await;
    let run = ctrl.runs.add(&chat_id, "", ctrl.chat.for_answer(), &model.line(), model.places());
    ctrl.emit_snapshot(&app).await;
    let mut on = |label: String| { let _ = app.emit("compact-progress", serde_json::json!({ "chat": chat_id, "label": label })); };
    let work = async {
        if !ctrl.runs.turn(&run, |ahead| on(queue_label(run.places(), ahead))).await {
            return Err("Compattazione interrotta.".into());
        }
        let ChatModel { url, alias, .. } = model.now(&ctrl).await.ok_or(NO_CHAT_MODEL)?;
        run.set_url(&url);
        let ws_dir = request.ready(&app, &ctrl, &run, &url, &alias).await;
        let (web, agent, temperature) = (request.web(), request.agent(), request.temperature);
        // "/compatta <che cosa tenere>"
        if let Some(f) = focus.as_deref().map(str::trim).filter(|f| !f.is_empty()) { let mut o = run.client.options(); o.focus = f.chars().take(1000).collect(); run.client.set_options(o); }
        run.client.compact_chat(&url, &alias, request.history, &effort, web, agent, ws_dir, request.system_prompt, temperature, used.unwrap_or(0), &mut on).await
    };
    let r = guarded(work).await.unwrap_or_else(|| Err(INTERNAL_ERROR.into()));
    ctrl.runs.end(&run);
    ctrl.emit_snapshot(&app).await;
    r
}

#[tauri::command]
async fn load_chats(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let path = ctrl.data_dir.join("chats_store.json");
    tokio::task::spawn_blocking(move || {
        if let Some(v) = storage::read_json_with_backup::<Value>(&path) {
            return serde_json::to_string(&v).unwrap_or_else(|_| "[]".into());
        }
        "[]".into()
    })
    .await
    .map_err(|e| format!("Errore lettura chat: {e}"))
}

#[tauri::command]
async fn save_chats(json_data: String, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let ctrl = Arc::clone(&ctrl);
    tokio::task::spawn_blocking(move || {
        let chats: Vec<Value> = serde_json::from_str(&json_data).map_err(|e| format!("Errore salvataggio chat: {e}"))?;
        storage::update_list(&ctrl.data_dir.join("chats_store.json"), |saved| {
            crate::sync::note_deletions(&ctrl, saved, &chats);
            *saved = chats;
            Ok(())
        })
        .map_err(|e| format!("Errore salvataggio chat: {e}"))
    })
    .await
    .map_err(|e| format!("Errore salvataggio chat: {e}"))?
}

#[tauri::command]
async fn read_diagnostic_logs(max_lines: Option<usize>) -> String {
    tokio::task::spawn_blocking(move || {
        let raw = storage::read_recent_logs(96 * 1024);
        let Some(limit) = max_lines.filter(|&n| n > 0) else {
            return raw;
        };
        let lines: Vec<&str> = raw.lines().collect();
        let start = lines.len().saturating_sub(limit);
        lines[start..].join("\n")
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
fn notify_native(title: String, body: String) {
    storage::notify_desktop(&title, &body);
}

fn read_idle_shutdown_minutes(data_dir: &std::path::Path) -> u64 {
    let prefs: Vec<Value> = storage::read_json_with_backup(&data_dir.join("prefs.json")).unwrap_or_default();
    prefs
        .iter()
        .find(|p| p.get("id").and_then(|v| v.as_str()) == Some("idle_shutdown"))
        .and_then(|p| p.get("minutes").and_then(|v| v.as_u64()))
        .unwrap_or(0)
}

/// What to do with the search of "Scelgo io": "use" the GPU that has arrived, "skip" it, or a GPU's name: that one now.
#[tauri::command]
async fn pick_gpu(what: String, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let pick = match what.as_str() {
        "use" => gpu_pick::Pick::Use,
        "skip" => gpu_pick::Pick::Skip,
        gpu => gpu_pick::Pick::Ask(gpu.to_uppercase()),
    };
    let st = ctrl.inner.lock().await;
    st.gpu_picks.as_ref().and_then(|tx| tx.send(pick).ok()).ok_or_else(|| "La ricerca della GPU è già finita.".into())
}

#[tauri::command]
async fn force_close_app(
    stop_gpu: bool,
    quit: Option<bool>,
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<(), String> {
    if stop_gpu {
        let _ = stop_server(Some("media".into()), app.clone(), ctrl.clone()).await;
        let _ = stop_server(None, app.clone(), ctrl.clone()).await;
    }
    if quit == Some(false) && tray::stays(&ctrl.data_dir) { // only the window goes
        tray::put_away(&app, &ctrl.data_dir);
        return Ok(());
    }
    if stop_gpu {
        // a request may still be on its way, and Colab would switch the GPU on after the app has gone: out of sight,
        // the app waits for the answer (half a minute at most) and gives it back
        if IN_FLIGHT.load(Ordering::SeqCst) > 0 {
            #[cfg(desktop)]
            for w in app.webview_windows().values() {
                let _ = w.hide();
            }
            let (mut quiet, t0) = (0, std::time::Instant::now());
            while quiet < 3 && t0.elapsed().as_secs() < 45 {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                quiet = if IN_FLIGHT.load(Ordering::SeqCst) == 0 { quiet + 1 } else { 0 };
            }
        }
    }
    ctrl.allow_close_flag.store(true, Ordering::SeqCst);
    app.exit(0);
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalAttachment {
    kind: String,
    name: String,
    path: Option<String>,
    data_url: Option<String>,
    text_content: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExtractedDocResponse {
    text_content: String,
    saved_path: String,
    /// Pictures inside the document/archive (base64), for vision models
    images: Vec<EmbeddedImageDto>,
    /// Pictures that could not be sent (vector EMF/WMF/SVG, TIFF, or over the limits)
    skipped_images: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EmbeddedImageDto {
    name: String,
    mime: String,
    data_base64: String,
}

#[tauri::command]
async fn get_workspace_dir(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    Ok(ctrl.workspace_dir.lock().await.to_string_lossy().to_string())
}

#[tauri::command]
async fn set_workspace_dir(
    path: String,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<String, String> {
    let cur = ctrl.workspace_dir.lock().await.clone();
    // empty = back to the app's own folder
    let target = if path.trim().is_empty() { harness::default_workspace_dir(&ctrl.data_dir) } else { harness::resolve_path(&cur, &path) };
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("Cartella workspace non valida ({}): {e}", target.display()))?;
    let norm = target.to_string_lossy().to_string();
    let _ = tokio::fs::write(ctrl.data_dir.join("workspace_path.txt"), &norm).await;
    *ctrl.workspace_dir.lock().await = target;
    Ok(norm)
}

/// The folders inside `path`, for the menu that chooses where the agent works (PC). Empty path = the drives (Windows).
#[tauri::command]
async fn list_folders(path: String) -> Result<Value, String> {
    tokio::task::spawn_blocking(move || {
        let entry = |name: String, p: &std::path::Path| serde_json::json!({ "name": name, "path": p.to_string_lossy() });
        if path.trim().is_empty() {
            let roots: Vec<_> = if cfg!(windows) { ('A'..='Z').map(|c| format!("{c}:\\")).collect() } else { vec!["/".to_string()] };
            let dirs: Vec<_> = roots.iter().map(std::path::Path::new).filter(|p| p.is_dir()).map(|p| entry(p.to_string_lossy().into(), p)).collect();
            return Ok(serde_json::json!({ "path": "", "parent": null, "dirs": dirs }));
        }
        let dir = std::path::PathBuf::from(path.trim());
        let list = std::fs::read_dir(&dir).map_err(|e| format!("Non riesco ad aprire la cartella {}: {e}", dir.display()))?;
        let mut names: Vec<_> = list
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
            .filter(|(n, _)| !n.starts_with(['.', '$']))
            .collect();
        names.sort_by_key(|(n, _)| n.to_lowercase());
        let parent = dir.parent().map(|p| p.to_string_lossy().to_string()).or_else(|| cfg!(windows).then(String::new));
        Ok(serde_json::json!({ "path": dir.to_string_lossy(), "parent": parent, "dirs": names.into_iter().take(500).map(|(n, p)| entry(n, &p)).collect::<Vec<_>>() }))
    })
    .await
    .map_err(|e| format!("Errore lettura cartelle: {e}"))?
}

/// Would opening this file start it? The agent downloads and writes files: a click on one of them must not run it.
#[cfg(any(target_os = "linux", windows))]
fn would_run(p: &std::path::Path) -> bool {
    #[cfg(windows)]
    const PROGRAMS: &[&str] = &[
        "exe", "bat", "cmd", "com", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "msi", "msp", "scr", "pif", "cpl", "hta", "lnk", "url", "reg", "jar",
        "py", "pyw", "appref-ms", "application", "chm", "inf", "msc", "scf",
    ];
    // here the text of a script opens in the editor: what runs is what has a program that starts it (launchers, packages,
    // Java, Windows programs through Wine)…
    #[cfg(target_os = "linux")]
    const PROGRAMS: &[&str] = &[
        "desktop", "appimage", "run", "bin", "out", "deb", "rpm", "flatpak", "flatpakref", "flatpakrepo", "snap", "jar", "exe", "com", "scr", "msi", "bat", "cmd", "lnk",
    ];
    let ext = p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if PROGRAMS.contains(&ext.as_str()) {
        return true;
    }
    // …and, whatever its name is, a program or a script that has the permission to run
    #[cfg(target_os = "linux")]
    if p.is_file() {
        use std::io::Read;
        use std::os::unix::fs::PermissionsExt;
        let mut start = [0u8; 4];
        let n = std::fs::File::open(p).and_then(|mut f| f.read(&mut start)).unwrap_or(0);
        let may_run = p.metadata().map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false);
        return start[..n].starts_with(b"\x7fELF") || may_run && start[..n].starts_with(b"#!");
    }
    false
}

#[tauri::command]
async fn open_local_file(path: String, app: AppHandle) -> Result<(), String> {
    let p = std::path::PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("File non trovato: {path}"));
    }
    #[cfg(any(target_os = "linux", windows))]
    {
        use tauri_plugin_opener::OpenerExt;
        // programs and scripts are never run from here: only shown in their folder
        if would_run(&p) {
            return app.opener().reveal_item_in_dir(&p).map_err(|e| format!("Impossibile mostrare {path}: {e}"));
        }
        #[cfg(target_os = "linux")]
        let r = std::process::Command::new("xdg-open")
            .arg(&p)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map(|mut child| {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            });
        #[cfg(windows)]
        let r = app.opener().open_path(p.to_string_lossy(), None::<&str>);
        r.map_err(|e| format!("Impossibile aprire {path}: {e}"))
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        // On Android the UI opens files through the native FileProvider bridge (MainActivity.kt);
        // a raw file path can't be handed to other apps, so tell the UI to show the preview instead.
        let _ = app;
        Err(format!("Apertura esterna non disponibile per {path}"))
    }
}

#[tauri::command]
async fn read_file_preview(path: String) -> Result<String, String> {
    let p = std::path::PathBuf::from(&path);
    if !p.is_file() {
        return Err(format!("File non trovato: {path}"));
    }
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let data = tokio::fs::read(&p)
        .await
        .map_err(|e| format!("Errore lettura {path}: {e}"))?;
    harness::extract_any_bytes(name, &data)
}

#[tauri::command]
async fn extract_zip_attachment(
    name: String,
    data_base64: String,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<ExtractedDocResponse, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let bytes = STANDARD
        .decode(data_base64.trim())
        .map_err(|e| format!("Decodifica base64 fallita: {e}"))?;
    let text_content = harness::extract_any_bytes(&name, &bytes)?;
    let (imgs, skipped_images) = harness::extract_embedded_images(&name, &bytes);
    let images = imgs
        .into_iter()
        .map(|i| EmbeddedImageDto { name: i.name, mime: i.mime.to_string(), data_base64: STANDARD.encode(&i.data) })
        .collect();

    // Save a working copy inside workspace/allegati/<safe_name> so the integrated agent
    // can immediately edit/extract/modify this document on disk!
    let ws = ctrl.workspace_dir.lock().await.clone();
    let safe_name = std::path::Path::new(&name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("allegato.bin");
    let allegati_dir = ws.join("allegati");
    let saved = allegati_dir.join(safe_name);
    let _ = fence::put(&ws, &saved, &bytes);
    Ok(ExtractedDocResponse {
        text_content,
        saved_path: saved.to_string_lossy().to_string(),
        images,
        skipped_images,
    })
}

/// Keeps a working copy of an attachment in <workspace>/allegati (for the agent) without extracting it:
/// PDFs are read by pdf.js in the UI, which also works on Android.
#[tauri::command]
async fn save_attachment_copy(
    name: String,
    data_base64: String,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let bytes = STANDARD
        .decode(data_base64.trim())
        .map_err(|e| format!("Decodifica base64 fallita: {e}"))?;
    let ws = ctrl.workspace_dir.lock().await.clone();
    let safe_name = std::path::Path::new(&name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("allegato.bin")
        .to_string();
    let dir = ws.join("allegati");
    let saved = dir.join(safe_name);
    fence::put(&ws, &saved, &bytes).map_err(|e| format!("Copia dell'allegato non salvata: {e}"))?;
    Ok(saved.to_string_lossy().to_string())
}

#[tauri::command]
async fn read_local_files(paths: Vec<String>) -> Result<Vec<LocalAttachment>, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let mut out = Vec::new();
    for raw in paths {
        let p = std::path::PathBuf::from(&raw);
        if !p.is_file() {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let img_mime = match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "webp" => Some("image/webp"),
            "gif" => Some("image/gif"),
            "bmp" => Some("image/bmp"),
            _ => None,
        };

        if let Some(mime) = img_mime {
            if let Ok(bytes) = tokio::fs::read(&p).await {
                if bytes.len() <= 25 * 1024 * 1024 {
                    let b64 = STANDARD.encode(&bytes);
                    out.push(LocalAttachment {
                        kind: "image".into(),
                        name,
                        path: Some(raw),
                        data_url: Some(format!("data:{mime};base64,{b64}")),
                        text_content: None,
                    });
                }
            }
            continue;
        }

        if let Ok(bytes) = tokio::fs::read(&p).await {
            match harness::extract_any_bytes(&name, &bytes) {
                Ok(extracted) => out.push(LocalAttachment {
                    kind: "text".into(),
                    name,
                    path: Some(raw),
                    data_url: None,
                    text_content: Some(extracted),
                }),
                Err(err_m) => {
                    if matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "zip" | "pdf" | "doc") {
                        out.push(LocalAttachment {
                            kind: "text".into(),
                            name,
                            path: Some(raw),
                            data_url: None,
                            text_content: Some(format!("[Avviso apertura file: {err_m}]")),
                        });
                    }
                }
            }
        }
    }
    Ok(out)
}

#[tauri::command]
async fn open_deepseek_harness(
    app: AppHandle,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<String, String> {
    // launches are serialized: a second call while one is starting must not kill the process it is waiting for
    static DSH_LAUNCH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one_at_a_time = DSH_LAUNCH.lock().await;
    ctrl.append_log(&app, "Avvio DeepSeek Harness integrato (--no-open + proxy locale)...").await;
    let url = desktop_hooks::launch_dsh_web().await?;
    // without the key in the address: the log gets copied and shared
    ctrl.append_log(&app, format!("DeepSeek Harness integrato pronto su {}", url.split('?').next().unwrap_or_default())).await;
    Ok(url)
}

#[tauri::command]
async fn get_media_state(ctrl: State<'_, Arc<AppController>>) -> Result<Option<ServerSnapshot>, String> {
    match ctrl.media_slot() {
        Some(m) => Ok(Some(m.inner.lock().await.snapshot.clone())),
        None => Ok(None),
    }
}

/// A message written while its chat is at work. False = the answer has just ended: it has to be sent the usual way.
#[tauri::command]
fn queue_chat_message(chat_id: String, text: String, ctrl: State<'_, Arc<AppController>>) -> bool {
    let run = ctrl.runs.of(&chat_id).filter(|r| !r.client.is_stopped());
    if let Some(r) = &run {
        r.client.push_steer(text.trim().to_string());
    }
    run.is_some()
}

/// The permission mode chosen in the chat (ask / auto / full), synced with the other devices by the UI.
#[tauri::command]
fn permission_set(mode: String) {
    permissions::set_mode(&mode);
}

/// May the programs of the agent connect to a new site without asking? (never to the other programs of this computer)
#[tauri::command]
fn agent_sites(all: bool) {
    fence::sites::set_all(all);
}

#[tauri::command]
fn tool_approval_answer(id: String, allow: bool) {
    permissions::answer(&id, allow);
}

/// The answer to a question of the agent (`ask_user`); empty = the agent decides.
#[tauri::command]
fn agent_question_answer(id: String, text: String) {
    permissions::reply(&id, text.trim());
}

/// "Rispondi subito" while the model is thinking.
#[tauri::command]
async fn answer_now(chat_id: String, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    match ctrl.runs.of(&chat_id) {
        Some(r) => r.client.answer_now().await,
        None => Err("La risposta è già finita.".into()),
    }
}

/// Files changed by these answers, and what "Riavvolgi" would do to each one.
#[tauri::command]
async fn rewind_preview(message_ids: Vec<String>) -> Vec<journal::Change> {
    tauri::async_runtime::spawn_blocking(move || journal::global().preview(&message_ids)).await.unwrap_or_default()
}

#[tauri::command]
async fn rewind_files(chat_id: String, message_ids: Vec<String>, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    if ctrl.runs.of(&chat_id).is_some() {
        return Err("Ferma prima la risposta in corso.".into());
    }
    let (ok, problems) = tauri::async_runtime::spawn_blocking(move || journal::global().rewind(&message_ids)).await.map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "restored": ok, "problems": problems }))
}

/// Messages deleted for good: what the app kept of those answers (their steps, the copies of the files) goes from the disk.
#[tauri::command]
async fn forget_answers(message_ids: Vec<String>, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let dir = ctrl.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        steplog::forget(&dir, &message_ids);
        journal::global().forget(&message_ids);
    }).await.map_err(|e| e.to_string())
}

/// Commands of the agent still running in the background.
#[tauri::command]
fn shell_jobs() -> Vec<shell::JobInfo> {
    #[cfg(any(target_os = "linux", windows))]
    return shell::running();
    #[cfg(not(any(target_os = "linux", windows)))]
    Vec::new()
}

#[tauri::command]
async fn shell_job_stop(id: u32) {
    #[cfg(any(target_os = "linux", windows))]
    if let Some(j) = shell::job(id) {
        j.stop().await;
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = id;
}

/// The last change to the files made by these answers (the ones of the chat on the screen).
#[tauri::command]
async fn undo_last_agent_edit(message_ids: Vec<String>) -> Result<String, String> {
    tokio::task::spawn_blocking(move || crate::harness::undo_last(&message_ids))
        .await
        .map_err(|e| format!("Errore annullamento: {e}"))?
}

#[tauri::command]
async fn get_undo_count(message_ids: Vec<String>) -> usize {
    tokio::task::spawn_blocking(move || crate::harness::undo_count(&message_ids))
        .await
        .unwrap_or(0)
}

const INTERNAL_ERROR: &str = "Errore interno di Prometio: questa operazione si è fermata, l'app resta aperta. Riprova; il dettaglio è nel log diagnostico.";

/// Runs `f`; `None` if it hit an internal error (a panic, already written in app.log by the hook). The caller
/// says so to the user and puts its own state right, instead of leaving something spinning for ever.
async fn guarded<T>(f: impl std::future::Future<Output = T>) -> Option<T> {
    use futures_util::FutureExt;
    std::panic::AssertUnwindSafe(f).catch_unwind().await.ok()
}

/// One answer at a time in a chat: an older one still winding down (Stop was just pressed) is over before the next.
async fn finish_previous_answer(app: &AppHandle, ctrl: &Arc<AppController>, chat: &str) {
    if let Some(dropped) = ctrl.runs.finish(chat, std::time::Duration::from_secs(15)).await {
        agent_tools::browser_free(app, chat);
        let _ = app.emit("chat-delta", ChatDeltaEvent::end(&dropped.message, None)); // so no bubble stays spinning
    }
}

/// Stop, for one chat: the others go on.
#[tauri::command]
async fn stop_chat_stream(chat_id: String, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    if let Some(run) = ctrl.runs.of(&chat_id) {
        run.client.cancel().await;
    }
    ctrl.emit_snapshot(&app).await;
    // Stop means everything: the commands it left in the background too
    #[cfg(any(target_os = "linux", windows))]
    shell::stop_of(&chat_id).await;
    Ok(())
}

/// Before the app starts: its version, for one that is open already; and one that has just made place for this gets the time to
/// go. False = this desktop has no bus to look for the other one with.
#[cfg(not(target_os = "android"))]
fn one_app() -> bool {
    let id = "com.colabaiserver.rust";
    #[cfg(windows)]
    let dir = dirs::data_dir().map(|d| d.join(id));
    #[cfg(not(windows))]
    let dir = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from).filter(|p| p.is_absolute()).or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share"))).map(|d| d.join(id));
    if let Some(d) = dir.filter(|d| d.is_dir()) { let _ = std::fs::write(d.join(bot::hands::OPENED), env!("CARGO_PKG_VERSION")); }
    if std::env::var_os("DAEMON_AFTER").is_some() {
        std::env::remove_var("DAEMON_AFTER");
        std::thread::sleep(std::time::Duration::from_millis(1500));
    }
    cfg!(windows) || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Windows calls it USERPROFILE: one name everywhere (Hugging Face token, "~" in paths…)
    #[cfg(windows)]
    if std::env::var_os("HOME").is_none() {
        if let Some(h) = std::env::var_os("USERPROFILE") {
            std::env::set_var("HOME", h);
        }
    }
    // The self-test: what its window remembers (theme, buttons, the permission of the agent) stays with it as well. Without
    // this it is the memory of the app the user is working with.
    if std::env::var_os("COLAB_AB_SELFTEST").is_some() {
        let own = std::env::temp_dir().join("colab-ai-selftest").join("window");
        std::env::set_var(if cfg!(windows) { "WEBVIEW2_USER_DATA_FOLDER" } else { "XDG_DATA_HOME" }, own);
    }
    // the bot on a computer without a screen: no window, nothing of the interface
    #[cfg(not(target_os = "android"))]
    {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.iter().any(|a| a == "--server") { std::process::exit(bot::server::run(&args)); }
    }
    let builder = tauri::Builder::default();
    // one app at a time: the second one shows the window of the first, that may be at work without it (bot/hands.rs)
    #[cfg(not(target_os = "android"))]
    let builder = if std::env::var_os("COLAB_AB_SELFTEST").is_none() && one_app() { builder.plugin(tauri_plugin_single_instance::init(|app, args, _| bot::hands::opened_again(app, &args))) } else { builder };
    builder
        .plugin(tauri_plugin_opener::Builder::new().open_js_links_on_click(false).build()) // its script would go in the pages of the browser too, and stop their links
        .register_uri_scheme_protocol("visual", |_, req| visuals::serve(&req))
        .register_asynchronous_uri_scheme_protocol("gallery", media::shown::serve)
        .setup(|app| {
            let selftest = std::env::var("COLAB_AB_SELFTEST").ok().map(std::path::PathBuf::from);
            let data_dir = if selftest.is_some() {
                // isolated, signed-out data dir: the self-test never sees the user's GPUs or chats
                let d = std::env::temp_dir().join("colab-ai-selftest");
                if std::env::var_os("COLAB_AB_FIRST_RUN").is_none() {
                    let prefs_path = d.join("prefs.json");
                    let _ = std::fs::create_dir_all(&d);
                    let _ = storage::update_list(&prefs_path, |list| {
                        if !list.iter().any(|p| p["id"] == "lang") {
                            list.push(serde_json::json!({ "id": "lang", "lang": "it" }));
                        }
                        Ok(())
                    });
                }
                d
            } else {
                app.path()
                    .app_data_dir()
                    .unwrap_or_else(|_| std::env::temp_dir().join("colab-ai-server-rust"))
            };
            let page = app.handle().clone();
            storage::on_internal_error(move || { let _ = page.emit("internal-error", INTERNAL_ERROR); });
            journal::global().set_dir(data_dir.join("undo"));
            let controller = Arc::new(AppController::new(data_dir.clone()));
            let media = Arc::new(AppController::new_slot(data_dir, Some(&controller)));
            let _ = media.peer.set(Arc::downgrade(&controller));
            let _ = controller.media.set(Arc::clone(&media));
            if let Some(out) = selftest {
                agent_tools::spawn_selftest(app.handle().clone(), Arc::clone(&controller), out);
            } else if sync::pretend_drive().is_none() {
                controller.spawn_idle_sync_watcher(app.handle().clone());
                media.spawn_idle_sync_watcher(app.handle().clone());
            }
            live::start(Arc::clone(&controller), Some(app.handle().clone()));
            bot::hands::start(Arc::clone(&controller), app.handle().clone());
            // started by the system with the computer: the bot is at work, its window waits to be asked for
            if bot::autostart::hidden(std::env::args()) && tray::stays(&controller.data_dir) {
                if let Some(w) = app.get_window("main") { let _ = w.hide(); }
            }
            tray::follow(app.handle(), &controller.data_dir);
            #[cfg(target_os = "linux")]
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.with_webview(|wv| {
                    use webkit2gtk::glib::object::Cast;
                    use webkit2gtk::{PermissionRequestExt, SettingsExt, UserMediaPermissionRequestExt, WebViewExt};
                    let view = wv.inner();
                    if let Some(s) = view.settings() {
                        s.set_enable_media_stream(true);
                    }
                    view.connect_permission_request(|v, req| {
                        let Ok(um) = req.clone().downcast::<webkit2gtk::UserMediaPermissionRequest>() else {
                            return false;
                        };
                        let own = v.uri().and_then(|u| url::Url::parse(u.as_str()).ok()).is_some_and(|u| {
                            (u.scheme() == "tauri" && u.host_str() == Some("localhost"))
                                || (matches!(u.scheme(), "http" | "https") && u.host_str() == Some("tauri.localhost"))
                                || (cfg!(debug_assertions) && u.scheme() == "http" && u.host_str() == Some("127.0.0.1"))
                        });
                        if own && asr::mic_allowed() && um.is_for_audio_device() && !um.is_for_video_device() {
                            req.allow();
                        } else {
                            req.deny();
                        }
                        true
                    });
                });
            }
            tauri::async_runtime::spawn(makers::studio::resume(Arc::clone(&controller)));
            app.manage(controller);
            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } if window.label() == "main" => {
                let ctrl = window.state::<Arc<AppController>>();
                let media_on = ctrl.media_slot().map(|m| m.gpu_active_flag.load(Ordering::SeqCst)).unwrap_or(false);
                let stays = tray::stays(&ctrl.data_dir);
                // A second click on X within 8 s always closes (GPUs stay on): if the page is stuck
                // and cannot show the confirmation, the app must still be closable.
                static LAST_CLOSE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
                let now = chrono::Utc::now().timestamp_millis();
                let second_click = now - LAST_CLOSE.swap(now, Ordering::SeqCst) < 8000;
                if (ctrl.gpu_active_flag.load(Ordering::SeqCst) || media_on)
                    && !ctrl.allow_close_flag.load(Ordering::SeqCst)
                    && !second_click
                {
                    api.prevent_close();
                    let _ = window.emit("confirm-close", serde_json::json!({ "quit": !stays }));
                } else if stays {
                    api.prevent_close();
                    ctrl.allow_close_flag.store(false, Ordering::SeqCst); // asked again next time
                    tray::put_away(window.app_handle(), &ctrl.data_dir);
                }
            }
            tauri::WindowEvent::DragDrop(drop_ev) => match drop_ev {
                tauri::DragDropEvent::Enter { .. } => {
                    let _ = window.emit("native-file-hover", true);
                }
                tauri::DragDropEvent::Leave => {
                    let _ = window.emit("native-file-hover", false);
                }
                tauri::DragDropEvent::Drop { paths, .. } => {
                    let _ = window.emit("native-file-hover", false);
                    let list: Vec<String> = paths
                        .iter()
                        .map(|p| p.to_string_lossy().to_string())
                        .collect();
                    if !list.is_empty() {
                        let _ = window.emit("native-file-drop", list);
                    }
                }
                _ => {}
            },
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_catalog,
            pick_gpu,
            get_initial_state,
            set_selected_model,
            set_selected_gpu,
            set_reasoning_effort,
            model_reasoning_levels,
            chat::answer_model,
            visuals::visual_page,
            media::shown::gallery_word,
            media::gallery_where,
            agent_tools::selftest_report,
            set_civitai_token,
            set_search_api_key,
            has_search_api_key,
            set_hf_token,
            save_attachment_copy,
            start_oauth,
            finish_oauth,
            sign_out,
            refresh_status,
            start_or_switch_server,
            stop_server,
            send_chat_message,
            stop_chat_stream,
            queue_chat_message,
            get_media_state,
            sync::sync_chats,
            sync::drive_folder_link,
            refresh::set_refresh,
            sync::lora_library_get,
            sync::lora_library_put,
            sync::sync_remote_stamp,
            sync::memory_get,
            sync::memory_put,
            sync::memory_delete,
            asr::asr_status,
            asr::asr_prepare,
            asr::asr_start,
            asr::asr_push,
            asr::asr_finish,
            asr::asr_cancel,
            tts::tts_status,
            tts::tts_prepare,
            tts::tts_speak,
            tts::voice_langs,
            tts::voice_lang_remove,
            undo_last_agent_edit,
            get_undo_count,
            answer_now,
            rewind_preview,
            rewind_files,
            forget_answers,
            shell_jobs,
            shell_job_stop,
            read_diagnostic_logs,
            notify_native,
            app_version,
            update::update_state,
            update::update_check,
            update::update_download,
            update::update_stop,
            update::update_install,
            gguf::model_arch,
            gguf::model_quants,
            sync::model_settings_get,
            sync::model_settings_put,
            permission_set,
            agent_sites,
            tool_approval_answer,
            agent_question_answer,
            hub::hub_inspect_media,
            hub::hub_add_media,
            hub::media_model_profile,
            sync::prefs_get,
            tailscale::tailscale_local_status,
            tailscale::tailscale_local_setup,
            sync::prefs_put,
            providers::providers_get,
            providers::providers_put,
            providers::providers_delete,
            providers::providers_set_target,
            providers::providers_set_team,
            providers::providers_set_media_target,
            makers::studio::studio_models,
            makers::studio::studio_api,
            makers::studio::studio_thumb,
            image_api::api_image_generate,
            providers::providers_models,
            providers::providers_size,
            providers::providers_thinking,
            providers::providers_set_size,
            providers::providers_catalogue,
            adblock::adblock_state,
            adblock::adblock_set,
            desktop_hooks::install_deepseek_harness,
            agent_tools::agent_browser_reply,
            agent_tools::open_agent_browser,
            agent_tools::agent_browser_bounds,
            agent_tools::agent_browser_dock,
            screen_panel::agent_screens,
            screen_panel::agent_screen_frame,
            screen_panel::agent_screen_do,
            screen_panel::agent_screen_close,
            agent_tools::agent_browser_view,
            agent_tools::agent_browser_go,
            agent_tools::agent_browser_type,
            agent_tools::agent_browser_where,
            agent_tools::agent_browser_console,
            agent_tools::agent_browser_pick,
            agent_tools::agent_page_hook,
            agent_tools::agent_browser_seen,
            agent_tools::try_page,
            agent_tools::try_html,
            get_chat_states,
            compact_chat_context,
            load_chats,
            save_chats,
            read_local_files,
            extract_zip_attachment,
            get_workspace_dir,
            set_workspace_dir,
            agent_safety,
            live::live_share,
            bot::hands::bot_state,
            bot::hands::bot_set,
            bot::hands::bot_put,
            bot::hands::bot_remove,
            bot::hands::bot_try,
            bot::hands::bot_chat,
            bot::hands::bot_say,
            bot::hands::bot_again,
            bot::hands::bot_unsay,
            bot::hands::bot_read,
            bot::hands::bot_forget,
            bot::hands::bot_quit,
            bot::hands::bot_starts,
            providers::providers_set_backup,
            live::sync_look,
            bot::chat_devices,
            live::live_ask,
            live::live_start,
            live::live_take_back,
            list_folders,
            skills::skills_list,
            skills::skill_put,
            skills::skill_delete,
            skills::skill_import,
            mcp::plugins_list,
            mcp::plugin_put,
            mcp::plugin_set,
            mcp::plugin_delete,
            mcp::plugin_test,
            open_local_file,
            read_file_preview,
            open_deepseek_harness,
            force_close_app,
            tray::window_close,
            tray::window_close_set,
            media::media_api,
            media::media_save_result,
            media::media_local_list,
            media::media_local_read,
            media::media_local_delete,
            media::media_export,
            media::media_gallery_path,
            hub::hub_search,
            hub::hub_inspect,
            hub::hub_add,
            hub::hf_access,
            hub::hub_list,
            hub::hub_check_media,
            hub::lora_inspect,
            hub::hub_remove,
            hub::hub_bin,
            hub::hub_restore,
            hub::hub_forget,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|_app, ev| {
            if let tauri::RunEvent::Exit = ev {
                mcp::stop_all();
                #[cfg(any(target_os = "linux", windows))]
                shell::kill_all_now();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::pkce_s256_challenge;
    use crate::colab_api::{strip_xssi, uuid_to_web_safe_base64};
    use crate::desktop_hooks::update_dsh_patch_text;
    use uuid::Uuid;

    #[test]
    fn test_pkce_s256_rfc7636() {
        // RFC 7636 Appendix B test vector
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(pkce_s256_challenge(verifier), expected);
    }

    #[test]
    fn test_xssi_strip_and_uuid_nbh() {
        assert_eq!(strip_xssi(")]}'\n{\"ok\":true}"), "{\"ok\":true}");
        assert_eq!(strip_xssi("{\"ok\":true}"), "{\"ok\":true}");
        let nbh = uuid_to_web_safe_base64(Uuid::new_v4());
        assert_eq!(nbh.len(), 44);
        assert!(!nbh.contains('-'));
        assert!(nbh.ends_with("........"));
    }

    #[test]
    fn test_catalog_models_and_gpus() {
        let models = crate::catalog::builtin_models();
        assert_eq!(models.len(), 1);
        let gpus = all_gpus();
        // the page remembers a choice by its name (chat-extra.js): the names are all there, each one once
        let ids: Vec<&str> = gpus.iter().map(|g| g.id.as_str()).collect();
        for id in ["auto", "together", "choose", "fast", "B200", "G4", "H100", "A100-80", "A100-40", "L4", "V100", "T4"] {
            assert_eq!(ids.iter().filter(|x| **x == id).count(), 1, "{id}");
        }
        assert_eq!(gpus[0].id, "auto", "the first one is the choice when nothing else fits");
        assert!(gpus.iter().filter(|g| g.gpus.len() == 1).all(|g| !g.parallel && !g.choose));
        assert!(gpu_rank("B200") < gpu_rank("G4"));
        assert!(gpu_rank("G4") < gpu_rank("H100"));
        assert!(gpu_rank("H100") < gpu_rank("A100"));
        assert!(gpu_rank("A100") < gpu_rank("L4"));
        assert!(gpu_rank("L4") < gpu_rank("V100"));
        assert!(gpu_rank("V100") < gpu_rank("T4"));
        assert!(model_by_id("qwen4").is_llm());
        assert!(model_by_id("customvid_test").is_image_or_video());
    }

    #[test]
    fn test_dsh_colab_lists_only_running_model() {
        let sample = "\
    providers:
      local-llama:
        baseURL: http://127.0.0.1:8080/v1
        models:
          - id: other-model
            contextWindow: 32768
      colab-llama:
        displayName: Google Colab (GPU)
        baseURL: https://old.trycloudflare.com/v1
        models:
          - id: qwen4-35b-a3b
            name: Qwen4 (Colab)
            contextWindow: 131072
            maxTokens: 16384
            compat:
              thinkingFormat: openai
          - id: other-model
            contextWindow: 262144
      unsloth:
        baseURL: http://127.0.0.1:8888/v1
";
        use crate::desktop_hooks::DshColabModel;
        // known model: one entry, its hand-written settings kept, real context
        let up = update_dsh_patch_text(sample, "https://new.trycloudflare.com/v1",
            &DshColabModel { id: "qwen4-35b-a3b", name: "Qwen4 35B", ctx_window: 524288, vision: false, remembered: None, reasoning: &crate::chat::Reasoning::Unknown });
        assert!(up.contains("baseURL: https://new.trycloudflare.com/v1"));
        let colab = &up[up.find("colab-llama:").unwrap()..up.find("unsloth:").unwrap()];
        assert_eq!(colab.matches("- id:").count(), 1, "{colab}");
        assert!(colab.contains("- id: qwen4-35b-a3b\n            name: \"Qwen4 35B (Colab)\"\n            contextWindow: 524288\n            maxTokens: 16384\n            compat:\n              thinkingFormat: openai"));
        // other providers untouched
        assert!(up.contains("local-llama:\n        baseURL: http://127.0.0.1:8080/v1\n        models:\n          - id: other-model\n            contextWindow: 32768"));
        assert!(up.contains("unsloth:\n        baseURL: http://127.0.0.1:8888/v1"));
        // model added from "I miei modelli": generated entry, with images when it has a vision projector
        let up2 = update_dsh_patch_text(&up, "https://new.trycloudflare.com/v1",
            &DshColabModel { id: "custom_gemma", name: "gemma-3-27b-it", ctx_window: 131072, vision: true, remembered: None, reasoning: &crate::chat::Reasoning::Unknown });
        let colab2 = &up2[up2.find("colab-llama:").unwrap()..up2.find("unsloth:").unwrap()];
        assert_eq!(colab2.matches("- id:").count(), 1, "{colab2}");
        assert!(colab2.contains("- id: custom_gemma\n            name: \"gemma-3-27b-it (Colab)\"\n            contextWindow: 131072\n            maxTokens: 16384\n            input:\n              - text\n              - image"));
        // back to Qwen4: its hand-written settings come back from the memory
        let mem = crate::desktop_hooks::colab_model_blocks(sample);
        let up3 = update_dsh_patch_text(&up2, "https://new.trycloudflare.com/v1",
            &DshColabModel { id: "qwen4-35b-a3b", name: "Qwen4 35B", ctx_window: 262144, vision: false, remembered: mem.get("qwen4-35b-a3b"), reasoning: &crate::chat::Reasoning::Unknown });
        assert!(up3.contains("- id: qwen4-35b-a3b\n            name: \"Qwen4 35B (Colab)\"\n            contextWindow: 262144\n            maxTokens: 16384\n            compat:\n              thinkingFormat: openai"), "{up3}");
    }

    #[test]
    fn test_every_model_launches_its_own_remote_family() {
        // Built-in models are LLMs; image/video models come from "I miei modelli" and use the universal pipeline
        let families = ["checkpoint", "custom_media"];
        let mut models = all_models();
        models.push(model_by_id("customvid_test"));
        models.push(model_by_id("customimg_test"));
        for m in models {
            let (env, script) = remote_launch_spec(&m, "tok", "");
            if m.is_llm() {
                assert!(script == SCRIPT_REMOTE_START, "{}", m.id);
                assert_eq!(env["LLM_MODEL"], m.id);
                assert_eq!(env["COLAB_IMAGE_MODEL"], "");
            } else {
                assert!(script == SCRIPT_REMOTE_COMFYUI, "{}", m.id);
                let fam = &env["COLAB_IMAGE_MODEL"];
                assert!(families.contains(&fam.as_str()), "{} -> {fam}", m.id);
                assert!(SCRIPT_REMOTE_COMFYUI.contains(&format!("\"{fam}\"")), "family {fam} unknown to remote script");
            }
        }
        assert_eq!(heartbeat_env(&model_by_id("customvid_test"))["SERVICE_MODE"], "ui");
        assert_eq!(heartbeat_env(&model_by_id("qwen4"))["SERVICE_MODE"], "llm");
    }

    #[test]
    fn test_parse_discover_and_oauth_code() {
        let j = serde_json::json!({"alive": true, "starting": false, "mode": "customvid_test", "url": "https://a.trycloudflare.com", "ctx": 0});
        let (alive, starting, url, mode, ctx) = parse_discover(&j);
        assert!(alive && !starting);
        assert_eq!(url, "https://a.trycloudflare.com");
        assert_eq!(model_by_id(&mode).id, "customvid_test");
        assert_eq!(model_by_id(&mode).category, crate::catalog::ModelCategory::Video);
        assert_eq!(ctx, 0);
        assert_eq!(crate::auth::extract_auth_code("  4/0AbCd-ef  "), "4/0AbCd-ef");
        assert_eq!(
            crate::auth::extract_auth_code(
                "https://sdk.cloud.google.com/applicationdefaultauthcode.html?state=x&code=4%2F0AbCd-ef&scope=openid"
            ),
            "4/0AbCd-ef"
        );
    }

    #[test]
    fn test_colab_nodes_cover_the_loaders_the_ui_uses() {
        // every custom node class the generated workflows use must be in the node pack sent to the VM
        for cls in ["CLIPLoaderGGUFAny", "UnetLoaderGGUFAny", "DaemonFinish"] {
            assert!(concat!(include_str!("../scripts/gradio_ui.py"), include_str!("../scripts/media_tools.py")).contains(&format!("\"{cls}\"")));
            assert!(SCRIPT_REMOTE_COMFYUI.contains(&format!("class {cls}:")), "{cls} missing from colab_nodes.py");
            assert!(SCRIPT_REMOTE_COMFYUI.contains(&format!("\"{cls}\": {cls}")), "{cls} not registered");
        }
    }

    #[test]
    fn test_remote_python_scripts_compile() {
        let dir = std::env::temp_dir().join(format!("colab_py_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let gradio = SCRIPT_REMOTE_COMFYUI
            .split("GRADIO_UI_CODE = r'''")
            .nth(1)
            .and_then(|r| r.split("'''").next())
            .unwrap();
        for (name, code) in [
            ("start.py", SCRIPT_REMOTE_START),
            ("comfy.py", SCRIPT_REMOTE_COMFYUI),
            ("hb.py", SCRIPT_REMOTE_HEARTBEAT),
            ("discover.py", SCRIPT_REMOTE_DISCOVER),
            ("gradio_ui.py", gradio),
        ] {
            let p = dir.join(name);
            std::fs::write(&p, code).unwrap();
            let out = std::process::Command::new(if cfg!(windows) { "python" } else { "python3" })
                .env("PYTHONUTF8", "1")
                .args(["-c", "import ast,sys; ast.parse(open(sys.argv[1]).read())"])
                .arg(&p)
                .output();
            if let Ok(out) = out {
                assert!(out.status.success(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_embedded_scripts_present() {
        assert!(SCRIPT_REMOTE_START.contains("READY_JSON="));
        assert!(SCRIPT_REMOTE_COMFYUI.contains("READY_JSON="));
        assert!(SCRIPT_REMOTE_HEARTBEAT.contains("METRICS_JSON="));
    }

    #[test]
    fn test_reasoning_params_mapping() {
        let mut off = serde_json::json!({});
        crate::chat::apply_reasoning_params(&mut off, "off");
        assert_eq!(off["reasoning_budget_tokens"], 0);
        assert_eq!(off["chat_template_kwargs"]["enable_thinking"], false);

        let mut low = serde_json::json!({});
        crate::chat::apply_reasoning_params(&mut low, "low");
        assert_eq!(low["reasoning_budget_tokens"], 1024);
        assert_eq!(low["chat_template_kwargs"]["enable_thinking"], true);

        let mut xhigh = serde_json::json!({});
        crate::chat::apply_reasoning_params(&mut xhigh, "xhigh");
        assert_eq!(xhigh["reasoning_budget_tokens"], -1);
        assert_eq!(xhigh["reasoning_effort"], "xhigh");
    }

    #[test]
    fn test_session_spent_uses_rate_when_balance_not_yet_updated() {
        // Balance unchanged after 60s at 3.60/hr => should estimate 0.060, not 0.0
        let spent = compute_session_spent(Some(600.0), Some(600.0), Some(3.6), 60);
        assert!((spent - 0.06).abs() < 1e-6);
        // When real balance drops more than estimate, use real drop
        let spent_real = compute_session_spent(Some(600.0), Some(599.5), Some(3.6), 60);
        assert!((spent_real - 0.5).abs() < 1e-6);
    }

    #[test]
    fn test_g4_and_l4_omit_shape_hm_and_outcome_messages() {
        assert!(!colab_api::should_send_high_mem_param("G4", true));
        assert!(!colab_api::should_send_high_mem_param("L4", true));
        assert!(colab_api::should_send_high_mem_param("A100", true));
        assert!(colab_api::should_send_high_mem_param("T4", true));
        assert!(!colab_api::should_send_high_mem_param("A100", false));

        let msg = colab_api::explain_assign_failure(&serde_json::json!({"outcome": 2}));
        assert!(msg.contains("momentaneamente esaurita"));

        let lv: Vec<String> = ["low", "high", "max"].iter().map(|s| s.to_string()).collect();
        assert_eq!(crate::chat::resolve_reasoning_effort("medium", &lv), "high");
        assert_eq!(crate::chat::resolve_reasoning_effort("xhigh", &lv), "max");
        assert_eq!(crate::chat::resolve_reasoning_effort("low", &lv), "low");
        assert_eq!(crate::chat::resolve_reasoning_effort("off", &lv), "off");
        assert_eq!(crate::chat::resolve_reasoning_effort("medium", &[]), "medium");
        let mut b = serde_json::json!({});
        crate::chat::apply_reasoning_for_model(&mut b, "off", &lv);
        assert!(b.get("reasoning_effort").is_none());
        assert_eq!(b["chat_template_kwargs"]["enable_thinking"], false);
        let props = serde_json::json!({"chat_template_caps": {"reasoning_effort_levels": ["low", "high", "max"]}});
        assert_eq!(crate::chat::parse_reasoning_levels(&props), lv);
        let fb = crate::chat::pick_fallback_reasoning_effort(
            "high",
            r#"{"error":{"message":"reasoning_effort \"high\" is not supported by the chat template, supported levels: low, medium, xhigh"}}"#,
        );
        assert_eq!(fb.as_deref(), Some("xhigh"));

        let rss = r#"<rss><channel><item><title>Notizia &amp; Test</title><link>https://example.com/art</link><pubDate>Thu, 10 Dec 2026 19:00:00 GMT</pubDate></item></channel></rss>"#;
        let news = crate::chat::parse_google_news_rss(rss, 5);
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].0, "Notizia & Test");

        let xml_sample = r#"Cerco notizie.<tool_use>{"name":"web_search","arguments":{"query":"X news"}}</tool_use>"#;
        let (clean_t, calls) = crate::chat::extract_xml_tool_calls(xml_sample);
        assert_eq!(clean_t, "Cerco notizie.");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "web_search");
        assert_eq!(calls[0].arguments["query"], "X news");

        let wiki = r#"{"query":{"search":[{"title":"Roma","snippet":"Capitale <span>d'Italia</span>."}]}}"#;
        let wres = crate::chat::parse_wikipedia_json(wiki, 3);
        assert_eq!(wres.len(), 1);
        assert_eq!(wres[0].0, "Wikipedia: Roma");
        assert_eq!(wres[0].1, "Capitale d'Italia.");

        let dsh_log = "dsh web: http://127.0.0.1:3080/?token=abc123XYZ\ndsh web: --no-open\n";
        assert_eq!(
            desktop_hooks::extract_dsh_token_url(dsh_log).as_deref(),
            Some("http://127.0.0.1:3080/?token=abc123XYZ")
        );
        let raw_req = "POST /api/chat HTTP/1.1\r\nHost: 127.0.0.1:3081\r\nOrigin: http://127.0.0.1:3081\r\nConnection: keep-alive\r\nSec-Fetch-Site: cross-site";
        let (rewritten, is_ws) =
            desktop_hooks::rewrite_dsh_proxy_headers(raw_req, 3081, 3080, "dsh-auth-x=tok");
        assert!(!is_ws);
        assert!(rewritten.contains("Host: 127.0.0.1:3080\r\n"));
        assert!(rewritten.contains("Origin: http://127.0.0.1:3080\r\n"));
        assert!(rewritten.contains("Sec-Fetch-Site: same-origin\r\n"));
        assert!(rewritten.contains("Cookie: dsh-auth-x=tok\r\n"));
        assert!(rewritten.contains("Connection: close\r\n"));

        let brave_sample = r#"
          <div data-type="web">
            <a href="/go/v1/TOKEN123"><cite class="snippet-url">https://x.com › user › status</cite>
            <div class="title search-snippet-title" title="Quote > test / X">Post reale su X</div></a>
            <div class="content desktop-default-regular">2 hours ago - Novità GPT-6.3 Astra su X.</div>
          </div>
        "#;
        let bres = crate::chat::parse_brave_search_html(brave_sample, 5);
        assert_eq!(bres.len(), 1);
        assert_eq!(bres[0].domain, "x.com");
        assert_eq!(bres[0].title, "Post reale su X");
        // Brave hides the target behind /go/: the real address is rebuilt from the displayed URL
        assert_eq!(bres[0].url, "https://x.com/user/status");
        assert!(bres[0].snippet.contains("GPT-6.3 Astra"));

        assert_eq!(
            crate::chat::strip_tool_xml_for_display(
                "Intro <tool_call>{\"name\":\"web_search\"}</tool_call> Risposta finale"
            ),
            "Intro  Risposta finale"
        );
        assert_eq!(
            crate::chat::strip_tool_xml_for_display("Testo prima <tool_use>{\"name\":\"web"),
            "Testo prima"
        );

        let hn_json = r#"{"hits":[{"objectID":"123","title":"Qwen4 35B MoE Benchmarks","url":"https://example.org/qwen4","points":240,"num_comments":88,"created_at":"2026-12-10T18:00:00Z"}]}"#;
        let hn_res = crate::chat::parse_hn_algolia_sources(hn_json, 3);
        assert_eq!(hn_res.len(), 1);
        assert_eq!(hn_res[0].domain, "example.org");
        assert!(hn_res[0].snippet.contains("240 punti"));
    }

    #[tokio::test]
    async fn test_e2e_chat_loop_and_empty_reasoning_recovery() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtOrd};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let req_count = Arc::new(AtomicUsize::new(0));
        let req_count_srv = req_count.clone();

        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 32768];
                let mut total = 0usize;
                loop {
                    let nread = tokio::time::timeout(
                        std::time::Duration::from_millis(200),
                        sock.read(&mut buf[total..]),
                    )
                    .await
                    .unwrap_or(Ok(0))
                    .unwrap_or(0);
                    if nread == 0 {
                        break;
                    }
                    total += nread;
                    let head_body = String::from_utf8_lossy(&buf[..total]);
                    if let Some(sep) = head_body.find("\r\n\r\n") {
                        let cl: usize = head_body[..sep]
                            .lines()
                            .find_map(|l| {
                                let lo = l.to_ascii_lowercase();
                                lo.strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse().ok())
                            })
                            .unwrap_or(0);
                        if total >= sep + 4 + cl {
                            break;
                        }
                    }
                }
                let body_str = String::from_utf8_lossy(&buf[..total]);
                if body_str.starts_with("GET /props") || body_str.starts_with("GET /v1/cache/status") {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    continue;
                }
                if body_str.starts_with("GET /page") {
                    let html = "<html><title>Post X</title><body>Novità GPT-6.3 Astra confermate su X.</body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                        html.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    continue;
                }

                let n = req_count_srv.fetch_add(1, AtOrd::SeqCst);
                let sse = match n {
                    // Turn 0 (with tools): emits native fetch_url call
                    0 => format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"c1\",\"function\":{{\"name\":\"fetch_url\",\"arguments\":\"{{\\\"url\\\":\\\"http://127.0.0.1:{port}/page\\\"}}\"}}}}]}}}}]}}\n\ndata: [DONE]\n\n"
                    ),
                    // Turns 1..11 (with tools): the model keeps looping until the safety cap (12 rounds with web search)
                    1..=11 => format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"tool_calls\":[{{\"index\":0,\"id\":\"c2\",\"function\":{{\"name\":\"fetch_url\",\"arguments\":\"{{\\\"url\\\":\\\"http://127.0.0.1:{port}/page\\\"}}\"}}}}]}}}}]}}\n\ndata: [DONE]\n\n"
                    ),
                    // Turn 12 (final answer in the same conversation, so the server's cache is still valid): same tools,
                    // none may be called, the work done is there. It burns ONLY reasoning_content, 0 visible content!
                    12 => {
                        assert!(body_str.contains("\"tool_choice\":\"none\"") && body_str.contains("\"tools\":["), "same tools, not callable");
                        assert!(body_str.contains("[Fine dei passi]") && body_str.contains("\"role\":\"tool\""));
                        concat!(
                            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Sto riflettendo...\"}}]}\n\n",
                            "data: [DONE]\n\n"
                        ).to_string()
                    }
                    // Turn 13 (clean request without tools, thinking OFF): emits real visible Markdown!
                    _ => {
                        assert!(!body_str.contains("\"tool_choice\"") && !body_str.contains("[Fine dei passi]"), "clean request");
                        assert!(body_str.contains("\"enable_thinking\":false"), "Fallback recovery must turn thinking off");
                        concat!(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"Ecco la **risposta finale** completa!\"}}],\"timings\":{\"predicted_per_second\":85.5,\"predicted_n\":12}}\n\n",
                            "data: [DONE]\n\n"
                        ).to_string()
                    }
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{sse}"
                );
                let _ = sock.write_all(resp.as_bytes()).await;
                if n >= 13 {
                    break;
                }
            }
        });

        let client = crate::chat::LlmChatClient::new_no_proxy();
        let events = Arc::new(std::sync::Mutex::new(Vec::<crate::chat::ChatDeltaEvent>::new()));
        let ev_cb = events.clone();

        client
            .stream_chat(
                &format!("http://127.0.0.1:{port}"),
                "qwen4-35b-a3b",
                vec![crate::chat::WireMessage::user("Cerca novità")],
                "low",
                true,
                false,
                std::env::temp_dir(),
                None,
                0.7,
                "m-test-1".into(),
                move |ev| {
                    ev_cb.lock().unwrap_or_else(|e| e.into_inner()).push(ev);
                },
            )
            .await;

        let _ = srv.await;
        let evs = events.lock().unwrap_or_else(|e| e.into_inner());
        let last = evs.last().expect("must emit final event");
        assert!(last.done, "final event must have done=true");
        assert!(last.error.is_none(), "must have no error: {:?}", last.error);
        let final_text = last.replace_content.clone().unwrap_or_default();
        assert!(
            final_text.contains("risposta finale"),
            "Expected non-empty recovered Markdown answer, got: {final_text:?}"
        );
        assert_eq!(req_count.load(AtOrd::SeqCst), 14); // 12 tool rounds + synthesis + recovery
    }

    /// Phone screen off / network switch: (1) the first request dies before any answer and must be
    /// retried, (2) the answer is cut mid-way and must be RESUMED with an assistant prefill, ending
    /// with the complete text and a backend state the UI can resync from.
    #[tokio::test]
    async fn test_chat_survives_connection_drops() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtOrd};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let n_req = Arc::new(AtomicUsize::new(0));
        let n_srv = n_req.clone();
        let bodies = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let bodies_srv = bodies.clone();
        let srv = tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 65536];
                let mut total = 0usize;
                loop {
                    let n = tokio::time::timeout(std::time::Duration::from_millis(300), sock.read(&mut buf[total..]))
                        .await
                        .unwrap_or(Ok(0))
                        .unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    total += n;
                    let t = String::from_utf8_lossy(&buf[..total]).to_string();
                    if let Some(sep) = t.find("\r\n\r\n") {
                        let cl: usize = t[..sep]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok()))
                            .unwrap_or(0);
                        if total >= sep + 4 + cl {
                            break;
                        }
                    }
                }
                let req = String::from_utf8_lossy(&buf[..total]).to_string();
                if req.starts_with("GET ") {
                    // /props (context size, reasoning levels): not part of what this test counts
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                    continue;
                }
                bodies_srv.lock().unwrap_or_else(|e| e.into_inner()).push(req);
                let k = n_srv.fetch_add(1, AtOrd::SeqCst);
                match k {
                    // 1st: connection dropped before any byte of answer
                    0 => drop(sock),
                    // 2nd: half answer, then the link dies (no finish_reason, no [DONE])
                    1 => {
                        let _ = sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"Parte uno, \"}}]}\n\n")
                            .await;
                        drop(sock);
                    }
                    // 3rd: continuation of the prefilled assistant message
                    _ => {
                        let _ = sock
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"parte due.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
                            .await;
                        break;
                    }
                }
            }
        });

        let client = crate::chat::LlmChatClient::new_no_proxy();
        let mut state = crate::chat::ChatStreamState::start("m-net");
        let mut last: Option<crate::chat::ChatDeltaEvent> = None;
        client
            .stream_chat(
                &format!("http://127.0.0.1:{port}"),
                "qwen4-35b-a3b",
                vec![crate::chat::WireMessage::user("Scrivi due parti")],
                "low",
                false,
                false,
                std::env::temp_dir(),
                None,
                0.7,
                "m-net".into(),
                |ev| {
                    state.apply(&ev);
                    if ev.done {
                        last = Some(ev);
                    }
                },
            )
            .await;
        let _ = srv.await;
        let last = last.expect("final event");
        assert!(last.error.is_none(), "unexpected error: {:?}", last.error);
        assert_eq!(last.replace_content.as_deref(), Some("Parte uno, parte due."));
        assert_eq!(n_req.load(AtOrd::SeqCst), 3);
        let reqs = bodies.lock().unwrap_or_else(|e| e.into_inner());
        let cont_body: serde_json::Value =
            serde_json::from_str(&reqs[2][reqs[2].find("\r\n\r\n").unwrap() + 4..]).unwrap();
        let last_msg = cont_body["messages"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last_msg["role"], "assistant", "continuation must prefill the partial answer");
        assert_eq!(last_msg["content"], "Parte uno, ");
        assert!(cont_body.get("tools").is_none());
        // backend state (what the UI resyncs from after screen-off) is complete too
        assert!(state.done);
        assert_eq!(state.content, "Parte uno, parte due.");
        assert!(state.tool_steps.iter().any(|s| s.kind == "net" && s.done));
    }

    #[tokio::test]
    async fn test_read_local_files_image_and_text() {
        let dir = std::env::temp_dir().join(format!("colab_att_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let png_path = dir.join("sample.png");
        let txt_path = dir.join("hello.rs");
        std::fs::write(&png_path, b"\x89PNG\r\n\x1a\nfake").unwrap();
        std::fs::write(&txt_path, "fn main() { println!(\"ok\"); }").unwrap();

        let res = read_local_files(vec![
            png_path.to_string_lossy().to_string(),
            txt_path.to_string_lossy().to_string(),
        ])
        .await
        .unwrap();
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].kind, "image");
        assert!(res[0].data_url.as_deref().unwrap().starts_with("data:image/png;base64,"));
        assert_eq!(res[1].kind, "text");
        assert!(res[1].text_content.as_deref().unwrap().contains("fn main()"));

        // Verify real ZIP extraction (both tree listing and file contents)
        let mut zip_buf = Vec::new();
        {
            use std::io::Write;
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("progetto/hello.py", opts).unwrap();
            zw.write_all(b"print('ciao dal file zip!')").unwrap();
            zw.start_file("progetto/bin.dat", opts).unwrap();
            zw.write_all(&[0u8, 1, 2, 3]).unwrap();
            zw.finish().unwrap();
        }
        let zip_path = dir.join("demo.zip");
        std::fs::write(&zip_path, &zip_buf).unwrap();
        let zres = read_local_files(vec![zip_path.to_string_lossy().to_string()])
            .await
            .unwrap();
        assert_eq!(zres.len(), 1);
        let ztxt = zres[0].text_content.as_deref().unwrap();
        assert!(ztxt.contains("progetto/hello.py"));
        assert!(ztxt.contains("print('ciao dal file zip!')"));
        assert!(!ztxt.contains('\0'));

        // Verify real Word .docx extraction
        let mut docx_buf = Vec::new();
        {
            use std::io::Write;
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut docx_buf));
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("word/document.xml", opts).unwrap();
            zw.write_all(
                br#"<w:document><w:body><w:p><w:r><w:t>Titolo documento Word</w:t></w:r></w:p><w:p><w:r><w:t>Secondo paragrafo &amp; dettagli.</w:t></w:r></w:p></w:body></w:document>"#,
            )
            .unwrap();
            zw.finish().unwrap();
        }
        let docx_path = dir.join("relazione.docx");
        std::fs::write(&docx_path, &docx_buf).unwrap();
        let dres = read_local_files(vec![docx_path.to_string_lossy().to_string()])
            .await
            .unwrap();
        assert_eq!(dres.len(), 1);
        let dtxt = dres[0].text_content.as_deref().unwrap();
        assert!(dtxt.contains("Titolo documento Word"));
        assert!(dtxt.contains("Secondo paragrafo & dettagli."));

        // Verify integrated harness: create real Word .docx -> read -> edit -> verify!
        let created_docx = harness::tool_write_file(
            &dir,
            "nuovo_report.docx",
            "# Piano 2026\n\n- **Obiettivo**: creare documenti Word reali\n- Stato: bozza",
        )
        .unwrap();
        assert!(created_docx.is_file());
        let read_back = harness::tool_read_file(&dir, "nuovo_report.docx").unwrap();
        assert!(read_back.contains("Piano 2026"));
        assert!(read_back.contains("bozza"));

        let (_, count) = harness::tool_edit_file_multi(&dir, "nuovo_report.docx", &[("bozza".into(), "approvato".into())], false).map(|r| (r.0, r.1)).unwrap();
        assert_eq!(count, 1);
        let read_edited = harness::tool_read_file(&dir, "nuovo_report.docx").unwrap();
        assert!(read_edited.contains("approvato"));
        assert!(!read_edited.contains("bozza"));

        // Verify real ZIP extraction into workspace folder
        let ext_msg = harness::tool_extract_zip(&dir, "demo.zip", "estratto").unwrap();
        assert!(ext_msg.contains("Estratti"));
        assert!(dir.join("estratto/progetto/hello.py").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_catalog_vision_and_grouping() {
        assert!(model_by_id("qwen4").supports_vision);
        let models = all_models();
        let mut seen_cats = Vec::new();
        for m in models {
            if seen_cats.last() != Some(&m.category) {
                assert!(!seen_cats.contains(&m.category), "categories in all_models() must stay contiguous: {seen_cats:?}");
                seen_cats.push(m.category);
            }
        }
    }

    #[test]
    fn the_harness_offers_the_levels_of_the_running_model() {
        use crate::chat::Reasoning;
        let base = "providers:\n  colab-llama:\n    baseURL: https://old/v1\n    models:\n      - id: a\n  other:\n    reasoning: low\n";
        let go = |text: &str, id: &str, r: Reasoning, rem: Option<&Vec<String>>| desktop_hooks::update_dsh_patch_text(text, "https://new/v1",
            &desktop_hooks::DshColabModel { id, name: "A", ctx_window: 8192, vision: true, remembered: rem, reasoning: &r });
        let lv = |l: &[&str]| Reasoning::Levels(l.iter().map(|s| s.to_string()).collect());
        // levels of the server, the same words sent back, and thinking stays on when nothing is chosen
        let a = go(base, "a", lv(&["low", "high", "xhigh"]), None);
        assert!(a.contains("  colab-llama:\n    reasoning: high\n    baseURL: https://new/v1\n"), "{a}");
        assert!(a.contains("        compat:\n          thinkingFormat: openai\n          supportsReasoningEffort: true\n        reasoningEfforts:\n          off: none\n          low: low\n          high: high\n          xhigh: xhigh\n"), "{a}");
        assert!(a.ends_with("  other:\n    reasoning: low\n"), "{a}");
        assert_eq!(go(&a, "a", lv(&["low", "high", "xhigh"]), None), a, "the second time nothing changes");
        // a server that does not answer leaves the levels already written
        assert_eq!(go(&a, "a", Reasoning::Unknown, None), a);
        // old hand-written levels the model refuses go away, the other switches stay
        let rem: Vec<String> = ["        compat:", "          thinkingFormat: openai", "          supportsStore: false", "        reasoningEfforts:", "          medium: medium"].iter().map(|s| s.to_string()).collect();
        let b = go(&a, "b", lv(&["low", "max"]), Some(&rem));
        assert!(!b.contains("medium") && b.contains("supportsStore: false") && b.matches("compat:").count() == 1, "{b}");
        assert!(b.contains("    reasoning: max\n"), "{b}");
        // only on and off
        let c = go(&b, "c", Reasoning::OnOff, None);
        assert!(c.contains("thinkingFormat: qwen-chat-template\n        reasoningEfforts:\n          off: none\n          high: high\n") && c.contains("    reasoning: high\n"), "{c}");
        // nothing to choose: a leftover default would block every answer
        let d = go(&c, "d", Reasoning::Fixed, None);
        assert!(!d.contains("reasoningEfforts") && !d.contains("reasoning: high") && d.contains("reasoning: low"), "{d}");
        // what the server says
        let p = |t: &str, l: serde_json::Value| crate::chat::parse_reasoning(&serde_json::json!({ "chat_template": t, "chat_template_caps": { "reasoning_effort_levels": l } }));
        assert_eq!(p("x", serde_json::json!(["low"])), lv(&["low"]));
        assert_eq!(p("{% if enable_thinking %}", serde_json::json!([])), Reasoning::OnOff);
        assert_eq!([p("<think>", serde_json::Value::Null), p("x", serde_json::Value::Null)], [Reasoning::Fixed, Reasoning::Never]);
        assert_eq!(crate::chat::parse_reasoning(&serde_json::json!({})), Reasoning::Unknown);
        // Strata lists no levels: its template says which model it is
        let s = |t: &str| crate::chat::parse_reasoning(&serde_json::json!({ "build_info": "Strata 0.1.84", "chat_template": t, "chat_template_caps": { "supports_tools": true } }));
        assert_eq!(s("{{- '[MODEL_SETTINGS]' -}}"), lv(&["low", "high", "max"]));
        assert_eq!(s("Reasoning effort is set to {{ e }}. enable_thinking"), lv(&["low", "high", "xhigh"]));
        assert_eq!(s("{% if enable_thinking %}"), Reasoning::OnOff);
    }

    /// The queue for a GPU was cancelled and another start began: when the old one ends (its last request to Colab
    /// takes half a minute) the new one goes on, and can still be cancelled.
    #[test]
    fn a_cancelled_start_leaves_the_new_one_alone() {
        let begin = |st: &mut RuntimeInternals| {
            st.start_seq += 1;
            st.cancel_start_tx = Some(watch::channel(false).0);
            st.snapshot.is_starting = true;
            st.snapshot.badge_text = "● AVVIO SU T4...".into();
            st.start_seq
        };
        let mut st = RuntimeInternals::default();
        let (old, new) = (begin(&mut st), begin(&mut st));
        assert!(!st.start_ended(old));
        assert!(st.snapshot.is_starting && st.cancel_start_tx.is_some());
        assert_eq!(st.snapshot.badge_text, "● AVVIO SU T4...");
        assert!(st.start_ended(new));
        assert!(!st.snapshot.is_starting && st.cancel_start_tx.is_none());
        assert!(st.snapshot.badge_text.contains("SERVER SPENTO"));
    }

    #[test]
    fn a_context_chosen_by_hand_does_not_stay() {
        let dir = std::env::temp_dir().join(format!("daemon-hints-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("launch_hints.json"), r#"{"L4|qwen4":{"ctx":32768,"slots":1,"updatedAt":1}}"#).unwrap();
        assert!(launch_hint_get(&dir, "L4|qwen4").is_none(), "kept by an old version, maybe after a start with settings by hand");
        launch_hint_put(&dir, "L4|qwen4", serde_json::json!({ "auto": true, "ctx": 196608, "slots": 3 }));
        assert_eq!(launch_hint_get(&dir, "L4|qwen4").unwrap()["ctx"], 196608);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn test_dsh_patch_builtin_vision() {
        let base = "      colab-llama:\n        baseURL: https://old/v1\n        models:\n          - id: old\n";
        let m = desktop_hooks::DshColabModel {
            id: "qwen4-35b-a3b",
            name: "Qwen4-35B",
            ctx_window: 131_072,
            vision: true,
            remembered: None,
            reasoning: &crate::chat::Reasoning::Unknown,
        };
        let patched = desktop_hooks::update_dsh_patch_text(base, "https://new/v1", &m);
        assert!(patched.contains("input:\n              - text\n              - image"), "{patched}");
    }

    #[tokio::test]
    #[ignore]
    async fn test_live_web_search() {
        let chat = crate::chat::LlmChatClient::new();
        let x_res = chat.exec_web_search("site:x.com GPT-6.3 Astra").await;
        println!("LIVE X SEARCH ({} sources):", x_res.len());
        for s in &x_res {
            println!("  [{}] {} -> {}", s.domain, s.title, s.snippet);
        }
        assert!(!x_res.is_empty(), "Live X search should return real results");
    }

    #[tokio::test]
    #[ignore]
    async fn test_live_dsh_embedded_proxy() {
        #[cfg(target_os = "linux")]
        if crate::desktop_hooks::has_dsh_installed() {
            let proxy_url = crate::desktop_hooks::launch_dsh_web().await.expect("launch_dsh_web");
            println!("LIVE DSH PROXY URL: {proxy_url}");
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            let resp = http.get(&proxy_url).send().await.expect("GET DSH proxy");
            let status = resp.status().as_u16();
            let body = resp.text().await.unwrap_or_default();
            println!("LIVE DSH PROXY HTTP {status}, body_len={}", body.len());
            assert_eq!(status, 200, "DSH embedded proxy must return HTTP 200 OK (no 401!)");
            assert!(body.contains("<html") || body.contains("<!doctype"), "Must return real DSH HTML");
            // Clean up test dsh instance
            let _ = std::process::Command::new("pkill")
                .args(["-f", "[n]ode.*/dsh web"])
                .status();
        }
    }
}

#[cfg(test)]
mod guard_tests {
    #[tokio::test]
    async fn an_internal_error_stays_in_its_operation() {
        assert_eq!(super::guarded(async { 7 }).await, Some(7));
        let shared = std::sync::Arc::new(std::sync::Mutex::new(1));
        let s2 = shared.clone();
        let r = super::guarded(async move {
            tokio::task::yield_now().await;
            let mut g = s2.lock().unwrap_or_else(|e| e.into_inner());
            *g = 2;
            let text = "İ";
            let _ = &text[..1 + *g - 2]; // the kind of mistake that used to close the app
        }).await;
        assert_eq!(r, None);
        assert_eq!(*shared.lock().unwrap_or_else(|e| e.into_inner()), 2); // still usable afterwards
    }
}

#[cfg(all(test, target_os = "linux"))]
mod open_tests {
    #[test]
    fn a_click_on_a_file_never_runs_it() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("daemon-apri-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        let file = |name: &str, text: &[u8], mode: u32| {
            let p = d.join(name);
            std::fs::write(&p, text).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
            p
        };
        for (name, text, mode) in [("Gioco.AppImage", &b"x"[..], 0o644), ("app.desktop", b"[Desktop Entry]", 0o644), ("setup.EXE", b"MZ", 0o644), ("x.deb", b"!<arch>", 0o644),
            ("foto.jpg", b"\x7fELF\x02", 0o644), ("programma", b"\x7fELF\x02", 0o755), ("avvia.sh", b"#!/bin/sh\n", 0o755), ("avvia", b"#!/usr/bin/env python3\n", 0o755)] {
            assert!(super::would_run(&file(name, text, mode)), "{name}");
        }
        for (name, text, mode) in [("main.py", &b"#!/usr/bin/env python3\n"[..], 0o644), ("app.js", b"let a", 0o644), ("nota.txt", b"ciao", 0o777), ("documento.pdf", b"%PDF", 0o644), ("LEGGIMI", b"", 0o644)] {
            assert!(!super::would_run(&file(name, text, mode)), "{name}");
        }
        assert!(!super::would_run(&d), "a folder opens");
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod folder_tests {
    #[tokio::test]
    async fn folders_listed_without_files_and_hidden_ones() {
        let d = std::env::temp_dir().join(format!("daemon-cartelle-{}", std::process::id()));
        for n in ["b", "A", ".nascosta"] {
            std::fs::create_dir_all(d.join(n)).unwrap();
        }
        std::fs::write(d.join("file.txt"), "x").unwrap();
        let v = super::list_folders(d.to_string_lossy().into()).await.unwrap();
        let names: Vec<_> = v["dirs"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["A", "b"]);
        assert_eq!(v["parent"].as_str().unwrap(), d.parent().unwrap().to_string_lossy());
        assert!(super::list_folders(d.join("non-esiste").to_string_lossy().into()).await.is_err());
        assert!(!super::list_folders(String::new()).await.unwrap()["dirs"].as_array().unwrap().is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
