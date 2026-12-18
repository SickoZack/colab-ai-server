//! Native image screen: talks to the JSON API of the image server on the Colab VM
//! (`/api/v1/*` in gradio_ui.py) and keeps a local gallery that survives the VM.

use crate::catalog::{model_by_id, api_key};
use crate::AppController;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::State;

const API_PATHS: &[&str] = &["info", "generate", "progress", "jobs", "cancel", "history", "library", "upload", "lora"];

fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        crate::http_client_builder()
            .user_agent("Mozilla/5.0")
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default()
    })
}

/// URL of the image/video server: the second session when it runs one, else the main session.
pub async fn media_base_url(ctrl: &AppController) -> Result<String, String> {
    if let Some(m) = ctrl.media_slot() {
        let st = m.inner.lock().await;
        if st.snapshot.is_running && !st.snapshot.active_url.is_empty() && !model_by_id(&st.snapshot.active_model_id).is_llm() {
            return Ok(st.snapshot.active_url.trim_end_matches('/').to_string());
        }
    }
    let st = ctrl.inner.lock().await;
    let model = model_by_id(&st.snapshot.active_model_id);
    if !st.snapshot.is_running || st.snapshot.active_url.is_empty() || model.is_llm() {
        return Err("Avvia prima un modello immagini nella tab Server GPU.".into());
    }
    Ok(st.snapshot.active_url.trim_end_matches('/').to_string())
}

fn safe_name(name: &str) -> Result<String, String> {
    let n = std::path::Path::new(name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if n.is_empty() || n.starts_with('.') {
        return Err("Nome file non valido".into());
    }
    Ok(n)
}

fn gallery_dir(ctrl: &AppController) -> PathBuf {
    let d = ctrl.data_dir.join("gallery");
    let _ = std::fs::create_dir_all(d.join("thumbs"));
    d
}

fn index_path(ctrl: &AppController) -> PathBuf {
    gallery_dir(ctrl).join("index.json")
}

fn read_index(ctrl: &AppController) -> Vec<Value> {
    crate::storage::read_json_with_backup::<Vec<Value>>(&index_path(ctrl)).unwrap_or_default()
}

fn write_index(ctrl: &AppController, items: &[Value]) -> Result<(), String> {
    let bytes = serde_json::to_vec(items).unwrap_or_default();
    crate::storage::atomic_write(&index_path(ctrl), &bytes, true)
        .map_err(|e| format!("Galleria non salvata: {e}"))
}

fn server_error(status: reqwest::StatusCode, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("detail").and_then(|d| d.as_str().map(|s| s.to_string())));
    match (status.as_u16(), detail) {
        (_, Some(d)) => d,
        (401, None) => "Il server immagini ha rifiutato la chiave dell'app.".into(),
        (404, None) => "Il server immagini è di una versione vecchia: riavvia il modello dalla tab Server GPU.".into(),
        (502..=504, None) | (530, None) => "Il tunnel verso Colab non risponde (riprovo da solo).".into(),
        (c, None) => format!("Errore del server immagini (HTTP {c})."),
    }
}

/// Generic call to /api/v1/<path>. GET when body is None, POST otherwise.
#[tauri::command]
pub async fn media_api(
    path: String,
    body: Option<Value>,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    if !API_PATHS.contains(&path.as_str()) {
        return Err("Richiesta non consentita".into());
    }
    let base = media_base_url(&ctrl).await?;
    let url = format!("{base}/api/v1/{path}");
    let timeout = if path == "upload" || path == "lora" { 600 } else { 30 };
    let mut body = body;
    if path == "lora" {
        if let Some(obj) = body.as_mut().and_then(|v| v.as_object_mut()) {
            let empty_tok = obj.get("token").and_then(|v| v.as_str()).map(|s| s.trim().is_empty()).unwrap_or(true);
            if empty_tok {
                let tok = ctrl.auth.get_civitai_token().await;
                if !tok.is_empty() {
                    obj.insert("token".into(), json!(tok));
                }
            }
        }
    }
    let req = match &body {
        Some(b) => http().post(&url).json(b),
        None => http().get(&url),
    };
    let resp = req
        .header("X-Api-Key", api_key())
        .timeout(std::time::Duration::from_secs(timeout))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                "Il server immagini non risponde (timeout).".to_string()
            } else {
                "Connessione al server immagini persa (riprovo da solo).".to_string()
            }
        })?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(server_error(status, &text));
    }
    serde_json::from_str(&text).map_err(|_| "Risposta del server immagini non leggibile.".into())
}

async fn fetch_file(base: &str, name: &str, thumb: bool) -> Result<Vec<u8>, String> {
    let resp = http()
        .get(format!("{base}/api/v1/file"))
        .query(&[("name", name), ("thumb", if thumb { "1" } else { "0" })])
        .header("X-Api-Key", api_key())
        .timeout(std::time::Duration::from_secs(180))
        .send()
        .await
        .map_err(|_| "Download dell'immagine dal server non riuscito.".to_string())?;
    let status = resp.status();
    if !status.is_success() {
        let t = resp.text().await.unwrap_or_default();
        return Err(server_error(status, &t));
    }
    resp.bytes()
        .await
        .map(|b| b.to_vec())
        .map_err(|_| "Download dell'immagine interrotto.".into())
}

/// Thumbnail (or full file) from the VM as base64, for images not yet in the local gallery.
#[tauri::command]
pub async fn media_remote_file(
    name: String,
    thumb: bool,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<String, String> {
    let name = safe_name(&name)?;
    let base = media_base_url(&ctrl).await?;
    Ok(STANDARD.encode(fetch_file(&base, &name, thumb).await?))
}

/// Downloads a finished result (full + thumbnail) into the local gallery with its settings.
#[tauri::command]
pub async fn media_save_result(
    name: String,
    meta: Value,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    save_result(&ctrl, name, meta).await
}

/// Copies a finished result from the GPU into the local gallery (also used by the chat agent)
pub async fn save_result(ctrl: &AppController, name: String, meta: Value) -> Result<Value, String> {
    let name = safe_name(&name)?;
    let dir = gallery_dir(ctrl);
    let full = dir.join(&name);
    let thumb_path = dir.join("thumbs").join(format!("{name}.jpg"));
    if !full.is_file() {
        let base = media_base_url(ctrl).await?;
        let bytes = fetch_file(&base, &name, false).await?;
        tokio::fs::write(&full, &bytes)
            .await
            .map_err(|e| format!("Immagine non salvata sul dispositivo: {e}"))?;
        if let Ok(t) = fetch_file(&base, &name, true).await {
            let _ = tokio::fs::write(&thumb_path, &t).await;
        }
    }
    let mut item = if meta.is_object() { meta } else { json!({}) };
    item["name"] = json!(name);
    item["saved_ts"] = json!(chrono::Utc::now().timestamp());
    let mut idx = read_index(ctrl);
    idx.retain(|v| v.get("name").and_then(|n| n.as_str()) != Some(name.as_str()));
    idx.insert(0, item.clone());
    write_index(ctrl, &idx)?;
    Ok(item)
}

#[tauri::command]
pub async fn media_local_list(ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Value>, String> {
    let dir = gallery_dir(&ctrl);
    Ok(read_index(&ctrl)
        .into_iter()
        .filter(|v| {
            v.get("name")
                .and_then(|n| n.as_str())
                .map(|n| dir.join(n).is_file())
                .unwrap_or(false)
        })
        .collect())
}

/// Local gallery image as base64 (thumbnail when available and asked for).
#[tauri::command]
pub async fn media_local_read(
    name: String,
    thumb: bool,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<String, String> {
    let name = safe_name(&name)?;
    let dir = gallery_dir(&ctrl);
    let t = dir.join("thumbs").join(format!("{name}.jpg"));
    let p = if thumb && t.is_file() { t } else { dir.join(&name) };
    let bytes = tokio::fs::read(&p)
        .await
        .map_err(|_| "Immagine non trovata sul dispositivo.".to_string())?;
    Ok(STANDARD.encode(bytes))
}

#[tauri::command]
pub async fn media_local_delete(name: String, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let name = safe_name(&name)?;
    let dir = gallery_dir(&ctrl);
    let _ = std::fs::remove_file(dir.join(&name));
    let _ = std::fs::remove_file(dir.join("thumbs").join(format!("{name}.jpg")));
    let mut idx = read_index(&ctrl);
    idx.retain(|v| v.get("name").and_then(|n| n.as_str()) != Some(name.as_str()));
    write_index(&ctrl, &idx)
}

fn is_video_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".mp4") || n.ends_with(".webm") || n.ends_with(".mov")
}

/// Pictures folder for images, Videos/Movies folder for videos, each with a "Colab AI" subfolder.
fn export_dir(video: bool) -> PathBuf {
    #[cfg(target_os = "android")]
    {
        PathBuf::from(if video { "/storage/emulated/0/Movies/Colab AI" } else { "/storage/emulated/0/Pictures/Colab AI" })
    }
    #[cfg(not(target_os = "android"))]
    {
        let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()));
        // XDG folders (e.g. ~/Immagini and ~/Video on an Italian desktop)
        let key = if video { "XDG_VIDEOS_DIR=" } else { "XDG_PICTURES_DIR=" };
        let from_xdg = std::fs::read_to_string(home.join(".config/user-dirs.dirs"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with(key))
                    .map(|l| l.trim_start_matches(key).trim_matches('"').replace("$HOME", &home.to_string_lossy()))
            })
            .map(PathBuf::from)
            .filter(|p| p.is_dir());
        from_xdg
            .unwrap_or_else(|| home.join(if video { "Videos" } else { "Pictures" }))
            .join("Colab AI")
    }
}

/// Local gallery file path on this device (used on Android for FileBridge MediaStore export).
#[tauri::command]
pub async fn media_gallery_path(name: String, ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let name = safe_name(&name)?;
    let src = gallery_dir(&ctrl).join(&name);
    if !src.is_file() {
        return Err("File non trovato sul dispositivo.".into());
    }
    Ok(src.to_string_lossy().to_string())
}

/// Copies a gallery image (or video) to the user's pictures (or videos) folder and returns the path.
#[tauri::command]
pub async fn media_export(name: String, ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let name = safe_name(&name)?;
    let src = gallery_dir(&ctrl).join(&name);
    if !src.is_file() {
        return Err("File non trovato sul dispositivo.".into());
    }
    let dir = export_dir(is_video_name(&name));
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cartella {} non creabile: {e}", dir.display()))?;
    let dst = dir.join(&name);
    std::fs::copy(&src, &dst).map_err(|e| format!("Copia non riuscita in {}: {e}", dir.display()))?;
    Ok(dst.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_name_rejects_paths() {
        assert_eq!(safe_name("../../etc/passwd").unwrap(), "passwd");
        assert!(safe_name("..").is_err());
        assert!(safe_name(".hidden").is_err());
        assert_eq!(safe_name("a_1.png").unwrap(), "a_1.png");
        assert!(is_video_name("x_video_colab_00001_.MP4"));
        assert!(!is_video_name("x.png"));
    }

    #[test]
    fn server_error_prefers_detail() {
        let s = reqwest::StatusCode::from_u16(409).unwrap();
        assert_eq!(server_error(s, r#"{"detail":"occupato"}"#), "occupato");
        let s = reqwest::StatusCode::from_u16(404).unwrap();
        assert!(server_error(s, "x").contains("versione vecchia"));
    }
}

/// Path of a gallery file on this device
pub fn gallery_file(ctrl: &AppController, name: &str) -> PathBuf {
    gallery_dir(ctrl).join(name)
}

/// POST/GET to the media server API without the Tauri State wrapper (chat agent)
pub async fn api_call(ctrl: &AppController, path: &str, body: Option<Value>) -> Result<Value, String> {
    let base = media_base_url(ctrl).await?;
    let url = format!("{base}/api/v1/{path}");
    let mut body = body;
    if path == "lora" {
        if let Some(obj) = body.as_mut().and_then(|v| v.as_object_mut()) {
            let empty_tok = obj.get("token").and_then(|v| v.as_str()).map(|s| s.trim().is_empty()).unwrap_or(true);
            if empty_tok {
                let tok = ctrl.auth.get_civitai_token().await;
                if !tok.is_empty() {
                    obj.insert("token".into(), json!(tok));
                }
            }
        }
    }
    let req = match &body {
        Some(b) => http().post(&url).json(b),
        None => http().get(&url),
    };
    let resp = req
        .header("X-Api-Key", api_key())
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| "Connessione al server immagini persa.".to_string())?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(server_error(status, &text));
    }
    serde_json::from_str(&text).map_err(|_| "Risposta del server immagini non leggibile.".into())
}
