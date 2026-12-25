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
    #[allow(unused_mut)]
    let mut l = entry().get("providers").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    #[cfg(test)]
    l.extend(PRETEND.lock().unwrap().iter().cloned());
    l
}

/// Services of the tests, each on its own port.
#[cfg(test)]
pub static PRETEND: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());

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

/// The model chosen in the chat: "" = the Colab GPU, "gpu2" = the second session, "<provider id>|<model>" = an API model.
pub fn target() -> String {
    entry().get("target").and_then(|v| v.as_str()).unwrap_or("").to_string()
}

/// (base url, model) of a choice that is an API model.
pub fn api_of(target: &str) -> Option<(String, String)> {
    let (pid, model) = target.split_once('|')?;
    let p = providers().into_iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some(pid))?;
    let base = normalize_base(p.get("base").and_then(|v| v.as_str()).unwrap_or(""));
    (!base.is_empty() && !model.is_empty()).then(|| (base, model.to_string()))
}

/// The chat target chosen in the app: Some((base url, model)) for an API model, None for the Colab GPU.
pub fn chat_target() -> Option<(String, String)> {
    api_of(&target())
}

/// The model that goes on when the chosen one cannot (its credit is over, the service is down): a choice like `target`, and
/// "gpu" for the one on Colab. "" = none: the user is told, and nothing is spent elsewhere.
pub fn backup() -> String {
    backup_in(&read_prefs())
}
pub fn backup_in(prefs: &[Value]) -> String {
    entry_in(prefs)["backup"].as_str().unwrap_or("").to_string()
}

#[tauri::command]
pub async fn providers_set_backup(target: String) -> Result<Value, String> {
    if !(target.is_empty() || target == "gpu" || target.contains('|')) { return Err("Modello sconosciuto.".into()); }
    update_entry(true, |e| e["backup"] = json!(target))
}

/// The name the user has given to the service at this address.
pub fn name_for(url: &str) -> Option<String> {
    provider_for(url).map(|p| p["name"].as_str().filter(|n| !n.is_empty()).unwrap_or("Il servizio").to_string())
}

/// Who works for the model of the chat, when the team is on (choices like `target`, without "").
pub fn team() -> Vec<String> {
    team_in(&entry())
}

fn team_in(e: &Value) -> Vec<String> {
    if e["team"]["on"] != true { return vec![]; }
    e["team"]["helpers"].as_array().map(|l| l.iter().filter_map(|t| t.as_str()).filter(|t| !t.is_empty()).map(String::from).take(MAX_HELPERS).collect()).unwrap_or_default()
}
const MAX_HELPERS: usize = 4;

/// The team of the chat, saved with the providers and so the same on every device.
#[tauri::command]
pub async fn providers_set_team(on: bool, helpers: Vec<String>) -> Result<Value, String> {
    let mut list: Vec<String> = Vec::new();
    for h in helpers { if (h == "gpu" || h == "gpu2" || h.contains('|')) && !list.contains(&h) && list.len() < MAX_HELPERS { list.push(h); } }
    update_entry(true, |e| e["team"] = json!({ "on": on && !list.is_empty(), "helpers": list }))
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

/// How a model thinks: only what it really has is offered in the chat, and only that is sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Thinking {
    /// The model does not reason: nothing to choose.
    pub no: bool,
    /// Levels it accepts, weakest first. Empty = it only goes on and off or, without `off`, it decides by itself.
    pub levels: Vec<String>,
    /// Reasoning can be switched off.
    pub off: bool,
}

const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

impl Thinking {
    /// What to ask for the level chosen in the chat: one of the model's own, "none" (off), "on" (it has no levels).
    /// None = say nothing. The nearest level wins, the stronger of two; what cannot be switched off thinks the least.
    pub fn fit(&self, wanted: &str) -> Option<String> {
        if self.no {
            return None;
        }
        if matches!(wanted, "off" | "none") {
            return if self.off { Some("none".into()) } else { self.levels.first().cloned() };
        }
        if self.levels.is_empty() {
            return self.off.then(|| "on".to_string());
        }
        let rank = |l: &str| LEVELS.iter().position(|x| *x == l).unwrap_or(2) as i32;
        self.levels.iter().min_by_key(|l| ((rank(l) - rank(wanted)).abs(), -rank(l))).cloned()
    }

    /// The short form saved with the provider (see `thinking_from`).
    pub(crate) fn text(&self) -> String {
        if self.no { "-".into() } else { self.levels.iter().map(String::as_str).chain(self.off.then_some("none")).collect::<Vec<_>>().join(" ") }
    }
}

/// The reasoning of one entry of a /models list, in the short form saved with the provider ("think"): "-" = none,
/// else the levels, with "none" when it can be switched off. OpenRouter declares it for every model
/// ("supported_parameters" and "reasoning"), Google's own list only says "thinking". None = not declared.
fn thinking_of_model(m: &Value, id: &str) -> Option<String> {
    let join = |l: Vec<&str>, off: bool| Some(l.into_iter().chain(off.then_some("none")).collect::<Vec<_>>().join(" "));
    if m["supportedGenerationMethods"].is_array() {
        return if m["thinking"] == true { join(vec!["low", "medium", "high"], true) } else { Some("-".into()) };
    }
    let params = m["supported_parameters"].as_array()?;
    let (r, off) = (&m["reasoning"], m["reasoning"]["mandatory"] != true);
    if r.is_null() {
        // the routers ("openrouter/free") pick another model each time: the level is made fit for that one there
        let any = id.starts_with("openrouter/") || params.iter().any(|p| p == "reasoning");
        return if any { join(vec!["low", "medium", "high"], true) } else { Some("-".into()) };
    }
    match &r["supported_efforts"] {
        Value::Array(said) => join(LEVELS.into_iter().filter(|l| said.iter().any(|s| s == l)).collect(), off),
        // null = every level. Not there = the model has none, but a level can become a budget of tokens where it takes one
        Value::Null if r.get("supported_efforts").is_some() => join(LEVELS.to_vec(), off),
        _ if r["supports_max_tokens"] == true => join(vec!["low", "medium", "high"], off),
        _ => join(vec![], off),
    }
}

/// The levels as the providers' own guides give them (read on 25 Dec 2026), for those whose list of models does not.
/// Who is not here gets the three usual ones, and what a model refuses is learned from its answer (`learn`).
fn documented(url: &str, model: &str) -> Option<&'static str> {
    let m = model.rsplit('/').next().unwrap_or(model).to_lowercase();
    let is = |l: &[&str]| l.iter().any(|p| m.starts_with(p));
    let at = |host: &str| url.contains(host);
    if at("generativelanguage.googleapis.com") {
        return match () {
            _ if is(&["gemini-2.5"]) => Some("low medium high none"),
            _ if is(&["gemma"]) => Some("none"),
            _ if is(&["gemini-helium"]) => Some("minimal low medium high xhigh"),
            _ if is(&["gemini-4-neon", "gemini-4-hydrogen"]) => Some("low medium high xhigh"),
            _ if is(&["gemini-4"]) || m.contains("pro") => Some("low medium high"),
            _ if m.contains("flash") => Some("minimal low medium high"),
            _ => None,
        };
    }
    match () {
        _ if at("api.deepseek.com") => Some("low high max none"),
        _ if at("api.groq.com") && is(&["qwen"]) => Some("low medium high none"),
        _ if at("api.groq.com") && is(&["gpt-oss"]) => Some("low medium high"),
        _ if at("api.groq.com") && is(&["muse-spark"]) => Some("low medium high xhigh"),
        _ if at("api.mistral.ai") && is(&["mistral-small", "mistral-medium"]) => Some("high none"),
        _ if at("api.mistral.ai") && is(&["mistral-large"]) => Some("low medium high"),
        _ if at("api.mistral.ai") && is(&["zai-glm"]) => Some("low high max"),
        _ if at("api.openai.com") && is(&["gpt-4", "gpt-3", "chatgpt"]) => Some("-"),
        _ if at("api.openai.com") && is(&["o1", "o3", "o4", "gpt-6-astra", "gpt-6.1", "gpt-6.2"]) => Some("low medium high"),
        _ if at("api.openai.com") && is(&["gpt-6.3"]) => Some("low medium high xhigh"),
        _ if at("api.openai.com") && is(&["gpt-5.1"]) => Some("low medium high none"),
        _ if at("api.openai.com") && is(&["gpt-5."]) => Some("low medium high xhigh none"),
        _ if at("api.openai.com") && is(&["gpt-5"]) => Some("minimal low medium high"),
        _ if at("api.x.ai") && is(&["grok-4.3"]) => Some("low medium none"),
        _ if at("api.x.ai") && is(&["grok-4.5"]) => Some("low medium high"),
        _ if at("api.x.ai") && is(&["grok-4.6", "grok-4.7"]) => Some("low medium high xhigh"),
        _ => None,
    }
}

/// "-" = it does not reason; "" = it always does, as much as it likes; "none" = only on and off; else its levels, with "none"
/// when it can be switched off.
pub(crate) fn thinking_from(said: Option<&str>) -> Thinking {
    let said = said.unwrap_or("low medium high none");
    Thinking { no: said == "-", off: said.split(' ').any(|l| l == "none"), levels: said.split(' ').filter(|l| LEVELS.contains(l)).map(String::from).collect() }
}

/// What is known of a model: a refusal says more than a guide, and a guide more than a list that only says "it thinks".
fn thinking_said(p: &Value, url: &str, model: &str) -> Option<String> {
    let of = |k: &str| p[k][model].as_str().map(String::from);
    let listed = of("think");
    of("learned").or_else(|| listed.clone().filter(|t| t == "-")).or_else(|| documented(url, model).map(String::from)).or(listed)
}

/// How the API model behind an endpoint reasons.
pub fn thinking_for(url: &str, model: &str) -> Thinking {
    thinking_from(provider_for(url).and_then(|p| thinking_said(&p, url, model)).as_deref())
}

/// The levels listed in a refusal: "Supported values are: 'low' and 'high'", "expected one of `none`, `low`", "must be one of
/// [low, high]"… It is the longest row of such words; a single one counts only after "are", "is", "be" or "of".
pub(crate) fn levels_in(err: &str) -> Vec<&'static str> {
    let low = err.to_lowercase();
    let (mut best, mut row, mut before, mut introduced) = (vec![], vec![], "", false);
    for w in low.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|w| !w.is_empty()).chain(["."]) {
        if let Some(l) = LEVELS.into_iter().chain(["none"]).find(|l| *l == w) {
            if row.is_empty() {
                introduced = matches!(before, "are" | "is" | "be" | "of");
            }
            row.push(l);
        } else if !matches!(w, "or" | "and" | "default" | "auto" | "ultra" | "null" | "n") {
            if row.len() > best.len() && (introduced || row.len() > 1) {
                best = row.clone();
            }
            row.clear();
        }
        before = w;
    }
    best
}

/// What a refusal teaches about a model that was asked for `sent`. None = nothing new.
fn lesson(now: &Thinking, sent: &str, err: &str) -> Option<Thinking> {
    let (low, listed) = (err.to_lowercase(), levels_in(err));
    let named = sent != "on" && low.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == sent);
    let mut t = now.clone();
    if !listed.is_empty() {
        t.levels = LEVELS.into_iter().filter(|l| listed.contains(l)).map(String::from).collect();
        t.off = listed.contains(&"none");
    } else if sent == "none" && (named || ["mandatory", "disab", "turned off", "turn off"].iter().any(|k| low.contains(k))) {
        t.off = false;
    } else if named {
        t.levels.retain(|l| l != sent);
    } else {
        (t.levels, t.off) = (vec![], false); // the setting itself is refused: the model decides by itself
    }
    (t != *now).then_some(t)
}

/// A provider refused the level asked for: what the model really takes is remembered, for the next requests and for the menu
/// of the chat. `again` = also the second try was refused: there is nothing to choose. True = the next try will be different.
pub fn learn(url: &str, model: &str, wanted: &str, err: &str, again: bool) -> bool {
    let now = thinking_for(url, model);
    let (Some(sent), Some(id)) = (now.fit(wanted), provider_for(url).map(|p| p["id"].clone())) else { return false };
    let t = if again { Thinking::default() } else { lesson(&now, &sent, err).unwrap_or_default() };
    update_entry(false, |e| {
        for p in e["providers"].as_array_mut().into_iter().flatten().filter(|p| p["id"] == id) {
            p["learned"][model] = json!(t.text());
        }
    })
    .is_ok()
}

/// The version in a name ("gemini-3.8-flash" → 3.8), to have the newest first; "…-latest" and the names without one come before.
fn version(name: &str) -> f64 {
    let from = name.find(|c: char| c.is_ascii_digit());
    let digits: String = from.map(|i| name[i..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect()).unwrap_or_default();
    digits.trim_end_matches('.').parse().unwrap_or(f64::MAX)
}

/// Dollars for a million tokens, read and written ("0.3/2.5"), where the list tells (OpenRouter, by the single token).
fn cost_of_model(m: &Value) -> Option<String> {
    let of = |k: &str| m["pricing"][k].as_str().and_then(|s| s.parse::<f64>().ok()).or(m["pricing"][k].as_f64()).filter(|n| *n >= 0.0);
    let (read, written) = (of("prompt")? * 1e6, of("completion")? * 1e6);
    // two figures are enough to choose
    let short = |n: f64| { let digits = if n >= 10.0 { 0 } else { 1 - n.max(1e-4).log10().floor() as i32 }.max(0) as usize; let t = format!("{n:.digits$}"); if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t } };
    (read + written > 0.0).then(|| format!("{}/{}", short(read), short(written)))
}

/// true when a model of the list makes pictures: OpenRouter says so ("output_modalities" with "image"),
/// for the others the usual names (gpt-image, dall-e, imagen, flux, "-image" models such as Gemini's).
fn makes_images(m: &Value, id: &str) -> bool {
    if id.starts_with("openrouter/") {
        return false; // the routers choose a model each time: they answer, whatever they could do
    }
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
        // the page asks again for the levels of a model when what is known of it changes
        let url = normalize_base(p["base"].as_str().unwrap_or(""));
        let think: serde_json::Map<String, Value> = p["models"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).filter_map(|m| Some((m.to_string(), json!(thinking_said(&p, &url, m)?)))).collect();
        if let Some(o) = p.as_object_mut() {
            o.remove("key");
            o.remove("learned");
            if o.contains_key("think") || !think.is_empty() {
                o.insert("think".into(), json!(think));
            }
            o.insert("hasKey".into(), json!(!key.is_empty()));
            o.insert("keyEnd".into(), json!(key_end(&key)));
        }
        p
    }).collect();
    json!({ "providers": list, "target": e.get("target").cloned().unwrap_or(json!("")), "imageTarget": e.get("imageTarget").cloned().unwrap_or(json!("")), "backup": e.get("backup").cloned().unwrap_or(json!("")), "team": { "on": e["team"]["on"] == true, "helpers": e["team"]["helpers"].as_array().cloned().unwrap_or_default() } })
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
            "ctx": kept("ctx", json!({})), "img": kept("img", json!([])), "think": kept("think", Value::Null), "learned": kept("learned", json!({})), "cost": kept("cost", json!({})), "ctxManual": ctx_manual }));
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
    for k in ["target", "imageTarget", "backup"] {
        if e[k].as_str().and_then(|t| t.split_once('|')).is_some_and(|(pid, _)| pid == id) {
            e[k] = json!("");
        }
    }
    if let Some(l) = e.pointer_mut("/team/helpers").and_then(|v| v.as_array_mut()) {
        l.retain(|t| t.as_str().and_then(|t| t.split_once('|')).is_none_or(|(pid, _)| pid != id));
        if l.is_empty() { e["team"]["on"] = json!(false); }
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
    // the newest first, where the list says when they came out
    let mut entries = entries;
    entries.sort_by_key(|m| std::cmp::Reverse(m["created"].as_u64().unwrap_or(0)));
    let dated = entries.first().zip(entries.last()).is_some_and(|(a, b)| a["created"] != b["created"]);
    let mut ctx = serde_json::Map::new();
    let mut cost = serde_json::Map::new();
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
        if let Some(c) = cost_of_model(m) {
            cost.insert(id.clone(), json!(c));
        }
        if let Some(t) = thinking_of_model(m, &id) {
            think.insert(id.clone(), json!(t));
        }
        names.push(id);
    }
    img.sort();
    img.dedup();
    let mut mute = std::collections::HashSet::new();
    // Google's OpenAI-compatible list has no sizes: its own list (same key) has them as "inputTokenLimit"
    if base.contains("generativelanguage.googleapis.com") && !key.is_empty() {
        let native = format!("{}/v1beta/models?pageSize=1000", base.split("/v1beta").next().unwrap_or(&base));
        if let Ok(r) = http.get(native).header("x-goog-api-key", &key).send().await {
            if let Ok(g) = r.json::<Value>().await {
                for m in g.get("models").and_then(|d| d.as_array()).cloned().unwrap_or_default() {
                    let Some(id) = m["name"].as_str().map(clean) else { continue };
                    // search by meaning, live voice, music: they cannot answer in a chat
                    if m["supportedGenerationMethods"].as_array().is_some_and(|l| !l.iter().any(|x| x == "generateContent")) && !img.contains(&id) {
                        mute.insert(id);
                        continue;
                    }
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
    if !dated {
        names.sort_by(|a, b| version(b).total_cmp(&version(a)).then_with(|| a.cmp(b)));
    }
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| !mute.contains(n) && seen.insert(n.clone()));
    // remember them, so the model list is there on the other devices too
    update_entry(quiet != Some(true), |e| {
        for q in e["providers"].as_array_mut().into_iter().flatten().filter(|q| q["id"] == id.as_str()) {
            q["models"] = json!(names);
            q["ctx"] = json!(ctx);
            q["img"] = json!(img);
            q["think"] = json!(think);
            q["cost"] = json!(cost);
            if quiet != Some(true) {
                q["learned"] = json!({}); // asked by hand: what the refusals taught is learned again
            }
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
        assert_eq!(t(json!({"id": "openrouter/free", "supported_parameters": all})).unwrap(), "low medium high none");
        // only on and off, a budget of tokens in place of the levels, every level
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false}})).unwrap(), "none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false, "supports_max_tokens": true}})).unwrap(), "low medium high none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"supported_efforts": null, "mandatory": true}})).unwrap(), "minimal low medium high xhigh max");
        assert_eq!(t(json!({"id": "g", "supportedGenerationMethods": ["generateContent"], "thinking": true})).unwrap(), "low medium high none");
        assert_eq!(t(json!({"id": "g", "supportedGenerationMethods": ["generateContent"]})).unwrap(), "-");
        assert_eq!(t(json!({"id": "groq-model"})), None);
        assert_eq!(thinking_from(Some("low high max")), Thinking { no: false, off: false, levels: vec!["low".into(), "high".into(), "max".into()] });
        assert_eq!(thinking_from(Some("")), Thinking::default());
        assert!(thinking_from(Some("-")).no);
        assert_eq!(thinking_from(None).text(), "low medium high none");
    }
    #[test]
    fn levels_from_the_guides_of_the_providers() {
        let of = |url: &str, model: &str| thinking_from(thinking_said(&json!({}), url, model).as_deref()).text();
        let g = "https://generativelanguage.googleapis.com/v1beta/openai";
        assert_eq!(["gemini-2.5-flash", "gemini-3.8-flash", "gemini-3.1-pro-preview", "gemini-4-carbon", "gemini-4-neon", "gemini-helium", "gemma-4-31b-it"].map(|m| of(g, m)),
            ["low medium high none", "minimal low medium high", "low medium high", "low medium high", "low medium high xhigh", "minimal low medium high xhigh", "none"]);
        assert_eq!(of("https://api.deepseek.com", "deepseek-v4-pro"), "low high max none");
        assert_eq!(["qwen/qwen3.8-27b", "openai/gpt-oss-120b", "altro/nuovo-1"].map(|m| of("https://api.groq.com/openai", m)), ["low medium high none", "low medium high", "low medium high none"]);
        assert_eq!(["mistral-small-2603", "mistral-large-4-0"].map(|m| of("https://api.mistral.ai", m)), ["high none", "low medium high"]);
        assert_eq!(["gpt-5-mini", "gpt-5.1", "gpt-5.6", "gpt-6.3-astra", "o3", "gpt-4.1"].map(|m| of("https://api.openai.com", m)), ["minimal low medium high", "low medium high none", "low medium high xhigh none", "low medium high xhigh", "low medium high", "-"]);
        // Google's list says that this one does not think; a refusal says more than all
        assert_eq!(thinking_said(&json!({ "think": { "gemini-3-flash": "-" } }), g, "gemini-3-flash").unwrap(), "-");
        assert_eq!(thinking_said(&json!({ "think": { "gemini-3-flash": "low" }, "learned": { "gemini-3-flash": "high" } }), g, "gemini-3-flash").unwrap(), "high");
    }
    /// The words of real services.
    #[test]
    fn refusals_are_understood() {
        let now = thinking_from(None);
        let after = |sent: &str, err: &str| lesson(&now, sent, err).map(|t| t.text());
        for (sent, err, has) in [
            ("low", "Unsupported value: 'low' is not supported with the 'gpt-5.4' model. Supported values are: 'none', 'medium', 'high', and 'xhigh'.", "medium high xhigh none"),
            ("low", "Unsupported value: 'low' is not supported with the 'x-chat-latest' model. Supported values are: 'medium'.", "medium"),
            ("none", "`reasoning_effort` must be one of `low`, `medium`, or `high`", "low medium high"),
            ("medium", "body.reasoning_effort: Input should be 'high' or 'none'", "high none"),
            ("medium", "unknown variant `medium`, expected one of `none`, `low`, `high`, `max`", "low high max none"),
            ("none", r#"{"error":{"message":"Invalid option: expected one of \"max\"|\"high\"|\"low\""}}"#, "low high max"),
            ("none", "Reasoning is mandatory for this endpoint and cannot be disabled.", "low medium high"),
            ("medium", "Thinking level MEDIUM is not supported for this model.", "low high none"),
            ("medium", "Unrecognized request argument supplied: reasoning_effort", ""),
            ("none", "reasoning_effort is not supported with this model", ""),
        ] {
            assert_eq!(after(sent, err).as_deref(), Some(has), "{err}");
        }
        assert_eq!(levels_in("max_tokens is too high, reasoning uses max 5 of the low tier"), Vec::<&str>::new());
        assert_eq!(after("none", "must be one of none, low, medium, high"), None);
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
    fn the_newest_models_come_first() {
        let mut l = ["gemini-2.5-pro", "gemma-4-31b-it", "gemini-3.8-flash", "gemini-pro-latest", "gemini-4-neon"];
        l.sort_by(|a, b| version(b).total_cmp(&version(a)).then_with(|| a.cmp(b)));
        assert_eq!(l, ["gemini-pro-latest", "gemini-4-neon", "gemma-4-31b-it", "gemini-3.8-flash", "gemini-2.5-pro"]);
    }
    #[test]
    fn what_a_model_costs() {
        let of = |read: &str, written: &str| cost_of_model(&json!({ "pricing": { "prompt": read, "completion": written } }));
        assert_eq!(of("0.000004", "0.00002").unwrap(), "4/20");
        assert_eq!(of("0.0000003", "0.0000025").unwrap(), "0.3/2.5");
        assert_eq!(of("0.000000035", "0.0000001405").unwrap(), "0.035/0.14");
        assert_eq!(of("0.00015", "0.0006").unwrap(), "150/600");
        assert_eq!((of("0", "0"), of("-1", "-1"), cost_of_model(&json!({}))), (None, None, None));
    }
    #[test]
    fn picture_models_are_recognised() {
        let or_img = json!({"id": "google/gemini-3-pro-image", "architecture": {"output_modalities": ["image", "text"]}});
        let or_txt = json!({"id": "openai/gpt-image-like-name", "architecture": {"output_modalities": ["text"]}});
        assert!(makes_images(&or_img, "google/gemini-3-pro-image"));
        assert!(!makes_images(&or_txt, "openai/gpt-image-like-name")); // OpenRouter's own list wins
        assert!(!makes_images(&or_img, "openrouter/auto"));
        assert!(makes_images(&json!({"id": "gpt-image-1"}), "gpt-image-1"));
        assert!(makes_images(&json!({"id": "imagen-4.0-generate-001"}), "imagen-4.0-generate-001"));
        assert!(!makes_images(&json!({"id": "gemini-3-flash"}), "gemini-3-flash"));
    }
}
