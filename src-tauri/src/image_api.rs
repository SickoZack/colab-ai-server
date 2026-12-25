//! Pictures made by an API provider instead of a Colab GPU: the model chosen in Settings (or the chat model,
//! when it is a picture model). Two ways providers offer it, tried in the right order for each one:
//! - OpenAI-style `images/generations` (OpenAI gpt-image / dall-e, Google AI Studio imagen, Together, …):
//!   answers with `data[].b64_json` or `data[].url`;
//! - chat with `modalities: ["image","text"]` (OpenRouter, Gemini image models): the answer message carries
//!   `images[].image_url.url`, a data URL.
//!
//! The pictures go to the same gallery as the GPU ones (so they are synced too) and, for the agent, to
//! generati/ in the working folder.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::time::Duration;

use crate::AppController;

fn http() -> reqwest::Client {
    crate::http_client_builder().timeout(Duration::from_secs(240)).build().unwrap_or_default()
}

/// "data:image/png;base64,AAA…" → (bytes, "png")
fn from_data_url(u: &str) -> Option<(Vec<u8>, String)> {
    let rest = u.strip_prefix("data:")?;
    let (head, data) = rest.split_once(',')?;
    let ext = head.split(';').next().unwrap_or("image/png").rsplit('/').next().unwrap_or("png").replace("jpeg", "jpg");
    STANDARD.decode(data.trim()).ok().map(|b| (b, ext))
}

async fn fetch_url(u: &str) -> Option<(Vec<u8>, String)> {
    let r = http().get(u).send().await.ok()?;
    let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("image/png").to_string();
    let ext = ct.rsplit('/').next().unwrap_or("png").split(';').next().unwrap_or("png").replace("jpeg", "jpg");
    let b = r.bytes().await.ok()?.to_vec();
    (!b.is_empty()).then_some((b, ext))
}

/// The pictures in an answer of either kind.
pub async fn pictures_in(v: &Value) -> Vec<(Vec<u8>, String)> {
    let mut out = Vec::new();
    for d in v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
        if let Some(b) = d.get("b64_json").and_then(|x| x.as_str()).and_then(|s| STANDARD.decode(s).ok()) {
            out.push((b, "png".to_string()));
        } else if let Some(u) = d.get("url").and_then(|x| x.as_str()) {
            if let Some(p) = if u.starts_with("data:") { from_data_url(u) } else { fetch_url(u).await } {
                out.push(p);
            }
        }
    }
    let msg = v.pointer("/choices/0/message").cloned().unwrap_or(Value::Null);
    for im in msg.get("images").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
        let u = im.pointer("/image_url/url").or_else(|| im.get("url")).and_then(|x| x.as_str()).unwrap_or("");
        if let Some(p) = if u.starts_with("data:") { from_data_url(u) } else if !u.is_empty() { fetch_url(u).await } else { None } {
            out.push(p);
        }
    }
    // some servers put the picture in the content parts
    if let Some(parts) = msg.get("content").and_then(|c| c.as_array()) {
        for p in parts {
            let u = p.pointer("/image_url/url").and_then(|x| x.as_str()).unwrap_or("");
            if let Some(x) = if u.starts_with("data:") { from_data_url(u) } else { None } {
                out.push(x);
            }
        }
    }
    out
}

/// Size string for the images endpoint ("1024x1024"), rounded to what most models accept.
pub fn size_for(w: u64, h: u64) -> String {
    let (w, h) = (w.clamp(256, 2048), h.clamp(256, 2048));
    if w == h {
        "1024x1024".into()
    } else if w > h {
        "1536x1024".into()
    } else {
        "1024x1536".into()
    }
}

fn content(prompt: &str, photos: &[String]) -> Value {
    if photos.is_empty() { return json!(prompt); }
    let mut parts = vec![json!({ "type": "text", "text": prompt })];
    parts.extend(photos.iter().map(|p| json!({ "type": "image_url", "image_url": { "url": p } })));
    json!(parts)
}

/// Makes the pictures with one provider/model. `chat_first`: try the chat way first (OpenRouter and
/// Gemini image models), else the images endpoint first; the other one is the fallback.
/// `photos` (data URLs): the pictures to change; only the providers that make pictures in a chat take them.
pub async fn generate(base: &str, key: &str, model: &str, prompt: &str, w: u64, h: u64, photos: &[String]) -> Result<Vec<(Vec<u8>, String)>, String> {
    let chat_first = !photos.is_empty() || base.contains("openrouter.ai") || model.to_lowercase().contains("gemini");
    let images_req = || {
        let url = crate::providers::api_url(base, "images/generations");
        let body = json!({ "model": model, "prompt": prompt, "n": 1, "size": size_for(w, h) });
        http().post(url).bearer_auth(key).json(&body)
    };
    let chat_req = || {
        let url = crate::providers::api_url(base, "chat/completions");
        let ratio = if w == h { "1:1" } else if w > h { "16:9" } else { "9:16" };
        let body = json!({ "model": model, "messages": [ { "role": "user", "content": content(prompt, photos) } ],
            "modalities": ["image", "text"], "image_config": { "aspect_ratio": ratio }, "stream": false });
        http().post(url).bearer_auth(key).json(&body)
    };
    let mut last_err = String::new();
    for round in 0..if photos.is_empty() { 2 } else { 1 } {
        let use_chat = (round == 0) == chat_first;
        let resp = if use_chat { chat_req() } else { images_req() }.send().await;
        let r = match resp {
            Ok(r) => r,
            Err(e) => { last_err = format!("Provider non raggiungibile: {e}"); continue; }
        };
        let code = r.status().as_u16();
        let text = r.text().await.unwrap_or_default();
        if code == 401 || code == 403 {
            return Err("Chiave API non valida o senza permesso per le immagini.".into());
        }
        if !(200..300).contains(&code) {
            let detail = serde_json::from_str::<Value>(&text).ok()
                .and_then(|v| v.pointer("/error/message").or_else(|| v.get("error")).or_else(|| v.get("message")).and_then(|m| m.as_str()).map(String::from))
                .unwrap_or_else(|| text.chars().take(160).collect());
            last_err = format!("Il provider ha risposto HTTP {code}: {detail}");
            continue;
        }
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let pics = pictures_in(&v).await;
        if !pics.is_empty() {
            return Ok(pics);
        }
        last_err = "Il modello non ha restituito immagini (forse è solo testo).".into();
    }
    Err(last_err)
}

/// Makes pictures and saves them in the gallery; returns their gallery names.
#[allow(clippy::too_many_arguments)]
pub async fn generate_to_gallery(ctrl: &AppController, base: &str, key: &str, model: &str, provider: &str, prompt: &str, w: u64, h: u64, photos: &[String]) -> Result<Vec<String>, String> {
    let pics = generate(base, key, model, prompt, w, h, photos).await?;
    let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let mut names = Vec::new();
    for (k, (bytes, ext)) in pics.into_iter().enumerate() {
        let ext = if ["png", "jpg", "webp", "gif"].contains(&ext.as_str()) { ext } else { "png".to_string() };
        let name = format!("api_{stamp}_{k}.{ext}");
        crate::media::store_local(ctrl, &name, &bytes)?;
        let meta = json!({ "prompt": prompt, "width": w, "height": h, "model": format!("{model} · {provider}"), "family": "api", "seed": "—" });
        crate::media::save_result(ctrl, name.clone(), meta).await?;
        names.push(name);
    }
    Ok(names)
}

/// For the chat when an API picture model is chosen: the message becomes the prompt. Uses the chat model
/// when it makes pictures, else the model chosen in Settings → Immagini via API.
#[tauri::command]
pub async fn api_image_generate(prompt: String, width: Option<u64>, height: Option<u64>, ctrl: tauri::State<'_, std::sync::Arc<AppController>>) -> Result<Value, String> {
    let (base, key, model, provider) = crate::providers::chat_image_target()
        .or_else(crate::providers::image_target)
        .ok_or("Nessun modello immagini API scelto: impostalo in Impostazioni → Immagini via API.")?;
    let names = generate_to_gallery(&ctrl, &base, &key, &model, &provider, prompt.trim(), width.unwrap_or(1024), height.unwrap_or(1024), &[]).await?;
    Ok(json!({ "names": names, "model": model, "provider": provider }))
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("image_api::data_url", |s| { from_data_url(s); from_data_url(&format!("data:image/png;base64,{s}")); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pictures_are_found_in_both_answer_kinds() {
        let png = STANDARD.encode([137u8, 80, 78, 71]);
        let a = json!({ "data": [ { "b64_json": png } ] });
        assert_eq!(pictures_in(&a).await.len(), 1);
        let b = json!({ "choices": [ { "message": { "content": "ecco", "images": [ { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{png}") } } ] } } ] });
        let p = pictures_in(&b).await;
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].1, "jpg");
        assert!(pictures_in(&json!({ "choices": [ { "message": { "content": "solo testo" } } ] })).await.is_empty());
    }

    #[test]
    fn sizes_follow_the_shape() {
        assert_eq!(size_for(1024, 1024), "1024x1024");
        assert_eq!(size_for(1920, 1080), "1536x1024");
        assert_eq!(size_for(720, 1280), "1024x1536");
    }
}
