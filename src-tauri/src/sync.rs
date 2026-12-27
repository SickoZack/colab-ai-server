//! Chats synced between the user's devices through one private file in their Google Drive
//! (the `drive.file` scope the app already has: it only sees files it created itself). Everything the app keeps there is in
//! one folder (home.rs).
//! Merge rule: per chat, the most recently updated copy wins; deleted chats leave a tombstone
//! so they don't come back from another device.

use crate::AppController;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tauri::State;

pub(crate) mod home;

pub(crate) const FILE_NAME: &str = "colab-ai-chats.json";

fn http() -> reqwest::Client {
    crate::http_client_builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(60))
        .build()
        .unwrap_or_default()
}

/// Where Drive answers.
fn drive() -> String {
    pretend_drive().unwrap_or_else(|| "https://www.googleapis.com".into())
}

/// A pretend Drive for the tests (tests/app/drive.py), only in the debug program. With it nothing goes to Google, and the
/// account is a pretend one too.
pub fn pretend_drive() -> Option<String> {
    if !cfg!(debug_assertions) { return None; }
    static AT: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    AT.get_or_init(|| std::env::var("COLAB_AB_DRIVE").ok().or_else(|| std::fs::read_to_string("/data/data/com.colabaiserver.rust/test_drive.txt").ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())).clone()
}

fn tombstones_path(ctrl: &AppController) -> std::path::PathBuf {
    ctrl.data_dir.join("chats_deleted.json")
}

pub fn read_tombstones(ctrl: &AppController) -> HashMap<String, i64> {
    std::fs::read_to_string(tombstones_path(ctrl)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn write_tombstones(ctrl: &AppController, t: &HashMap<String, i64>) {
    let _ = crate::storage::atomic_write_str(&tombstones_path(ctrl), &serde_json::to_string(t).unwrap_or_default(), false);
}

/// Called when the app saves its chats: chats that disappeared were deleted by the user.
pub fn note_deletions(ctrl: &AppController, old: &[Value], new: &[Value]) {
    let ids = |l: &[Value]| -> HashSet<String> { l.iter().filter_map(|c| c["id"].as_str().map(String::from)).collect() };
    let new_ids = ids(new);
    let gone: Vec<String> = ids(old).into_iter().filter(|i| !new_ids.contains(i)).collect();
    if gone.is_empty() {
        return;
    }
    let mut t = read_tombstones(ctrl);
    let now = chrono::Utc::now().timestamp_millis();
    for g in gone {
        t.insert(g, now);
    }
    write_tombstones(ctrl, &t);
}

fn updated(c: &Value) -> i64 {
    c.get("updatedAt").and_then(|v| v.as_i64()).unwrap_or(0)
}

/// The newest chats kept, besides every pinned one and every one in a folder (same number in chat-folders.js).
const KEEP_CHATS: usize = 100;

/// Pure merge, unit tested. `kept` = chats pinned or put in a folder: they are never dropped for their age.
pub fn merge(local: &[Value], remote: &[Value], tomb: &HashMap<String, i64>, kept: &HashSet<String>) -> Vec<Value> {
    let mut n = 0;
    let mut out = merge_by_id(local, remote, tomb);
    out.retain(|c| {
        c["id"].as_str().is_some_and(|id| kept.contains(id)) || {
            n += 1;
            n <= KEEP_CHATS
        }
    });
    out
}

/// What this device keeps and what goes to Drive. A chat being answered now (`at_work`) stays as it is here and is not
/// sent: the other devices keep the copy they have, and get the new one when the answer is over.
fn merge_around(local: &[Value], remote: &[Value], tomb: &HashMap<String, i64>, kept: &HashSet<String>, at_work: &HashSet<String>) -> (Vec<Value>, Vec<Value>) {
    let working = |c: &&Value| c["id"].as_str().is_some_and(|id| at_work.contains(id));
    let quiet: Vec<Value> = local.iter().filter(|c| !working(c)).cloned().collect();
    let shared = merge(&quiet, remote, tomb, kept);
    let mut here: Vec<Value> = shared.iter().filter(|c| !working(c)).chain(local.iter().filter(working)).cloned().collect();
    here.sort_by_key(|c| -updated(c));
    (here, shared)
}

/// Chats pinned or inside a folder that still exists.
fn kept_chats(prefs: &[Value]) -> HashSet<String> {
    let folders: HashSet<&str> = prefs
        .iter()
        .filter(|p| p["deleted"] != true)
        .filter_map(|p| p["id"].as_str()?.strip_prefix("chatFolder:"))
        .collect();
    prefs
        .iter()
        .filter(|p| p["pinned"] == true || p["folder"].as_str().is_some_and(|f| folders.contains(f)))
        .filter_map(|p| p["id"].as_str()?.strip_prefix("chatPlace:").map(String::from))
        .collect()
}

/// Newest copy of each `id` wins (no size limit). Used for chats and for the LoRA library.
pub fn merge_by_id(local: &[Value], remote: &[Value], tomb: &HashMap<String, i64>) -> Vec<Value> {
    let mut by_id: HashMap<String, Value> = HashMap::new();
    for c in local.iter().chain(remote.iter()) {
        let Some(id) = c.get("id").and_then(|v| v.as_str()) else { continue };
        match by_id.get(id) {
            Some(prev) if updated(prev) >= updated(c) => {}
            _ => {
                by_id.insert(id.to_string(), c.clone());
            }
        }
    }
    let mut out: Vec<Value> = by_id
        .into_iter()
        .filter(|(id, c)| tomb.get(id).map(|t| *t < updated(c)).unwrap_or(true))
        .map(|(_, c)| c)
        .collect();
    out.sort_by_key(|c| -updated(c));
    out
}

/// Adds `news` to a saved list (the newest of each id wins) and returns the whole list.
fn merge_into(path: &std::path::Path, news: &[Value]) -> Result<Vec<Value>, String> {
    crate::storage::update_list(path, |l| {
        *l = merge_by_id(l, news, &HashMap::new());
        Ok(l.clone())
    })
}

// ---------------------------------------------------------------- LoRA library
// Entries: { id: "<family>|<url>", url, file, family, updatedAt, deleted? }. A removed LoRA stays
// as `deleted: true` so the removal reaches the other devices too.

fn lora_path(ctrl: &AppController) -> std::path::PathBuf {
    ctrl.data_dir.join("lora_library.json")
}

fn read_loras(ctrl: &AppController) -> Vec<Value> {
    crate::storage::read_list(&lora_path(ctrl))
}

#[tauri::command]
pub async fn lora_library_get(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    Ok(read_loras(&ctrl))
}

/// Adds/updates (or with `deleted: true` removes) one entry; newest wins.
#[tauri::command]
pub async fn lora_library_put(entry: Value, ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    if entry.get("id").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
        return Err("LoRA senza id".into());
    }
    let mut e = entry;
    e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
    merge_into(&lora_path(&ctrl), &[e])
}

pub fn lora_library_list(ctrl: &AppController) -> Vec<Value> {
    read_loras(ctrl)
}

/// Adds a LoRA to the library from Rust (used when a LoRA had been added as if it were a model).
pub fn lora_library_add(ctrl: &AppController, mut e: Value) {
    e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
    let _ = merge_into(&lora_path(ctrl), &[e]);
}

// ---------------------------------------------------------------- per-model launch settings
// Entries: { id: "<model id>", quant?, ctx?, kvK?, kvV?, slots?, vision?, spec?, batch?, ubatch?, fallback?,
// updatedAt, deleted? }. Saved per model and synced like the LoRA library.

fn settings_path(ctrl: &AppController) -> std::path::PathBuf {
    ctrl.data_dir.join("model_settings.json")
}

fn read_settings(ctrl: &AppController) -> Vec<Value> {
    crate::storage::read_list(&settings_path(ctrl))
}

/// The saved manual settings of `model_id` (None = automatic).
pub fn model_settings_for(ctrl: &AppController, model_id: &str) -> Option<Value> {
    read_settings(ctrl)
        .into_iter()
        .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(model_id) && !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false))
}

#[tauri::command]
pub async fn model_settings_get(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    Ok(read_settings(&ctrl).into_iter().filter(|e| !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false)).collect())
}

/// Saves one model's settings (or with `deleted: true` goes back to automatic); newest wins across devices.
#[tauri::command]
pub async fn model_settings_put(entry: Value, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    if entry.get("id").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
        return Err("Impostazioni senza modello".into());
    }
    let mut e = entry;
    e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
    merge_into(&settings_path(&ctrl), &[e]).map(|_| ())
}

// ---------------------------------------------------------------- app preferences shared by all devices
// Entries: { id: "hidden:<model id>", hidden, updatedAt } (models taken out of "I miei modelli").

fn prefs_path(ctrl: &AppController) -> std::path::PathBuf {
    ctrl.data_dir.join("prefs.json")
}

fn read_prefs(ctrl: &AppController) -> Vec<Value> {
    crate::storage::read_list(&prefs_path(ctrl))
}

/// Preferences with their own commands (the page neither reads nor writes them here): they hold keys, commands to
/// run, or long texts.
fn has_own_commands(id: &str) -> bool {
    id == "apiProviders" || id == "server_key" || id.starts_with("plugin:") || id.starts_with("skill:") || id.starts_with(crate::hub::BIN)
}

/// What the page may see. Whatever a preference is, a key never leaves the app: only whether there is one, and its end.
fn for_page(prefs: Vec<Value>) -> Vec<Value> {
    prefs
        .into_iter()
        .filter(|p| !p["id"].as_str().is_some_and(has_own_commands))
        .map(|mut p| {
            if let Some(o) = p.as_object_mut() {
                for k in ["token", "secret", "password"] {
                    o.remove(k);
                }
                if let Some(key) = o.remove("key") {
                    let key = key.as_str().unwrap_or("").to_string();
                    o.insert("hasKey".into(), json!(!key.is_empty()));
                    o.insert("keyEnd".into(), json!(crate::providers::key_end(&key)));
                }
            }
            p
        })
        .collect()
}

#[tauri::command]
pub async fn prefs_get(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    Ok(for_page(read_prefs(&ctrl)))
}

/// Saves one preference from the page. Without the field "key" the saved key stays (the page doesn't know it);
/// an empty one removes it.
#[tauri::command]
pub async fn prefs_put(entry: Value, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    put_from_page(&prefs_path(&ctrl), entry)
}

fn put_from_page(path: &std::path::Path, mut e: Value) -> Result<(), String> {
    let id = e["id"].as_str().unwrap_or("").to_string();
    if id.is_empty() {
        return Err("Preferenza senza id".into());
    }
    if has_own_commands(&id) {
        return Err("Questa preferenza si cambia dalla sua sezione.".into());
    }
    for k in ["hasKey", "keyEnd"] {
        if let Some(o) = e.as_object_mut() {
            o.remove(k); // only made for the page
        }
    }
    crate::storage::update_list(path, |l| {
        let old = l.iter().find(|p| p["id"] == id.as_str());
        if e.get("key").is_none() {
            if let Some(k) = old.and_then(|p| p.get("key")).cloned() {
                e["key"] = k;
            }
        }
        // what the user just chose replaces the saved one, even in the same millisecond
        e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis().max(old.map(updated).unwrap_or(0) + 1));
        *l = merge_by_id(l, std::slice::from_ref(&e), &HashMap::new());
        Ok(())
    })
}

// ---------------------------------------------------------------- persistent agent memory (synced via Drive)
// Entries: { id, text, category?, updatedAt, deleted? }. Injected concisely in every chat prompt.

fn memory_path_for(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("agent_memory.json")
}

pub fn read_memories_dir(data_dir: &std::path::Path) -> Vec<Value> {
    crate::storage::read_list(&memory_path_for(data_dir))
}

pub fn active_memories_dir(data_dir: &std::path::Path) -> Vec<Value> {
    read_memories_dir(data_dir)
        .into_iter()
        .filter(|e| !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false))
        .filter(|e| !e.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().is_empty())
        .collect()
}

pub fn memory_prompt_block_dir(data_dir: &std::path::Path) -> String {
    let mems = active_memories_dir(data_dir);
    if mems.is_empty() {
        return String::new();
    }
    let mut lines = Vec::new();
    for m in mems.iter().take(25) {
        let text = m.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
        let cat = m.get("category").and_then(|v| v.as_str()).unwrap_or("").trim();
        if !text.is_empty() {
            if cat.is_empty() {
                lines.push(format!("- {text}"));
            } else {
                lines.push(format!("- [{cat}] {text}"));
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "Memoria persistente dell'utente (fatti e preferenze salvati tra le chat):\n{}",
        lines.join("\n")
    )
}

pub fn memory_save_dir(data_dir: &std::path::Path, text: &str, category: &str) -> Result<Value, String> {
    let clean = text.trim();
    if clean.is_empty() {
        return Err("Testo memoria vuoto.".into());
    }
    let clipped: String = clean.chars().take(400).collect();
    let cat: String = category.trim().chars().take(40).collect();
    let now = chrono::Utc::now().timestamp_millis();
    crate::storage::update_list(&memory_path_for(data_dir), |l| {
        // Avoid exact duplicates (case-insensitive)
        if let Some(dup) = l.iter().find(|e| {
            !e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false)
                && e.get("text").and_then(|t| t.as_str()).unwrap_or("").trim().eq_ignore_ascii_case(&clipped)
        }) {
            return Ok(dup.clone());
        }
        let entry = json!({
            "id": format!("mem_{}", uuid::Uuid::new_v4().simple()),
            "text": clipped,
            "category": if cat.is_empty() { "generale" } else { cat.as_str() },
            "updatedAt": now,
        });
        *l = merge_by_id(l, std::slice::from_ref(&entry), &HashMap::new());
        Ok(entry)
    })
}

pub fn memory_delete_dir(data_dir: &std::path::Path, id_or_query: &str) -> Result<usize, String> {
    let q = id_or_query.trim();
    if q.is_empty() {
        return Err("Specifica id o testo da rimuovere.".into());
    }
    let ql = q.to_lowercase();
    let now = chrono::Utc::now().timestamp_millis();
    crate::storage::update_list(&memory_path_for(data_dir), |l| {
        let mut updates = Vec::new();
        for e in l.iter() {
            if e.get("deleted").and_then(|d| d.as_bool()).unwrap_or(false) {
                continue;
            }
            let id = e.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let txt = e.get("text").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            if id == q || (!ql.is_empty() && txt.contains(&ql)) {
                let mut del = e.clone();
                del["deleted"] = json!(true);
                del["updatedAt"] = json!(now.max(updated(e) + 1));
                updates.push(del);
            }
        }
        *l = merge_by_id(l, &updates, &HashMap::new());
        Ok(updates.len())
    })
}

#[tauri::command]
pub async fn memory_get(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    Ok(active_memories_dir(&ctrl.data_dir))
}

#[tauri::command]
pub async fn memory_put(text: String, category: Option<String>, ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    memory_save_dir(&ctrl.data_dir, &text, category.as_deref().unwrap_or("generale"))?;
    Ok(active_memories_dir(&ctrl.data_dir))
}

#[tauri::command]
pub async fn memory_delete(id: String, ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    memory_delete_dir(&ctrl.data_dir, &id)?;
    Ok(active_memories_dir(&ctrl.data_dir))
}

/// A removed custom model must stay removed on the other devices too.
pub fn add_tombstone(ctrl: &AppController, id: &str) {
    let mut t = read_tombstones(ctrl);
    t.insert(id.to_string(), chrono::Utc::now().timestamp_millis());
    write_tombstones(ctrl, &t);
}

/// launch_hints.json: per "<GPU>|<model>" key the newest hint wins.
fn merge_hints(local: &Value, remote: &Value) -> Value {
    let mut out = local.as_object().cloned().unwrap_or_default();
    if let Some(r) = remote.as_object() {
        for (k, v) in r {
            let newer = out.get(k).map(|l| updated(v) > updated(l)).unwrap_or(true);
            if newer {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

const QUOTA_PROJECT: &str = "drive_quota_project.txt";
fn quota_project_path(ctrl: &AppController) -> std::path::PathBuf {
    ctrl.data_dir.join(QUOTA_PROJECT)
}

fn read_quota_project(ctrl: &AppController) -> Option<String> {
    quota_project_in(&ctrl.data_dir)
}

fn quota_project_in(dir: &std::path::Path) -> Option<String> {
    if pretend_drive().is_some() { return Some("test".into()); }
    std::fs::read_to_string(dir.join(QUOTA_PROJECT))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn write_quota_project(ctrl: &AppController, project: &str) {
    let _ = std::fs::write(quota_project_path(ctrl), project.trim());
}

fn clear_quota_project(ctrl: &AppController) {
    let _ = std::fs::remove_file(quota_project_path(ctrl));
}

fn apply_drive_auth(req: reqwest::RequestBuilder, token: &str, quota_project: Option<&str>) -> reqwest::RequestBuilder {
    let r = req.bearer_auth(token);
    match quota_project {
        Some(p) if !p.is_empty() => r.header("x-goog-user-project", p),
        _ => r,
    }
}

/// Checks whether `drive.googleapis.com` accepts requests billed/attributed to `project`.
async fn probe_drive_with_project(token: &str, project: &str) -> bool {
    let r = apply_drive_auth(
        http()
            .get(format!("{}/drive/v3/files", drive()))
            .query(&[("pageSize", "1"), ("spaces", "drive"), ("fields", "files(id)")]),
        token,
        Some(project),
    )
    .send()
    .await;
    matches!(r, Ok(resp) if resp.status().is_success())
}

/// Lists active Google Cloud projects accessible with the signed-in OAuth token.
pub(crate) async fn list_active_gcp_projects(token: &str) -> Vec<String> {
    let Ok(r) = http()
        .get("https://cloudresourcemanager.googleapis.com/v1/projects")
        .bearer_auth(token)
        .query(&[("filter", "lifecycleState:ACTIVE")])
        .send()
        .await
    else {
        return vec![];
    };
    if !r.status().is_success() {
        return vec![];
    }
    let Ok(v) = r.json::<Value>().await else {
        return vec![];
    };
    let mut ids: Vec<String> = v
        .get("projects")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|p| p.get("projectId").and_then(|x| x.as_str()).map(String::from))
                .collect()
        })
        .unwrap_or_default();
    // Prefer standard/default projects before gen-lang-client projects (which often lack Service Usage API).
    ids.sort_by_key(|id| if id.starts_with("gen-lang-client-") { 1 } else { 0 });
    ids
}

/// Switches a free Google service on for a Cloud project of the user (Drive for the synchronization, Colab for the GPUs).
pub(crate) async fn enable_google_api(token: &str, project: &str, service: &str) -> bool {
    let r = http()
        .post(format!("https://serviceusage.googleapis.com/v1/projects/{project}/services/{service}:enable"))
        .bearer_auth(token)
        .header("x-goog-user-project", project)
        .header(reqwest::header::CONTENT_LENGTH, "0")
        .body("")
        .send()
        .await;
    r.is_ok_and(|r| r.status().is_success())
}

/// Enables the free Google Drive API on a GCP project and waits briefly for propagation.
async fn enable_drive_api_on_project(token: &str, project: &str) -> bool {
    if !enable_google_api(token, project, "drive.googleapis.com").await {
        return false;
    }
    for _ in 0..8 {
        tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
        if probe_drive_with_project(token, project).await {
            return true;
        }
    }
    false
}

/// Resolves a GCP quota project for `drive.googleapis.com` (required when authenticating with the
/// Google Cloud ADC OAuth client used by Colab). Cached in `drive_quota_project.txt` across runs.
async fn resolve_drive_quota_project(ctrl: &AppController, token: &str, allow_enable: bool) -> Option<String> {
    if let Some(cached) = read_quota_project(ctrl) {
        return Some(cached);
    }
    let projects = list_active_gcp_projects(token).await;
    if projects.is_empty() {
        return None;
    }
    // 1. Fast read-only scan: pick any project that already has Drive API enabled.
    for pid in projects.iter().take(8) {
        if probe_drive_with_project(token, pid).await {
            write_quota_project(ctrl, pid);
            return Some(pid.clone());
        }
    }
    // 2. If allowed (full sync, never the 8s background stamp probe), enable the free Drive API automatically.
    if allow_enable {
        for pid in projects.iter().take(4) {
            if enable_drive_api_on_project(token, pid).await {
                write_quota_project(ctrl, pid);
                return Some(pid.clone());
            }
        }
    }
    None
}

async fn find_file_meta(token: &str, quota_project: Option<&str>) -> Result<Option<(String, String)>, (u16, String)> {
    let r = apply_drive_auth(
        http()
            .get(format!("{}/drive/v3/files", drive()))
            .query(&[
                ("q", format!("name='{FILE_NAME}' and trashed=false")),
                ("spaces", "drive".into()),
                ("fields", "files(id,modifiedTime)".into()),
                ("orderBy", "modifiedTime desc".into()),
            ]),
        token,
        quota_project,
    )
    .send()
    .await
    .map_err(|e| (0, format!("Drive non raggiungibile: {e}")))?;
    let status = r.status();
    if !status.is_success() {
        let code = status.as_u16();
        let body = r.text().await.unwrap_or_default();
        let msg = if code == 403 && (body.contains("quota project") || body.contains("has not been used") || body.contains("disabled")) {
            "Google Drive API non abilitata sul progetto Google Cloud (403)".into()
        } else {
            format!("Drive ha risposto {status}")
        };
        return Err((code, msg));
    }
    let v: Value = r.json().await.map_err(|e| (0, e.to_string()))?;
    let id = v.pointer("/files/0/id").and_then(|x| x.as_str());
    let t = v.pointer("/files/0/modifiedTime").and_then(|x| x.as_str()).unwrap_or("");
    Ok(id.map(|i| (i.to_string(), t.to_string())))
}

/// Cheap change probe (one tiny Drive query, no download): the modification time of the shared file.
#[tauri::command]
pub async fn sync_remote_stamp(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    if !ctrl.auth.is_signed_in().await {
        return Ok(String::new());
    }
    let Some(qp) = read_quota_project(&ctrl) else {
        // Wait for `sync_chats` to initialize the quota project rather than hitting 403 every 8s.
        return Ok(String::new());
    };
    let token = ctrl.auth.get_valid_access_token().await?;
    Ok(find_file_meta(&token, Some(&qp))
        .await
        .map_err(|(_, m)| m)?
        .map(|(_, t)| t)
        .unwrap_or_default())
}

pub(crate) async fn download(token: &str, quota_project: Option<&str>, id: &str) -> Result<Value, String> {
    let r = apply_drive_auth(
        http()
            .get(format!("{}/drive/v3/files/{id}", drive()))
            .query(&[("alt", "media")]),
        token,
        quota_project,
    )
    .send()
    .await
    .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Drive ha risposto {}", r.status()));
    }
    r.json().await.map_err(|_| "File di sincronizzazione non leggibile".into())
}

/// Writes a file of the app: over `id`, or a new one with this name. Returns its id.
pub(crate) async fn upload(token: &str, quota_project: Option<&str>, id: Option<&str>, name: &str, body: &Value) -> Result<String, String> {
    upload_told(token, quota_project, id, name, body).await.map(|r| r.0)
}

/// The same, with the moment of the change as Drive writes it.
pub(crate) async fn upload_told(token: &str, quota_project: Option<&str>, id: Option<&str>, name: &str, body: &Value) -> Result<(String, String), String> {
    let data = serde_json::to_vec(body).unwrap_or_default();
    let r = match id {
        Some(id) => apply_drive_auth(
            http()
                .patch(format!("{}/upload/drive/v3/files/{id}", drive()))
                .query(&[("uploadType", "media"), ("fields", "id,modifiedTime")])
                .header("Content-Type", "application/json")
                .body(data),
            token,
            quota_project,
        )
        .send()
        .await,
        None => {
            let boundary = "colabaisync7f3a";
            let mut meta = json!({ "name": name, "mimeType": "application/json" });
            let folder = home::known().map(|h| h.data);
            if let Some(f) = &folder { meta["parents"] = json!([f]); }
            let meta = meta.to_string();
            let mut b = Vec::new();
            b.extend_from_slice(format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/json\r\n\r\n").as_bytes());
            b.extend_from_slice(&data);
            b.extend_from_slice(format!("\r\n--{boundary}--").as_bytes());
            let r = apply_drive_auth(
                http()
                    .post(format!("{}/upload/drive/v3/files", drive()))
                    .query(&[("uploadType", "multipart"), ("fields", "id,modifiedTime,trashed")])
                    .header("Content-Type", format!("multipart/related; boundary={boundary}"))
                    .body(b),
                token,
                quota_project,
            )
            .send()
            .await;
            // the user has thrown the folder away: the file is made outside, and a new folder will take it in
            if folder.is_some() && r.as_ref().is_ok_and(|r| r.status().as_u16() == 404) {
                home::forget();
                return Box::pin(upload_told(token, quota_project, None, name, body)).await;
            }
            r
        }
    }
    .map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Caricamento su Drive non riuscito ({})", r.status()));
    }
    let v: Value = r.json().await.unwrap_or_default();
    if id.is_none() && v["trashed"] == true && home::known().is_some() {
        home::forget();
        remove(token, quota_project, v["id"].as_str().unwrap_or("")).await;
        return Box::pin(upload_told(token, quota_project, None, name, body)).await;
    }
    Ok((id.map(String::from).or_else(|| v["id"].as_str().map(String::from)).unwrap_or_default(), v["modifiedTime"].as_str().unwrap_or("").to_string()))
}

/// A file of the app on Drive: id, name, when it changed (ms).
pub(crate) struct Found {
    pub id: String,
    pub name: String,
    pub changed: String,
    /// How long ago, by the clock of Drive
    pub age_ms: i64,
}

/// The files of the app that answer to `q`, the last changed first.
pub(crate) async fn find(token: &str, quota_project: Option<&str>, q: &str) -> Result<Vec<Found>, String> {
    let r = apply_drive_auth(
        http().get(format!("{}/drive/v3/files", drive())).query(&[("q", format!("({q}) and trashed=false").as_str()), ("spaces", "drive"), ("fields", "files(id,name,modifiedTime)"), ("orderBy", "modifiedTime desc"), ("pageSize", "40")]),
        token,
        quota_project,
    )
    .send()
    .await
    .map_err(|e| format!("Drive non raggiungibile: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Drive ha risposto {}", r.status()));
    }
    let ms = |t: &str| chrono::DateTime::parse_from_rfc3339(t).or_else(|_| chrono::DateTime::parse_from_rfc2822(t)).map(|d| d.timestamp_millis()).ok();
    let now = r.headers().get("date").and_then(|d| d.to_str().ok()).and_then(ms).unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let text = |f: &Value, k: &str| f[k].as_str().unwrap_or("").to_string();
    Ok(v["files"].as_array().map(|l| l.iter().map(|f| Found { id: text(f, "id"), name: text(f, "name"), changed: text(f, "modifiedTime"), age_ms: ms(&text(f, "modifiedTime")).map(|t| (now - t).max(0)).unwrap_or(0) }).collect()).unwrap_or_default())
}

/// True = it was there.
pub(crate) async fn remove(token: &str, quota_project: Option<&str>, id: &str) -> bool {
    apply_drive_auth(http().delete(format!("{}/drive/v3/files/{id}", drive())), token, quota_project).send().await.is_ok_and(|r| r.status().is_success())
}

/// Is a file still there? With no network it is: nothing is known.
pub(crate) async fn is_there(token: &str, quota_project: Option<&str>, id: &str) -> bool {
    apply_drive_auth(http().get(format!("{}/drive/v3/files/{id}", drive())).query(&[("fields", "id")]), token, quota_project).send().await.map_or(true, |r| r.status().as_u16() != 404)
}

/// The access to Drive, when the first synchronisation has already prepared it.
pub(crate) async fn ready_access(ctrl: &AppController) -> Option<(String, String)> {
    if !ctrl.auth.is_signed_in().await { return None; }
    let qp = read_quota_project(ctrl)?;
    let token = ctrl.auth.get_valid_access_token().await.ok()?;
    home::soon(&token, Some(&qp), &ctrl.data_dir);
    Some((token, qp))
}

/// The address of the folder of the app, for who wants to look at it.
#[tauri::command]
pub async fn drive_folder_link(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let (token, qp) = drive_auth(&ctrl).await?;
    let h = home::ready(&token, qp.as_deref(), &ctrl.data_dir).await.ok_or("Google Drive non risponde: riprova tra poco.")?;
    Ok(format!("https://drive.google.com/drive/folders/{}", h.id))
}

/// Downloads the chats of the other devices, merges, saves locally and uploads the result.
/// Returns the merged chat list (JSON) for the UI.
#[tauri::command]
pub async fn sync_chats(ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let r = sync_core(&ctrl).await;
    // gallery files go to / come from Drive in the background (big videos must not hold the chat sync)
    if r.is_ok() {
        let c = Arc::clone(ctrl.inner());
        tauri::async_runtime::spawn(async move { gallery_drive_sync(&c).await; });
    }
    r
}

// ---------------------------------------------------------------- gallery on Drive
// Every generated picture / video is uploaded to the gallery inside the folder of the app (home.rs). The index travels with
// the chats; other devices get the thumbnails at once and the full file when it is opened.

static GALLERY_SYNC: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn drive_auth(ctrl: &AppController) -> Result<(String, Option<String>), String> {
    if !ctrl.auth.is_signed_in().await {
        return Err("Accedi con Google per avere la galleria su tutti i dispositivi.".into());
    }
    let token = ctrl.auth.get_valid_access_token().await?;
    Ok((token, read_quota_project(ctrl)))
}

fn mime_of(name: &str) -> &'static str {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".mp4") { "video/mp4" } else if n.ends_with(".webm") { "video/webm" } else if n.ends_with(".mov") { "video/quicktime" }
    else if n.ends_with(".jpg") || n.ends_with(".jpeg") { "image/jpeg" } else if n.ends_with(".webp") { "image/webp" } else if n.ends_with(".gif") { "image/gif" } else { "image/png" }
}

/// Resumable upload (works for any size, also videos over 5 MB): returns the new file id.
async fn drive_upload_file(token: &str, qp: Option<&str>, folder: &str, name: &str, path: &std::path::Path) -> Result<String, String> {
    let bytes = tokio::fs::read(path).await.map_err(|e| e.to_string())?;
    let mime = mime_of(name);
    let start = apply_drive_auth(http().post(format!("{}/upload/drive/v3/files", drive())).query(&[("uploadType", "resumable"), ("fields", "id,trashed")])
        .header("X-Upload-Content-Type", mime).header("X-Upload-Content-Length", bytes.len().to_string())
        .json(&json!({ "name": name, "parents": [folder], "mimeType": mime })), token, qp)
        .send().await.map_err(|e| e.to_string())?;
    if !start.status().is_success() {
        if start.status().as_u16() == 404 { home::forget(); } // the folder is not there any more: the next time in a new one
        return Err(format!("Drive ha rifiutato il caricamento ({})", start.status()));
    }
    let loc = start.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("Drive non ha dato l'indirizzo di caricamento")?.to_string();
    let r = http().put(loc).header("Content-Type", mime).body(bytes).timeout(std::time::Duration::from_secs(1800)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("Caricamento su Drive non riuscito ({})", r.status()));
    }
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    let id = v["id"].as_str().map(String::from).ok_or("Drive non ha dato l'id del file")?;
    if v["trashed"] == true {
        home::forget();
        remove(token, qp, &id).await;
        return Err("La cartella dell'app su Drive è nel cestino.".into());
    }
    Ok(id)
}

async fn drive_download(token: &str, qp: Option<&str>, id: &str) -> Result<Vec<u8>, String> {
    let r = apply_drive_auth(http().get(format!("{}/drive/v3/files/{id}", drive())).query(&[("alt", "media")]), token, qp)
        .timeout(std::time::Duration::from_secs(1800)).send().await.map_err(|e| e.to_string())?;
    if !r.status().is_success() {
        return Err(format!("File non scaricato da Drive ({})", r.status()));
    }
    r.bytes().await.map(|b| b.to_vec()).map_err(|e| e.to_string())
}

/// A gallery file (or its thumbnail) made on another device, downloaded from Drive into this gallery.
pub async fn gallery_fetch(ctrl: &AppController, name: &str, thumb: bool) -> Result<(), String> {
    let entry = crate::media::read_index(ctrl).into_iter().find(|v| v.get("name").and_then(|n| n.as_str()) == Some(name))
        .ok_or("Immagine non trovata sul dispositivo.")?;
    let key = if thumb && entry.get("driveThumbId").is_some() { "driveThumbId" } else { "driveId" };
    let id = entry.get(key).and_then(|x| x.as_str()).ok_or("Immagine non trovata sul dispositivo.")?.to_string();
    let (full, th) = crate::media::local_paths(ctrl, name);
    let dst = if key == "driveThumbId" { th } else { full };
    // the chat and the gallery can ask for the same file together: it comes once, and nobody sees half of it
    static COMING: std::sync::Mutex<Vec<(std::path::PathBuf, Arc<tokio::sync::Mutex<()>>)>> = std::sync::Mutex::new(vec![]);
    let turn = {
        let mut l = COMING.lock().unwrap_or_else(|e| e.into_inner());
        l.retain(|t| Arc::strong_count(&t.1) > 1);
        if !l.iter().any(|t| t.0 == dst) { l.push((dst.clone(), Arc::default())); }
        l.iter().find(|t| t.0 == dst).map(|t| Arc::clone(&t.1)).unwrap_or_default()
    };
    let _turn = turn.lock().await;
    if dst.is_file() { return Ok(()); }
    let (token, qp) = drive_auth(ctrl).await?;
    let bytes = drive_download(&token, qp.as_deref(), &id).await?;
    let part = dst.with_extension("part");
    tokio::fs::write(&part, &bytes).await.map_err(|e| format!("File non salvato: {e}"))?;
    tokio::fs::rename(&part, &dst).await.map_err(|e| format!("File non salvato: {e}"))
}

/// Files of a deleted gallery entry go to the Drive bin.
pub async fn drive_trash(ctrl: &AppController, ids: &[String]) {
    let Ok((token, qp)) = drive_auth(ctrl).await else { return };
    for id in ids {
        let _ = apply_drive_auth(http().patch(format!("{}/drive/v3/files/{id}", drive())).json(&json!({ "trashed": true })), &token, qp.as_deref()).send().await;
    }
}

/// Uploads the gallery files that are not on Drive yet, and fetches the thumbnails of the ones made on the
/// other devices. One run at a time.
pub async fn gallery_drive_sync(ctrl: &AppController) {
    let Ok(_guard) = GALLERY_SYNC.try_lock() else { return };
    let Ok((token, qp)) = drive_auth(ctrl).await else { return };
    let Some(folder) = home::ready(&token, qp.as_deref(), &ctrl.data_dir).await.map(|h| h.gallery) else { return };
    for v in crate::media::read_index(ctrl) {
        let Some(name) = v.get("name").and_then(|n| n.as_str()).map(String::from) else { continue };
        let (full, thumb) = crate::media::local_paths(ctrl, &name);
        if v.get("driveId").is_none() && full.is_file() {
            let Ok(id) = drive_upload_file(&token, qp.as_deref(), &folder, &name, &full).await else { continue };
            let tid = if thumb.is_file() && thumb.metadata().map(|m| m.len()).unwrap_or(0) != full.metadata().map(|m| m.len()).unwrap_or(0) {
                drive_upload_file(&token, qp.as_deref(), &folder, &format!("anteprima_{name}.jpg"), &thumb).await.ok()
            } else {
                None
            };
            crate::media::update_entry(ctrl, &name, |e| {
                e["driveId"] = json!(id);
                if let Some(t) = &tid { e["driveThumbId"] = json!(t); }
            });
        } else if v.get("driveId").is_some() && !thumb.is_file() && !full.is_file() {
            let _ = gallery_fetch(ctrl, &name, true).await;
        }
    }
}

/// The whole sync round (also used by the live test tool).
pub async fn sync_core(ctrl: &AppController) -> Result<String, String> {
    if !ctrl.auth.is_signed_in().await {
        return Err("Accedi con Google per sincronizzare le chat.".into());
    }
    let mut token = ctrl.auth.get_valid_access_token().await?;
    let mut quota_project = resolve_drive_quota_project(ctrl, &token, true).await;
    let path = ctrl.data_dir.join("chats_store.json");
    let id = match find_file_meta(&token, quota_project.as_deref()).await {
        Ok(meta) => meta.map(|(i, _)| i),
        Err((401, _)) => {
            token = ctrl.auth.force_refresh_access_token().await?;
            find_file_meta(&token, quota_project.as_deref())
                .await
                .map_err(|(_, m)| m)?
                .map(|(i, _)| i)
        }
        Err((403, _)) => {
            // Cached project may have lost Drive API access: clear and re-discover once.
            clear_quota_project(ctrl);
            quota_project = resolve_drive_quota_project(ctrl, &token, true).await;
            find_file_meta(&token, quota_project.as_deref())
                .await
                .map_err(|(_, m)| m)?
                .map(|(i, _)| i)
        }
        Err((_, msg)) => return Err(msg),
    };
    // the first file of all is made inside; the ones that are already there can wait
    if id.is_none() { home::ready(&token, quota_project.as_deref(), &ctrl.data_dir).await; } else { home::soon(&token, quota_project.as_deref(), &ctrl.data_dir); }
    let mut tomb_remote: HashMap<String, i64> = HashMap::new();
    let mut remote: Vec<Value> = vec![];
    let mut remote_loras: Vec<Value> = vec![];
    let mut remote_settings: Vec<Value> = vec![];
    let mut remote_custom: Vec<Value> = vec![];
    let mut remote_prefs: Vec<Value> = vec![];
    let mut remote_memories: Vec<Value> = vec![];
    let mut remote_hints = json!({});
    let mut remote_gallery: Vec<Value> = vec![];
    if let Some(fid) = &id {
        let v = download(&token, quota_project.as_deref(), fid).await?;
        remote = v.get("chats").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_loras = v.get("loras").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_settings = v.get("modelSettings").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_custom = v.get("customModels").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_prefs = v.get("prefs").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_memories = v.get("memories").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        remote_hints = v.get("launchHints").cloned().unwrap_or(json!({}));
        remote_gallery = v.get("gallery").and_then(|c| c.as_array()).cloned().unwrap_or_default();
        if let Some(rt) = v.get("deleted").and_then(|d| d.as_object()) {
            tomb_remote = rt.iter().map(|(k, t)| (k.clone(), t.as_i64().unwrap_or(0))).collect();
        }
    }
    // the bots of before had a chat each, among the others: they are one now, with a file of its own (bot/talk.rs)
    let had = remote.len();
    let bots: Vec<Value> = remote.iter().filter(|c| crate::bot::talk::of_before(c)).cloned().collect();
    if !bots.is_empty() {
        remote.retain(|c| !crate::bot::talk::of_before(c));
        crate::bot::talk::take_in(&ctrl.data_dir, &bots);
    }
    let mut tomb = read_tombstones(ctrl);
    for (k, t) in tomb_remote {
        let e = tomb.entry(k).or_insert(t);
        *e = (*e).max(t);
    }
    let loras = merge_into(&lora_path(ctrl), &remote_loras)?;
    let msettings = merge_into(&settings_path(ctrl), &remote_settings)?;
    let custom = merge_by_id(&crate::hub::sync_values(), &remote_custom, &tomb);
    crate::hub::sync_apply(&custom);
    let prefs = merge_into(&prefs_path(ctrl), &remote_prefs)?;
    // the saved chats are read here, once the network is over: what was written in the meantime counts too
    let (here, merged) = crate::storage::update_list(&path, |saved| {
        let r = merge_around(saved, &remote, &tomb, &kept_chats(&prefs), &ctrl.runs.chats());
        saved.clone_from(&r.0);
        Ok(r)
    })?;
    let memories = merge_into(&memory_path_for(&ctrl.data_dir), &remote_memories)?;
    // gallery index (files travel apart, see gallery_drive_sync); newest entry wins, deletions stick
    let gallery = merge_by_id(&crate::media::index_for_sync(ctrl), &remote_gallery, &tomb);
    crate::media::apply_synced_index(ctrl, &gallery);
    let hints_path = ctrl.data_dir.join("launch_hints.json");
    let local_hints: Value = crate::storage::read_json_with_backup(&hints_path).unwrap_or(json!({}));
    let hints = merge_hints(&local_hints, &remote_hints);
    let _ = crate::storage::atomic_write_str(&hints_path, &hints.to_string(), false);
    // tombstones older than 60 days are forgotten
    let cutoff = chrono::Utc::now().timestamp_millis() - 60 * 24 * 3600 * 1000;
    tomb.retain(|_, t| *t > cutoff);
    write_tombstones(ctrl, &tomb);
    let merged_json = serde_json::to_string(&merged).unwrap_or_else(|_| "[]".into());
    let changed_remote = serde_json::to_string(&remote).unwrap_or_default() != merged_json
        || serde_json::to_string(&remote_loras).unwrap_or_default() != serde_json::to_string(&loras).unwrap_or_default()
        || serde_json::to_string(&remote_settings).unwrap_or_default() != serde_json::to_string(&msettings).unwrap_or_default()
        || serde_json::to_string(&remote_custom).unwrap_or_default() != serde_json::to_string(&custom).unwrap_or_default()
        || serde_json::to_string(&remote_prefs).unwrap_or_default() != serde_json::to_string(&prefs).unwrap_or_default()
        || serde_json::to_string(&remote_memories).unwrap_or_default() != serde_json::to_string(&memories).unwrap_or_default()
        || remote_hints != hints
        || serde_json::to_string(&remote_gallery).unwrap_or_default() != serde_json::to_string(&gallery).unwrap_or_default();
    if id.is_none() || changed_remote || remote.len() != had {
        upload(&token, quota_project.as_deref(), id.as_deref(), FILE_NAME, &json!({ "version": 1, "chats": merged, "deleted": tomb, "loras": loras, "modelSettings": msettings, "customModels": custom, "prefs": prefs, "memories": memories, "launchHints": hints, "gallery": gallery })).await?;
    }
    serde_json::to_string(&here).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_list(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("colab_ai_{name}_{}.json", uuid::Uuid::new_v4().simple()))
    }

    #[test]
    fn a_chat_being_answered_is_left_alone_and_the_others_travel() {
        let c = |id: &str, at: i64, text: &str| json!({ "id": id, "updatedAt": at, "messages": text });
        let ids = |l: &[Value]| l.iter().map(|c| format!("{}={}", c["id"].as_str().unwrap(), c["messages"].as_str().unwrap())).collect::<Vec<_>>();
        let local = [c("lavora", 50, "a meta"), c("nuova", 60, "a meta"), c("finita", 40, "tutta")];
        let remote = [c("lavora", 10, "prima"), c("telefono", 30, "dal telefono")];
        let at_work = HashSet::from(["lavora".to_string(), "nuova".to_string()]);
        let (here, shared) = merge_around(&local, &remote, &HashMap::new(), &HashSet::new(), &at_work);
        assert_eq!(ids(&here), ["nuova=a meta", "lavora=a meta", "finita=tutta", "telefono=dal telefono"]);
        assert_eq!(ids(&shared), ["finita=tutta", "telefono=dal telefono", "lavora=prima"]);
        // the answers are over: everything goes
        let (here, shared) = merge_around(&local, &shared, &HashMap::new(), &HashSet::new(), &HashSet::new());
        assert_eq!(here, shared);
        assert_eq!(ids(&here), ["nuova=a meta", "lavora=a meta", "finita=tutta", "telefono=dal telefono"]);
    }

    #[test]
    fn no_key_ever_reaches_the_page() {
        let prefs = vec![
            json!({"id": "apiProviders", "providers": [{"id": "p", "key": "SEGRETO-provider"}]}),
            json!({"id": "server_key", "key": "SEGRETO-server"}),
            json!({"id": "plugin:x", "secret": "SEGRETO-plugin"}),
            json!({"id": "tailscale", "enabled": true, "key": "SEGRETO-tailscale-wxyz"}),
            json!({"id": "un-domani", "token": "SEGRETO-t", "secret": "SEGRETO-s", "password": "SEGRETO-p", "x": 1}),
            json!({"id": "lang", "lang": "it"}),
        ];
        let seen = for_page(prefs);
        assert!(!serde_json::to_string(&seen).unwrap().contains("SEGRETO"), "{seen:?}");
        assert_eq!(seen, vec![
            json!({"id": "tailscale", "enabled": true, "hasKey": true, "keyEnd": "wxyz"}),
            json!({"id": "un-domani", "x": 1}),
            json!({"id": "lang", "lang": "it"}),
        ]);
    }

    #[test]
    fn the_page_changes_a_preference_without_losing_its_key() {
        let p = temp_list("chiave");
        let key = || crate::storage::read_list(&p).iter().find(|e| e["id"] == "tailscale").and_then(|e| e["key"].as_str().map(String::from));
        put_from_page(&p, json!({"id": "tailscale", "enabled": true, "key": "tskey-1"})).unwrap();
        put_from_page(&p, json!({"id": "tailscale", "enabled": false, "hasKey": true, "keyEnd": "ey-1"})).unwrap();
        let now = crate::storage::read_list(&p);
        assert_eq!((key().as_deref(), &now[0]["enabled"], now[0].get("hasKey")), (Some("tskey-1"), &json!(false), None));
        put_from_page(&p, json!({"id": "tailscale", "enabled": false, "key": ""})).unwrap();
        assert_eq!(key().as_deref(), Some(""));
        assert!(put_from_page(&p, json!({"id": "server_key", "key": "x"})).is_err());
        assert!(put_from_page(&p, json!({"id": "apiProviders"})).is_err());
        assert!(put_from_page(&p, json!({"x": 1})).is_err());
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("json.bak"));
    }

    #[test]
    fn writers_at_the_same_time_lose_nothing() {
        let p = temp_list("insieme");
        std::thread::scope(|s| {
            for t in 0..8 {
                let p = &p;
                s.spawn(move || {
                    for n in 0..10 {
                        if t % 2 == 0 {
                            put_from_page(p, json!({"id": format!("a{t}-{n}")})).unwrap();
                        } else {
                            merge_into(p, &[json!({"id": format!("a{t}-{n}"), "updatedAt": 5})]).unwrap();
                        }
                    }
                });
            }
        });
        assert_eq!(crate::storage::read_list(&p).len(), 80);
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(p.with_extension("json.bak"));
    }

    #[test]
    fn hints_newest_wins_per_gpu_model() {
        let l = json!({"L4|qwen4": {"ctx": 1, "updatedAt": 5}, "T4|qwen4": {"ctx": 2, "updatedAt": 9}});
        let r = json!({"L4|qwen4": {"ctx": 3, "updatedAt": 7}, "A100|x": {"ctx": 4, "updatedAt": 1}});
        let m = merge_hints(&l, &r);
        assert_eq!(m["L4|qwen4"]["ctx"], 3);
        assert_eq!(m["T4|qwen4"]["ctx"], 2);
        assert_eq!(m["A100|x"]["ctx"], 4);
    }

    #[test]
    fn removed_custom_model_stays_removed() {
        let local = vec![json!({"id": "custom_a", "updatedAt": 100})];
        let remote = vec![json!({"id": "custom_a", "updatedAt": 100}), json!({"id": "custom_b", "updatedAt": 50})];
        let mut tomb = HashMap::new();
        tomb.insert("custom_a".to_string(), 200);
        let m = merge_by_id(&local, &remote, &tomb);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0]["id"], "custom_b");
    }
    #[test]
    fn old_chats_stay_when_pinned_or_in_a_folder() {
        let chats: Vec<Value> = (0..130).map(|i| json!({"id": format!("c{i}"), "updatedAt": 1000 - i})).collect();
        let prefs = [
            json!({"id": "chatFolder:f1", "name": "Lavoro"}),
            json!({"id": "chatFolder:f2", "name": "Via", "deleted": true}),
            json!({"id": "chatPlace:c120", "folder": "f1"}),
            json!({"id": "chatPlace:c121", "folder": "f2"}),
            json!({"id": "chatPlace:c129", "folder": "", "pinned": true}),
        ];
        let m = merge(&chats, &[], &HashMap::new(), &kept_chats(&prefs));
        let has = |id: &str| m.iter().any(|c| c["id"] == id);
        assert_eq!(m.len(), KEEP_CHATS + 2);
        assert!(has("c99") && has("c120") && has("c129") && !has("c121") && !has("c100"));
    }

    #[test]
    fn newest_copy_wins_and_deletions_stick() {
        let a = json!({"id": "a", "updatedAt": 10, "title": "old"});
        let a2 = json!({"id": "a", "updatedAt": 20, "title": "new"});
        let b = json!({"id": "b", "updatedAt": 5});
        let c = json!({"id": "c", "updatedAt": 50});
        let mut tomb = HashMap::new();
        tomb.insert("b".to_string(), 7);
        tomb.insert("c".to_string(), 40); // edited again after deletion on another device: kept
        let m = merge(&[a, b], &[a2, c], &tomb, &HashSet::new());
        let ids: Vec<&str> = m.iter().map(|c| c["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["c", "a"]);
        assert_eq!(m[1]["title"], "new");
    }

    #[test]
    fn lora_removal_wins_when_newer() {
        let here = json!({"id": "ltx2|https://x/1", "file": "a.safetensors", "updatedAt": 10});
        let there = json!({"id": "ltx2|https://x/1", "deleted": true, "updatedAt": 20});
        let other = json!({"id": "wan14|https://x/2", "updatedAt": 5});
        let m = merge_by_id(&[here, other], &[there], &HashMap::new());
        assert_eq!(m.len(), 2);
        assert_eq!(m[0]["deleted"], true);
    }

    #[test]
    fn persistent_memory_save_prompt_and_delete() {
        let dir = std::env::temp_dir().join(format!("colab_ai_mem_test_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        memory_save_dir(&dir, "Preferisco risposte concise in italiano", "stile").unwrap();
        memory_save_dir(&dir, "Preferisco risposte concise in italiano", "stile").unwrap(); // dedup
        assert_eq!(active_memories_dir(&dir).len(), 1);
        let blk = memory_prompt_block_dir(&dir);
        assert!(blk.contains("[stile]") && blk.contains("concise"), "{blk}");
        let n = memory_delete_dir(&dir, "concise").unwrap();
        assert_eq!(n, 1);
        assert!(active_memories_dir(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
