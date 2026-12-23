//! Chat models from API providers (OpenRouter, DeepSeek, Groq, Mistral, OpenAI or any OpenAI-compatible
//! server): the chat works without a Colab GPU. Stored in prefs.json (entry "apiProviders"), so it is synced to
//! the user's other devices through their own Google Drive like the other preferences; keys never reach the UI.

use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

static DATA_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
const PREF_ID: &str = "apiProviders";

pub fn init(data_dir: &std::path::Path) {
    let _ = DATA_DIR.set(data_dir.to_path_buf());
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    DATA_DIR.get().cloned()
}

fn prefs_path() -> Option<std::path::PathBuf> {
    DATA_DIR.get().map(|d| d.join("prefs.json"))
}

pub fn read_prefs() -> Vec<Value> {
    prefs_path().map(|p| crate::storage::read_list(&p)).unwrap_or_default()
}

fn entry_in(prefs: &[Value]) -> Value {
    prefs.iter().find(|e| e["id"] == PREF_ID).cloned().unwrap_or_else(|| json!({ "id": PREF_ID, "providers": [], "target": "" }))
}

fn entry() -> Value {
    entry_in(&read_prefs())
}

fn put_in(prefs: &mut Vec<Value>, e: Value) {
    prefs.retain(|x| x["id"] != e["id"]);
    prefs.push(e);
}

/// Changes the saved providers in one step; what the page may see of them comes back.
/// `touch` = the user changed them. Without it they don't get "newer": what the user changed on another device
/// still wins at the next sync.
fn update_entry(touch: bool, change: impl FnOnce(&mut Value)) -> Result<Value, String> {
    let path = prefs_path().ok_or("Dati dell'app non pronti")?;
    crate::storage::update_list(&path, |prefs| {
        let mut e = entry_in(prefs);
        let before = e.clone();
        change(&mut e);
        if e != before {
            if touch {
                e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
            }
            put_in(prefs, e.clone());
        }
        Ok(public_view(&e))
    })
}

/// Stores one synced preference (it needs its `id`), in place of the previous one.
pub fn put_pref(mut e: Value) -> Result<(), String> {
    e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
    let path = prefs_path().ok_or("Dati dell'app non pronti")?;
    crate::storage::update_list(&path, |prefs| {
        put_in(prefs, e);
        Ok(())
    })
}

/// "…abcd": enough to recognise a key without showing it.
pub fn key_end(key: &str) -> String {
    let n = key.chars().count();
    if n < 12 { String::new() } else { key.chars().skip(n - 4).collect() }
}

/// "https://openrouter.ai/api/v1/" → "https://openrouter.ai/api": the chat adds "/v1/chat/completions" itself.
pub fn normalize_base(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    let b = b.strip_suffix("/chat/completions").unwrap_or(b);
    b.strip_suffix("/v1").unwrap_or(b).trim_end_matches('/').to_string()
}

/// Full URL of an API path ("chat/completions", "models"). Most servers live under "/v1"; Google AI Studio's
/// OpenAI-compatible API already carries its version in the base ("…/v1beta/openai").
pub fn api_url(base: &str, path: &str) -> String {
    let b = base.trim_end_matches('/');
    if b.contains("/v1beta") || b.ends_with("/openai") && b.contains("generativelanguage.googleapis.com") {
        format!("{b}/{path}")
    } else {
        format!("{b}/v1/{path}")
    }
}

fn providers() -> Vec<Value> {
    entry().get("providers").and_then(|v| v.as_array()).cloned().unwrap_or_default()
}

/// The provider an endpoint belongs to (None = the Colab server).
fn provider_for(url: &str) -> Option<Value> {
    providers().into_iter().find(|p| {
        let b = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
        !b.is_empty() && (url == b || url.starts_with(&format!("{b}/")))
    })
}

/// The API key of the provider an endpoint belongs to.
pub fn key_for(url: &str) -> Option<String> {
    provider_for(url).and_then(|p| p.get("key").and_then(|v| v.as_str()).map(String::from)).filter(|k| !k.is_empty())
}

/// true for an API provider: no llama.cpp extras (thinking budgets, /props) in the requests.
pub fn is_external(url: &str) -> bool {
    provider_for(url).is_some()
}

/// The chat target chosen in the app: Some((base url, model)) for an API model, None for the Colab GPU.
pub fn chat_target() -> Option<(String, String)> {
    let t = entry().get("target").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (pid, model) = t.split_once('|')?;
    let p = providers().into_iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pid))?;
    let base = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    (!base.is_empty() && !model.is_empty()).then(|| (base, model.to_string()))
}

/// The context window of an API model, in tokens: read from the provider's model list ("ctx", saved by
/// providers_models), else the size the user typed for that provider ("ctxManual"). None = unknown.
pub fn ctx_for(url: &str, model: &str) -> Option<u64> {
    let p = provider_for(url)?;
    p.pointer(&format!("/ctx/{}", model.replace('~', "~0").replace('/', "~1"))).and_then(|v| v.as_u64()).filter(|&n| n > 0)
        .or_else(|| p.get("ctxManual").and_then(|v| v.as_u64()).filter(|&n| n > 0))
}

/// The context window in one entry of a /models list. Every provider names it differently: OpenRouter and
/// Together "context_length", Groq "context_window", Mistral "max_context_length", vLLM "max_model_len",
/// Google's own list "inputTokenLimit".
fn ctx_of_model(m: &Value) -> Option<u64> {
    ["context_length", "context_window", "max_context_length", "max_model_len", "inputTokenLimit", "max_input_tokens"]
        .iter().find_map(|k| m.get(*k).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))))
        .or_else(|| m.pointer("/top_provider/context_length").and_then(|v| v.as_u64()))
        .filter(|&n| n >= 1024)
}

/// How a model thinks, as far as its provider says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Thinking {
    /// The model does not reason: nothing to choose.
    pub no: bool,
    /// Levels it accepts, weakest first. Empty = not declared.
    pub levels: Vec<String>,
    /// Reasoning can be switched off.
    pub off: bool,
}

const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The reasoning of one entry of a /models list, in the short form saved with the provider ("think"): "-" = none,
/// else the levels, with "none" when it can be switched off. OpenRouter declares it for every model
/// ("supported_parameters" and "reasoning"), Google's own list only says "thinking". None = not declared.
fn thinking_of_model(m: &Value, id: &str) -> Option<String> {
    let join = |l: Vec<&str>, off: bool| Some(l.into_iter().chain(off.then_some("none")).collect::<Vec<_>>().join(" "));
    if m["supportedGenerationMethods"].is_array() {
        return if m["thinking"] == true { join(vec!["low", "medium", "high"], true) } else { Some("-".into()) };
    }
    let params = m["supported_parameters"].as_array()?;
    // the routers ("openrouter/free") pick another model each time
    if !id.starts_with("openrouter/") && m["reasoning"].is_null() && !params.iter().any(|p| p == "reasoning") {
        return Some("-".into());
    }
    let said = m["reasoning"]["supported_efforts"].as_array().cloned().unwrap_or_default();
    join(LEVELS.into_iter().filter(|l| said.iter().any(|s| s == l)).collect(), m["reasoning"]["mandatory"] != true)
}

fn thinking_from(saved: Option<&str>, openrouter: bool) -> Thinking {
    match saved {
        Some("-") => Thinking { no: true, off: true, levels: vec![] },
        Some(t) => Thinking { no: false, off: t.split(' ').any(|l| l == "none"), levels: t.split(' ').filter(|l| LEVELS.contains(l)).map(String::from).collect() },
        // OpenRouter turns any level into what the model understands; the others get only these (see body_for in chat.rs)
        None if openrouter => Thinking { no: false, off: true, levels: vec![] },
        None => Thinking { no: false, off: true, levels: vec!["low".into(), "medium".into(), "high".into()] },
    }
}

/// How the API model behind an endpoint reasons.
pub fn thinking_for(url: &str, model: &str) -> Thinking {
    let saved = provider_for(url).and_then(|p| p["think"][model].as_str().map(String::from));
    thinking_from(saved.as_deref(), url.contains("openrouter.ai"))
}

/// true when a model of the list makes pictures: OpenRouter says so ("output_modalities" with "image"),
/// for the others the usual names (gpt-image, dall-e, imagen, flux, "-image" models such as Gemini's).
fn makes_images(m: &Value, id: &str) -> bool {
    let listed = m.pointer("/architecture/output_modalities").and_then(|v| v.as_array())
        .map(|a| a.iter().any(|x| x.as_str() == Some("image")));
    if let Some(b) = listed {
        return b;
    }
    let l = id.to_lowercase();
    ["gpt-image", "dall-e", "imagen", "flux", "stable-diffusion", "sdxl", "seedream", "recraft", "ideogram", "-image"].iter().any(|k| l.contains(k))
}

/// The picture model chosen in Settings → Immagini via API: (base url, key, model, provider name).
pub fn image_target() -> Option<(String, String, String, String)> {
    let t = entry().get("imageTarget").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (pid, model) = t.split_once('|')?;
    let p = providers().into_iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pid))?;
    let base = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    (!base.is_empty() && !model.is_empty()).then(|| (base, key, model.to_string(), name))
}

/// Base url, key and provider name of the API chat model, when it is a picture model (the chat then
/// makes pictures from the message instead of answering with text).
pub fn chat_image_target() -> Option<(String, String, String, String)> {
    let t = entry().get("target").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (pid, model) = t.split_once('|')?;
    let p = providers().into_iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pid))?;
    let is_img = p.get("img").and_then(|v| v.as_array()).map(|a| a.iter().any(|x| x.as_str() == Some(model))).unwrap_or(false);
    if !is_img {
        return None;
    }
    let base = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
    Some((base, key, model.to_string(), name))
}

/// "" = no picture model; "<provider id>|<model>" = the model the agent (and the chat) use for pictures.
#[tauri::command]
pub async fn providers_set_image_target(target: String) -> Result<Value, String> {
    update_entry(true, |e| e["imageTarget"] = json!(target))
}

/// For the UI: everything but the keys (only whether one is set and its last 4 characters).
fn public_view(e: &Value) -> Value {
    let list: Vec<Value> = e.get("providers").and_then(|v| v.as_array()).cloned().unwrap_or_default().into_iter().map(|mut p| {
        let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if let Some(o) = p.as_object_mut() {
            o.remove("key");
            o.insert("hasKey".into(), json!(!key.is_empty()));
            o.insert("keyEnd".into(), json!(key_end(&key)));
        }
        p
    }).collect();
    json!({ "providers": list, "target": e.get("target").cloned().unwrap_or(json!("")), "imageTarget": e.get("imageTarget").cloned().unwrap_or(json!("")) })
}

#[tauri::command]
pub async fn providers_get() -> Result<Value, String> {
    Ok(public_view(&entry()))
}

/// Adds or updates a provider. An empty `key` keeps the saved one.
#[tauri::command]
pub async fn providers_put(provider: Value) -> Result<Value, String> {
    let name = provider.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let base = normalize_base(provider.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    if !(base.starts_with("https://") || base.starts_with("http://")) {
        return Err("Indirizzo non valido: deve iniziare con https://".into());
    }
    let id = provider.get("id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).map(String::from)
        .unwrap_or_else(|| format!("p{}", chrono::Utc::now().timestamp_millis()));
    let new_key = provider.get("key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let models: Vec<Value> = provider.get("models").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let ctx_manual = provider.get("ctxManual").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).unwrap_or(0);
    update_entry(true, |e| {
        let mut list = e["providers"].as_array().cloned().unwrap_or_default();
        // what was read from the provider's model list stays; the typed context comes from the form (0 = none)
        let old = list.iter().find(|p| p["id"] == id.as_str()).cloned().unwrap_or(json!({}));
        let kept = |k: &str, none: Value| old.get(k).cloned().unwrap_or(none);
        let key = if new_key.is_empty() { kept("key", json!("")) } else { json!(new_key) };
        list.retain(|p| p["id"] != id.as_str());
        list.push(json!({ "id": id, "name": if name.is_empty() { base.clone() } else { name }, "base": base, "key": key, "models": models,
            "ctx": kept("ctx", json!({})), "img": kept("img", json!([])), "think": kept("think", Value::Null), "ctxManual": ctx_manual }));
        e["providers"] = json!(list);
    })
}

#[tauri::command]
pub async fn providers_delete(id: String) -> Result<Value, String> {
    update_entry(true, |e| remove_provider(e, &id))
}

/// The provider goes, and so does every choice of one of its models (chat and pictures).
fn remove_provider(e: &mut Value, id: &str) {
    if let Some(l) = e["providers"].as_array_mut() {
        l.retain(|p| p["id"] != id);
    }
    for k in ["target", "imageTarget"] {
        if e[k].as_str().and_then(|t| t.split_once('|')).is_some_and(|(pid, _)| pid == id) {
            e[k] = json!("");
        }
    }
}

/// "" = the Colab GPU; "<provider id>|<model>" = that API model.
#[tauri::command]
pub async fn providers_set_target(target: String) -> Result<Value, String> {
    update_entry(true, |e| e["target"] = json!(target))
}

/// The models a provider offers (GET /v1/models), sorted by name; also saved with the provider.
/// `quiet` = read again by the app itself, not asked by the user.
#[tauri::command]
pub async fn providers_models(id: String, quiet: Option<bool>) -> Result<Vec<String>, String> {
    let p = providers().into_iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some(id.as_str())).ok_or("Provider non trovato")?;
    let base = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let http = crate::http_client_builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let mut req = http.get(api_url(&base, "models"));
    if !key.is_empty() {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let resp = req.send().await.map_err(|e| format!("Provider non raggiungibile: {e}"))?;
    let code = resp.status().as_u16();
    if code == 401 || code == 403 {
        return Err("Chiave API non valida o senza permessi.".into());
    }
    if !resp.status().is_success() {
        return Err(format!("Il provider ha risposto con errore HTTP {code}."));
    }
    let v: Value = resp.json().await.map_err(|e| format!("Risposta non valida: {e}"))?;
    let entries = v.get("data").or_else(|| v.get("models")).and_then(|d| d.as_array()).cloned().unwrap_or_default();
    let clean = |x: &str| x.strip_prefix("models/").unwrap_or(x).to_string(); // Google AI Studio lists "models/gemini-…"
    let mut ctx = serde_json::Map::new();
    let mut names: Vec<String> = Vec::new();
    let mut img: Vec<String> = Vec::new();
    let mut think = serde_json::Map::new();
    for m in &entries {
        let Some(id) = m.get("id").or_else(|| m.get("name")).and_then(|x| x.as_str()).map(clean) else { continue };
        if let Some(n) = ctx_of_model(m) {
            ctx.insert(id.clone(), json!(n));
        }
        if makes_images(m, &id) {
            img.push(id.clone());
        }
        if let Some(t) = thinking_of_model(m, &id) {
            think.insert(id.clone(), json!(t));
        }
        names.push(id);
    }
    img.sort();
    img.dedup();
    // Google's OpenAI-compatible list has no sizes: its own list (same key) has them as "inputTokenLimit"
    if base.contains("generativelanguage.googleapis.com") && !key.is_empty() {
        let native = format!("{}/v1beta/models?pageSize=1000", base.split("/v1beta").next().unwrap_or(&base));
        if let Ok(r) = http.get(native).header("x-goog-api-key", &key).send().await {
            if let Ok(g) = r.json::<Value>().await {
                for m in g.get("models").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
                    let Some(id) = m["name"].as_str().map(clean) else { continue };
                    if let Some(t) = thinking_of_model(&m, &id) {
                        think.insert(id.clone(), json!(t));
                    }
                    if let Some(n) = ctx_of_model(&m) {
                        ctx.insert(id, json!(n));
                    }
                }
            }
        }
    }
    names.sort();
    names.dedup();
    // remember them, so the model list is there on the other devices too
    update_entry(quiet != Some(true), |e| {
        for q in e["providers"].as_array_mut().into_iter().flatten().filter(|q| q["id"] == id.as_str()) {
            q["models"] = json!(names);
            q["ctx"] = json!(ctx);
            q["img"] = json!(img);
            q["think"] = json!(think);
        }
    })?;
    Ok(names)
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("providers::urls", |s| { api_url(s, "models"); normalize_base(s); let v: Value = serde_json::from_str(s).unwrap_or(Value::String(s.into())); ctx_of_model(&v); thinking_of_model(&v, s); makes_images(&v, s); public_view(&v); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_removed_provider_leaves_no_choice_behind() {
        let mut e = json!({ "providers": [{ "id": "p1", "key": "k" }, { "id": "p12" }], "target": "p12|a", "imageTarget": "p1|pic" });
        remove_provider(&mut e, "p1");
        assert_eq!(e, json!({ "providers": [{ "id": "p12" }], "target": "p12|a", "imageTarget": "" }));
        remove_provider(&mut e, "p12");
        assert_eq!((e["target"].as_str(), e["providers"].as_array().map(Vec::len)), (Some(""), Some(0)));
    }

    #[test]
    fn bases_are_normalised() {
        assert_eq!(normalize_base("https://openrouter.ai/api/v1/"), "https://openrouter.ai/api");
        let g = normalize_base("https://generativelanguage.googleapis.com/v1beta/openai/");
        assert_eq!(api_url(&g, "chat/completions"), "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions");
        assert_eq!(api_url("https://openrouter.ai/api", "models"), "https://openrouter.ai/api/v1/models");
        assert_eq!(normalize_base("https://api.groq.com/openai/v1"), "https://api.groq.com/openai");
        assert_eq!(normalize_base("https://api.deepseek.com"), "https://api.deepseek.com");
        assert_eq!(normalize_base("https://x.dev/v1/chat/completions"), "https://x.dev");
    }
    #[test]
    fn model_context_windows_are_read() {
        assert_eq!(ctx_of_model(&json!({"id": "a", "context_length": 262144})), Some(262144));
        assert_eq!(ctx_of_model(&json!({"id": "a", "top_provider": {"context_length": 131072}})), Some(131072));
        assert_eq!(ctx_of_model(&json!({"id": "a", "context_window": 32768})), Some(32768));
        assert_eq!(ctx_of_model(&json!({"name": "models/gemini-3-pro", "inputTokenLimit": 1048576})), Some(1048576));
        assert_eq!(ctx_of_model(&json!({"id": "a", "max_context_length": "128000"})), Some(128000));
        assert_eq!(ctx_of_model(&json!({"id": "a"})), None);
    }
    #[test]
    fn reasoning_levels_are_the_models_own() {
        let t = |m: Value| thinking_of_model(&m, m["id"].as_str().unwrap_or("x"));
        let all = json!(["max_tokens", "reasoning"]);
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": true, "supported_efforts": ["max", "high", "low"]}})).unwrap(), "low high max");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false, "supported_efforts": ["high", "none"]}})).unwrap(), "high none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": true}})).unwrap(), "");
        assert_eq!(t(json!({"id": "a", "supported_parameters": ["max_tokens"], "reasoning": null})).unwrap(), "-");
        assert_eq!(t(json!({"id": "openrouter/free", "supported_parameters": all})).unwrap(), "none");
        assert_eq!(t(json!({"id": "g", "supportedGenerationMethods": ["generateContent"], "thinking": true})).unwrap(), "low medium high none");
        assert_eq!(t(json!({"id": "g", "supportedGenerationMethods": ["generateContent"]})).unwrap(), "-");
        assert_eq!(t(json!({"id": "groq-model"})), None);
        assert_eq!(thinking_from(Some("low high max"), true), Thinking { no: false, off: false, levels: vec!["low".into(), "high".into(), "max".into()] });
        assert_eq!(thinking_from(Some(""), true), Thinking::default());
        assert!(thinking_from(Some("-"), true).no);
        assert_eq!(thinking_from(None, false).levels, ["low", "medium", "high"]);
        assert!(thinking_from(None, true).levels.is_empty());
    }
    /// OpenRouter's public list: `cargo test --lib live_openrouter -- --ignored --nocapture`
    #[ignore]
    #[tokio::test]
    async fn live_openrouter_levels() {
        let v: Value = crate::http_client_builder().build().unwrap().get("https://openrouter.ai/api/v1/models").send().await.unwrap().json().await.unwrap();
        let mut n = std::collections::BTreeMap::<String, usize>::new();
        for m in v["data"].as_array().unwrap() {
            let id = m["id"].as_str().unwrap();
            let t = thinking_of_model(m, id).unwrap();
            if id.starts_with("openrouter/") { println!("{id}: {t:?}"); }
            *n.entry(t).or_default() += 1;
        }
        println!("{n:#?}");
    }
    #[test]
    fn picture_models_are_recognised() {
        let or_img = json!({"id": "google/gemini-3-pro-image", "architecture": {"output_modalities": ["image", "text"]}});
        let or_txt = json!({"id": "openai/gpt-image-like-name", "architecture": {"output_modalities": ["text"]}});
        assert!(makes_images(&or_img, "google/gemini-3-pro-image"));
        assert!(!makes_images(&or_txt, "openai/gpt-image-like-name")); // OpenRouter's own list wins
        assert!(makes_images(&json!({"id": "gpt-image-1"}), "gpt-image-1"));
        assert!(makes_images(&json!({"id": "imagen-4.0-generate-001"}), "imagen-4.0-generate-001"));
        assert!(!makes_images(&json!({"id": "gemini-3-flash"}), "gemini-3-flash"));
    }
}
