use crate::catalog::api_key;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{watch, Mutex};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireMessage {
    pub role: String,
    /// Plain string OR OpenAI multimodal array (`[{"type":"text",...}, {"type":"image_url",...}]`)
    pub content: Value,
    /// Id of the message in the chat: finds what the agent did in that answer (steplog.rs)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// When the user sent it, local time
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<String>,
    /// Short list of what the agent did in that answer, for the devices that do not have the full log
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<String>,
}

impl WireMessage {
    /// A request sent now.
    pub fn user(text: impl Into<String>) -> Self {
        Self { role: "user".into(), content: Value::String(text.into()), id: None, sent: Some(chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()), steps: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSource {
    pub title: String,
    pub url: String,
    pub domain: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStep {
    pub id: String,
    pub kind: String, // "search" | "fetch" | "fs" | "read" | "write" | "edit" | "zip" | "shell"
    pub label: String,
    pub detail: Option<String>,
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedFile {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatDeltaEvent {
    pub message_id: String,
    pub content_delta: String,
    pub replace_content: Option<String>,
    /// The text being cleared was a progress note written before tool calls: keep it in the timeline
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep_as_note: bool,
    pub reasoning_delta: String,
    pub tokens_per_sec: Option<f64>,
    pub total_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    /// Context reused from the cache over ALL the requests of this answer (the agent makes one per step)
    pub cache_use: Option<CacheUse>,
    pub tool_step: Option<ToolStep>,
    pub sources: Option<Vec<WebSource>>,
    pub created_files: Option<Vec<CreatedFile>>,
    pub done: bool,
    pub error: Option<String>,
}

/// `reasoning_budget_tokens` is the name llama-server reads (`reasoning_budget` was ignored: no limit at all).
pub fn apply_reasoning_params(body: &mut Value, reasoning_effort: &str) {
    match reasoning_effort {
        "off" | "none" => {
            body["reasoning_effort"] = Value::String("none".into());
            body["reasoning_budget_tokens"] = json!(0);
            body["chat_template_kwargs"] = json!({ "enable_thinking": false });
        }
        "low" => {
            body["reasoning_effort"] = Value::String("low".into());
            body["reasoning_budget_tokens"] = json!(1024);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
        "medium" => {
            body["reasoning_effort"] = Value::String("medium".into());
            body["reasoning_budget_tokens"] = json!(3072);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
        "minimal" => {
            body["reasoning_effort"] = Value::String("minimal".into());
            body["reasoning_budget_tokens"] = json!(512);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
        "max" => {
            body["reasoning_effort"] = Value::String("max".into());
            body["reasoning_budget_tokens"] = json!(-1);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
        "xhigh" => {
            body["reasoning_effort"] = Value::String("xhigh".into());
            body["reasoning_budget_tokens"] = json!(-1);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
        _ => {
            body["reasoning_effort"] = Value::String("high".into());
            body["reasoning_budget_tokens"] = json!(8192);
            body["chat_template_kwargs"] = json!({ "enable_thinking": true });
        }
    }
}

/// How much of the context sent to the model came from its cache.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct CacheUse {
    pub cached: u64,
    pub prompt: u64,
}

impl CacheUse {
    /// Adds one request. The ones that say nothing about the cache are left out of both numbers.
    fn add(sum: Option<Self>, cached: Option<u64>, prompt: Option<u64>) -> Option<Self> {
        let (Some(c), Some(p)) = (cached, prompt) else { return sum };
        let s = sum.unwrap_or(Self { cached: 0, prompt: 0 });
        Some(Self { cached: s.cached + c.min(p), prompt: s.prompt + p })
    }
}

/// Prompt tokens reused from the cache, as the services report them: OpenAI, OpenRouter and Gemini;
/// DeepSeek; Anthropic. None = the service does not say.
fn cached_from_usage(usage: &Value) -> Option<u64> {
    ["/prompt_tokens_details/cached_tokens", "/prompt_cache_hit_tokens", "/cache_read_input_tokens"]
        .iter()
        .find_map(|k| usage.pointer(k).and_then(Value::as_u64))
}

/// Reasoning levels the model's chat template accepts, as llama-server reports them in `/props`
/// (`chat_template_caps.reasoning_effort_levels`). Empty = unknown (any level is sent as is).
pub fn parse_reasoning_levels(props: &Value) -> Vec<String> {
    props["chat_template_caps"]["reasoning_effort_levels"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

static REASONING_LEVELS: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Vec<String>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// How the thinking of the running model is controlled, as its server says (`/props`).
#[derive(Debug, Clone, PartialEq)]
pub enum Reasoning {
    /// The server did not answer or does not say (e.g. FreeToken)
    Unknown,
    /// Nothing to choose: the model never thinks, or always does
    Fixed,
    /// Only on or off
    OnOff,
    /// These levels, and off
    Levels(Vec<String>),
}

pub fn parse_reasoning(props: &Value) -> Reasoning {
    let levels = parse_reasoning_levels(props);
    match props["chat_template"].as_str() {
        _ if !levels.is_empty() => Reasoning::Levels(levels),
        Some(t) if t.contains("enable_thinking") => Reasoning::OnOff,
        Some(t) if !t.is_empty() => Reasoning::Fixed,
        _ => Reasoning::Unknown,
    }
}

static REASONING: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Reasoning>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

static CTX_SIZES: std::sync::LazyLock<std::sync::Mutex<HashMap<String, u64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));
/// Does the running llama-server read images (`/props` modalities.vision)?
static VISION: std::sync::LazyLock<std::sync::Mutex<HashMap<String, bool>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// A tool result can carry a picture after this mark (browser screenshot): text, then a data URL.
pub const IMG_MARK: &str = "\u{1}IMG\u{1}";
pub fn split_tool_image(out: &str) -> (String, Option<String>) {
    match out.split_once(IMG_MARK) {
        Some((t, img)) if img.starts_with("data:image/") => (t.to_string(), Some(img.to_string())),
        Some((t, _)) => (t.to_string(), None),
        None => (out.to_string(), None),
    }
}
/// Key of the arguments that were not valid JSON.
const BAD_ARGS: &str = "_non_valido";
/// Where the summary of the compacted conversation starts in the system prompt.
const SUMMARY_MARK: &str = "\n\n[Riassunto automatico";
const SHOT_TAG: &str = "[Foto della pagina del browser]";

/// Only the newest browser screenshot stays in the conversation (each one costs ~1000+ tokens).
fn drop_old_screenshots(messages: &mut [Value]) {
    for m in messages.iter_mut() {
        let is_shot = m["content"].as_array().map(|a| a.iter().any(|p| p["text"].as_str().map(|t| t.starts_with(SHOT_TAG)).unwrap_or(false))).unwrap_or(false);
        if is_shot {
            m["content"] = json!("[Foto precedente della pagina: tolta, vale quella più recente]");
        }
    }
}

/// Context window of one conversation on the running llama-server (`/props`), 0 = unknown (FreeToken, APIs).
pub fn parse_ctx_size(props: &Value) -> u64 {
    props.pointer("/default_generation_settings/n_ctx").and_then(|v| v.as_u64())
        .or_else(|| props.get("n_ctx").and_then(|v| v.as_u64()))
        .unwrap_or(0)
}

/// The model in use reads pictures (known for the Colab server; API models: the list of the provider does not
/// say it reliably, so they are not sent any).
fn sees_pictures(base_url: &str, model_alias: &str) -> bool {
    VISION.lock().unwrap_or_else(|e| e.into_inner()).get(&format!("{}|{model_alias}", base_url.trim_end_matches('/'))).copied().unwrap_or(false)
}

pub async fn fetch_ctx_size(http: &Client, base_url: &str, model_alias: &str) -> u64 {
    // API models: the size read from the provider's model list (or typed by the user); 0 = unknown, and the
    // agent then compacts only when the provider says the context is full
    if crate::providers::is_external(base_url) {
        return crate::providers::ctx_for(base_url, model_alias).unwrap_or(0);
    }
    let key = format!("{}|{model_alias}", base_url.trim_end_matches('/'));
    if let Some(v) = CTX_SIZES.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return *v;
    }
    // one /props request gives both: fetch_reasoning_levels stores the context size too
    let _ = fetch_reasoning_levels(http, base_url, model_alias).await;
    CTX_SIZES.lock().unwrap_or_else(|e| e.into_inner()).get(&key).copied().unwrap_or(0)
}

/// The to-do list as the model sent it, cleaned up: the list may come as a JSON string, items as plain strings,
/// statuses in other words ("done", "in corso"…). Exactly one step stays in progress (the first; when none is,
/// the first step not done yet). Returns the list and what had to be fixed.
pub fn normalize_todo(args: &Value) -> (Vec<Value>, Vec<String>) {
    let mut fixes = Vec::new();
    let raw = match args.get("items").or_else(|| args.get("todos")).or_else(|| args.get("todo")) {
        Some(Value::String(t)) => {
            fixes.push("la lista era testo, non un elenco".to_string());
            serde_json::from_str::<Value>(t).ok().and_then(|v| v.as_array().cloned()).unwrap_or_else(|| {
                t.lines().map(|l| l.trim().trim_start_matches(|c: char| c == '-' || c == '*' || c.is_ascii_digit() || c == '.' || c == ')').trim()).filter(|l| !l.is_empty()).map(|l| json!(l)).collect()
            })
        }
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    let mut items: Vec<Value> = raw.iter().filter_map(|it| {
        let (content, status) = match it {
            Value::String(t) => (t.trim().to_string(), String::new()),
            Value::Object(o) => (
                ["content", "text", "title", "step", "task", "description"].iter().find_map(|k| o.get(*k).and_then(|v| v.as_str())).unwrap_or("").trim().to_string(),
                o.get("status").or_else(|| o.get("state")).and_then(|v| v.as_str()).unwrap_or("").trim().to_lowercase(),
            ),
            _ => (String::new(), String::new()),
        };
        if content.is_empty() {
            return None;
        }
        let st = match status.replace(['-', ' '], "_").as_str() {
            "completed" | "complete" | "done" | "finished" | "fatto" | "completato" | "ok" | "✓" => "completed",
            "in_progress" | "inprogress" | "doing" | "active" | "current" | "in_corso" | "running" | "started" => "in_progress",
            "pending" | "todo" | "to_do" | "da_fare" | "not_started" | "" => "pending",
            other => { let _ = other; "pending" }
        };
        if !matches!(status.as_str(), "completed" | "in_progress" | "pending") {
            fixes.push(format!("stato «{status}» letto come {st}"));
        }
        Some(json!({ "content": content, "status": st }))
    }).collect();
    let in_prog: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i["status"] == "in_progress").map(|(k, _)| k).collect();
    if in_prog.len() > 1 {
        fixes.push(format!("{} passi erano in corso insieme: tengo solo il primo", in_prog.len()));
        for k in &in_prog[1..] {
            items[*k]["status"] = json!("pending");
        }
    } else if in_prog.is_empty() {
        if let Some(k) = items.iter().position(|i| i["status"] == "pending") {
            items[k]["status"] = json!("in_progress");
        }
    }
    fixes.dedup();
    (items, fixes)
}

/// After a compaction the to-do list goes into the system prompt, so the agent does not lose its plan.
fn keep_todo_in_system(messages: &mut [Value], todo: &[Value]) {
    if todo.is_empty() || messages.is_empty() {
        return;
    }
    let sys = messages[0]["content"].as_str().unwrap_or("").to_string();
    let sys = match sys.find("\n\n[Lista dei passi attuale") { Some(i) => sys[..i].to_string(), None => sys };
    messages[0]["content"] = json!(format!("{sys}\n\n[Lista dei passi attuale (todo_write)] {}", todo_text(todo)));
}

/// "2/5 completati · in corso: X · da fare: Y, Z" for the model and the summary after a compaction.
pub fn todo_text(items: &[Value]) -> String {
    let done = items.iter().filter(|i| i["status"] == "completed").count();
    let cur = items.iter().find(|i| i["status"] == "in_progress").and_then(|i| i["content"].as_str()).unwrap_or("");
    let next: Vec<&str> = items.iter().filter(|i| i["status"] == "pending").filter_map(|i| i["content"].as_str()).collect();
    let mut t = format!("{done}/{} completati", items.len());
    if !cur.is_empty() {
        t.push_str(&format!(" · in corso: {cur}"));
    }
    if !next.is_empty() {
        t.push_str(&format!(" · da fare: {}", next.join("; ")));
    }
    t
}

fn add_sources(all: &mut Vec<WebSource>, new: &[WebSource]) {
    for s in new {
        if !all.iter().any(|x| x.url == s.url) {
            all.push(s.clone());
        }
    }
}

/// The sub-questions of a Deep Research plan from the model's answer: a JSON array, or one per line.
pub fn parse_research_plan(text: &str) -> Vec<String> {
    let mut out: Vec<String> = match (text.find('['), text.rfind(']')) {
        (Some(a), Some(b)) if b > a => serde_json::from_str::<Vec<Value>>(&text[a..=b]).ok().map(|v| v.iter().filter_map(|x| x.as_str().or_else(|| x.get("question").and_then(|q| q.as_str()))).map(|x| x.trim().to_string()).collect()).unwrap_or_default(),
        _ => Vec::new(),
    };
    if out.is_empty() {
        out = text.lines().map(|l| l.trim().trim_start_matches(|c: char| c == '-' || c == '*' || c.is_ascii_digit() || c == '.' || c == ')').trim().to_string()).filter(|l| l.len() > 8 && l.ends_with('?') || l.len() > 20).collect();
    }
    out.retain(|q| !q.is_empty());
    out.dedup();
    out.truncate(3); // one researcher per GPU slot: all of them at the same time
    out
}

/// A tool result that reports a failure (the tools answer in Italian, the host tools may answer in English).
pub fn looks_like_tool_error(out: &str) -> bool {
    let t = out.trim_start();
    ["Errore", "ERRORE", "Error", "error:", "File non trovato", "Cartella non trovata", "Percorso non trovato", "Testo `", "Impossibile", "Tool sconosciuto", "Comando fallito", "Il comando è fallito"]
        .iter()
        .any(|p| t.starts_with(p))
}

/// "the request exceeds the available context size" (llama.cpp), "maximum context length" (OpenAI-style APIs)…
pub fn is_context_overflow(err: &str) -> bool {
    let l = err.to_lowercase();
    (l.contains("context") && (l.contains("exceed") || l.contains("too long") || l.contains("maximum") || l.contains("length")))
        || l.contains("too many tokens") || l.contains("prompt is too long")
}

/// API providers (OpenAI, Groq…) refuse llama.cpp's extra fields: keep only the standard ones, and send the
/// reasoning level the way each one expects it:
/// - OpenRouter: `reasoning: {effort}` (none … max), mapped by OpenRouter to every model family;
/// - Google AI Studio: `reasoning_effort` none / low / medium / high;
/// - the others (OpenAI-compatible): `reasoning_effort` minimal … high ("off" is left out: not every API knows "none").
///
/// `_no_reasoning` (set after a 400 about reasoning) drops the level altogether.
pub fn body_for(url: &str, body: &Value) -> Value {
    if !crate::providers::is_external(url) {
        let mut b = body.clone();
        if let Some(o) = b.as_object_mut() {
            o.remove("_no_reasoning");
        }
        return b;
    }
    let mut b = body.clone();
    if crate::providers::thinking_for(url, body["model"].as_str().unwrap_or("")).no {
        b["_no_reasoning"] = json!(true);
    }
    body_for_api(url, &b)
}

fn body_for_api(url: &str, body: &Value) -> Value {
    let mut b = body.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("reasoning_budget_tokens");
        o.remove("reasoning_control");
        o.remove("chat_template_kwargs");
        let eff = o.remove("reasoning_effort").and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let drop = o.remove("_no_reasoning").is_some();
        if drop || eff.is_empty() {
            return b;
        }
        let eff = if eff == "off" { "none".to_string() } else { eff };
        if url.contains("openrouter.ai") {
            o.insert("reasoning".into(), json!({ "effort": eff }));
        } else if url.contains("generativelanguage.googleapis.com") {
            let g = match eff.as_str() {
                "none" => "none",
                "minimal" | "low" => "low",
                "medium" => "medium",
                _ => "high",
            };
            o.insert("reasoning_effort".into(), json!(g));
        } else {
            let g = match eff.as_str() {
                "none" => None,
                "xhigh" | "max" => Some("high"),
                other => Some(other),
            };
            if let Some(g) = g {
                o.insert("reasoning_effort".into(), json!(g));
            }
        }
    }
    b
}

/// Bearer key for a chat endpoint: an API provider's own key, else the Colab server key.
pub fn auth_for(url: &str) -> String {
    crate::providers::key_for(url).unwrap_or_else(api_key)
}

/// Which model really wrote an answer, by message: a router ("openrouter/free") says it only in the stream.
static ANSWERED_BY: std::sync::LazyLock<std::sync::Mutex<HashMap<String, String>>> = std::sync::LazyLock::new(Default::default);

fn note_answer_model(message_id: &str, chunk: &Value) {
    let Some(m) = chunk["model"].as_str().filter(|m| !m.is_empty()) else { return };
    let mut l = ANSWERED_BY.lock().unwrap_or_else(|e| e.into_inner());
    if l.get(message_id).map(String::as_str) != Some(m) {
        if l.len() > 100 {
            l.clear();
        }
        l.insert(message_id.to_string(), m.to_string());
    }
}

#[tauri::command]
pub fn answer_model(message_id: String) -> Option<String> {
    ANSWERED_BY.lock().unwrap_or_else(|e| e.into_inner()).get(&message_id).cloned()
}

/// Asks the running llama-server which reasoning levels its model supports (cached per server + model).
/// API models: what their provider declares, with "none" when reasoning can be switched off.
pub async fn fetch_reasoning_levels(http: &Client, base_url: &str, model_alias: &str) -> Vec<String> {
    if crate::providers::is_external(base_url) {
        let t = crate::providers::thinking_for(base_url, model_alias);
        return match t.levels.is_empty() {
            true => vec![],
            false => t.levels.into_iter().chain(t.off.then(|| "none".to_string())).collect(),
        };
    }
    let key = format!("{}|{model_alias}", base_url.trim_end_matches('/'));
    if let Some(v) = REASONING_LEVELS.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return v.clone();
    }
    let url = format!("{}/props", base_url.trim_end_matches('/'));
    let req = http.get(&url).header("Authorization", format!("Bearer {}", auth_for(base_url))).send();
    let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_secs(8), req).await else {
        return Vec::new(); // network hiccup: not cached, retried next time
    };
    let levels = if resp.status().is_success() {
        let props = resp.json::<Value>().await.unwrap_or(Value::Null);
        CTX_SIZES.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), parse_ctx_size(&props));
        VISION.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), props.pointer("/modalities/vision").and_then(|v| v.as_bool()).unwrap_or(false));
        REASONING.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), parse_reasoning(&props));
        parse_reasoning_levels(&props)
    } else {
        CTX_SIZES.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), 0);
        REASONING.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), Reasoning::Unknown);
        Vec::new() // server without /props (e.g. FreeToken): remember "unknown"
    };
    REASONING_LEVELS.lock().unwrap_or_else(|e| e.into_inner()).insert(key, levels.clone());
    levels
}

fn effort_rank(level: &str) -> Option<i32> {
    Some(match level {
        "minimal" => 0,
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 4,
        "max" => 5,
        _ => return None,
    })
}

/// Maps the chat's chosen level to the nearest one the model supports (ties go to the stronger one).
/// "off" stays off; with no known levels the choice is kept.
pub fn resolve_reasoning_effort(requested: &str, levels: &[String]) -> String {
    if levels.is_empty() || matches!(requested, "off" | "none") || levels.iter().any(|l| l == requested) {
        return requested.to_string();
    }
    let want = effort_rank(requested).unwrap_or(2);
    levels
        .iter()
        .filter_map(|l| effort_rank(l).map(|r| (l, r)))
        .min_by_key(|(_, r)| ((r - want).abs(), -r))
        .map(|(l, _)| l.clone())
        .unwrap_or_else(|| levels[0].clone())
}

/// `apply_reasoning_params` that never sends a level the model's template would reject.
pub fn apply_reasoning_for_model(body: &mut Value, reasoning_effort: &str, levels: &[String]) {
    apply_reasoning_params(body, &resolve_reasoning_effort(reasoning_effort, levels));
    if levels.is_empty() {
        return;
    }
    let sent = body["reasoning_effort"].as_str().unwrap_or("").to_string();
    if !levels.contains(&sent) {
        if let Some(obj) = body.as_object_mut() {
            obj.remove("reasoning_effort");
        }
    }
}

pub fn pick_fallback_reasoning_effort(requested: &str, err_body: &str) -> Option<String> {
    let marker = "supported levels:";
    let lower = err_body.to_lowercase();
    let idx = lower.find(marker)?;
    let tail = &lower[idx + marker.len()..];
    let end = tail.find(['"', '}', '\n']).unwrap_or(tail.len());
    let supported: Vec<&str> = tail[..end]
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if supported.is_empty() {
        return None;
    }
    let preference: &[&str] = match requested {
        "off" | "none" => &["none", "minimal", "low"],
        "low" => &["low", "minimal", "medium"],
        "medium" => &["medium", "low", "high", "xhigh"],
        "high" => &["high", "xhigh", "medium", "low"],
        "xhigh" => &["xhigh", "high", "medium", "low"],
        _ => &["medium", "high", "xhigh", "low"],
    };
    for cand in preference {
        if supported.iter().any(|s| s == cand) {
            return Some((*cand).to_string());
        }
    }
    Some(supported[0].to_string())
}

fn strip_html_tags(s: &str) -> String {
    // Strip <script> and <style> blocks first
    let mut cleaned = String::with_capacity(s.len());
    // ASCII only: same length as `s`, so a position in one is valid in the other ("İ".to_lowercase() is longer)
    let lower = s.to_ascii_lowercase();
    let mut i = 0usize;
    let bytes = s.as_bytes();
    while i < bytes.len() {
        if lower[i..].starts_with("<script") {
            if let Some(end) = lower[i..].find("</script>") {
                i += end + 9;
                continue;
            }
        }
        if lower[i..].starts_with("<style") {
            if let Some(end) = lower[i..].find("</style>") {
                i += end + 8;
                continue;
            }
        }
        if let Some(ch) = s[i..].chars().next() {
            cleaned.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    let mut out = String::with_capacity(cleaned.len());
    let mut in_tag = false;
    let mut tag_buf = String::new();
    for ch in cleaned.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' => {
                in_tag = false;
                let t = tag_buf.trim().to_lowercase();
                if t.starts_with("br")
                    || t.starts_with("/p")
                    || t.starts_with("/div")
                    || t.starts_with("/li")
                    || t.starts_with("/h")
                    || t.starts_with("/tr")
                {
                    out.push(' ');
                }
            }
            _ if in_tag => {
                if tag_buf.len() < 12 {
                    tag_buf.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    out.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Decodes named and numeric HTML entities (`&amp;`, `&#8217;`, `&#x2019;`, ...).
pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        let tail = &rest[p..];
        let semi = tail.char_indices().take(12).find(|(_, c)| *c == ';').map(|(i, _)| i);
        if let Some(semi) = semi {
            let ent = &tail[1..semi];
            let named = match ent {
                "amp" => Some("&"), "lt" => Some("<"), "gt" => Some(">"), "quot" => Some("\""),
                "apos" | "rsquo" | "lsquo" => Some("'"), "nbsp" => Some(" "), "hellip" => Some("…"),
                "mdash" => Some("—"), "ndash" => Some("–"), "laquo" => Some("«"), "raquo" => Some("»"),
                "ldquo" | "rdquo" => Some("\""), "egrave" => Some("è"), "eacute" => Some("é"), "agrave" => Some("à"),
                "ograve" => Some("ò"), "ugrave" => Some("ù"), "igrave" => Some("ì"), "Egrave" => Some("È"),
                "euro" => Some("€"), "copy" => Some("©"), "middot" => Some("·"),
                _ => None,
            };
            let rep: Option<String> = named.map(|x| x.to_string()).or_else(|| {
                let num = ent.strip_prefix('#')?;
                let code = if let Some(h) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                    u32::from_str_radix(h, 16).ok()?
                } else {
                    num.parse::<u32>().ok()?
                };
                char::from_u32(code).map(|c| c.to_string())
            });
            if let Some(r) = rep {
                out.push_str(&r);
                rest = &tail[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &tail[1..];
    }
    out.push_str(rest);
    out
}

fn tag_at(lower: &[u8], i: usize, name: &str) -> bool {
    let n = name.as_bytes();
    lower.len() > i + 1 + n.len()
        && lower[i] == b'<'
        && &lower[i + 1..i + 1 + n.len()] == n
        && matches!(lower[i + 1 + n.len()], b'>' | b' ' | b'\n' | b'\t' | b'\r' | b'/')
}

/// HTML fragment -> plain text keeping paragraph and list structure.
fn html_to_text(s: &str) -> String {
    const BLOCK: &[&str] = &[
        "p", "div", "li", "h1", "h2", "h3", "h4", "h5", "h6", "tr", "br", "section", "article", "ul", "ol",
        "table", "blockquote", "pre", "dd", "dt", "hr", "td", "th",
    ];
    let mut out = String::with_capacity(s.len() / 2);
    let mut in_tag = false;
    let mut tag = String::new();
    for ch in s.chars() {
        if in_tag {
            if ch == '>' {
                in_tag = false;
                let closing = tag.starts_with('/');
                let name = tag
                    .trim_start_matches('/')
                    .split(|c: char| c.is_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if BLOCK.contains(&name.as_str()) {
                    out.push(if matches!(name.as_str(), "td" | "th") { ' ' } else { '\n' });
                    if name == "li" && !closing {
                        out.push_str("- ");
                    }
                }
            } else if tag.len() < 16 {
                tag.push(ch);
            }
        } else if ch == '<' {
            in_tag = true;
            tag.clear();
        } else {
            out.push(ch);
        }
    }
    let decoded = decode_entities(&out);
    let mut lines: Vec<String> = Vec::new();
    for l in decoded.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() || l == "-" {
            continue;
        }
        lines.push(l);
    }
    lines.join("\n")
}

/// Readable text of a web page as (title, text): uses `dom_smoothie` (MIT Rust port of Mozilla
/// Readability) first to strip navigation, cookie banners, sidebars and boilerplate cleanly,
/// with a lightweight HTML fallback for small fragments or non-article pages.
pub fn extract_readable(html: &str) -> (String, String) {
    if html.len() >= 180 {
        if let Ok(mut reader) = dom_smoothie::Readability::new(html, None, None) {
            if let Ok(article) = reader.parse() {
                let clean = html_to_text(article.content.as_ref());
                if clean.chars().count() >= 180 {
                    let title = decode_entities(&article.title)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    return (title, clean);
                }
            }
        }
    }
    const DROP: &[&str] = &[
        "head", "script", "style", "noscript", "svg", "nav", "header", "footer", "aside", "form", "iframe",
        "template", "button", "select", "dialog",
    ];
    let title = {
        let lower = html.to_ascii_lowercase();
        lower
            .find("<title")
            .and_then(|a| lower[a..].find('>').map(|g| a + g + 1))
            .and_then(|a| lower[a..].find("</title>").map(|b| (a, a + b)))
            .map(|(a, b)| decode_entities(&html[a..b]).split_whitespace().collect::<Vec<_>>().join(" "))
            .unwrap_or_default()
    };
    let lower = html.to_ascii_lowercase();
    let lb = lower.as_bytes();
    let mut cleaned = String::with_capacity(html.len());
    let (mut i, mut copy_from) = (0usize, 0usize);
    while i < lb.len() {
        if lb[i] == b'<' {
            if lower[i..].starts_with("<!--") {
                if let Some(e) = lower[i..].find("-->") {
                    cleaned.push_str(&html[copy_from..i]);
                    i += e + 3;
                    copy_from = i;
                    continue;
                }
            }
            if let Some(t) = DROP.iter().find(|t| tag_at(lb, i, t)) {
                let close = format!("</{t}");
                if let Some(e) = lower[i..].find(&close) {
                    let end = lower[i + e..].find('>').map(|g| i + e + g + 1).unwrap_or(lb.len());
                    cleaned.push_str(&html[copy_from..i]);
                    i = end;
                    copy_from = i;
                    continue;
                }
            }
        }
        i += 1;
    }
    cleaned.push_str(&html[copy_from..]);
    let cl = cleaned.to_ascii_lowercase();
    let region = ["article", "main"].iter().find_map(|t| {
        let a = cl.find(&format!("<{t}"))?;
        let b = cl.rfind(&format!("</{t}>"))?;
        (b > a).then(|| html_to_text(&cleaned[a..b]))
    });
    let text = match region {
        Some(t) if t.chars().count() >= 400 => t,
        _ => html_to_text(&cleaned),
    };
    (title, text)
}

/// Pages worth opening automatically after a search (Google News / Brave redirects, videos and PDFs are not).
fn readable_candidate(s: &WebSource) -> bool {
    let u = s.url.to_ascii_lowercase();
    !(u.contains("news.google.com") || u.contains("search.brave.com") || u.contains("youtube.com")
        || u.contains("youtu.be") || u.ends_with(".pdf"))
}

fn domain_of(raw_url: &str) -> String {
    url::Url::parse(raw_url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string()))
        .unwrap_or_else(|| "web".into())
}

fn extract_xml_tag(block: &str, tag: &str) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    if let Some(a) = block.find(&open) {
        let rest = &block[a + open.len()..];
        if let Some(b) = rest.find(&close) {
            let raw = rest[..b]
                .trim()
                .trim_start_matches("<![CDATA[")
                .trim_end_matches("]]>");
            return strip_html_tags(raw);
        }
    }
    String::new()
}

/// Scans past an HTML opening tag respecting quoted attribute values (which may contain `>`).
fn find_tag_close_gt(s: &str) -> Option<usize> {
    let mut in_quote: Option<u8> = None;
    for (idx, &b) in s.as_bytes().iter().enumerate() {
        match in_quote {
            Some(q) if b == q => in_quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => in_quote = Some(b),
            None if b == b'>' => return Some(idx),
            None => {}
        }
    }
    None
}

/// Parses Brave Search HTML (`data-type="web"` blocks) into rich `WebSource` objects with real domains & fresh snippets.
pub fn parse_brave_search_html(html: &str, limit: usize) -> Vec<WebSource> {
    let mut out = Vec::new();
    for raw_block in html.split("data-type=\"web\"").skip(1) {
        if out.len() >= limit {
            break;
        }
        let end_cap = raw_block
            .char_indices()
            .nth(4500)
            .map(|(i, _)| i)
            .unwrap_or(raw_block.len());
        let blk = &raw_block[..end_cap];

        // 1. Extract href from first <a href="...">
        let href = blk
            .find("<a href=\"")
            .and_then(|p| {
                let tail = &blk[p + 9..];
                tail.find('"').map(|e| &tail[..e])
            })
            .unwrap_or("");
        if href.is_empty() {
            continue;
        }
        let link = if href.starts_with('/') {
            format!("https://search.brave.com{href}")
        } else if href.starts_with("http://") || href.starts_with("https://") {
            href.to_string()
        } else {
            continue;
        };

        // 2. Extract real displayed domain from <cite ...>...</cite>
        let domain = blk
            .find("<cite")
            .and_then(|p| {
                let tail = &blk[p..];
                let gt = find_tag_close_gt(tail)?;
                let inner = &tail[gt + 1..];
                let close = inner.find("</cite>")?;
                let cleaned = strip_html_tags(&inner[..close]);
                let no_proto = cleaned
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .trim_start_matches("www.");
                let dom = no_proto
                    .split(|c: char| c.is_whitespace() || c == '›' || c == '/')
                    .next()
                    .unwrap_or("")
                    .trim();
                if dom.is_empty() { None } else { Some(dom.to_string()) }
            })
            .unwrap_or_else(|| domain_of(&link));

        // Brave hides the target behind /go/ redirects: rebuild it from the displayed URL
        // ("https://github.com › ggml-org › llama.cpp › releases"), which is what the user sees anyway.
        let link = if link.contains("search.brave.com/go/") {
            blk.find("<cite")
                .and_then(|p| {
                    let tail = &blk[p..];
                    let gt = find_tag_close_gt(tail)?;
                    let inner = &tail[gt + 1..];
                    let close = inner.find("</cite>")?;
                    let shown = decode_entities(&strip_html_tags(&inner[..close]));
                    let parts: Vec<&str> = shown.split('›').map(|x| x.trim()).filter(|x| !x.is_empty()).collect();
                    let host = parts.first()?.trim_end_matches('/');
                    let host = if host.starts_with("http") { host.to_string() } else { format!("https://{host}") };
                    // a path segment cut with "..." can't be trusted: stop at the host + clean segments
                    let path: Vec<&str> = parts[1..].iter().take_while(|x| !x.contains('…') && !x.contains("...") && !x.contains(' ')).copied().collect();
                    let u = if path.is_empty() { host } else { format!("{host}/{}", path.join("/")) };
                    url::Url::parse(&u).ok().map(|x| x.to_string())
                })
                .unwrap_or(link)
        } else {
            link
        };

        // 3. Extract title from search-snippet-title
        let title = blk
            .find("search-snippet-title")
            .and_then(|p| {
                let tag_start = blk[..p].rfind('<').unwrap_or(p);
                let tail = &blk[tag_start..];
                let gt = find_tag_close_gt(tail)?;
                let inner = &tail[gt + 1..];
                let close = inner.find("</div>")?;
                let t = strip_html_tags(&inner[..close]);
                if t.is_empty() { None } else { Some(t) }
            })
            .unwrap_or_default();

        if title.is_empty() {
            continue;
        }

        // 4. Extract snippet from content desktop-default-regular
        let snippet = blk
            .find("content desktop-default-regular")
            .and_then(|p| {
                let tag_start = blk[..p].rfind('<').unwrap_or(p);
                let tail = &blk[tag_start..];
                let gt = find_tag_close_gt(tail)?;
                let inner = &tail[gt + 1..];
                let close = inner.find("</div>")?;
                let s = strip_html_tags(&inner[..close]);
                if s.is_empty() {
                    None
                } else {
                    Some(s.chars().take(320).collect::<String>())
                }
            })
            .unwrap_or_default();

        out.push(WebSource {
            title,
            url: link,
            domain,
            snippet,
        });
    }
    out
}

/// Parses Google News RSS `<item>` entries into full `WebSource` objects.
pub fn parse_rss_sources(xml: &str, limit: usize) -> Vec<WebSource> {
    let mut out = Vec::new();
    let mut cursor = xml;
    while out.len() < limit {
        let Some(i_start) = cursor.find("<item>") else {
            break;
        };
        let after_item = &cursor[i_start + 6..];
        let Some(i_end) = after_item.find("</item>") else {
            break;
        };
        let block = &after_item[..i_end];
        let title = extract_xml_tag(block, "title");
        let mut link = extract_xml_tag(block, "link");
        // Unwrap Bing News RSS redirect links (`bing.com/news/apiclick.aspx?...&url=<real_url>`)
        if link.contains("bing.com/news/apiclick.aspx") {
            if let Ok(parsed_u) = url::Url::parse(&link) {
                if let Some((_, real_u)) = parsed_u.query_pairs().find(|(k, _)| k == "url") {
                    if real_u.starts_with("http://") || real_u.starts_with("https://") {
                        link = real_u.into_owned();
                    }
                }
            }
        }
        let desc = extract_xml_tag(block, "description");
        let pub_date = extract_xml_tag(block, "pubDate");
        let mut domain = domain_of(&link);
        if domain.contains("news.google.com") {
            if let Some(sp) = block.find("<source") {
                let srest = &block[sp..];
                if let Some(gt) = srest.find('>') {
                    if let Some(sc) = srest[gt + 1..].find("</source>") {
                        let pub_name = strip_html_tags(&srest[gt + 1..gt + 1 + sc]);
                        if !pub_name.is_empty() {
                            domain = pub_name;
                        }
                    }
                }
            }
        }
        if !title.is_empty() && !link.is_empty() {
            let snippet = if !desc.is_empty() && !desc.contains("news.google.com") {
                desc.chars().take(280).collect()
            } else if !pub_date.is_empty() {
                format!("Pubblicato: {pub_date}")
            } else {
                String::new()
            };
            out.push(WebSource {
                title,
                url: link,
                domain,
                snippet,
            });
        }
        cursor = &after_item[i_end + 7..];
    }
    out
}

/// Kept for compatibility with existing unit tests.
pub fn parse_google_news_rss(xml: &str, limit: usize) -> Vec<(String, String)> {
    parse_rss_sources(xml, limit)
        .into_iter()
        .map(|s| (s.title, s.snippet))
        .collect()
}

pub fn parse_wikipedia_sources(body: &str, lang: &str, limit: usize) -> Vec<WebSource> {
    let Ok(j) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = j
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(|s| s.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .take(limit)
        .filter_map(|item| {
            let title = item.get("title").and_then(|v| v.as_str())?.trim().to_string();
            let snippet = strip_html_tags(
                item.get("snippet").and_then(|v| v.as_str()).unwrap_or(""),
            );
            if title.is_empty() {
                None
            } else {
                let slug = title.replace(' ', "_");
                let encoded = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect::<String>();
                Some(WebSource {
                    title: format!("Wikipedia: {title}"),
                    url: format!("https://{lang}.wikipedia.org/wiki/{encoded}"),
                    domain: format!("{lang}.wikipedia.org"),
                    snippet,
                })
            }
        })
        .collect()
}

pub fn parse_wikipedia_json(body: &str, limit: usize) -> Vec<(String, String)> {
    parse_wikipedia_sources(body, "it", limit)
        .into_iter()
        .map(|s| (s.title, s.snippet))
        .collect()
}

pub fn parse_hn_algolia_sources(body: &str, limit: usize) -> Vec<WebSource> {
    let Ok(j) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(hits) = j.get("hits").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    hits.iter()
        .filter_map(|h| {
            let title = h.get("title").and_then(|v| v.as_str())?.trim().to_string();
            if title.is_empty() {
                return None;
            }
            let obj_id = h.get("objectID").and_then(|v| v.as_str()).unwrap_or("");
            let url = h
                .get("url")
                .and_then(|v| v.as_str())
                .filter(|u| !u.is_empty())
                .map(|u| u.to_string())
                .unwrap_or_else(|| format!("https://news.ycombinator.com/item?id={obj_id}"));
            let pts = h.get("points").and_then(|v| v.as_u64()).unwrap_or(0);
            let comments = h.get("num_comments").and_then(|v| v.as_u64()).unwrap_or(0);
            let created = h
                .get("created_at")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .chars()
                .take(10)
                .collect::<String>();
            let domain = domain_of(&url);
            Some(WebSource {
                title,
                url,
                domain,
                snippet: format!("Hacker News ({created}) · {pts} punti · {comments} commenti"),
            })
        })
        .take(limit)
        .collect()
}

/// Parses DuckDuckGo Lite HTML results as a free no-API-key fallback search engine.
pub fn parse_ddg_lite_html(html: &str, limit: usize) -> Vec<WebSource> {
    let Ok(anchor_re) = regex::Regex::new(r#"(?is)<a\s+([^>]+)>(.*?)</a>"#) else {
        return Vec::new();
    };
    let Ok(href_re) = regex::Regex::new(r#"(?is)href=["']([^"']+)["']"#) else {
        return Vec::new();
    };
    let snip_re = regex::Regex::new(r#"(?is)<td[^>]+class=["'][^"']*result-snippet[^"']*["'][^>]*>(.*?)</td>"#).ok();
    let snippets: Vec<String> = snip_re
        .as_ref()
        .map(|re| {
            re.captures_iter(html)
                .map(|c| strip_html_tags(&c[1]).split_whitespace().collect::<Vec<_>>().join(" "))
                .collect()
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut idx = 0usize;
    for cap in anchor_re.captures_iter(html) {
        let attrs = &cap[1];
        if !attrs.to_ascii_lowercase().contains("result-link") {
            continue;
        }
        let Some(hcap) = href_re.captures(attrs) else { continue };
        let raw_href = decode_entities(&hcap[1]);
        let url = if raw_href.contains("uddg=") {
            url::Url::parse(&if raw_href.starts_with("//") { format!("https:{raw_href}") } else { raw_href.clone() })
                .ok()
                .and_then(|u| u.query_pairs().find(|(k, _)| k == "uddg").map(|(_, v)| v.into_owned()))
                .unwrap_or(raw_href)
        } else {
            raw_href
        };
        let snippet = snippets.get(idx).cloned().unwrap_or_default();
        idx += 1;
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let title = strip_html_tags(&cap[2]).split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            continue;
        }
        out.push(WebSource {
            domain: domain_of(&url),
            title,
            url,
            snippet: snippet.chars().take(320).collect(),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Parses arXiv Atom XML entries for `academic` focus searches (Perplexica-style).
pub fn parse_arxiv_xml(xml: &str, limit: usize) -> Vec<WebSource> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(a) = rest.find("<entry>") {
        rest = &rest[a + 7..];
        let Some(b) = rest.find("</entry>") else { break };
        let block = &rest[..b];
        rest = &rest[b + 8..];
        let title = extract_xml_tag(block, "title").split_whitespace().collect::<Vec<_>>().join(" ");
        let id = extract_xml_tag(block, "id").trim().to_string();
        let summary = extract_xml_tag(block, "summary").split_whitespace().collect::<Vec<_>>().join(" ");
        let published: String = extract_xml_tag(block, "published").chars().take(10).collect();
        if title.is_empty() || !id.starts_with("http") {
            continue;
        }
        out.push(WebSource {
            title,
            url: id.clone(),
            domain: "arxiv.org".into(),
            snippet: format!("arXiv ({published}) · {}", summary.chars().take(340).collect::<String>()),
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// Parses OpenAlex Works JSON (free scholarly API, no key needed) for `academic` focus.
pub fn parse_openalex_json(body: &str, limit: usize) -> Vec<WebSource> {
    let Ok(j) = serde_json::from_str::<Value>(body) else { return Vec::new() };
    let Some(arr) = j.get("results").and_then(|v| v.as_array()) else { return Vec::new() };
    arr.iter()
        .filter_map(|w| {
            let title = w.get("display_name").and_then(|v| v.as_str())?.trim().to_string();
            let url = w
                .get("primary_location")
                .and_then(|l| l.get("landing_page_url"))
                .and_then(|v| v.as_str())
                .or_else(|| w.get("doi").and_then(|v| v.as_str()))
                .or_else(|| w.get("id").and_then(|v| v.as_str()))?
                .to_string();
            if !url.starts_with("http") {
                return None;
            }
            let year = w.get("publication_year").and_then(|v| v.as_i64()).unwrap_or(0);
            let cited = w.get("cited_by_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let venue = w
                .get("primary_location")
                .and_then(|l| l.get("source"))
                .and_then(|s| s.get("display_name"))
                .and_then(|v| v.as_str())
                .unwrap_or("OpenAlex");
            Some(WebSource {
                domain: domain_of(&url),
                title,
                url,
                snippet: format!("{venue} ({year}) · {cited} citazioni"),
            })
        })
        .take(limit)
        .collect()
}

/// Parses GitHub Repositories search JSON for `coding` focus (Perplexica-style).
pub fn parse_github_repos_json(body: &str, limit: usize) -> Vec<WebSource> {
    let Ok(j) = serde_json::from_str::<Value>(body) else { return Vec::new() };
    let Some(arr) = j.get("items").and_then(|v| v.as_array()) else { return Vec::new() };
    arr.iter()
        .filter_map(|r| {
            let name = r.get("full_name").and_then(|v| v.as_str())?.to_string();
            let url = r.get("html_url").and_then(|v| v.as_str())?.to_string();
            let stars = r.get("stargazers_count").and_then(|v| v.as_u64()).unwrap_or(0);
            let lang = r.get("language").and_then(|v| v.as_str()).unwrap_or("");
            let lic = r.get("license").and_then(|l| l.get("spdx_id")).and_then(|v| v.as_str()).unwrap_or("");
            let desc = r.get("description").and_then(|v| v.as_str()).unwrap_or("");
            let mut meta = format!("{stars}★");
            if !lang.is_empty() { meta.push_str(&format!(" · {lang}")); }
            if !lic.is_empty() && lic != "NOASSERTION" { meta.push_str(&format!(" · {lic}")); }
            Some(WebSource {
                title: name,
                url,
                domain: "github.com".into(),
                snippet: format!("{meta} — {}", desc.chars().take(260).collect::<String>()),
            })
        })
        .take(limit)
        .collect()
}

/// Reranks search hits by query-term relevance while enforcing domain diversity (Perplexica-style).
pub fn rerank_sources(query: &str, sources: Vec<WebSource>, limit: usize) -> Vec<WebSource> {
    let terms: Vec<String> = query
        .to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !matches!(*w, "the" | "and" | "for" | "con" | "per" | "una" | "che" | "come" | "del" | "della" | "site"))
        .map(String::from)
        .collect();
    let mut scored: Vec<(i32, usize, WebSource)> = sources
        .into_iter()
        .enumerate()
        .map(|(idx, s)| {
            let tl = s.title.to_lowercase();
            let sl = s.snippet.to_lowercase();
            let mut score: i32 = 100 - (idx.min(30) as i32) * 2;
            for t in &terms {
                if tl.contains(t) { score += 18; }
                if sl.contains(t) { score += 7; }
            }
            if readable_candidate(&s) { score += 8; }
            if s.url.contains("news.google.com/rss/articles/") { score -= 25; }
            if s.snippet.len() > 80 { score += 5; }
            (score, idx, s)
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut out = Vec::new();
    let mut per_domain: HashMap<String, usize> = HashMap::new();
    for (_, _, s) in scored {
        let cnt = per_domain.entry(s.domain.clone()).or_insert(0);
        if *cnt >= 2 {
            continue;
        }
        *cnt += 1;
        out.push(s);
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct ParsedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

/// Detects inline `<tool_use>{...}</tool_use>` or `<tool_call>{...}</tool_call>` blocks
/// emitted by models in plain text, returning `(cleaned_text, parsed_calls)`.
pub fn extract_xml_tool_calls(text: &str) -> (String, Vec<ParsedToolCall>) {
    let mut calls = Vec::new();
    let mut cleaned = text.to_string();
    for (open_tag, close_tag) in [
        ("<tool_use>", "</tool_use>"),
        ("<tool_call>", "</tool_call>"),
    ] {
        while let Some(a) = cleaned.find(open_tag) {
            let rest = &cleaned[a + open_tag.len()..];
            let Some(b) = rest.find(close_tag) else {
                break;
            };
            let inner = rest[..b].trim();
            if let Ok(j) = serde_json::from_str::<Value>(inner) {
                if let Some(name) = j.get("name").and_then(|v| v.as_str()) {
                    let args = j.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    calls.push(ParsedToolCall {
                        id: format!("xml_{}", calls.len() + 1),
                        name: name.to_string(),
                        arguments: args,
                    });
                }
            }
            cleaned.replace_range(a..a + open_tag.len() + b + close_tag.len(), "");
        }
    }
    (cleaned.trim().to_string(), calls)
}

/// Removes complete `<tool_use>...</tool_use>` / `<tool_call>...</tool_call>` blocks
/// AND hides an unclosed trailing `<tool_use>` / `<tool_call>` tag during streaming,
/// while preserving all normal text before AND after tool tags.
/// Python-like literal ("x", 'x', """x""", [..], {..}, numbers, True/False/None) -> JSON.
fn parse_py_literal(src: &[char], i: &mut usize) -> Option<Value> {
    let skip_ws = |i: &mut usize| {
        while *i < src.len() && src[*i].is_whitespace() {
            *i += 1;
        }
    };
    skip_ws(i);
    let c = *src.get(*i)?;
    match c {
        '"' | '\'' => {
            let triple = src.len() >= *i + 3 && src[*i + 1] == c && src[*i + 2] == c;
            *i += if triple { 3 } else { 1 };
            let mut out = String::new();
            while *i < src.len() {
                let ch = src[*i];
                if ch == '\\' && *i + 1 < src.len() {
                    let n = src[*i + 1];
                    out.push(match n { 'n' => '\n', 't' => '\t', 'r' => '\r', other => other });
                    *i += 2;
                    continue;
                }
                if ch == c && (!triple || (src.len() >= *i + 3 && src[*i + 1] == c && src[*i + 2] == c)) {
                    *i += if triple { 3 } else { 1 };
                    return Some(Value::String(out));
                }
                out.push(ch);
                *i += 1;
            }
            None
        }
        '[' | '(' => {
            let close = if c == '[' { ']' } else { ')' };
            *i += 1;
            let mut arr = Vec::new();
            loop {
                skip_ws(i);
                if *src.get(*i)? == close {
                    *i += 1;
                    return Some(Value::Array(arr));
                }
                arr.push(parse_py_literal(src, i)?);
                skip_ws(i);
                if *src.get(*i)? == ',' {
                    *i += 1;
                }
            }
        }
        '{' => {
            *i += 1;
            let mut map = serde_json::Map::new();
            loop {
                skip_ws(i);
                if *src.get(*i)? == '}' {
                    *i += 1;
                    return Some(Value::Object(map));
                }
                let k = parse_py_literal(src, i)?;
                skip_ws(i);
                if *src.get(*i)? != ':' {
                    return None;
                }
                *i += 1;
                let v = parse_py_literal(src, i)?;
                map.insert(k.as_str().map(|x| x.to_string()).unwrap_or_else(|| k.to_string()), v);
                skip_ws(i);
                if *src.get(*i)? == ',' {
                    *i += 1;
                }
            }
        }
        _ => {
            let start = *i;
            while *i < src.len() && (src[*i].is_alphanumeric() || "_.-+".contains(src[*i])) {
                *i += 1;
            }
            let word: String = src[start..*i].iter().collect();
            match word.as_str() {
                "True" | "true" => Some(Value::Bool(true)),
                "False" | "false" => Some(Value::Bool(false)),
                "None" | "null" => Some(Value::Null),
                w => serde_json::from_str::<Value>(w).ok(),
            }
        }
    }
}

/// `web_search(queries=["a", "b"])` or `fetch_url("https://...")` -> (name, arguments).
fn parse_py_call(text: &str, known: &[&str]) -> Option<(String, Value)> {
    let t = text.trim().trim_start_matches('[').trim_end_matches(']').trim();
    let t = t.strip_prefix("print(").and_then(|x| x.strip_suffix(')')).unwrap_or(t).trim();
    let open = t.find('(')?;
    let name = t[..open].trim().rsplit('.').next()?.to_string();
    if !known.contains(&name.as_str()) {
        return None;
    }
    let chars: Vec<char> = t[open + 1..].chars().collect();
    let mut i = 0usize;
    let mut args = serde_json::Map::new();
    let first_param = match name.as_str() {
        "web_search" | "web_guidance" => "query",
        "fetch_url" => "url",
        "run_shell" => "command",
        "extract_zip" => "zip_path",
        _ => "path",
    };
    let mut positional = 0;
    loop {
        while i < chars.len() && (chars[i].is_whitespace() || chars[i] == ',') {
            i += 1;
        }
        if i >= chars.len() || chars[i] == ')' {
            break;
        }
        // keyword argument?
        let mut j = i;
        while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
            j += 1;
        }
        let mut k = j;
        while k < chars.len() && chars[k].is_whitespace() {
            k += 1;
        }
        if j > i && k < chars.len() && chars[k] == '=' && chars.get(k + 1) != Some(&'=') {
            let key: String = chars[i..j].iter().collect();
            i = k + 1;
            let v = parse_py_literal(&chars, &mut i)?;
            args.insert(key, v);
        } else {
            let v = parse_py_literal(&chars, &mut i)?;
            let key = if positional == 0 { first_param.to_string() } else { format!("arg{positional}") };
            positional += 1;
            args.insert(key, v);
        }
    }
    Some((name, Value::Object(args)))
}

/// Shell-like form `list_files /home/x` or `web_search llama.cpp news` -> first parameter of the tool.
fn parse_command_call(line: &str, known: &[&str]) -> Option<(String, Value)> {
    let t = line.trim().trim_start_matches('$').trim();
    let (name, rest) = t.split_once(char::is_whitespace)?;
    if !known.contains(&name) || name == "write_file" || name == "edit_file" {
        return None;
    }
    let arg = rest.trim().trim_matches(|c| c == '"' || c == '\'');
    if arg.is_empty() {
        return None;
    }
    let key = match name {
        "web_search" | "web_guidance" => "query",
        "fetch_url" => "url",
        "run_shell" => "command",
        "extract_zip" => "zip_path",
        _ => "path",
    };
    Some((name.to_string(), json!({ key: arg })))
}

/// Tool calls written as text by models whose chat template has no native tool calling (Gemma's
/// ```tool_code``` blocks, JSON blocks, `<tool_call>` tags, Llama-style `[fn(...)]`). Only names of
/// tools really offered are accepted, so ordinary code in an answer is never executed.
pub fn extract_text_tool_calls(text: &str, known: &[&str]) -> (String, Vec<ParsedToolCall>) {
    let (mut cleaned, mut calls) = extract_xml_tool_calls(text);
    let mut out = String::new();
    let mut rest = cleaned.as_str();
    while let Some(a) = rest.find("```") {
        let after = &rest[a + 3..];
        let Some(b) = after.find("```") else { break };
        let block = &after[..b];
        let (lang, body) = match block.find('\n') {
            Some(nl) => (block[..nl].trim().to_ascii_lowercase(), &block[nl + 1..]),
            None => (String::new(), block),
        };
        let mut found = false;
        // "web_search\nqueries = [...]\n" (name alone on the first line, then key = value lines)
        let body_owned;
        let body = {
            let lines: Vec<&str> = body.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
            let head = lines.first().map(|l| l.trim_end_matches([':', '(']).trim()).unwrap_or("");
            if lines.len() >= 2 && known.contains(&head) && lines[1..].iter().all(|l| l.contains('=') || l.starts_with(')')) {
                body_owned = format!("{head}({})", lines[1..].iter().filter(|l| !l.starts_with(')')).map(|l| l.trim_end_matches(',')).collect::<Vec<_>>().join(", "));
                body_owned.as_str()
            } else {
                body
            }
        };
        if matches!(lang.as_str(), "tool_code" | "tool_call" | "tool" | "python" | "py" | "json" | "") {
            for chunk in body.split('\n').map(|l| l.trim()).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n").split("\n\n") {
                let chunk = chunk.trim();
                if let Ok(j) = serde_json::from_str::<Value>(chunk) {
                    let j = j.get("tool_call").cloned().unwrap_or(j);
                    if let Some(name) = j.get("name").and_then(|v| v.as_str()).filter(|n| known.contains(n)) {
                        let args = j.get("arguments").or_else(|| j.get("parameters")).cloned().unwrap_or_else(|| json!({}));
                        let args = match args { Value::String(s) => serde_json::from_str(&s).unwrap_or(json!({})), a => a };
                        calls.push(ParsedToolCall { id: format!("txt_{}", calls.len() + 1), name: name.to_string(), arguments: args });
                        found = true;
                    }
                } else {
                    for line in chunk.lines() {
                        if let Some((name, args)) = parse_py_call(line, known).or_else(|| parse_command_call(line, known)) {
                            calls.push(ParsedToolCall { id: format!("txt_{}", calls.len() + 1), name, arguments: args });
                            found = true;
                        }
                    }
                }
            }
        }
        out.push_str(&rest[..a]);
        if !found {
            out.push_str(&rest[a..a + 3 + b + 3]);
        }
        rest = &after[b + 3..];
    }
    out.push_str(rest);
    // a whole answer that is just `[web_search(...)]` / a bare call line (Llama 3.x pythonic style)
    if calls.is_empty() {
        let t = out.trim();
        if t.lines().count() <= 4 {
            for line in t.lines() {
                if let Some((name, args)) = parse_py_call(line, known) {
                    calls.push(ParsedToolCall { id: format!("txt_{}", calls.len() + 1), name, arguments: args });
                }
            }
            if !calls.is_empty() {
                out.clear();
            }
        }
    }
    cleaned = out.trim().to_string();
    (cleaned, calls)
}

pub fn strip_tool_xml_for_display(text: &str) -> String {
    let (mut cleaned, _) = extract_xml_tool_calls(text);
    for open_tag in ["<tool_use>", "<tool_call>"] {
        if let Some(pos) = cleaned.find(open_tag) {
            cleaned.truncate(pos);
        }
    }
    cleaned.trim().to_string()
}

fn tool_definitions(web_search: bool, agent_mode: bool) -> Value {
    let mut defs: Vec<Value> = Vec::new();
    if web_search {
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "web_search",
                "description": "Cerca sul web in tempo reale (Brave, DuckDuckGo, Google News, Hacker News, Wikipedia, arXiv/OpenAlex, GitHub) e LEGGE automaticamente le pagine migliori. Passa 2-4 query diverse in `queries` e opzionalmente `focus` ('all', 'academic', 'coding', 'social', 'news'). Restituisce fonti numerate [n] con estratti da citare.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "queries": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Da 1 a 4 query brevi e diverse tra loro che coprono l'argomento"
                        },
                        "query": {
                            "type": "string",
                            "description": "Una singola query (alternativa a `queries`)"
                        },
                        "focus": {
                            "type": "string",
                            "enum": ["all", "academic", "coding", "social", "news"],
                            "description": "Focus di ricerca: all (generale), academic (arXiv/OpenAlex/paper), coding (GitHub/docs/HN), social (Reddit/HN/discussioni), news (notizie)"
                        }
                    }
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "fetch_url",
                "description": "Apre e legge per intero il testo di una pagina web (modalità lettura: senza menu e pubblicità). Usalo per approfondire una fonte o leggere un link dato dall'utente.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "URL completo http:// o https:// della pagina da leggere"
                        }
                    },
                    "required": ["url"]
                }
            }
        }));
    }
    if agent_mode {
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "web_guidance",
                "description": "Modern Web Guidance di Google Chrome: buone pratiche aggiornate per HTML, CSS e JavaScript lato client (dialog, tabelle, form, dark mode, accessibilità, prestazioni, sicurezza...). Con `query` (2-5 parole in inglese, es. \"light dismiss dialog\") cerca le guide; con `id` (anche più id separati da virgola) legge la guida intera.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "Ricerca breve in inglese sul componente o la funzione web" },
                        "id": { "type": "string", "description": "Id della guida da leggere, preso dai risultati della ricerca" }
                    }
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "list_files",
                "description": "Elenca file e cartelle nella workspace attiva o in un percorso locale.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Percorso relativo alla workspace (es. '.' o 'progetto') oppure percorso assoluto"
                        }
                    },
                    "required": ["path"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "read_file",
                "description": "Apre e legge QUALSIASI file o documento: Word (.docx), Excel (.xlsx), PowerPoint (.pptx), LibreOffice (.odt/.ods/.odp), PDF (.pdf), archivi ZIP (.zip), RTF e qualsiasi file di testo o codice. Per file lunghi di codice usa `start_line` e `end_line` (1-based) per leggere solo le righe necessarie con numerazione.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Percorso del file da aprire e leggere"
                        },
                        "start_line": {
                            "type": "integer",
                            "description": "Opzionale: prima riga (1-based) da leggere per file di testo/codice"
                        },
                        "end_line": {
                            "type": "integer",
                            "description": "Opzionale: ultima riga (1-based, inclusiva) da leggere"
                        }
                    },
                    "required": ["path"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "grep_search",
                "description": "Cerca una parola o regex in tutti i file del progetto/cartella (salta automaticamente .git, node_modules, target, binari) restituendo `file:riga: testo`. Usalo prima di read_file per trovare subito funzioni, simboli o stringhe.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "Testo o espressione regolare da cercare" },
                        "path": { "type": "string", "description": "Cartella o file in cui cercare (default '.')" },
                        "include": { "type": "string", "description": "Glob opzionale per filtrare i file (es. '*.rs' o '*.{ts,js}')" },
                        "case_insensitive": { "type": "boolean", "description": "Ignora maiuscole/minuscole (default true)" }
                    },
                    "required": ["pattern"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "glob_files",
                "description": "Trova rapidamente file per pattern glob (es. '**/*.rs', 'src/**/*.js', '*.docx') saltando cartelle di build/dipendenze.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "pattern": { "type": "string", "description": "Pattern glob (es. '**/*.py', '*.md')" },
                        "path": { "type": "string", "description": "Cartella di partenza (default '.')" }
                    },
                    "required": ["pattern"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "memory_save",
                "description": "Salva un fatto o preferenza duratura dell'utente nella memoria persistente sincronizzata tra PC e Android (es. stack preferito, regole di progetto, preferenze). Usalo quando l'utente dice 'ricordati che...' o condivide una preferenza stabile.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "text": { "type": "string", "description": "Nota concisa e chiara da ricordare" },
                        "category": { "type": "string", "description": "Categoria breve opzionale (es. preferenze, progetto, stile)" }
                    },
                    "required": ["text"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "memory_delete",
                "description": "Rimuove una nota dalla memoria persistente dell'utente quando chiede di dimenticarla o non è più valida.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "query": { "type": "string", "description": "ID o testo contenuto nella memoria da eliminare" }
                    },
                    "required": ["query"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "write_file",
                "description": "Crea o sovrascrive un file nella workspace. Se il nome finisce in `.docx`, genera un vero documento Microsoft Word (.docx) formattato (supporta titoli #, ##, ###, elenchi - e **grassetto**)! Supporta anche .txt, .md, .py, .rs, .js, .html, .json, .csv, ecc.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Percorso del file da creare o salvare (es. 'relazione.docx' o 'script.py')"
                        },
                        "content": {
                            "type": "string",
                            "description": "Contenuto completo del file (o testo/Markdown per generare un .docx Word)"
                        }
                    },
                    "required": ["path", "content"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "edit_file",
                "description": "Modifica chirurgicamente un file di testo/codice OPPURE un documento Microsoft Word (.docx) esistente sostituendo `find` con `replace`. `find` deve comparire una volta sola: se compare più volte non cambia nulla e te lo dice. Per più modifiche allo stesso file usa `edits` in una sola chiamata (o tutte o nessuna).",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Percorso del file o documento .docx da modificare"
                        },
                        "find": {
                            "type": "string",
                            "description": "Testo esatto esistente da sostituire"
                        },
                        "replace": {
                            "type": "string",
                            "description": "Nuovo testo sostitutivo"
                        },
                        "replace_all": {
                            "type": "boolean",
                            "description": "true = sostituisce tutte le occorrenze di `find`"
                        },
                        "edits": {
                            "type": "array",
                            "description": "Più modifiche allo stesso file, applicate in ordine (al posto di find/replace)",
                            "items": { "type": "object", "properties": { "find": { "type": "string" }, "replace": { "type": "string" } }, "required": ["find", "replace"] }
                        }
                    },
                    "required": ["path"]
                }
            }
        }));
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "extract_zip",
                "description": "Estrae tutti i file di un archivio .zip in una cartella della workspace per poterli aprire e modificare.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "zip_path": {
                            "type": "string",
                            "description": "Percorso del file .zip"
                        },
                        "dest_dir": {
                            "type": "string",
                            "description": "Cartella di destinazione (opzionale, default '<nome>_estratto')"
                        }
                    },
                    "required": ["zip_path"]
                }
            }
        }));
        #[cfg(any(target_os = "linux", windows))]
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "run_shell",
                "description": if cfg!(windows) {
                    "Esegue un comando PowerShell nella cartella workspace su Windows (es. python, git, npm, Get-ChildItem, Select-String). Sintassi PowerShell 5.1, NON bash: usa `;` e non `&&`. Vedi l'inizio e la fine dell'output. Se dura più di `timeout` secondi continua in background e lo segui con shell_job."
                } else {
                    "Esegue un comando bash nella cartella workspace su Linux (es. python3, git, libreoffice, ls, grep, test). Vedi l'inizio e la fine dell'output. Se dura più di `timeout` secondi continua in background e lo segui con shell_job. Nessuno può rispondere a domande o password: usa le opzioni non interattive."
                },
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {
                            "type": "string",
                            "description": if cfg!(windows) { "Comando PowerShell da eseguire" } else { "Comando bash da eseguire" }
                        },
                        "timeout": {
                            "type": "integer",
                            "description": "Secondi di attesa prima di passare in background (default 120, massimo 600)"
                        },
                        "background": {
                            "type": "boolean",
                            "description": "true per i programmi che restano accesi (es. un server di sviluppo): non aspetta la fine"
                        }
                    },
                    "required": ["command"]
                }
            }
        }));
        #[cfg(any(target_os = "linux", windows))]
        defs.push(json!({
            "type": "function",
            "function": {
                "name": "shell_job",
                "description": "Segue i comandi rimasti in background: `wait` aspetta che finisca, `status` legge l'output fin qui, `stop` lo ferma con tutto ciò che ha avviato, `list` li elenca.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["wait", "status", "stop", "list"] },
                        "id": { "type": "integer", "description": "Numero del comando" },
                        "seconds": { "type": "integer", "description": "Per `wait`: quanto aspettare al massimo (default 120, massimo 600)" }
                    },
                    "required": ["action"]
                }
            }
        }));
    }
    Value::Array(defs)
}

fn step_event(
    message_id: &str,
    step_id: &str,
    kind: &str,
    label: String,
    detail: Option<String>,
    done: bool,
    sources: Option<Vec<WebSource>>,
) -> ChatDeltaEvent {
    ChatDeltaEvent {
        message_id: message_id.to_string(),
        content_delta: String::new(),
        keep_as_note: false,
        replace_content: None,
        reasoning_delta: String::new(),
        tokens_per_sec: None,
        total_tokens: None,
        cache_use: None,
        prompt_tokens: None,
        tool_step: Some(ToolStep { id: step_id.to_string(), kind: kind.into(), label, detail, done }),
        sources,
        created_files: None,
        done: false,
        error: None,
    }
}

/// Resolves only when the stream was really cancelled. A dropped sender (e.g. the cancel handle
/// was replaced) must NOT count as a cancel nor spin the select loop.
async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// Everything streamed so far for the current answer. Kept in the backend so the UI can resync
/// after the Android WebView was paused (screen off) and missed some events.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatStreamState {
    pub message_id: String,
    pub content: String,
    pub reasoning: String,
    pub tool_steps: Vec<ToolStep>,
    pub sources: Vec<WebSource>,
    pub created_files: Vec<CreatedFile>,
    pub tokens_per_sec: Option<f64>,
    pub total_tokens: Option<u64>,
    pub prompt_tokens: Option<u64>,
    pub cache_use: Option<CacheUse>,
    pub done: bool,
    pub error: Option<String>,
}

impl ChatStreamState {
    pub fn start(message_id: &str) -> Self {
        Self { message_id: message_id.to_string(), ..Default::default() }
    }

    /// Applies one event exactly like the UI does.
    pub fn apply(&mut self, ev: &ChatDeltaEvent) {
        if ev.message_id != self.message_id {
            return;
        }
        if let Some(st) = &ev.tool_step {
            if let Some(ex) = self.tool_steps.iter_mut().find(|x| x.id == st.id) {
                ex.label = st.label.clone();
                ex.done = st.done;
                if st.detail.is_some() {
                    ex.detail = st.detail.clone();
                }
            } else {
                self.tool_steps.push(st.clone());
            }
        }
        if let Some(src) = &ev.sources {
            if !src.is_empty() {
                self.sources = src.clone();
            }
        }
        if let Some(f) = &ev.created_files {
            if !f.is_empty() {
                self.created_files = f.clone();
            }
        }
        self.reasoning.push_str(&ev.reasoning_delta);
        if let Some(rc) = &ev.replace_content {
            self.content = rc.clone();
        } else {
            self.content.push_str(&ev.content_delta);
        }
        if ev.tokens_per_sec.is_some() {
            self.tokens_per_sec = ev.tokens_per_sec;
        }
        if ev.total_tokens.is_some() {
            self.total_tokens = ev.total_tokens;
        }
        if ev.prompt_tokens.is_some() {
            self.prompt_tokens = ev.prompt_tokens;
        }
        if ev.cache_use.is_some() {
            self.cache_use = ev.cache_use;
        }
        if ev.error.is_some() {
            self.error = ev.error.clone();
        }
        if ev.done {
            self.done = true;
        }
    }
}

/// Errors worth retrying (phone asleep, Wi-Fi/4G switch, tunnel hiccup) — not model/config errors.
pub fn is_network_error(msg: &str) -> bool {
    let m = msg.to_lowercase();
    [
        "errore rete", "timeout", "stream interrotto", "stallo", "connessione", "connection", "dns",
        "http 502", "http 503", "http 504", "http 520", "http 521", "http 522", "http 523", "http 524", "http 530",
        "non risponde",
    ]
    .iter()
    .any(|k| m.contains(k))
}

impl ChatDeltaEvent {
    fn without_step(mut self) -> Self {
        self.tool_step = None;
        self
    }
}

struct TurnResult {
    turn_content: String,
    raw_tool_calls: HashMap<usize, (String, String, String)>,
    tps: Option<f64>,
    total_tokens: Option<u64>,
    prompt_tokens: Option<u64>,
    cache_tokens: Option<u64>,
    cancelled: bool,
    fatal_error: Option<String>,
    /// The connection dropped after part of the answer was received (screen off, network change):
    /// the caller resumes the answer instead of presenting a truncated one as complete.
    interrupted: bool,
    /// "Rispondi subito" on a server that cannot end the thinking by itself: ask again without it
    answer_now: bool,
    reasoning: String,
}

/// The completion being received, for "Rispondi subito".
#[derive(Clone)]
struct LiveTurn {
    endpoint: String,
    id: String,
    thinking: bool,
    /// When the server was told to end the thinking
    asked: Option<std::time::Instant>,
}

pub type HostFuture = std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

/// Tools that live outside the chat engine (in-app browser, image/video generation, app preview).
pub trait ToolHost: Send + Sync {
    /// OpenAI tool definitions available right now
    fn tools(&self) -> Vec<Value>;
    /// One line per tool family for the system prompt
    fn prompt_lines(&self) -> Vec<String>;
    /// Step kind + label shown while the tool runs
    fn step_label(&self, name: &str, args: &Value) -> (String, String);
    fn call(&self, name: &str, args: Value) -> HostFuture;
}

#[derive(Default, Clone)]
pub struct ChatOptions {
    pub subagents: bool,
    /// Session goal set with /goal: the agent keeps working until it is reached
    pub goal: String,
    /// Iterative multi-hop Deep Research mode (inspired by local-deep-research, MIT)
    pub deep_research: bool,
    /// Default search focus mode: all | academic | coding | social | news (Perplexica-style, MIT)
    pub search_focus: String,
    /// App data dir for persistent synced memory (`agent_memory.json`)
    pub data_dir: Option<std::path::PathBuf>,
    pub host: Option<std::sync::Arc<dyn ToolHost>>,
}

pub struct LlmChatClient {
    http: Client,
    cancel_tx: Arc<Mutex<Option<watch::Sender<bool>>>>,
    /// Brave Search API key set by the user (empty = free public sources only)
    search_key: std::sync::RwLock<String>,
    /// Messages the user sent while the agent was working; injected between tool rounds
    steer: std::sync::Mutex<Vec<String>>,
    opts: std::sync::RwLock<ChatOptions>,
    stopped: std::sync::atomic::AtomicBool,
    in_sub: std::sync::atomic::AtomicBool,
    live: std::sync::Mutex<Option<LiveTurn>>,
    answer_notify: tokio::sync::Notify,
}

impl LlmChatClient {
    /// How the thinking of the running model is controlled; a server that has just started gets a few tries.
    pub async fn reasoning(&self, base_url: &str, model_alias: &str) -> Reasoning {
        let key = format!("{}|{model_alias}", base_url.trim_end_matches('/'));
        for wait in [0, 2, 4] {
            tokio::time::sleep(Duration::from_secs(wait)).await;
            fetch_reasoning_levels(&self.http, base_url, model_alias).await;
            if let Some(r) = REASONING.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
                return r.clone();
            }
        }
        Reasoning::Unknown
    }

    /// Reasoning levels the running model accepts (empty = unknown).
    pub async fn reasoning_levels(&self, base_url: &str, model_alias: &str) -> Vec<String> {
        fetch_reasoning_levels(&self.http, base_url, model_alias).await
    }

    pub fn new() -> Self {
        let mut builder = Client::builder()
            .http1_only()
            .tcp_keepalive(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(20));
        if let Ok(ca_path) = std::env::var("SSL_CERT_FILE") {
            if let Ok(pem) = std::fs::read(ca_path) {
                if let Ok(cert) = reqwest::Certificate::from_pem(&pem) {
                    builder = builder.add_root_certificate(cert);
                }
            }
        }
        let http = builder.build().expect("reqwest chat client");
        Self {
            http,
            cancel_tx: Arc::new(Mutex::new(None)),
            search_key: std::sync::RwLock::new(String::new()),
            steer: std::sync::Mutex::new(Vec::new()),
            opts: std::sync::RwLock::new(ChatOptions::default()),
            stopped: std::sync::atomic::AtomicBool::new(false),
            in_sub: std::sync::atomic::AtomicBool::new(false),
            live: std::sync::Mutex::new(None),
            answer_notify: tokio::sync::Notify::new(),
        }
    }

    #[cfg(test)]
    pub fn new_no_proxy() -> Self {
        let http = Client::builder()
            .http1_only()
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .expect("reqwest chat client no_proxy");
        Self {
            http,
            cancel_tx: Arc::new(Mutex::new(None)),
            search_key: std::sync::RwLock::new(String::new()),
            steer: std::sync::Mutex::new(Vec::new()),
            opts: std::sync::RwLock::new(ChatOptions::default()),
            stopped: std::sync::atomic::AtomicBool::new(false),
            in_sub: std::sync::atomic::AtomicBool::new(false),
            live: std::sync::Mutex::new(None),
            answer_notify: tokio::sync::Notify::new(),
        }
    }

    pub fn set_search_key(&self, key: &str) {
        if let Ok(mut k) = self.search_key.write() {
            *k = key.trim().to_string();
        }
    }

    /// Official Brave Search API (needs the user's key): real result URLs, longer extracts, no blocking.
    async fn brave_api_search(&self, q: &str, key: &str) -> Result<Vec<WebSource>, String> {
        let mut u = url::Url::parse("https://api.search.brave.com/res/v1/web/search").unwrap();
        u.query_pairs_mut().append_pair("q", q).append_pair("count", "12").append_pair("extra_snippets", "true");
        let resp = self
            .http
            .get(u)
            .header("Accept", "application/json")
            .header("X-Subscription-Token", key)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Brave Search API non raggiungibile: {e}"))?;
        let code = resp.status().as_u16();
        if code == 401 || code == 403 || code == 422 {
            return Err("Chiave Brave Search non valida.".into());
        }
        if code == 429 || code == 402 {
            return Err("Credito o limite della chiave Brave Search esaurito.".into());
        }
        if !resp.status().is_success() {
            return Err(format!("Brave Search API: HTTP {code}"));
        }
        let j: Value = resp.json().await.map_err(|e| format!("Risposta Brave Search non valida: {e}"))?;
        let mut out = Vec::new();
        for section in ["news", "web"] {
            for r in j.pointer(&format!("/{section}/results")).and_then(|v| v.as_array()).cloned().unwrap_or_default() {
                let url = r.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if !url.starts_with("http") {
                    continue;
                }
                let mut snippet = decode_entities(&strip_html_tags(r.get("description").and_then(|v| v.as_str()).unwrap_or("")));
                if let Some(extra) = r.get("extra_snippets").and_then(|v| v.as_array()) {
                    for e in extra.iter().filter_map(|e| e.as_str()).take(2) {
                        snippet.push_str(" … ");
                        snippet.push_str(&decode_entities(&strip_html_tags(e)));
                    }
                }
                out.push(WebSource {
                    title: decode_entities(&strip_html_tags(r.get("title").and_then(|v| v.as_str()).unwrap_or(""))),
                    domain: domain_of(&url),
                    url,
                    snippet: snippet.chars().take(600).collect(),
                });
            }
        }
        Ok(out)
    }

    /// Queue a user message for the running agent (read at the next tool round)
    pub fn push_steer(&self, text: String) {
        if let Ok(mut q) = self.steer.lock() {
            q.push(text);
        }
    }

    fn take_steer(&self) -> Vec<String> {
        self.steer.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
    }

    pub fn set_options(&self, o: ChatOptions) {
        if let Ok(mut g) = self.opts.write() {
            *g = o;
        }
    }

    fn options(&self) -> ChatOptions {
        self.opts.read().map(|g| g.clone()).unwrap_or_default()
    }

    fn all_tool_defs(&self, web_search: bool, agent_mode: bool) -> Value {
        let mut defs = match tool_definitions(web_search, agent_mode) {
            Value::Array(a) => a,
            _ => vec![],
        };
        if agent_mode {
            defs.push(json!({ "type": "function", "function": {
                "name": "todo_write",
                "description": "Crea o aggiorna la lista dei passi (to-do) per un compito lungo. Passa SEMPRE la lista completa. Un solo passo alla volta in_progress.",
                "parameters": { "type": "object", "properties": { "items": { "type": "array", "items": { "type": "object", "properties": {
                    "content": { "type": "string", "description": "Passo breve, all'imperativo" },
                    "status": { "type": "string", "enum": ["pending", "in_progress", "completed"] }
                }, "required": ["content", "status"] } } }, "required": ["items"] }
            }}));
            let o = self.options();
            if o.subagents && !self.in_sub.load(std::sync::atomic::Ordering::SeqCst) {
                defs.push(json!({ "type": "function", "function": {
                    "name": "run_subagent",
                    "description": "Affida un sotto-compito indipendente (ricerca, analisi di file, controllo) a un sotto-agente con gli stessi strumenti e un contesto pulito. Restituisce il suo resoconto finale. Utile per non riempire il tuo contesto.",
                    "parameters": { "type": "object", "properties": {
                        "task": { "type": "string", "description": "Istruzioni complete e autosufficienti: il sotto-agente non vede questa conversazione" }
                    }, "required": ["task"] }
                }}));
                defs.push(json!({ "type": "function", "function": {
                    "name": "run_subagents",
                    "description": "Swarm: avvia 2-3 sotto-agenti IN PARALLELO, ognuno con un ruolo e un compito indipendente (es. ricercatore, programmatore, revisore; oppure una sotto-domanda di una ricerca ciascuno). Lavorano insieme sulla stessa GPU; ricevi tutti i loro resoconti e li unisci tu.",
                    "parameters": { "type": "object", "properties": {
                        "tasks": { "type": "array", "maxItems": 3, "items": { "type": "object", "properties": {
                            "role": { "type": "string", "description": "Ruolo breve, es. «ricercatore»" },
                            "task": { "type": "string", "description": "Istruzioni complete e autosufficienti: l'agente non vede questa conversazione né gli altri agenti" }
                        }, "required": ["task"] } }
                    }, "required": ["tasks"] }
                }}));
            }
        }
        // the host exists only for agent mode, web search or a picture / video maker (see build_host)
        if let Some(h) = self.options().host {
            defs.extend(h.tools());
        }
        Value::Array(defs)
    }

    /// Swarm (idea from OpenAI Swarm, MIT): 2-3 agents work at the same time, each in its own client and context;
    /// llama-server serves them in its parallel slots. Their steps show up live under one card each; Stop stops
    /// them all. Returns the reports, one section per agent.
    #[allow(clippy::too_many_arguments)]
    async fn run_swarm<F>(
        &self,
        tasks: &[(String, String)],
        base_url: &str,
        model_alias: &str,
        reasoning_effort: &str,
        web: bool,
        workspace_dir: &std::path::Path,
        temperature: f64,
        message_id: &str,
        step_id: &str,
        rx: &mut watch::Receiver<bool>,
        on_event: &mut F,
        agent: bool,
        sources_out: &mut Vec<WebSource>,
    ) -> String
    where
        F: FnMut(ChatDeltaEvent) + Send,
    {
        let n = tasks.len();
        on_event(step_event(message_id, step_id, "agent", format!("Swarm: {n} agenti al lavoro insieme"), Some(tasks.iter().map(|(r, t)| format!("• {}: {}", if r.is_empty() { "agente" } else { r }, t.chars().take(160).collect::<String>())).collect::<Vec<_>>().join("\n")), false, None));
        let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel::<(usize, ChatDeltaEvent)>();
        let children: Vec<Arc<LlmChatClient>> = (0..n).map(|_| {
            let c = self.child();
            if !agent {
                // a researcher: a short web search (8 rounds), not a whole Deep Research of its own (18)
                let mut o = c.options();
                o.deep_research = false;
                c.set_options(o);
            }
            Arc::new(c)
        }).collect();
        let reports: Vec<Arc<std::sync::Mutex<String>>> = (0..n).map(|_| Arc::new(std::sync::Mutex::new(String::new()))).collect();
        let futs = tasks.iter().enumerate().map(|(k, (role, task))| {
            let child = children[k].clone();
            let rep = reports[k].clone();
            let etx = etx.clone();
            let role_s = if role.is_empty() { "agente".to_string() } else { role.clone() };
            let prompt = format!("Sei il sotto-agente «{role_s}» di uno swarm: altri agenti lavorano in parallelo su altre parti. Svolgi SOLO il tuo compito con gli strumenti, poi scrivi un resoconto conciso e completo (percorsi, dati, fonti con link).");
            let (task, msg, ws) = (task.clone(), message_id.to_string(), workspace_dir.to_path_buf());
            async move {
                let cb: Box<dyn FnMut(ChatDeltaEvent) + Send> = Box::new(move |ev: ChatDeltaEvent| {
                    if let Ok(mut c) = rep.lock() {
                        if let Some(r) = &ev.replace_content { *c = r.clone(); }
                        c.push_str(&ev.content_delta);
                    }
                    let _ = etx.send((k, ev));
                });
                child.stream_chat_boxed(base_url, model_alias, vec![WireMessage::user(task)],
                    reasoning_effort, web, agent, ws, Some(prompt), temperature, msg, cb).await;
            }
        }).collect::<Vec<_>>();
        drop(etx);
        let all = futures_util::future::join_all(futs);
        tokio::pin!(all);
        let mut stop_sent = false;
        let roles: Vec<String> = tasks.iter().enumerate().map(|(k, (r, _))| if r.is_empty() { format!("agente {}", k + 1) } else { r.clone() }).collect();
        let forward = |k: usize, ev: ChatDeltaEvent, on_event: &mut F| {
            if let Some(mut st) = ev.tool_step {
                if st.kind != "user" && st.kind != "todo" {
                    st.id = format!("{step_id}-a{k}-{}", st.id);
                    st.label = format!("↳ [{}] {}", roles[k], st.label);
                    on_event(step_event(&ev.message_id, &st.id, &st.kind, st.label, st.detail, st.done, ev.sources.clone()));
                }
            }
        };
        loop {
            tokio::select! {
                _ = &mut all => break,
                Some((k, ev)) = erx.recv() => {
                    if let Some(src) = &ev.sources { add_sources(sources_out, src); }
                    forward(k, ev, on_event)
                }
                _ = tokio::time::sleep(Duration::from_millis(300)) => {
                    if !stop_sent && (*rx.borrow() || self.stopped.load(std::sync::atomic::Ordering::SeqCst)) {
                        stop_sent = true;
                        for c in &children { c.cancel().await; }
                    }
                }
            }
        }
        while let Ok((k, ev)) = erx.try_recv() {
            if let Some(src) = &ev.sources { add_sources(sources_out, src); }
            forward(k, ev, on_event);
        }
        let mut out = String::new();
        for (k, r) in reports.iter().enumerate() {
            let text = r.lock().map(|c| c.trim().to_string()).unwrap_or_default();
            out.push_str(&format!("## Resoconto di «{}»\n{}\n\n", roles[k], if text.is_empty() { "(nessun resoconto)" } else { &text }));
        }
        on_event(step_event(message_id, step_id, "agent", format!("Swarm finito: {n} resoconti"), Some(out.chars().take(3000).collect()), true, None));
        out
    }

    /// A client for one agent of a swarm: same connection, search key and tools, its own stop and context.
    fn child(&self) -> LlmChatClient {
        LlmChatClient {
            http: self.http.clone(),
            cancel_tx: Arc::new(Mutex::new(None)),
            search_key: std::sync::RwLock::new(self.search_key.read().map(|k| k.clone()).unwrap_or_default()),
            steer: std::sync::Mutex::new(Vec::new()),
            opts: std::sync::RwLock::new(self.options()),
            stopped: std::sync::atomic::AtomicBool::new(false),
            in_sub: std::sync::atomic::AtomicBool::new(true),
            live: std::sync::Mutex::new(None),
            answer_notify: tokio::sync::Notify::new(),
        }
    }

    /// "Rispondi subito": ends the thinking and lets the answer start. llama-server does it on the running
    /// request (what was thought stays, the KV cache too); elsewhere the request is made again without thinking.
    pub async fn answer_now(&self) -> Result<(), String> {
        let live = self.live.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|l| l.thinking).ok_or("In questo momento il modello non sta ragionando.")?;
        if !crate::providers::is_external(&live.endpoint) && !live.id.is_empty() {
            let r = self
                .http
                .post(format!("{}/control", live.endpoint))
                .header("Authorization", format!("Bearer {}", auth_for(&live.endpoint)))
                .timeout(Duration::from_secs(8))
                .json(&json!({ "id": live.id, "action": "reasoning_end" }))
                .send()
                .await;
            let ok = match r {
                Ok(r) if r.status().is_success() => r.json::<Value>().await.map(|j| j["success"] == true).unwrap_or(false),
                _ => false,
            };
            if ok {
                // if it keeps thinking anyway, the stream loop falls back to a new request
                if let Some(l) = self.live.lock().unwrap_or_else(|e| e.into_inner()).as_mut().filter(|l| l.id == live.id) {
                    l.asked = Some(std::time::Instant::now());
                }
                return Ok(());
            }
        }
        if self.live.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|l| l.thinking && l.id == live.id).unwrap_or(false) {
            self.answer_notify.notify_one();
        }
        Ok(())
    }

    fn stop_asked(&self, rx: &watch::Receiver<bool>) -> bool {
        *rx.borrow() || self.stopped.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Ends when Stop is pressed. Looks at the flag too: a sub-agent replaces the channel (see `run_subagent`).
    async fn until_stopped(&self, rx: &watch::Receiver<bool>) {
        while !self.stop_asked(rx) {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    /// After an internal error in an answer: nothing of it may weigh on the next ones.
    pub async fn reset(&self) {
        crate::permissions::deny_all();
        self.in_sub.store(false, std::sync::atomic::Ordering::SeqCst);
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.cancel_tx.lock().await = None;
    }

    pub async fn cancel(&self) {
        crate::permissions::deny_all();
        self.stopped.store(true, std::sync::atomic::Ordering::SeqCst);
        let mut guard = self.cancel_tx.lock().await;
        if let Some(tx) = guard.take() {
            let _ = tx.send(true);
        }
    }

    pub async fn exec_web_search(&self, query: &str) -> Vec<WebSource> {
        self.exec_web_search_focused(query, "all").await
    }

    /// Multi-source web search supporting Perplexica-style focus modes (`all`, `academic`, `coding`, `social`, `news`),
    /// with DuckDuckGo Lite free fallback and relevance+diversity reranking.
    pub async fn exec_web_search_focused(&self, query: &str, focus: &str) -> Vec<WebSource> {
        let q: String = query.trim().chars().take(200).collect();
        if q.is_empty() {
            return Vec::new();
        }
        let foc = focus.trim().to_ascii_lowercase();
        let key = self.search_key.read().map(|k| k.clone()).unwrap_or_default();
        if !key.is_empty() && (foc.is_empty() || foc == "all" || foc == "news") {
            match self.brave_api_search(&q, &key).await {
                Ok(found) if !found.is_empty() => return rerank_sources(&q, found, 15),
                Ok(_) => {}
                Err(e) => eprintln!("[web_search] {e} — uso le fonti gratuite"),
            }
        }
        let has_site_filter = q.to_lowercase().contains("site:");
        let ua_browser = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36";
        let ua_bot = "ColabAIServer/1.0 (https://localhost)";

        let mut sources = Vec::new();

        // Academic focus: arXiv + OpenAlex + Wikipedia EN + Brave
        if foc == "academic" {
            let mut arxiv_u = url::Url::parse("https://export.arxiv.org/api/query").unwrap();
            arxiv_u.query_pairs_mut().append_pair("search_query", &format!("all:{q}")).append_pair("max_results", "6");
            let mut oa_u = url::Url::parse("https://api.openalex.org/works").unwrap();
            oa_u.query_pairs_mut().append_pair("search", &q).append_pair("per-page", "6");
            let mut wiki_en = url::Url::parse("https://en.wikipedia.org/w/api.php").unwrap();
            wiki_en.query_pairs_mut().append_pair("action", "query").append_pair("list", "search").append_pair("srsearch", &q).append_pair("format", "json").append_pair("srlimit", "3");
            let mut brave_u = url::Url::parse("https://search.brave.com/search").unwrap();
            brave_u.query_pairs_mut().append_pair("q", &q);
            let (r_arx, r_oa, r_wk, r_br) = tokio::join!(
                self.http.get(arxiv_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(9)).send(),
                self.http.get(oa_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(8)).send(),
                self.http.get(wiki_en).header("User-Agent", ua_bot).timeout(Duration::from_secs(6)).send(),
                self.http.get(brave_u).header("User-Agent", ua_browser).header("Accept", "text/html").timeout(Duration::from_secs(8)).send(),
            );
            if let Ok(r) = r_arx { if r.status().is_success() { if let Ok(xml) = r.text().await { sources.extend(parse_arxiv_xml(&xml, 6)); } } }
            if let Ok(r) = r_oa { if r.status().is_success() { if let Ok(txt) = r.text().await { sources.extend(parse_openalex_json(&txt, 6)); } } }
            if let Ok(r) = r_wk { if r.status().is_success() { if let Ok(txt) = r.text().await { sources.extend(parse_wikipedia_sources(&txt, "en", 3)); } } }
            if let Ok(r) = r_br { if r.status().is_success() { if let Ok(html) = r.text().await { sources.extend(parse_brave_search_html(&html, 5)); } } }
            let mut seen_urls = HashSet::new();
            sources.retain(|s| seen_urls.insert(s.url.clone()));
            return rerank_sources(&q, sources, 15);
        }

        // Coding focus: GitHub API + HN Algolia + Bing Web RSS + Brave + DDG Lite fallback
        if foc == "coding" {
            let mut gh_u = url::Url::parse("https://api.github.com/search/repositories").unwrap();
            gh_u.query_pairs_mut().append_pair("q", &q).append_pair("sort", "stars").append_pair("per_page", "6");
            let mut hn_u = url::Url::parse("https://hn.algolia.com/api/v1/search").unwrap();
            hn_u.query_pairs_mut().append_pair("query", &q).append_pair("tags", "story").append_pair("hitsPerPage", "4");
            let mut bing_u = url::Url::parse("https://www.bing.com/search").unwrap();
            bing_u.query_pairs_mut().append_pair("q", &q).append_pair("format", "rss");
            let mut brave_u = url::Url::parse("https://search.brave.com/search").unwrap();
            brave_u.query_pairs_mut().append_pair("q", &q);
            let mut ddg_u = url::Url::parse("https://lite.duckduckgo.com/lite/").unwrap();
            ddg_u.query_pairs_mut().append_pair("q", &q);
            let (r_gh, r_hn, r_bing, r_br, r_ddg) = tokio::join!(
                self.http.get(gh_u).header("User-Agent", ua_bot).header("Accept", "application/vnd.github+json").timeout(Duration::from_secs(8)).send(),
                self.http.get(hn_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(7)).send(),
                self.http.get(bing_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(8)).send(),
                self.http.get(brave_u).header("User-Agent", ua_browser).header("Accept", "text/html").timeout(Duration::from_secs(9)).send(),
                self.http.get(ddg_u).header("User-Agent", ua_browser).timeout(Duration::from_secs(8)).send(),
            );
            if let Ok(r) = r_gh { if r.status().is_success() { if let Ok(txt) = r.text().await { sources.extend(parse_github_repos_json(&txt, 6)); } } }
            if let Ok(r) = r_bing { if r.status().is_success() { if let Ok(xml) = r.text().await { sources.extend(parse_rss_sources(&xml, 8)); } } }
            if let Ok(r) = r_br { if r.status().is_success() { if let Ok(html) = r.text().await { sources.extend(parse_brave_search_html(&html, 8)); } } }
            if let Ok(r) = r_ddg { if r.status().is_success() { if let Ok(html) = r.text().await { sources.extend(parse_ddg_lite_html(&html, 6)); } } }
            if let Ok(r) = r_hn { if r.status().is_success() { if let Ok(txt) = r.text().await { sources.extend(parse_hn_algolia_sources(&txt, 4)); } } }
            let mut seen_urls = HashSet::new();
            sources.retain(|s| seen_urls.insert(s.url.clone()));
            return rerank_sources(&q, sources, 15);
        }

        // Social focus: Reddit (via Bing Web RSS + Brave + DDG) + Hacker News
        if foc == "social" {
            let rq = if has_site_filter { q.clone() } else { format!("site:reddit.com {q}") };
            let mut bing_u = url::Url::parse("https://www.bing.com/search").unwrap();
            bing_u.query_pairs_mut().append_pair("q", &rq).append_pair("format", "rss");
            let mut brave_u = url::Url::parse("https://search.brave.com/search").unwrap();
            brave_u.query_pairs_mut().append_pair("q", &rq);
            let mut ddg_u = url::Url::parse("https://lite.duckduckgo.com/lite/").unwrap();
            ddg_u.query_pairs_mut().append_pair("q", &rq);
            let mut hn_u = url::Url::parse("https://hn.algolia.com/api/v1/search").unwrap();
            hn_u.query_pairs_mut().append_pair("query", &q).append_pair("tags", "story").append_pair("hitsPerPage", "6");
            let (r_bing, r_br, r_ddg, r_hn) = tokio::join!(
                self.http.get(bing_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(8)).send(),
                self.http.get(brave_u).header("User-Agent", ua_browser).header("Accept", "text/html").timeout(Duration::from_secs(9)).send(),
                self.http.get(ddg_u).header("User-Agent", ua_browser).timeout(Duration::from_secs(8)).send(),
                self.http.get(hn_u).header("User-Agent", ua_bot).timeout(Duration::from_secs(7)).send(),
            );
            if let Ok(r) = r_bing { if r.status().is_success() { if let Ok(xml) = r.text().await { sources.extend(parse_rss_sources(&xml, 8)); } } }
            if let Ok(r) = r_br { if r.status().is_success() { if let Ok(html) = r.text().await { sources.extend(parse_brave_search_html(&html, 9)); } } }
            if let Ok(r) = r_ddg { if r.status().is_success() { if let Ok(html) = r.text().await { sources.extend(parse_ddg_lite_html(&html, 7)); } } }
            if let Ok(r) = r_hn { if r.status().is_success() { if let Ok(txt) = r.text().await { sources.extend(parse_hn_algolia_sources(&txt, 5)); } } }
            let mut seen_urls = HashSet::new();
            sources.retain(|s| seen_urls.insert(s.url.clone()));
            return rerank_sources(&q, sources, 15);
        }

        // Default ("all") and "news": Bing Web/News RSS + Brave + DDG Lite + Google News IT/EN + HN + Wikipedia IT/EN
        let mut bing_web_url = url::Url::parse("https://www.bing.com/search").unwrap();
        bing_web_url.query_pairs_mut().append_pair("q", &q).append_pair("format", "rss");

        let mut bing_news_url = url::Url::parse("https://www.bing.com/news/search").unwrap();
        bing_news_url.query_pairs_mut().append_pair("q", &q).append_pair("format", "rss");

        let mut brave_url = url::Url::parse("https://search.brave.com/search").unwrap();
        brave_url.query_pairs_mut().append_pair("q", &q);

        let mut ddg_url = url::Url::parse("https://lite.duckduckgo.com/lite/").unwrap();
        ddg_url.query_pairs_mut().append_pair("q", &q);

        let mut gnews_it_url = url::Url::parse("https://news.google.com/rss/search").unwrap();
        gnews_it_url
            .query_pairs_mut()
            .append_pair("q", &q)
            .append_pair("hl", "it")
            .append_pair("gl", "IT")
            .append_pair("ceid", "IT:it");

        let mut gnews_en_url = url::Url::parse("https://news.google.com/rss/search").unwrap();
        gnews_en_url
            .query_pairs_mut()
            .append_pair("q", &q)
            .append_pair("hl", "en-US")
            .append_pair("gl", "US")
            .append_pair("ceid", "US:en");

        let mut hn_url = url::Url::parse("https://hn.algolia.com/api/v1/search").unwrap();
        hn_url
            .query_pairs_mut()
            .append_pair("query", &q)
            .append_pair("tags", "story")
            .append_pair("hitsPerPage", "4");

        let mut wiki_it_url = url::Url::parse("https://it.wikipedia.org/w/api.php").unwrap();
        wiki_it_url
            .query_pairs_mut()
            .append_pair("action", "query")
            .append_pair("list", "search")
            .append_pair("srsearch", &q)
            .append_pair("format", "json")
            .append_pair("srlimit", "2");

        let mut wiki_en_url = url::Url::parse("https://en.wikipedia.org/w/api.php").unwrap();
        wiki_en_url
            .query_pairs_mut()
            .append_pair("action", "query")
            .append_pair("list", "search")
            .append_pair("srsearch", &q)
            .append_pair("format", "json")
            .append_pair("srlimit", "2");

        let f_bing_web = async {
            if foc == "news" {
                None
            } else {
                self.http.get(bing_web_url).header("User-Agent", ua_bot).timeout(Duration::from_secs(8)).send().await.ok()
            }
        };
        let f_bing_news = self.http.get(bing_news_url).header("User-Agent", ua_bot).timeout(Duration::from_secs(8)).send();

        let f_brave = self
            .http
            .get(brave_url)
            .header("User-Agent", ua_browser)
            .header("Accept", "text/html,application/xhtml+xml")
            .header("Accept-Language", "it-IT,it;q=0.9,en-US;q=0.8,en;q=0.7")
            .timeout(Duration::from_secs(9))
            .send();

        let f_ddg = self
            .http
            .get(ddg_url)
            .header("User-Agent", ua_browser)
            .header("Accept", "text/html,application/xhtml+xml")
            .timeout(Duration::from_secs(8))
            .send();

        let f_news_it = self
            .http
            .get(gnews_it_url)
            .header("User-Agent", ua_bot)
            .timeout(Duration::from_secs(8))
            .send();

        let f_news_en = self
            .http
            .get(gnews_en_url)
            .header("User-Agent", ua_bot)
            .timeout(Duration::from_secs(8))
            .send();

        let f_hn = async {
            if has_site_filter || foc == "news" {
                None
            } else {
                self.http
                    .get(hn_url)
                    .header("User-Agent", ua_bot)
                    .timeout(Duration::from_secs(6))
                    .send()
                    .await
                    .ok()
            }
        };

        let f_wiki_it = async {
            if has_site_filter || foc == "news" {
                None
            } else {
                self.http.get(wiki_it_url).header("User-Agent", ua_bot).timeout(Duration::from_secs(6)).send().await.ok()
            }
        };

        let f_wiki_en = async {
            if has_site_filter || foc == "news" {
                None
            } else {
                self.http.get(wiki_en_url).header("User-Agent", ua_bot).timeout(Duration::from_secs(6)).send().await.ok()
            }
        };

        let (r_bing_web, r_bing_news, r_brave, r_ddg, r_news_it, r_news_en, r_hn, r_wiki_it, r_wiki_en) =
            tokio::join!(f_bing_web, f_bing_news, f_brave, f_ddg, f_news_it, f_news_en, f_hn, f_wiki_it, f_wiki_en);

        let mut brave_hits = 0usize;
        if let Ok(resp) = r_brave {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    let cap = if has_site_filter { 12 } else { 9 };
                    let parsed = parse_brave_search_html(&html, cap);
                    brave_hits = parsed.len();
                    sources.extend(parsed);
                }
            }
        }
        if let Some(resp) = r_bing_web {
            if resp.status().is_success() {
                if let Ok(xml) = resp.text().await {
                    sources.extend(parse_rss_sources(&xml, if has_site_filter { 10 } else { 8 }));
                }
            }
        }
        if let Ok(resp) = r_bing_news {
            if resp.status().is_success() {
                if let Ok(xml) = resp.text().await {
                    sources.extend(parse_rss_sources(&xml, if foc == "news" { 10 } else { 6 }));
                }
            }
        }
        if let Ok(resp) = r_ddg {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    let cap = if brave_hits < 3 { 10 } else { 5 };
                    sources.extend(parse_ddg_lite_html(&html, cap));
                }
            }
        }
        if let Ok(resp) = r_news_it {
            if resp.status().is_success() {
                if let Ok(xml) = resp.text().await {
                    sources.extend(parse_rss_sources(&xml, if foc == "news" { 6 } else { 4 }));
                }
            }
        }
        if let Ok(resp) = r_news_en {
            if resp.status().is_success() {
                if let Ok(xml) = resp.text().await {
                    sources.extend(parse_rss_sources(&xml, if foc == "news" { 6 } else { 4 }));
                }
            }
        }
        if let Some(resp) = r_hn {
            if resp.status().is_success() {
                if let Ok(body) = resp.text().await {
                    sources.extend(parse_hn_algolia_sources(&body, 4));
                }
            }
        }
        if let Some(resp) = r_wiki_it {
            if resp.status().is_success() {
                if let Ok(body) = resp.text().await {
                    sources.extend(parse_wikipedia_sources(&body, "it", 2));
                }
            }
        }
        if let Some(resp) = r_wiki_en {
            if resp.status().is_success() {
                if let Ok(body) = resp.text().await {
                    sources.extend(parse_wikipedia_sources(&body, "en", 2));
                }
            }
        }

        // Deduplicate by URL & normalized title, then rerank for relevance + domain diversity
        let mut seen_urls = HashSet::new();
        let mut seen_titles = HashSet::new();
        sources.retain(|s| {
            let norm_t = s.title.to_lowercase();
            seen_urls.insert(s.url.clone()) && seen_titles.insert(norm_t)
        });
        rerank_sources(&q, sources, 15)
    }

    /// The context is nearly full in the middle of a task: the older steps become a summary (made by the model
    /// itself, or a plain list of the steps if that fails) appended to the system prompt; the request and the
    /// latest steps stay word for word. Returns false when there is nothing left to shorten.
    /// Frees context in the agent loop without losing information (see compact.rs): old tool results go to
    /// files first; if that is not enough, the old chat and steps become an anchored, sectioned summary in the
    /// system prompt. The current request and the last `keep_tail` messages stay as they are.
    /// Returns what was done (for the timeline), None when there was nothing to free.
    async fn compact_agent_messages(&self, base_url: &str, model_alias: &str, messages: &mut Vec<Value>, keep_tail: usize, workspace: &std::path::Path) -> Option<String> {
        use crate::compact;
        // [0] system · [1..=req] the chat so far, ending with the current request · then the agent's steps
        let req = messages.iter().rposition(|m| m["role"] == "user" && !m["content"].as_str().unwrap_or("").starts_with('[')).unwrap_or(1).max(1);
        let steps_start = req + 1;
        // the kept tail must start with an assistant message, never with a tool result cut off from its call
        let mut tail = messages.len().saturating_sub(keep_tail).max(steps_start);
        while tail < messages.len() && messages[tail]["role"] != "assistant" {
            tail += 1;
        }
        let dir = workspace.join(".daemon").join("contesto");
        let ctx = fetch_ctx_size(&self.http, base_url, model_alias).await as usize;
        // layer 1: old tool results to files (nothing is lost: the agent can read them back)
        let freed = compact::clear_old_tool_results(messages, 1, tail, &dir, 1200);
        let enough = if ctx > 0 { compact::approx_tokens(messages) < ctx * 55 / 100 } else { freed > 24_000 };
        if freed > 0 && enough {
            return Some(format!("Risultati vecchi salvati in file ({} caratteri liberati): continuo", freed));
        }
        let old_chat: Vec<Value> = messages[1..req].to_vec();
        let old_steps: Vec<Value> = messages[steps_start..tail].to_vec();
        if old_chat.is_empty() && old_steps.is_empty() {
            // nothing old to summarise: the big results of the recent steps go to files too
            let end = messages.len();
            let more = compact::clear_old_tool_results(messages, steps_start, end, &dir, 6000);
            return (freed + more > 0).then(|| format!("Risultati lunghi salvati in file ({} caratteri liberati): continuo", freed + more));
        }
        let transcript: String = old_chat.iter().chain(old_steps.iter()).map(|m| compact::message_text(m, 4000)).collect::<Vec<_>>().join("\n");
        // the user's own words in the compacted part, kept word for word
        let users: Vec<String> = old_chat.iter().chain(old_steps.iter()).filter(|m| m["role"] == "user").filter_map(|m| {
            let t = m["content"].as_str().unwrap_or("");
            if t.starts_with("Risultato dello strumento") { return None; }
            Some(t.strip_prefix("[Messaggio aggiunto dall'utente mentre lavoravi]\n").unwrap_or(t).trim().to_string())
        }).filter(|t| !t.is_empty() && !t.starts_with('[')).collect();
        let sys = messages[0]["content"].as_str().unwrap_or("").to_string();
        const MARK: &str = SUMMARY_MARK;
        let (sys_base, previous) = match sys.find(MARK) {
            Some(i) => {
                let prev = sys[i..].split_once("]\n").map(|x| x.1).unwrap_or("");
                // the to-do list is appended after the summary (keep_todo_in_system): not part of it
                let prev = prev.split("\n\n[Lista dei passi attuale").next().unwrap_or("");
                (sys[..i].to_string(), prev.to_string())
            }
            None => (sys, String::new()),
        };
        let summary = match self.compact_conversation(base_url, model_alias, &previous, &transcript, &users).await {
            Ok(t) => t,
            Err(_) => {
                // the model could not summarise: keep the previous summary, the user's words, the references
                // and one line per step, so the essentials survive anyway
                let (body, pu, pr) = compact::split_summary(&previous);
                let lines = old_steps.iter().map(|m| compact::message_text(m, 240)).collect::<Vec<_>>().join("\n");
                let mut refs = pr;
                for a in compact::anchors(&transcript) { if !refs.contains(&a) { refs.push(a); } }
                refs.truncate(60);
                compact::join_summary(&format!("{body}\n\n## Passi fatti (elenco breve)\n{lines}"), &[pu, users].concat(), &refs)
            }
        };
        let mut out = vec![json!({ "role": "system", "content": format!("{sys_base}{MARK} della conversazione e dei passi già fatti: il contesto stava finendo. I risultati lunghi degli strumenti sono salvati in {} e si possono rileggere]\n{summary}", dir.display()) })];
        out.push(messages[req].clone());
        out.extend(messages[tail..].iter().cloned());
        *messages = out;
        Some("Passi vecchi riassunti (messaggi tuoi e riferimenti tenuti interi): continuo".into())
    }

    /// One answer without streaming or tools (planning steps), reasoning off.
    async fn complete_once(&self, base_url: &str, model_alias: &str, system: &str, user: &str, max_tokens: u32) -> Result<String, String> {
        let endpoint = crate::providers::api_url(base_url, "chat/completions");
        let mut body = json!({
            "model": model_alias,
            "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
            "stream": false, "temperature": 0.3, "max_tokens": max_tokens,
        });
        apply_reasoning_params(&mut body, "off");
        let resp = tokio::time::timeout(Duration::from_secs(120), self.http.post(&endpoint)
            .header("Authorization", format!("Bearer {}", auth_for(&endpoint)))
            .header("Content-Type", "application/json")
            .json(&body_for(&endpoint, &body)).send())
            .await.map_err(|_| "tempo scaduto".to_string())?.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {}", resp.status().as_u16()));
        }
        let j: Value = resp.json().await.map_err(|e| e.to_string())?;
        Ok(j.pointer("/choices/0/message/content").and_then(|v| v.as_str()).unwrap_or("").trim().to_string())
    }

    /// One summary request; `user` already holds the sections and the text.
    async fn summary_request(&self, endpoint: &str, model_alias: &str, system: &str, user: &str) -> Result<String, String> {
        let mut body = json!({
            "model": model_alias,
            "messages": [ { "role": "system", "content": system }, { "role": "user", "content": user } ],
            "stream": false,
            "temperature": 0.2,
            "max_tokens": 3000,
        });
        apply_reasoning_params(&mut body, "off");
        let resp = tokio::time::timeout(
            Duration::from_secs(150),
            self.http
                .post(endpoint)
                .header("Authorization", format!("Bearer {}", auth_for(endpoint)))
                .header("Content-Type", "application/json")
                .json(&body_for(endpoint, &body))
                .send(),
        )
        .await
        .map_err(|_| "Timeout durante la compattazione del contesto.".to_string())?
        .map_err(|e| format!("Errore rete compattazione: {e}"))?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let err_txt = resp.text().await.unwrap_or_default();
            let preview: String = err_txt.chars().take(180).collect();
            return Err(format!("Compattazione fallita HTTP {code}: {preview}"));
        }
        let j: Value = resp.json().await.map_err(|e| format!("Risposta JSON compattazione non valida: {e}"))?;
        let text = j.pointer("/choices/0/message/content").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        // models that think out loud: keep only the answer
        let text = match text.rfind("</think>") { Some(i) => text[i + 8..].trim().to_string(), None => text };
        if text.is_empty() {
            return Err("Il modello ha restituito un riassunto vuoto.".into());
        }
        Ok(text)
    }

    /// Anchored, sectioned summary (see compact.rs). `previous` = the summary of the last compaction ("" the
    /// first time), updated with `transcript`; a transcript too long for the model is read in chunks, each one
    /// updating the summary. `users` = the user's messages in `transcript`, kept word for word. The paths,
    /// URLs and errors of the transcript that the summary leaves out are appended to it.
    pub async fn compact_conversation(
        &self,
        base_url: &str,
        model_alias: &str,
        previous: &str,
        transcript: &str,
        users: &[String],
    ) -> Result<String, String> {
        use crate::compact;
        let endpoint = crate::providers::api_url(base_url, "chat/completions");
        let (prev_body, prev_users, prev_refs) = compact::split_summary(previous);
        // each chunk takes at most ~40% of the model's context (about 3 characters a token), the rest is for
        // the previous summary and the answer
        let ctx = fetch_ctx_size(&self.http, base_url, model_alias).await as usize;
        let size = if ctx > 0 { (ctx * 6 / 5).clamp(12_000, 240_000) } else { 40_000 };
        let mut parts = compact::chunks(transcript, size);
        if parts.len() > 12 {
            // very long: the oldest chunks are merged and clipped, the recent ones read in full
            let extra = parts.len() - 11;
            let head: String = parts.drain(..extra).collect::<Vec<_>>().join("");
            let v: Vec<char> = head.chars().collect();
            let keep = size.min(v.len());
            parts.insert(0, format!("{}\n[… parte più vecchia omessa …]\n{}", v[..keep / 2].iter().collect::<String>(), v[v.len() - keep / 2..].iter().collect::<String>()));
        }
        let mut running = prev_body.clone();
        let mut done = 0usize;
        for part in &parts {
            let (sys, user) = compact::prompt(&running, part);
            match self.summary_request(&endpoint, model_alias, &sys, &user).await {
                Ok(t) => { running = compact::split_summary(&t).0; done += 1; }
                Err(e) if done == 0 => return Err(e),
                Err(_) => break, // keep what was summarised so far; the references below still carry the rest
            }
        }
        let all_users = [prev_users, users.to_vec()].concat();
        let mut refs = prev_refs;
        for a in compact::anchors(transcript) {
            if !refs.contains(&a) { refs.push(a); }
        }
        let user_text = all_users.join("\n");
        let missing = compact::missing(&refs, &format!("{running}\n{user_text}"), 40);
        Ok(compact::join_summary(&running, &all_users, &missing))
    }

    /// Several searches at once; results interleaved so every query contributes its best hits first.
    #[cfg(test)]
    async fn search_many(&self, queries: &[String]) -> Vec<WebSource> {
        self.search_many_focused(queries, "all").await
    }

    async fn search_many_focused(&self, queries: &[String], focus: &str) -> Vec<WebSource> {
        // several focus modes at once ("coding,social,news"): every query runs on every chosen mode, results interleaved
        let mut focuses: Vec<String> = focus
            .split(',')
            .map(|f| f.trim().to_ascii_lowercase())
            .filter(|f| matches!(f.as_str(), "all" | "academic" | "coding" | "social" | "news"))
            .collect();
        focuses.dedup();
        if focuses.is_empty() || focuses.iter().any(|f| f == "all") {
            focuses = vec!["all".into()];
        }
        let pairs: Vec<(&String, &String)> = queries.iter().flat_map(|q| focuses.iter().map(move |f| (q, f))).collect();
        let res = futures_util::future::join_all(pairs.iter().map(|(q, f)| self.exec_web_search_focused(q, f))).await;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let longest = res.iter().map(|r| r.len()).max().unwrap_or(0);
        for i in 0..longest {
            for r in &res {
                if let Some(s) = r.get(i) {
                    if seen.insert(s.url.clone()) {
                        out.push(s.clone());
                    }
                }
            }
        }
        out.truncate(22);
        out
    }

    /// Opens several pages in parallel; pages that fail or hold almost no text come back as None.
    async fn read_many(&self, urls: &[String]) -> Vec<Option<String>> {
        futures_util::future::join_all(urls.iter().map(|u| async move {
            match tokio::time::timeout(Duration::from_secs(10), self.exec_fetch_url(u)).await {
                Ok(Ok((t, _))) if t.chars().count() > 300 => Some(t),
                _ => None,
            }
        }))
        .await
    }

    async fn exec_fetch_url(&self, raw_url: &str) -> Result<(String, WebSource), String> {
        let u = raw_url.trim();
        if !u.starts_with("http://") && !u.starts_with("https://") {
            return Err("URL non valido (deve iniziare con http:// o https://)".into());
        }
        if u.contains("search.brave.com/go/") {
            return Err(
                "Questo link è un redirect protetto Brave: usa direttamente lo snippet già fornito dai risultati di ricerca."
                    .into(),
            );
        }
        let resp = self
            .http
            .get(u)
            .header(
                "User-Agent",
                "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/128.0.0.0 Safari/537.36",
            )
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Impossibile aprire {u}: {e}"))?;

        if !resp.status().is_success() {
            return Err(format!("HTTP {} aprendo {u}", resp.status().as_u16()));
        }
        let ctype = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ctype.contains("pdf") || ctype.starts_with("image/") || ctype.starts_with("video/") || ctype.starts_with("audio/") {
            return Err(format!("{u} non è una pagina di testo ({ctype})."));
        }
        let body = resp.text().await.unwrap_or_default();
        let (title, full) = if ctype.contains("html") || body.trim_start().starts_with('<') {
            extract_readable(&body)
        } else {
            (String::new(), body)
        };
        let text: String = full.chars().take(12_000).collect();
        let src = WebSource {
            title: if title.is_empty() { domain_of(u) } else { title },
            url: u.to_string(),
            domain: domain_of(u),
            snippet: text.chars().take(180).collect(),
        };
        Ok((text, src))
    }


    /// Like `run_single_completion_turn`, but survives the phone sleeping / changing network:
    /// - a turn that failed before producing anything is retried (backoff up to ~1 min);
    /// - an answer cut in the middle is RESUMED: the partial text is sent back as an assistant
    ///   prefill and llama-server continues it, so the user gets the complete answer.
    #[allow(clippy::too_many_arguments)]
    async fn run_turn_resilient<F>(
        &self,
        endpoint: &str,
        mut body: Value,
        reasoning_effort: &str,
        allow_tools: bool,
        message_id: &str,
        rx: &mut watch::Receiver<bool>,
        last_tps: Option<f64>,
        step_counter: &mut usize,
        on_event: &mut F,
    ) -> TurnResult
    where
        F: FnMut(ChatDeltaEvent) + Send,
    {
        const WAITS: [u64; 5] = [2, 4, 8, 15, 25];
        let net_step = |id: &str, label: String, done: bool| ChatDeltaEvent {
            message_id: message_id.to_string(),
            content_delta: String::new(),
            keep_as_note: false,
            replace_content: None,
            reasoning_delta: String::new(),
            tokens_per_sec: None,
            total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
            tool_step: Some(ToolStep { id: id.to_string(), kind: "net".into(), label, detail: None, done }),
            sources: None,
            created_files: None,
            done: false,
            error: None,
        };
        let mut step_id: Option<String> = None;
        let new_step = |counter: &mut usize| {
            *counter += 1;
            format!("step_{}", *counter)
        };

        // 1) Whole-turn retries while nothing usable arrived
        let mut attempt = 0usize;
        let mut res = loop {
            let r = self
                .run_single_completion_turn(endpoint, body.clone(), reasoning_effort, allow_tools, message_id, rx, last_tps, "", on_event)
                .await;
            if r.answer_now {
                body = without_thinking(body, &r.reasoning);
                continue;
            }
            let retryable = r.fatal_error.as_deref().map(is_network_error).unwrap_or(false);
            if r.cancelled || !retryable || attempt >= WAITS.len() {
                break r;
            }
            let id = step_id.get_or_insert_with(|| new_step(step_counter)).clone();
            on_event(net_step(&id, format!("Connessione al server persa: riprovo tra {}s ({}/{})…", WAITS[attempt], attempt + 1, WAITS.len()), false));
            // drop any half-shown text of the failed attempt
            on_event(ChatDeltaEvent { replace_content: Some(String::new()), ..net_step(&id, String::new(), false) }.without_step());
            tokio::select! {
                _ = wait_cancelled(rx) => { break TurnResult { cancelled: true, ..r }; }
                _ = tokio::time::sleep(Duration::from_secs(WAITS[attempt])) => {}
            }
            attempt += 1;
        };
        if let Some(id) = &step_id {
            if res.fatal_error.is_none() && !res.cancelled {
                on_event(net_step(id, "Connessione ripristinata".into(), true));
            }
        }

        // 2) Resume an answer that was cut in the middle
        if !res.interrupted || res.cancelled {
            return res;
        }
        let mut text = res.turn_content.clone();
        let id = new_step(step_counter);
        let mut tries = 0usize;
        loop {
            if tries >= WAITS.len() {
                on_event(net_step(&id, "Connessione persa: risposta incompleta (premi Rigenera)".into(), true));
                break;
            }
            on_event(net_step(&id, format!("Connessione interrotta: riprendo la risposta ({}/{})…", tries + 1, WAITS.len()), false));
            tokio::select! {
                _ = wait_cancelled(rx) => { res.cancelled = true; break; }
                _ = tokio::time::sleep(Duration::from_secs(WAITS[tries])) => {}
            }
            let mut cont = body.clone();
            if let Some(obj) = cont.as_object_mut() {
                obj.remove("tools");
                obj.remove("tool_choice");
            }
            // Keep the partial text byte-exact (trailing spaces/newlines matter for the continuation)
            let prefix = if text.contains("<tool_") { strip_tool_xml_for_display(&text) } else { text.clone() };
            if let Some(msgs) = cont.get_mut("messages").and_then(|m| m.as_array_mut()) {
                msgs.push(json!({ "role": "assistant", "content": prefix }));
            }
            apply_reasoning_params(&mut cont, "off");
            let r = self
                .run_single_completion_turn(endpoint, cont, "off", false, message_id, rx, res.tps, &prefix, on_event)
                .await;
            res.tps = r.tps.or(res.tps);
            res.total_tokens = r.total_tokens.or(res.total_tokens);
            if r.cancelled {
                res.cancelled = true;
                break;
            }
            if !r.turn_content.is_empty() {
                text.push_str(&r.turn_content);
                tries = 0; // progress was made: the retry budget starts again
            } else {
                tries += 1;
            }
            if r.fatal_error.is_none() && !r.interrupted {
                on_event(net_step(&id, "Connessione ripristinata: risposta completata".into(), true));
                break;
            }
            if r.fatal_error.as_deref().map(|e| !is_network_error(e)).unwrap_or(false) {
                on_event(net_step(&id, "Ripresa non riuscita: risposta incompleta (premi Rigenera)".into(), true));
                break;
            }
        }
        res.turn_content = text;
        res.interrupted = false;
        res
    }

    /// One request to the model, with its state kept for "Rispondi subito".
    #[allow(clippy::too_many_arguments)]
    async fn run_single_completion_turn<F>(
        &self,
        endpoint: &str,
        mut body: Value,
        reasoning_effort: &str,
        allow_tools: bool,
        message_id: &str,
        rx: &mut watch::Receiver<bool>,
        last_tps: Option<f64>,
        content_prefix: &str,
        on_event: &mut F,
    ) -> TurnResult
    where
        F: FnMut(ChatDeltaEvent) + Send,
    {
        use futures_util::FutureExt;
        body["reasoning_control"] = json!(true); // llama-server: the thinking can be ended while it runs
        let _ = self.answer_notify.notified().now_or_never(); // a click that came too late for the last request
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = Some(LiveTurn { endpoint: endpoint.to_string(), id: String::new(), thinking: false, asked: None });
        let r = self.receive_completion(endpoint, body, reasoning_effort, allow_tools, message_id, rx, last_tps, content_prefix, on_event).await;
        *self.live.lock().unwrap_or_else(|e| e.into_inner()) = None;
        r
    }

    #[allow(clippy::too_many_arguments)]
    async fn receive_completion<F>(
        &self,
        endpoint: &str,
        mut body: Value,
        reasoning_effort: &str,
        allow_tools: bool,
        message_id: &str,
        rx: &mut watch::Receiver<bool>,
        last_tps: Option<f64>,
        content_prefix: &str,
        on_event: &mut F,
    ) -> TurnResult
    where
        F: FnMut(ChatDeltaEvent) + Send,
    {
        // Prompt-processing progress chunks while the server reads a long prompt (big documents, many page
        // images). They keep the Cloudflare tunnel and our 90 s stall timer alive and let the UI show it.
        if body.get("stream").and_then(|v| v.as_bool()).unwrap_or(false) {
            body["return_progress"] = Value::Bool(true);
        }
        let send_fut = tokio::time::timeout(
            Duration::from_secs(90),
            self.http
                .post(endpoint)
                .header("Authorization", format!("Bearer {}", auth_for(endpoint)))
                .header("Content-Type", "application/json")
                .header("Accept", "text/event-stream")
                .json(&body_for(endpoint, &body))
                .send(),
        );

        let resp_res = tokio::select! {
            _ = wait_cancelled(rx) => {
                return TurnResult {
                    turn_content: String::new(),
                    raw_tool_calls: HashMap::new(),
                    tps: last_tps,
                    total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                    cancelled: true,
                    interrupted: false,
                    answer_now: false,
                    reasoning: String::new(),
                    fatal_error: None,
                };
            }
            r = send_fut => r
        };

        let mut resp = match resp_res {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                return TurnResult {
                    turn_content: String::new(),
                    raw_tool_calls: HashMap::new(),
                    tps: last_tps,
                    total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                    cancelled: false,
                    interrupted: false,
                    answer_now: false,
                    reasoning: String::new(),
                    fatal_error: Some(format!("Errore rete LLM: {e}")),
                };
            }
            Err(_) => {
                return TurnResult {
                    turn_content: String::new(),
                    raw_tool_calls: HashMap::new(),
                    tps: last_tps,
                    total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                    cancelled: false,
                    interrupted: false,
                    answer_now: false,
                    reasoning: String::new(),
                    fatal_error: Some("Timeout: il server LLM non ha risposto entro 90 secondi.".into()),
                };
            }
        };

        // Transparent auto-fallback on HTTP 400 (unsupported reasoning_effort and/or tools)
        for _retry in 0..2 {
            if resp.status().as_u16() != 400 {
                break;
            }
            let err_txt = resp.text().await.unwrap_or_default();
            let mut retried = false;
            let low_err = err_txt.to_lowercase();
            if crate::providers::is_external(endpoint)
                && body.get("_no_reasoning").is_none()
                && (low_err.contains("reasoning") || low_err.contains("effort") || low_err.contains("thinking"))
            {
                // this API model refuses the chosen level: retry without it (the model then uses its own default)
                body["_no_reasoning"] = json!(true);
                retried = true;
            } else if err_txt.contains("reasoning_effort") && err_txt.contains("not supported") {
                if let Some(fb) = pick_fallback_reasoning_effort(reasoning_effort, &err_txt) {
                    body["reasoning_effort"] = Value::String(fb);
                } else if let Some(obj) = body.as_object_mut() {
                    obj.remove("reasoning_effort");
                }
                retried = true;
            }
            if err_txt.contains("return_progress") {
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("return_progress");
                }
                retried = true;
            }
            if err_txt.to_lowercase().contains("tool") {
                if let Some(obj) = body.as_object_mut() {
                    obj.remove("tools");
                    obj.remove("tool_choice");
                }
                retried = true;
            }
            if !retried {
                let preview: String = err_txt.chars().take(240).collect();
                return TurnResult {
                    turn_content: String::new(),
                    raw_tool_calls: HashMap::new(),
                    tps: last_tps,
                    total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                    cancelled: false,
                    interrupted: false,
                    answer_now: false,
                    reasoning: String::new(),
                    fatal_error: Some(format!("HTTP 400: {preview}")),
                };
            }
            match tokio::time::timeout(
                Duration::from_secs(90),
                self.http
                    .post(endpoint)
                    .header("Authorization", format!("Bearer {}", auth_for(endpoint)))
                    .header("Content-Type", "application/json")
                    .header("Accept", "text/event-stream")
                    .json(&body_for(endpoint, &body))
                    .send(),
            )
            .await
            {
                Ok(Ok(r2)) => resp = r2,
                Ok(Err(e)) => {
                    return TurnResult {
                        turn_content: String::new(),
                        raw_tool_calls: HashMap::new(),
                        tps: last_tps,
                        total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                        cancelled: false,
                        interrupted: false,
                        answer_now: false,
                        reasoning: String::new(),
                        fatal_error: Some(format!("Errore rete LLM: {e}")),
                    };
                }
                Err(_) => {
                    return TurnResult {
                        turn_content: String::new(),
                        raw_tool_calls: HashMap::new(),
                        tps: last_tps,
                        total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                        cancelled: false,
                        interrupted: false,
                        answer_now: false,
                        reasoning: String::new(),
                        fatal_error: Some("Timeout server LLM dopo fallback 400.".into()),
                    };
                }
            }
        }

        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let err_txt = resp.text().await.unwrap_or_default();
            let friendly = if !crate::providers::is_external(endpoint)
                && (code == 502 || code == 503)
                && (err_txt.contains("trycloudflare.com") || err_txt.contains("Bad gateway"))
            {
                format!(
                    "HTTP {code}: il server LLM su Colab non risponde (llama-server terminato o in riavvio). Vai in Server GPU e premi AVVIA / RIAVVIA MODELLO."
                )
            } else {
                let preview: String = err_txt.chars().take(240).collect();
                format!("HTTP {code}: {preview}")
            };
            return TurnResult {
                turn_content: String::new(),
                raw_tool_calls: HashMap::new(),
                tps: last_tps,
                total_tokens: None,
            cache_tokens: None,
            prompt_tokens: None,
                cancelled: false,
                interrupted: false,
                answer_now: false,
                reasoning: String::new(),
                fatal_error: Some(friendly),
            };
        }

        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::new(); // bytes: a letter can be split between two packets
        let mut turn_content = String::new();
        let mut reasoning = String::new();
        let mut answer_now = false;
        let mut emitted_visible_len: usize = 0;
        let mut first_token_at: Option<std::time::Instant> = None;
        let mut approx_tokens: u64 = 0;
        let mut final_tps: Option<f64> = None;
        // live speed = tokens of the last few seconds (the server's own figure only once the answer is
        // over: a value sent early on stayed on screen while the real speed changed)
        let mut tps_window: std::collections::VecDeque<(std::time::Instant, u64)> = std::collections::VecDeque::new();
        let mut final_total_tokens: Option<u64> = None;
        let mut final_prompt_tokens: Option<u64> = None;
        let mut final_cache_tokens: Option<u64> = None;
        let mut raw_tool_calls: HashMap<usize, (String, String, String)> = HashMap::new();
        let mut cancelled = false;
        let mut fatal_error: Option<String> = None;
        let mut interrupted = false;
        let mut finished = false;
        let prefill_id = format!(
            "prefill-{}",
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
        );
        let mut prefill_shown = false;
        let mut prefill_closed = false;
        let mut prefill_last_emit = std::time::Instant::now() - Duration::from_secs(5);
        let mut stall_waits = 0u32;
        let health_url = format!("{}/health", endpoint.trim_end_matches("/v1/chat/completions").trim_end_matches('/'));
        let prefill_step = |label: String, done: bool| ChatDeltaEvent {
            message_id: message_id.to_string(),
            content_delta: String::new(),
            keep_as_note: false,
            replace_content: None,
            reasoning_delta: String::new(),
            tokens_per_sec: None,
            total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
            tool_step: Some(ToolStep { id: prefill_id.clone(), kind: "read".into(), label, detail: None, done }),
            sources: None,
            created_files: None,
            done: false,
            error: None,
        };

        'stream_loop: loop {
            let next_chunk = tokio::select! {
                _ = wait_cancelled(rx) => {
                    cancelled = true;
                    break 'stream_loop;
                }
                _ = self.answer_notify.notified() => {
                    answer_now = turn_content.is_empty() && raw_tool_calls.is_empty();
                    if answer_now { break 'stream_loop; }
                    continue 'stream_loop;
                }
                c = tokio::time::timeout(Duration::from_secs(90), stream.next()) => c
            };

            match next_chunk {
                Err(_) => {
                    // 90s without data. A model with experts in RAM can read a long prompt that slowly: while
                    // nothing was written yet and the server still answers, keep waiting (up to ~15 minutes)
                    // instead of dropping the request and sending a new one (the old one would keep a slot busy).
                    if approx_tokens == 0 && turn_content.is_empty() && raw_tool_calls.is_empty() && stall_waits < 9 {
                        let alive = tokio::time::timeout(Duration::from_secs(10), self.http.get(&health_url).header("Authorization", format!("Bearer {}", auth_for(endpoint))).send())
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                            .map(|r| r.status().is_success() || r.status().as_u16() == 503)
                            .unwrap_or(false);
                        if alive {
                            stall_waits += 1;
                            on_event(prefill_step(format!("Il modello sta ancora leggendo il prompt (lento con la RAM): aspetto… {} min", (stall_waits as u64 * 100) / 60), false));
                            prefill_shown = true;
                            continue 'stream_loop;
                        }
                    }
                    // Stream stalled for 90s (typically the phone screen turned off / network changed)
                    if turn_content.is_empty() || !raw_tool_calls.is_empty() {
                        fatal_error = Some("Stream in stallo per 90s: connessione interrotta.".into());
                    } else {
                        interrupted = true;
                    }
                    break 'stream_loop;
                }
                Ok(None) => {
                    if !finished {
                        if !turn_content.is_empty() && raw_tool_calls.is_empty() {
                            interrupted = true;
                        } else if turn_content.is_empty() && raw_tool_calls.is_empty() && approx_tokens == 0 {
                            fatal_error = Some("Stream interrotto: connessione chiusa prima della risposta.".into());
                        }
                    }
                    break 'stream_loop;
                }
                Ok(Some(Err(e))) => {
                    if !turn_content.is_empty() && raw_tool_calls.is_empty() {
                        interrupted = true;
                    } else {
                        // nothing usable (or a half-received tool call): the whole turn is retried
                        fatal_error = Some(format!("Stream interrotto: {e}"));
                    }
                    break 'stream_loop;
                }
                Ok(Some(Ok(bytes))) => {
                    buf.extend_from_slice(&bytes);
                    while let Some(idx) = buf.iter().position(|b| *b == b'\n') {
                        let line = String::from_utf8_lossy(&buf[..idx]).trim().to_string();
                        buf.drain(..=idx);
                        if !line.starts_with("data:") {
                            continue;
                        }
                        let payload = line.trim_start_matches("data:").trim();
                        if payload == "[DONE]" {
                            break 'stream_loop;
                        }
                        if let Ok(j) = serde_json::from_str::<Value>(payload) {
                            note_answer_model(message_id, &j);
                            if let Some(pp) = j.get("prompt_progress") {
                                let total = pp.get("total").and_then(|v| v.as_u64()).unwrap_or(0);
                                // how full the context is, as soon as the server knows it (the usage comes only at the end)
                                if total > 0 && final_prompt_tokens != Some(total) {
                                    final_prompt_tokens = Some(total);
                                    on_event(ChatDeltaEvent { prompt_tokens: final_prompt_tokens, ..prefill_step(String::new(), false) }.without_step());
                                }
                                let done_n = pp.get("processed").and_then(|v| v.as_u64()).unwrap_or(0)
                                    + pp.get("cache").and_then(|v| v.as_u64()).unwrap_or(0);
                                // only worth showing for prompts that take a while (big attachments)
                                if total >= 2000 && !prefill_closed {
                                    let finished_prompt = done_n >= total;
                                    if finished_prompt && prefill_shown {
                                        prefill_closed = true;
                                        on_event(prefill_step(format!("Prompt letto ({total} token)"), true));
                                    } else if !finished_prompt && prefill_last_emit.elapsed() >= Duration::from_millis(700) {
                                        prefill_shown = true;
                                        prefill_last_emit = std::time::Instant::now();
                                        let pct = (done_n as f64 / total as f64 * 100.0).round() as u64;
                                        on_event(prefill_step(
                                            format!("Lettura del prompt: {pct}% ({done_n}/{total} token)"),
                                            false,
                                        ));
                                    }
                                }
                            }
                            if j
                                .get("choices")
                                .and_then(|c| c.as_array())
                                .and_then(|a| a.first())
                                .and_then(|c| c.get("finish_reason"))
                                .map(|f| !f.is_null())
                                .unwrap_or(false)
                            {
                                finished = true;
                            }
                            if let Some(timings) = j.get("timings") {
                                if let Some(tps) = timings.get("predicted_per_second").and_then(|v| v.as_f64()) {
                                    final_tps = Some(tps);
                                }
                                if let Some(n) = timings.get("predicted_n").and_then(|v| v.as_u64()) {
                                    final_total_tokens = Some(n);
                                }
                                // `prompt_n` = only the tokens really computed, `cache_n` = the reused ones
                                let cached = timings.get("cache_n").and_then(|v| v.as_u64());
                                if let Some(p) = timings.get("prompt_n").and_then(|v| v.as_u64()) {
                                    final_prompt_tokens = Some(p + cached.unwrap_or(0));
                                }
                                final_cache_tokens = cached.or(final_cache_tokens);
                            }
                            if let Some(usage) = j.get("usage") {
                                if let Some(n) = usage.get("completion_tokens").and_then(|v| v.as_u64()) {
                                    final_total_tokens = Some(n);
                                }
                                if let Some(p) = usage.get("prompt_tokens").and_then(|v| v.as_u64()) {
                                    final_prompt_tokens = Some(p);
                                }
                                final_cache_tokens = cached_from_usage(usage).or(final_cache_tokens);
                            }
                            if let Some(delta) = j
                                .get("choices")
                                .and_then(|c| c.as_array())
                                .and_then(|a| a.first())
                                .and_then(|c| c.get("delta"))
                            {
                                if let Some(tc_arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                                    for tc in tc_arr {
                                        let t_idx = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                                        let entry = raw_tool_calls.entry(t_idx).or_insert_with(|| {
                                            (format!("call_{t_idx}"), String::new(), String::new())
                                        });
                                        if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                                            if !id.is_empty() {
                                                entry.0 = id.to_string();
                                            }
                                        }
                                        if let Some(f) = tc.get("function") {
                                            if let Some(name) = f.get("name").and_then(|v| v.as_str()) {
                                                entry.1.push_str(name);
                                            }
                                            if let Some(args) = f.get("arguments").and_then(|v| v.as_str()) {
                                                entry.2.push_str(args);
                                            }
                                        }
                                    }
                                }

                                let content_delta = delta
                                    .get("content")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let reasoning_delta = delta
                                    .get("reasoning_content")
                                    .or_else(|| delta.get("reasoning"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();

                                if !reasoning_delta.is_empty() {
                                    reasoning.push_str(&reasoning_delta);
                                }
                                {
                                    let mut g = self.live.lock().unwrap_or_else(|e| e.into_inner());
                                    if let Some(l) = g.as_mut() {
                                        if l.id.is_empty() {
                                            l.id = j.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                                        }
                                        l.thinking = turn_content.is_empty() && content_delta.is_empty() && raw_tool_calls.is_empty() && !reasoning.is_empty();
                                        if l.thinking && l.asked.map(|t| t.elapsed() > Duration::from_secs(5)).unwrap_or(false) {
                                            answer_now = true; // told to stop, still thinking
                                        }
                                    }
                                }
                                if answer_now {
                                    break 'stream_loop;
                                }
                                if !content_delta.is_empty() || !reasoning_delta.is_empty() {
                                    if first_token_at.is_none() {
                                        first_token_at = Some(std::time::Instant::now());
                                    }
                                    approx_tokens += 1;
                                    turn_content.push_str(&content_delta);

                                    let live_tps = if finished && final_tps.is_some() {
                                        final_tps
                                    } else {
                                        let n = approx_tokens.max(final_total_tokens.unwrap_or(0));
                                        live_rate(&mut tps_window, std::time::Instant::now(), n)
                                    };
                                    let tok_count = final_total_tokens.or(Some(approx_tokens));

                                    // Compute visible content cleanly without leaking raw <tool_use>/<tool_call> tags
                                    let has_xml_marker = turn_content.contains("<tool_use>")
                                        || turn_content.contains("<tool_call>");
                                    if has_xml_marker {
                                        let visible_now = strip_tool_xml_for_display(&turn_content);
                                        if visible_now.len() != emitted_visible_len || !reasoning_delta.is_empty() {
                                            emitted_visible_len = visible_now.len();
                                            on_event(ChatDeltaEvent {
                                                message_id: message_id.to_string(),
                                                content_delta: String::new(),
                                                keep_as_note: false,
                                                replace_content: if allow_tools && visible_now.is_empty() {
                                                    None
                                                } else {
                                                    Some(format!("{content_prefix}{visible_now}"))
                                                },
                                                reasoning_delta,
                                                tokens_per_sec: live_tps,
                                                total_tokens: tok_count,
            cache_use: None,
            prompt_tokens: final_prompt_tokens,
                                                tool_step: None,
                                                sources: None,
                                                created_files: None,
                                                done: false,
                                                error: None,
                                            });
                                        }
                                    } else {
                                        emitted_visible_len = turn_content.len();
                                        on_event(ChatDeltaEvent {
                                            message_id: message_id.to_string(),
                                            content_delta,
                                            keep_as_note: false,
                                            replace_content: None,
                                            reasoning_delta,
                                            tokens_per_sec: live_tps,
                                            total_tokens: tok_count,
            cache_use: None,
            prompt_tokens: final_prompt_tokens,
                                            tool_step: None,
                                            sources: None,
                                            created_files: None,
                                            done: false,
                                            error: None,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if prefill_shown && !prefill_closed {
            on_event(prefill_step("Prompt letto".into(), true));
        }

        // whole answer: the server's measure, else tokens over the time since the first one
        let live_tps = final_tps.or_else(|| {
            first_token_at.and_then(|t0| {
                let s = t0.elapsed().as_secs_f64();
                if s > 0.05 && approx_tokens > 0 {
                    Some(approx_tokens.max(final_total_tokens.unwrap_or(0)) as f64 / s)
                } else {
                    None
                }
            })
        });

        TurnResult {
            turn_content,
            raw_tool_calls,
            tps: live_tps.or(last_tps),
            total_tokens: final_total_tokens.or(if approx_tokens > 0 { Some(approx_tokens) } else { None }),
            cache_tokens: final_cache_tokens,
            prompt_tokens: final_prompt_tokens,
            cancelled,
            fatal_error,
            interrupted,
            answer_now,
            reasoning,
        }
    }

    /// Type-erased entry used for sub-agents (a recursive async call needs a boxed, non-generic future)
    #[allow(clippy::too_many_arguments)]
    pub fn stream_chat_boxed<'a>(
        &'a self,
        base_url: &'a str,
        model_alias: &'a str,
        history: Vec<WireMessage>,
        reasoning_effort: &'a str,
        web_search: bool,
        agent_mode: bool,
        workspace_dir: std::path::PathBuf,
        custom_system_prompt: Option<String>,
        temperature: f64,
        message_id: String,
        on_event: Box<dyn FnMut(ChatDeltaEvent) + Send + 'a>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
        Box::pin(self.stream_chat(base_url, model_alias, history, reasoning_effort, web_search, agent_mode, workspace_dir, custom_system_prompt, temperature, message_id, on_event))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn stream_chat<F>(
        &self,
        base_url: &str,
        model_alias: &str,
        history: Vec<WireMessage>,
        reasoning_effort: &str,
        web_search: bool,
        agent_mode: bool,
        workspace_dir: std::path::PathBuf,
        custom_system_prompt: Option<String>,
        temperature: f64,
        message_id: String,
        mut on_event: F,
    ) where
        F: FnMut(ChatDeltaEvent) + Send,
    {
        let endpoint = crate::providers::api_url(base_url, "chat/completions");
        let effort_levels = fetch_reasoning_levels(&self.http, base_url, model_alias).await;
        let resolved_effort = resolve_reasoning_effort(reasoning_effort, &effort_levels);
        let reasoning_effort: &str = &resolved_effort;
        let (tx, mut rx) = watch::channel(false);
        {
            let mut guard = self.cancel_tx.lock().await;
            *guard = Some(tx);
        }

        let today = chrono::Local::now().format("%Y-%m-%d %H:%M");
        let base_persona = custom_system_prompt
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                "Sei un assistente AI esperto, chiaro e preciso (stile ChatGPT/Claude).".into()
            });
        // Short, pi-style instructions: how to work, not a list of features.
        let mut how = vec![
            "Come lavori:".to_string(),
            "- Domande semplici o saluti: rispondi subito, senza strumenti.".to_string(),
            "- Compiti complessi: procedi a passi. Usa uno strumento, guarda il risultato, decidi il passo successivo, continua finché il compito è davvero finito. Poi rispondi.".to_string(),
            "- Non inventare fatti verificabili (dati, date, prezzi, notizie, versioni): se non sei sicuro e hai gli strumenti, controlla.".to_string(),
            "- Quando chiami uno strumento scrivi SOLO la chiamata, senza anticipare la risposta: rispondi dopo aver visto i risultati.".to_string(),
            "- Data e ora: in fondo a ogni messaggio dell'utente c'è [Inviato: data ora], aggiunto dall'app. Quello dell'ultimo messaggio è il momento attuale. Non ripeterlo nelle risposte.".to_string(),
        ];
        let opts = self.options();
        let effective_web = web_search || opts.deep_research;
        let default_focus = if opts.search_focus.trim().is_empty() {
            "all".to_string()
        } else {
            opts.search_focus.trim().to_ascii_lowercase()
        };
        if effective_web {
            how.push(format!(
                "- Ricerca web (focus predefinito: `{default_focus}`): chiama `web_search` con 2-4 query diverse in `queries` (italiano e inglese, riformulando sempre i follow-up in query autonome e complete) e scegli `focus` (`all`, `academic`, `coding`, `social`, `news`) quando utile. Legge già le pagine migliori; se serve un dettaglio apri la fonte con `fetch_url`."
            ));
            if opts.deep_research {
                how.push(
                    "- MODALITÀ DEEP RESEARCH ATTIVA: conduci una ricerca iterativa multi-step approfondita (stile Local Deep Research): (1) scomponi la domanda in 3-5 sotto-domande/angolazioni distinte, (2) fai più round di `web_search` e `fetch_url` incrociando fonti primarie, (3) individua eventuali lacune o contraddizioni e fai un secondo giro mirato per verificarle, (4) concludi con un report completo, ben strutturato (sintesi esecutiva, analisi dettagliata, eventuale tabella comparativa) e citazioni puntuali [n].".to_string(),
                );
            }
            how.push(
                "- Citazioni: ogni fonte ha un numero [n]. Cita subito dopo la frase che supporta, es. \"... è uscito a marzo [2].\" Usa solo numeri ricevuti dagli strumenti e NON aggiungere un elenco di fonti in fondo: l'app lo mostra già.".to_string(),
            );
        }
        if agent_mode {
            how.push(format!(
                "- File, coding e comandi: lavori nella cartella `{}` con `glob_files` (trova file per pattern), `grep_search` (ricerca regex veloce nei file), `list_files`, `read_file` (usa `start_line`/`end_line` sui file lunghi; legge anche immagini, Word, Excel, PowerPoint, PDF, ZIP), `write_file` (anche veri .docx Word), `edit_file`, `extract_zip`{}. Prima orientati con `glob_files`/`grep_search`, leggi le righe che ti servono, poi modifica e verifica.",
                workspace_dir.display(),
                if cfg!(windows) { ", `run_shell` (PowerShell: il PC è Windows) e `shell_job` per i comandi in background" } else if cfg!(target_os = "linux") { ", `run_shell` e `shell_job` per i comandi in background" } else { "" }
            ));
            if crate::permissions::mode() == crate::permissions::Mode::Plan {
                how.push(
                    "- MODALITÀ PLAN (SOLA LETTURA): puoi esplorare, leggere file, cercare sul web e creare to-do, ma NON modificare file né eseguire comandi di scrittura. Produci un piano d'azione chiaro, concreto e verificato che l'utente potrà approvare passando a modalità Auto/Build.".to_string(),
                );
            }
            how.push("- Codice web (HTML, CSS, JavaScript lato client, anche dentro framework): PRIMA di scrivere chiama `web_guidance` con una query breve in inglese sul componente (es. \"light dismiss dialog\", \"responsive data table\"), poi leggi la guida giusta con `web_guidance` e `id`, e segui quelle pratiche moderne di Chrome invece di soluzioni vecchie o librerie inutili. Non serve per backend, script o configurazioni.".to_string());
            how.push("- Memoria persistente: hai `memory_save` e `memory_delete` per salvare preferenze, stack o decisioni durature dell'utente tra le chat (sincronizzate tra PC e Android).".to_string());
            how.push("- Se l'utente allega un documento e chiede di aprirlo, correggerlo o crearne una versione nuova, opera davvero sui file con gli strumenti.".to_string());
        }
        if agent_mode {
            how.push("- Compiti con più di 3 passi: crea subito la lista con `todo_write` e aggiornala man mano (un passo in_progress alla volta). Mentre lavori scrivi brevi frasi su cosa hai scoperto e cosa fai dopo: l'utente le vede.".to_string());
            if opts.subagents && !self.in_sub.load(std::sync::atomic::Ordering::SeqCst) {
                how.push("- Puoi delegare sotto-compiti indipendenti a `run_subagent` (istruzioni complete: non vede la chat). Se il lavoro si divide in 2-3 parti indipendenti, usa `run_subagents` per farle IN PARALLELO, poi unisci e controlla i resoconti.".to_string());
            }
        }
        if let Some(h) = &opts.host {
            how.extend(h.prompt_lines());
        }
        how.push("- Spiegazioni visive: quando un concetto si capisce meglio con un grafico, un diagramma o una piccola simulazione interattiva, aggiungi un blocco ```visual con una pagina HTML autonoma (HTML+CSS+JS inline, niente librerie esterne, sfondo trasparente, colori neutri). L'app la mostra interattiva dentro la risposta. Usalo solo quando aiuta davvero.".to_string());
        how.push("- Rispondi nella lingua dell'utente, in Markdown pulito: prima la risposta, poi i dettagli. Niente preamboli.".to_string());
        if !opts.goal.trim().is_empty() && !self.in_sub.load(std::sync::atomic::Ordering::SeqCst) {
            how.push(format!("- OBIETTIVO DELLA SESSIONE (impostato dall'utente con /goal): {}. Continua a lavorare finché non è raggiunto e verificato; alla fine dì chiaramente se è raggiunto.", opts.goal.trim()));
        }
        let memory_section = opts
            .data_dir
            .as_deref()
            .map(crate::sync::memory_prompt_block_dir)
            .unwrap_or_default();
        // nothing here changes from one message to the next (the time is in the messages): the server keeps the
        // whole beginning of the conversation in its KV cache
        let mut sys_prompt = if memory_section.is_empty() {
            format!("{base_persona}\n\n{}", how.join("\n"))
        } else {
            format!("{base_persona}\n\n{memory_section}\n\n{}", how.join("\n"))
        };

        let any_tools = effective_web || agent_mode || opts.host.is_some();
        let is_sub = self.in_sub.load(std::sync::atomic::Ordering::SeqCst);
        let ctx_size = fetch_ctx_size(&self.http, base_url, model_alias).await;
        let step_dir = opts.data_dir.as_deref().filter(|_| !is_sub);
        let (old_summary, chat) = crate::steplog::expand(&history, step_dir, ctx_size as usize, any_tools);
        if let Some(t) = old_summary {
            sys_prompt.push_str(&t);
        }
        let mut base_messages: Vec<Value> = Vec::with_capacity(chat.len() + 1);
        base_messages.push(json!({ "role": "system", "content": sys_prompt }));
        base_messages.extend(chat);
        // what is on screen as the answer: saved with the steps, to recognise it later
        let shown = Arc::new(std::sync::Mutex::new(String::new()));
        let shown2 = shown.clone();
        let mut known_steps = std::collections::HashSet::new();
        let mut on_event = move |ev: ChatDeltaEvent| {
            if let Ok(mut t) = shown2.lock() {
                if ev.tool_step.as_ref().map(|s| s.kind != "user" && known_steps.insert(s.id.clone())).unwrap_or(false) { t.clear(); } // it became a progress note
                if let Some(r) = &ev.replace_content { *t = r.clone(); }
                t.push_str(if ev.replace_content.is_some() { "" } else { &ev.content_delta });
            }
            on_event(ev);
        };
        let save_steps = |messages: &[Value], from: usize, compacted: bool, message_id: &str| {
            let Some(d) = step_dir else { return };
            let answer = shown.lock().map(|t| t.clone()).unwrap_or_default();
            let log = if compacted {
                let sys = messages[0]["content"].as_str().unwrap_or("");
                let t = sys.find(SUMMARY_MARK).map(|i| sys[i..].split("\n\n[Lista dei passi attuale").next().unwrap_or("").to_string()).unwrap_or_default();
                crate::steplog::Log { answer, summary: Some(t), messages: messages[1..].to_vec() }
            } else {
                crate::steplog::Log { answer, summary: None, messages: messages[from.min(messages.len())..].to_vec() }
            };
            crate::steplog::save(d, message_id, &log);
        };
        if !is_sub {
            crate::journal::global().set_message(&message_id);
        }

        let base_len = base_messages.len();
        let mut messages = base_messages.clone();
        let mut all_sources: Vec<WebSource> = Vec::new();
        let mut all_created_files: Vec<CreatedFile> = Vec::new();
        let mut collected_tool_notes: Vec<String> = Vec::new();
        let mut searched_queries: HashSet<String> = HashSet::new();
        let mut read_urls: HashSet<String> = HashSet::new();
        let mut step_counter: usize = 0;

        // Like pi / Codex: the model keeps working until it is done; the cap is only a safety net.
        if !is_sub {
            let _ = self.take_steer(); // leftovers from an older reply are re-sent by the app as normal messages
            self.stopped.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        let allow_steer = (agent_mode || effective_web) && !is_sub;
        let max_tool_rounds = if agent_mode && opts.deep_research {
            36
        } else if agent_mode {
            30
        } else if opts.deep_research {
            18
        } else if effective_web {
            8
        } else {
            0
        };
        let mut last_tps: Option<f64> = None;
        let mut last_tokens: Option<u64> = None;
        let mut last_prompt_tokens: Option<u64> = None;
        let mut cache_use: Option<CacheUse> = None;
        let mut final_visible_text = String::new();
        let mut cancelled = false;
        let mut need_clean_synthesis = false;

        // reliability: context size (automatic compaction), repeated calls, errors in a row, final check
        let mut compactions = 0usize;
        let mut compacted = false; // something was really moved out of the conversation
        let mut edit_epoch = 0usize; // files changed: the same check can be repeated
        let mut call_counts: HashMap<String, usize> = HashMap::new();
        let mut err_streak = 0usize;
        let mut call_seq = 0usize;
        let mut last_modify_seq = 0usize;
        let mut last_check_seq = 0usize;
        let mut verify_nudged = false;
        // the agent's to-do list: checked before the final answer, reminded when forgotten, kept through compactions
        let mut todo_state: Vec<Value> = Vec::new();
        let mut last_todo_seq = 0usize;
        let mut todo_nudged = false;

        // Deep Research in visible steps (ideas from local-deep-research and open_deep_research, MIT): a plan the
        // user sees as a list, one researcher per sub-question working in parallel, then the agent checks, fills
        // the gaps and writes the report in the normal loop below.
        if opts.deep_research && !is_sub && effective_web && max_tool_rounds > 0 && !*rx.borrow() {
            let question = history.iter().rev().find(|m| m.role == "user").map(|m| match &m.content {
                Value::String(t) => t.clone(),
                Value::Array(a) => a.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(" "),
                _ => String::new(),
            }).unwrap_or_default();
            if question.trim().len() > 12 {
                step_counter += 1;
                let plan_id = format!("plan_{step_counter}");
                on_event(step_event(&message_id, &plan_id, "plan", "Deep Research: preparo il piano".into(), None, false, None));
                let plan = self.complete_once(base_url, model_alias,
                    "Sei il pianificatore di una ricerca approfondita. Scomponi la domanda in 2-3 sotto-domande di ricerca indipendenti, concrete e verificabili sul web, che insieme coprono tutta la domanda. Rispondi SOLO con un array JSON di stringhe, nella lingua della domanda.",
                    &format!("Data di oggi: {today}.\nDomanda: {question}"), 600).await.map(|t| parse_research_plan(&t)).unwrap_or_default();
                let subs = if plan.is_empty() { vec![question.trim().chars().take(300).collect::<String>()] } else { plan };
                on_event(step_event(&message_id, &plan_id, "plan", format!("Piano: {} sotto-domande", subs.len()), Some(subs.iter().map(|q| format!("• {q}")).collect::<Vec<_>>().join("\n")), true, None));
                let mut items: Vec<Value> = subs.iter().map(|q| json!({ "content": format!("Ricerca: {q}"), "status": "in_progress" })).collect();
                items.push(json!({ "content": "Confronta le fonti e chiarisci lacune e contraddizioni", "status": "pending" }));
                items.push(json!({ "content": "Scrivi il report finale con le fonti", "status": "pending" }));
                on_event(step_event(&message_id, "todo", "todo", format!("To-do · 0/{} completati", items.len()), Some(Value::Array(items.clone()).to_string()), true, None));
                let mut reports = String::new();
                for (b, chunk) in subs.chunks(3).enumerate() {
                    if *rx.borrow() || self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    let tasks: Vec<(String, String)> = chunk.iter().enumerate().map(|(k, q)| (format!("ricercatore {}", b * 3 + k + 1), format!(
                        "Domanda principale (contesto): {question}\n\nLa tua parte: {q}\n\nCerca con web_search (più query diverse) e leggi le fonti migliori con fetch_url, preferendo fonti primarie e recenti. Riporta i fatti trovati con numeri e date, ognuno con il link della fonte. Segnala se le fonti non sono d'accordo."))).collect();
                    step_counter += 1;
                    let sid = format!("research_{step_counter}");
                    reports.push_str(&self.run_swarm(&tasks, base_url, model_alias, reasoning_effort, true, &workspace_dir, temperature, &message_id, &sid, &mut rx, &mut on_event, false, &mut all_sources).await);
                }
                for it in items.iter_mut() {
                    if it["status"] == "in_progress" { it["status"] = json!("completed"); }
                }
                let k = items.len() - 2;
                items[k]["status"] = json!("in_progress");
                let done_n = items.iter().filter(|i| i["status"] == "completed").count();
                on_event(step_event(&message_id, "todo", "todo", format!("To-do · {done_n}/{} completati", items.len()), Some(Value::Array(items.clone()).to_string()), true, None));
                todo_state = items;
                last_todo_seq = call_seq;
                collected_tool_notes.push(format!("### Ricerca preliminare (swarm)\n{}", reports.chars().take(8000).collect::<String>()));
                let todo_step = if agent_mode { format!(" (3) aggiorna la lista dei passi con todo_write ({});", todo_text(&todo_state)) } else { String::new() };
                messages.push(json!({ "role": "user", "content": format!(
                    "[Ricerca preliminare: {} ricercatori hanno lavorato in parallelo sulle sotto-domande]\n\n{reports}\n\nOra: (1) confronta i resoconti e trova lacune o contraddizioni; (2) se serve chiariscile con ricerche mirate (web_search, fetch_url);{todo_step} poi scrivi il report finale: sintesi iniziale, analisi per punti, tabella comparativa se utile, e le fonti come link.",
                    subs.len()) }));
            }
        }

        for turn in 0..=max_tool_rounds {
            if *rx.borrow() || self.stopped.load(std::sync::atomic::Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            // about 80% of the context used: the older steps become a summary before the next request
            if ctx_size > 0 && compactions < 6 && last_prompt_tokens.unwrap_or(0) as f64 > ctx_size as f64 * 0.8 {
                step_counter += 1;
                let sid = format!("compact_{step_counter}");
                on_event(step_event(&message_id, &sid, "compact", "Contesto quasi pieno: riassumo i passi più vecchi".into(), None, false, None));
                let done = self.compact_agent_messages(base_url, model_alias, &mut messages, 6, &workspace_dir).await;
                compactions += 1;
                compacted |= done.is_some();
                keep_todo_in_system(&mut messages, &todo_state);
                last_prompt_tokens = Some(0);
                on_event(step_event(&message_id, &sid, "compact", done.unwrap_or_else(|| "Niente da riassumere".into()), None, true, None));
            }
            // the user wrote while we were working: show it in the timeline and let the model read it now
            if turn > 0 && allow_steer {
                for (k, text) in self.take_steer().into_iter().enumerate() {
                    on_event(step_event(&message_id, &format!("steer-{turn}-{k}"), "user", text.clone(), None, true, None));
                    messages.push(json!({ "role": "user", "content": format!("[Messaggio aggiunto dall'utente mentre lavoravi]\n{text}") }));
                }
            }

            let allow_tools = any_tools && turn < max_tool_rounds;
            let mut body = json!({
                "model": model_alias,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
                "temperature": temperature.clamp(0.0, 2.0),
            });
            apply_reasoning_for_model(&mut body, reasoning_effort, &effort_levels);
            if allow_tools {
                body["tools"] = self.all_tool_defs(effective_web, agent_mode);
                body["tool_choice"] = Value::String("auto".into());
            }

            let res = self
                .run_turn_resilient(
                    &endpoint,
                    body,
                    reasoning_effort,
                    allow_tools,
                    &message_id,
                    &mut rx,
                    last_tps,
                    &mut step_counter,
                    &mut on_event,
                )
                .await;

            last_tps = res.tps.or(last_tps);
            last_tokens = res.total_tokens.or(last_tokens);
            last_prompt_tokens = res.prompt_tokens.or(last_prompt_tokens);
            cache_use = CacheUse::add(cache_use, res.cache_tokens, res.prompt_tokens);
            // after every step, not only at the end: context used and cache, on screen while the agent works
            on_event(ChatDeltaEvent { prompt_tokens: res.prompt_tokens, total_tokens: res.total_tokens, cache_use, ..step_event(&message_id, "", "", String::new(), None, true, None) }.without_step());
            if res.cancelled {
                cancelled = true;
                break;
            }
            if let Some(err) = res.fatal_error.as_ref().filter(|e| is_context_overflow(e) && compactions < 6) {
                let _ = err;
                step_counter += 1;
                let sid = format!("compact_{step_counter}");
                on_event(step_event(&message_id, &sid, "compact", "Il contesto è pieno: riassumo i passi più vecchi e riprovo".into(), None, false, None));
                let done = self.compact_agent_messages(base_url, model_alias, &mut messages, 4, &workspace_dir).await;
                let ok = done.is_some();
                compactions += 1;
                compacted |= ok;
                keep_todo_in_system(&mut messages, &todo_state);
                on_event(step_event(&message_id, &sid, "compact", done.map(|d| d.replace(": continuo", ": riprovo")).unwrap_or_else(|| "Non c'è più niente da riassumere".into()), None, true, None));
                if ok {
                    continue;
                }
            }
            if let Some(err) = res.fatal_error {
                save_steps(&messages, base_len, compacted, &message_id);
                on_event(ChatDeltaEvent {
                    message_id,
                    content_delta: String::new(),
                    keep_as_note: false,
                    replace_content: None,
                    reasoning_delta: String::new(),
                    tokens_per_sec: last_tps,
                    total_tokens: last_tokens,
            cache_use,
            prompt_tokens: last_prompt_tokens,
                    tool_step: None,
                    sources: if all_sources.is_empty() { None } else { Some(all_sources) },
                    created_files: if all_created_files.is_empty() { None } else { Some(all_created_files) },
                    done: true,
                    error: Some(err),
                });
                let mut guard = self.cancel_tx.lock().await;
                *guard = None;
                return;
            }

            // Collect tool calls (native OpenAI OR XML fallback) ONLY when allow_tools is true
            let mut pending_calls: Vec<ParsedToolCall> = Vec::new();
            let mut used_native_tools = false;
            if allow_tools {
                if !res.raw_tool_calls.is_empty() {
                    used_native_tools = true;
                    let mut indices: Vec<usize> = res.raw_tool_calls.keys().copied().collect();
                    indices.sort_unstable();
                    for idx in indices {
                        if let Some((id, name, args_str)) = res.raw_tool_calls.get(&idx) {
                            if !name.is_empty() {
                                // cut or broken arguments: the tool does not run with half of them, the model is told
                                let args = match serde_json::from_str::<Value>(args_str) {
                                    Ok(v) if v.is_object() => v,
                                    _ if args_str.trim().is_empty() || args_str.trim() == "null" => json!({}),
                                    _ => json!({ BAD_ARGS: args_str.chars().take(200).collect::<String>() }),
                                };
                                // some servers number the calls from zero at every turn: unique in the conversation
                                let id = if id.starts_with("call_") && id.len() < 9 { format!("{id}_{step_counter}_{}", message_id.chars().rev().take(6).collect::<String>()) } else { id.clone() };
                                pending_calls.push(ParsedToolCall { id, name: name.clone(), arguments: args });
                            }
                        }
                    }
                } else {
                    let defs = self.all_tool_defs(effective_web, agent_mode);
                    let names: Vec<String> = defs
                        .as_array()
                        .map(|a| a.iter().filter_map(|d| d.pointer("/function/name").and_then(|n| n.as_str()).map(String::from)).collect())
                        .unwrap_or_default();
                    let known: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
                    let (_cleaned_txt, xml_calls) = extract_text_tool_calls(&res.turn_content, &known);
                    if !xml_calls.is_empty() {
                        pending_calls = xml_calls;
                        // text written before the call is a guess made without the data: never show it
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: Some(String::new()),
                            reasoning_delta: String::new(),
                            tokens_per_sec: last_tps,
                            total_tokens: last_tokens,
            cache_use,
            prompt_tokens: last_prompt_tokens,
                            tool_step: None,
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                    }
                }
            }

            if pending_calls.is_empty() && agent_mode && !verify_nudged && last_modify_seq > last_check_seq && turn + 2 < max_tool_rounds {
                // files were changed and nothing was checked after: one look before saying it is done
                verify_nudged = true;
                messages.push(json!({ "role": "assistant", "content": res.turn_content.clone() }));
                messages.push(json!({ "role": "user", "content": "[Controllo automatico] Prima di concludere verifica davvero il risultato: rileggi i file che hai modificato (read_file) oppure rilancia il comando o il test (run_shell). Se trovi un errore correggilo. Poi scrivi la risposta finale." }));
                step_counter += 1;
                on_event(step_event(&message_id, &format!("verify_{step_counter}"), "verify", "Verifico il risultato prima di concludere".into(), None, true, None));
                on_event(ChatDeltaEvent {
                    message_id: message_id.clone(),
                    content_delta: String::new(),
                    keep_as_note: false,
                    replace_content: Some(String::new()),
                    reasoning_delta: String::new(),
                    tokens_per_sec: last_tps,
                    total_tokens: last_tokens,
                    cache_use,
                    prompt_tokens: last_prompt_tokens,
                    tool_step: None,
                    sources: None,
                    created_files: None,
                    done: false,
                    error: None,
                });
                continue;
            }
            let unfinished = todo_state.iter().filter(|i| i["status"] != "completed").count();
            if pending_calls.is_empty() && agent_mode && unfinished > 0 && !todo_nudged && turn + 2 < max_tool_rounds {
                // the plan still has steps to do: finish them, or say in the list that they are done / not needed
                todo_nudged = true;
                messages.push(json!({ "role": "assistant", "content": res.turn_content.clone() }));
                messages.push(json!({ "role": "user", "content": format!("[Controllo automatico della lista] La tua lista ha ancora {unfinished} passi non completati ({}). Se li hai già fatti, aggiorna la lista con todo_write segnandoli completed; se mancano, falli ora; se non servono più, toglili dalla lista. Poi scrivi la risposta finale.", todo_text(&todo_state)) }));
                step_counter += 1;
                on_event(step_event(&message_id, &format!("todochk_{step_counter}"), "verify", format!("Controllo la lista: {unfinished} passi non completati"), None, true, None));
                on_event(ChatDeltaEvent {
                    message_id: message_id.clone(),
                    content_delta: String::new(),
                    keep_as_note: false,
                    replace_content: Some(String::new()),
                    reasoning_delta: String::new(),
                    tokens_per_sec: last_tps,
                    total_tokens: last_tokens,
                    cache_use,
                    prompt_tokens: last_prompt_tokens,
                    tool_step: None,
                    sources: None,
                    created_files: None,
                    done: false,
                    error: None,
                });
                continue;
            }
            if pending_calls.is_empty() {
                final_visible_text = strip_tool_xml_for_display(&res.turn_content);
                if final_visible_text.is_empty() {
                    // Model produced ONLY reasoning or empty output -> force clean synthesis!
                    need_clean_synthesis = true;
                }
                break;
            }

            // Record assistant tool_calls message
            if used_native_tools {
                let tc_wire: Vec<Value> = pending_calls
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.id,
                            "type": "function",
                            "function": {
                                "name": c.name,
                                "arguments": c.arguments.to_string()
                            }
                        })
                    })
                    .collect();
                messages.push(json!({
                    "role": "assistant",
                    "content": if res.turn_content.is_empty() { Value::Null } else { Value::String(res.turn_content.clone()) },
                    "tool_calls": tc_wire,
                }));
            } else {
                let calls_txt = pending_calls
                    .iter()
                    .map(|c| format!("```tool_code\n{}({})\n```", c.name, c.arguments))
                    .collect::<Vec<_>>()
                    .join("\n");
                messages.push(json!({ "role": "assistant", "content": calls_txt }));
            }

            // Execute each tool call and emit live step + clickable source cards
            let is_last_tool_round = turn + 1 >= max_tool_rounds;
            let mut round_shot: Option<Value> = None; // goes after all the tool results of this round
            let mut round_pics: Vec<Value> = Vec::new();
            for call in pending_calls {
                step_counter += 1;
                let step_id = format!("step_{step_counter}");
                // the same call with the same arguments a third time: it will not give anything new
                let times = {
                    let n = call_counts.entry(format!("{edit_epoch}|{}|{}", call.name, call.arguments)).or_insert(0);
                    *n += 1;
                    *n
                };
                // a page is scrolled and a command waited for with the same arguments many times: that is not a loop
                let many = call.name.starts_with("browser_") || call.name == "shell_job";
                let repeated = times > if many { 12 } else { 2 } && call.name != "todo_write";
                if repeated {
                    on_event(step_event(&message_id, &format!("{step_id}_rep"), "verify", format!("Fermato: {} ripetuto con gli stessi dati", call.name), None, true, None));
                }
                // permissions (Plan / Chiedi / Auto / Accesso completo)
                let cur_mode = crate::permissions::mode();
                let refused: Option<String> = if self.stop_asked(&rx) {
                    Some("Interrotto dall'utente: non eseguito.".into())
                } else if let Some(raw) = call.arguments.get(BAD_ARGS).and_then(|v| v.as_str()) {
                    let msg = format!("Errore: gli argomenti di `{}` non sono un JSON valido o sono stati tagliati (iniziano con: {raw}). Non ho eseguito nulla: ripeti la chiamata con argomenti completi. Se il contenuto è molto lungo, dividilo in più chiamate.", call.name);
                    on_event(step_event(&message_id, &format!("{step_id}_arg"), "verify", format!("Chiamata incompleta: {}", call.name), None, true, None));
                    Some(msg)
                } else if let Some(why) = crate::permissions::never(&call.name, &call.arguments, &workspace_dir) {
                    on_event(step_event(&message_id, &format!("{step_id}_no"), "approval", format!("Bloccato: {why}"), None, true, None));
                    Some(format!("Errore: bloccato per sicurezza ({why}). Vale con qualsiasi permesso: non riprovare in altri modi. Se serve davvero, spiega all'utente come farlo da solo."))
                } else if repeated {
                    Some(format!("Hai già chiamato `{}` {} volte con gli stessi argomenti: il risultato non cambierà. Cambia strategia (altri argomenti, un altro strumento) oppure, se hai già quello che ti serve, scrivi la risposta.", call.name, times - 1))
                } else if crate::permissions::is_plan_blocked(cur_mode, &call.name) {
                    on_event(step_event(
                        &message_id,
                        &format!("{step_id}_plan"),
                        "approval",
                        format!("Modalità Plan (sola lettura): bloccato {}", call.name),
                        None,
                        true,
                        None,
                    ));
                    Some(
                        "Modalità PLAN (sola lettura) attiva: non modificare file o eseguire comandi mutanti. Completa la tua analisi di sola lettura e presenta all'utente un piano dettagliato che potrà poi eseguire passando a modalità Auto/Build."
                            .to_string(),
                    )
                } else if crate::permissions::interactive() {
                    match crate::permissions::needs_question(cur_mode, &call.name, &call.arguments, &workspace_dir) {
                        Some(q) => {
                            let ask_id = format!("{message_id}:{step_id}:ask");
                            let sid = format!("{step_id}_ask");
                            let (mid, qq) = (message_id.clone(), (q.label.clone(), q.detail.clone()));
                            let open_ev = step_event(&mid, &sid, "approval", qq.0.clone(), Some(format!("{}\u{1}{}", ask_id, qq.1)), false, None);
                            let allowed = crate::permissions::ask(&ask_id, || on_event(open_ev)).await;
                            let verdict = if allowed { format!("Consentito: {}", q.label.trim_end_matches('?')) } else { format!("Rifiutato: {}", q.label.trim_end_matches('?')) };
                            on_event(step_event(&message_id, &sid, "approval", verdict, Some(q.detail.clone()), true, None));
                            if allowed { None } else { Some("L'utente NON ha dato il permesso per questa azione. Non ripeterla e non aggirarla con altri strumenti: spiega cosa volevi fare e chiedi come procedere.".to_string()) }
                        }
                        None => None,
                    }
                } else {
                    None
                };
                let mut pending_image: Option<String> = None;
                let tool_output = if let Some(msg) = refused { msg } else { match call.name.as_str() {
                    "web_search" => {
                        let mut wanted: Vec<String> = Vec::new();
                        match call.arguments.get("queries") {
                            Some(Value::Array(arr)) => wanted.extend(arr.iter().filter_map(|q| q.as_str()).map(|q| q.trim().to_string())),
                            Some(Value::String(one)) => wanted.push(one.trim().to_string()),
                            _ => {}
                        }
                        if let Some(q) = call.arguments.get("query").and_then(|v| v.as_str()) {
                            wanted.push(q.trim().to_string());
                        }
                        let req_focus = call
                            .arguments
                            .get("focus")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().to_ascii_lowercase())
                            .filter(|s| s.split(',').all(|f| matches!(f.trim(), "all" | "academic" | "coding" | "social" | "news")))
                            .unwrap_or_else(|| default_focus.clone());
                        let mut queries: Vec<String> = Vec::new();
                        for q in wanted {
                            let dedup_key = format!("{req_focus}|{}", q.to_lowercase());
                            if !q.is_empty() && queries.len() < 4 && searched_queries.insert(dedup_key) {
                                queries.push(q);
                            }
                        }
                        if queries.is_empty() {
                            "Queste ricerche sono già state fatte: usa i risultati ricevuti (citandoli con [n]) oppure cerca con query diverse.".to_string()
                        } else {
                            let focus_tag = if req_focus != "all" { format!(" [{req_focus}]") } else { String::new() };
                            let label_q = queries.iter().map(|q| format!("\"{q}\"")).collect::<Vec<_>>().join(" · ");
                            on_event(step_event(&message_id, &step_id, "search", format!("Cerco{focus_tag} {label_q}"), None, false, None));
                            let found = self.search_many_focused(&queries, &req_focus).await;
                            for s in &found {
                                if !all_sources.iter().any(|x| x.url == s.url) {
                                    all_sources.push(s.clone());
                                }
                            }
                            let read_cap = if opts.deep_research { 5 } else { 4 };
                            let excerpt_cap = if opts.deep_research { 3500 } else { 2500 };
                            let to_read: Vec<String> = found
                                .iter()
                                .filter(|s| readable_candidate(s) && !read_urls.contains(&s.url))
                                .take(read_cap)
                                .map(|s| s.url.clone())
                                .collect();
                            if !to_read.is_empty() {
                                on_event(step_event(
                                    &message_id,
                                    &step_id,
                                    "search",
                                    format!("Leggo {} pagine trovate…", to_read.len()),
                                    None,
                                    false,
                                    Some(all_sources.clone()),
                                ));
                            }
                            let pages = self.read_many(&to_read).await;
                            let mut excerpts: HashMap<String, String> = HashMap::new();
                            for (u, page) in to_read.iter().zip(pages) {
                                read_urls.insert(u.clone());
                                if let Some(t) = page {
                                    excerpts.insert(u.clone(), t);
                                }
                            }
                            let num = |url: &str, all: &[WebSource]| all.iter().position(|x| x.url == url).map(|i| i + 1).unwrap_or(0);
                            let detail = found
                                .iter()
                                .map(|s| format!("[{}] {} — {}{}", num(&s.url, &all_sources), s.title, s.domain, if excerpts.contains_key(&s.url) { " ✓ letta" } else { "" }))
                                .collect::<Vec<_>>()
                                .join("\n");
                            on_event(step_event(
                                &message_id,
                                &step_id,
                                "search",
                                format!("Ricerca{focus_tag} {label_q} · {} fonti, {} pagine lette", found.len(), excerpts.len()),
                                Some(detail),
                                true,
                                Some(all_sources.clone()),
                            ));
                            if found.is_empty() {
                                "Nessun risultato: prova query diverse, più brevi o in inglese.".to_string()
                            } else {
                                let mut out = String::new();
                                for s in &found {
                                    out.push_str(&format!("[{}] {} — {}\nURL: {}\n", num(&s.url, &all_sources), s.title, s.domain, s.url));
                                    match excerpts.get(&s.url) {
                                        Some(t) => out.push_str(&format!("Testo della pagina (estratto):\n{}\n\n", t.chars().take(excerpt_cap).collect::<String>())),
                                        None => out.push_str(&format!("{}\n\n", s.snippet)),
                                    }
                                }
                                out.push_str("Cita queste fonti nel testo con il loro numero [n].");
                                collected_tool_notes.push(format!("### Ricerca {label_q}\n{}", out.chars().take(6000).collect::<String>()));
                                out
                            }
                        }
                    }
                    "fetch_url" => {
                        let url_arg = call
                            .arguments
                            .get("url")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let dom = domain_of(&url_arg);
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id.clone(),
                                kind: "fetch".into(),
                                label: format!("Lettura pagina: {dom}"),
                                detail: None,
                                done: false,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        match self.exec_fetch_url(&url_arg).await {
                            Ok((txt, src)) => {
                                read_urls.insert(src.url.clone());
                                let header = format!("{}\nURL: {}", src.title, src.url);
                                if !all_sources.iter().any(|x| x.url == src.url) {
                                    all_sources.push(src.clone());
                                }
                                let n = all_sources.iter().position(|x| x.url == src.url).map(|i| i + 1).unwrap_or(0);
                                on_event(ChatDeltaEvent {
                                    message_id: message_id.clone(),
                                    content_delta: String::new(),
                                    keep_as_note: false,
                                    replace_content: None,
                                    reasoning_delta: String::new(),
                                    tokens_per_sec: None,
                                    total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
                                    tool_step: Some(ToolStep {
                                        id: step_id,
                                        kind: "fetch".into(),
                                        label: format!("Letta pagina: {dom}"),
                                        detail: Some(txt.chars().take(1200).collect()),
                                        done: true,
                                    }),
                                    sources: Some(all_sources.clone()),
                                    created_files: None,
                                    done: false,
                                    error: None,
                                });
                                collected_tool_notes.push(format!("### [{n}] Pagina letta ({dom})\n{}", txt.chars().take(4000).collect::<String>()));
                                format!("[{n}] {header}\n\n{txt}\n\nCita questa fonte come [{n}].")
                            }
                            Err(err_m) => {
                                on_event(ChatDeltaEvent {
                                    message_id: message_id.clone(),
                                    content_delta: String::new(),
                                    keep_as_note: false,
                                    replace_content: None,
                                    reasoning_delta: String::new(),
                                    tokens_per_sec: None,
                                    total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
                                    tool_step: Some(ToolStep {
                                        id: step_id,
                                        kind: "fetch".into(),
                                        label: format!("Impossibile leggere {dom}"),
                                        detail: Some(err_m.clone()),
                                        done: true,
                                    }),
                                    sources: None,
                                    created_files: None,
                                    done: false,
                                    error: None,
                                });
                                if err_m.contains("404") {
                                    // usually an address the model made up: send it back to real links
                                    format!("{err_m}\nLa pagina non esiste: non inventare indirizzi. Apri solo link presi dai risultati di web_search o dalle pagine già lette.")
                                } else {
                                    err_m
                                }
                            }
                        }
                    }
                    "list_files" => {
                        let p = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or(".").to_string();
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id.clone(),
                                kind: "fs".into(),
                                label: format!("Esploro cartella: {p}"),
                                detail: None,
                                done: false,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        let res = crate::harness::tool_list_files(&workspace_dir, &p);
                        let (lbl, out_str) = match res {
                            Ok(s) => (format!("Esplorata cartella: {p}"), s),
                            Err(e) => (format!("Errore cartella: {p}"), e),
                        };
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id,
                                kind: "fs".into(),
                                label: lbl,
                                detail: Some(out_str.chars().take(2500).collect()),
                                done: true,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        collected_tool_notes.push(format!("### Cartella `{p}`\n{out_str}"));
                        out_str
                    }
                    "web_guidance" => {
                        let what = call.arguments.get("id").and_then(|v| v.as_str()).filter(|x| !x.trim().is_empty()).map(|x| format!("Guida web: {x}"))
                            .unwrap_or_else(|| format!("Cerco nelle guide web: {}", call.arguments.get("query").and_then(|v| v.as_str()).unwrap_or("")));
                        let out_str = crate::web_guidance::tool(&call.arguments).await;
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id,
                                kind: "search".into(),
                                label: what,
                                detail: Some(out_str.chars().take(2500).collect()),
                                done: true,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        out_str
                    }
                    "read_file" => {
                        let p = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let s_line = call.arguments.get("start_line").and_then(|v| v.as_u64()).map(|n| n as usize);
                        let e_line = call.arguments.get("end_line").and_then(|v| v.as_u64()).map(|n| n as usize);
                        let range_lbl = match (s_line, e_line) {
                            (Some(a), Some(b)) => format!(" ({a}-{b})"),
                            (Some(a), None) => format!(" (da riga {a})"),
                            _ => String::new(),
                        };
                        on_event(step_event(&message_id, &step_id, "read", format!("Apro file: {p}{range_lbl}"), None, false, None));
                        let res = match crate::harness::read_picture(&workspace_dir, &p) {
                            // the picture itself goes to models that see; the others are told
                            Some(Ok((note, url))) if sees_pictures(base_url, model_alias) => { pending_image = Some(url); Ok(format!("{note} L'immagine è nel messaggio che segue.")) }
                            Some(Ok((note, _))) => Err(format!("Errore: {note} Con il modello in uso le immagini dei file non si possono guardare: dillo all'utente, oppure usa un comando per ricavarne i dati.")),
                            Some(Err(e)) => Err(e),
                            None => crate::harness::tool_read_file_range(&workspace_dir, &p, s_line, e_line),
                        };
                        let (lbl, out_str) = match res {
                            Ok(s) => (format!("Letto file: {p}{range_lbl}"), s),
                            Err(e) => (format!("Errore lettura: {p}"), e),
                        };
                        on_event(step_event(&message_id, &step_id, "read", lbl, Some(out_str.chars().take(3000).collect()), true, None));
                        collected_tool_notes.push(format!("### File letto `{p}`\n{}", out_str.chars().take(4000).collect::<String>()));
                        out_str
                    }
                    "grep_search" => {
                        let pat = call.arguments.get("pattern").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let rel = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let inc = call.arguments.get("include").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let ci = call.arguments.get("case_insensitive").and_then(|v| v.as_bool()).unwrap_or(true);
                        on_event(step_event(&message_id, &step_id, "search", format!("Grep `{pat}`"), None, false, None));
                        let (lbl, out_str) = match crate::harness::tool_grep_search(&workspace_dir, &pat, &rel, &inc, ci) {
                            Ok(s) => (format!("Grep `{pat}` completato"), s),
                            Err(e) => (format!("Errore grep `{pat}`"), e),
                        };
                        on_event(step_event(&message_id, &step_id, "search", lbl, Some(out_str.chars().take(2500).collect()), true, None));
                        out_str
                    }
                    "glob_files" => {
                        let pat = call.arguments.get("pattern").and_then(|v| v.as_str()).unwrap_or("**/*").to_string();
                        let rel = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        on_event(step_event(&message_id, &step_id, "fs", format!("Cerco file `{pat}`"), None, false, None));
                        let (lbl, out_str) = match crate::harness::tool_glob_files(&workspace_dir, &pat, &rel) {
                            Ok(s) => (format!("File trovati per `{pat}`"), s),
                            Err(e) => (format!("Errore ricerca file `{pat}`"), e),
                        };
                        on_event(step_event(&message_id, &step_id, "fs", lbl, Some(out_str.chars().take(2500).collect()), true, None));
                        out_str
                    }
                    "memory_save" => {
                        let text = call.arguments.get("text").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let cat = call.arguments.get("category").and_then(|v| v.as_str()).unwrap_or("generale").to_string();
                        let out_str = if let Some(dd) = opts.data_dir.as_deref() {
                            match crate::sync::memory_save_dir(dd, &text, &cat) {
                                Ok(_) => format!("Memoria salvata [{cat}]: {text}"),
                                Err(e) => format!("Errore salvataggio memoria: {e}"),
                            }
                        } else {
                            "Memoria persistente non disponibile in questo contesto.".into()
                        };
                        on_event(step_event(&message_id, &step_id, "memory", format!("Ricordato: {}", text.chars().take(60).collect::<String>()), Some(out_str.clone()), true, None));
                        out_str
                    }
                    "memory_delete" => {
                        let q = call.arguments.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let out_str = if let Some(dd) = opts.data_dir.as_deref() {
                            match crate::sync::memory_delete_dir(dd, &q) {
                                Ok(n) => format!("Rimosse {n} note dalla memoria persistente."),
                                Err(e) => format!("Errore rimozione memoria: {e}"),
                            }
                        } else {
                            "Memoria persistente non disponibile in questo contesto.".into()
                        };
                        on_event(step_event(&message_id, &step_id, "memory", "Memoria aggiornata".into(), Some(out_str.clone()), true, None));
                        out_str
                    }
                    "write_file" => {
                        let p = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let content = call.arguments.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let write_preview: String = content.chars().take(4500).collect();
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id.clone(),
                                kind: "write".into(),
                                label: format!("Scrivo file: {p}"),
                                detail: Some(write_preview.clone()),
                                done: false,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        let (lbl, out_str) = match crate::harness::tool_write_file(&workspace_dir, &p, &content) {
                            Ok(saved) => {
                                let name = saved.file_name().and_then(|n| n.to_str()).unwrap_or(&p).to_string();
                                let full_path = saved.to_string_lossy().to_string();
                                if !all_created_files.iter().any(|f| f.path == full_path) {
                                    all_created_files.push(CreatedFile { name: name.clone(), path: full_path.clone() });
                                }
                                (format!("Salvato file: {name}"), format!("File salvato con successo in: {full_path}"))
                            }
                            Err(e) => (format!("Errore scrittura: {p}"), e),
                        };
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id,
                                kind: "write".into(),
                                label: lbl,
                                detail: Some(if content.chars().count() > 4500 {
                                    format!("{write_preview}\n...[+{} caratteri]", content.chars().count() - 4500)
                                } else {
                                    write_preview
                                }),
                                done: true,
                            }),
                            sources: None,
                            created_files: if all_created_files.is_empty() { None } else { Some(all_created_files.clone()) },
                            done: false,
                            error: None,
                        });
                        collected_tool_notes.push(format!("### File scritto `{p}`\n{out_str}"));
                        out_str
                    }
                    "edit_file" => {
                        let p = call.arguments.get("path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let g = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                        // some models send the list as a JSON string
                        let list = match call.arguments.get("edits") {
                            Some(Value::String(t)) => serde_json::from_str::<Value>(t).ok().and_then(|v| v.as_array().cloned()),
                            Some(Value::Array(a)) => Some(a.clone()),
                            _ => None,
                        }.unwrap_or_default();
                        let mut edits: Vec<(String, String)> = list.iter().map(|e| (g(e, "find"), g(e, "replace"))).collect();
                        if edits.is_empty() || !g(&call.arguments, "find").is_empty() {
                            edits.insert(0, (g(&call.arguments, "find"), g(&call.arguments, "replace")));
                        }
                        let all = call.arguments.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false);
                        let diff_preview = edits.iter().map(|(f, r)| format!("- {}\n+ {}", f.chars().take(1200).collect::<String>(), r.chars().take(1200).collect::<String>())).collect::<Vec<_>>().join("\n");
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id.clone(),
                                kind: "edit".into(),
                                label: format!("Modifico documento: {p}"),
                                detail: Some(diff_preview.clone()),
                                done: false,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        let (lbl, out_str, final_diff) = match crate::harness::tool_edit_file_multi(&workspace_dir, &p, &edits, all) {
                            Ok((saved, count, diff)) => {
                                let name = saved.file_name().and_then(|n| n.to_str()).unwrap_or(&p).to_string();
                                let full_path = saved.to_string_lossy().to_string();
                                if !all_created_files.iter().any(|f| f.path == full_path) {
                                    all_created_files.push(CreatedFile { name: name.clone(), path: full_path.clone() });
                                }
                                (
                                    format!("Modificato {name} ({count} sostituzioni)"),
                                    format!("Documento modificato con successo ({count} sostituzioni) in: {full_path}"),
                                    diff,
                                )
                            }
                            Err(e) => (format!("Errore modifica: {p}"), e, diff_preview.clone()),
                        };
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id,
                                kind: "edit".into(),
                                label: lbl,
                                detail: Some(final_diff),
                                done: true,
                            }),
                            sources: None,
                            created_files: if all_created_files.is_empty() { None } else { Some(all_created_files.clone()) },
                            done: false,
                            error: None,
                        });
                        collected_tool_notes.push(format!("### Documento modificato `{p}`\n{out_str}"));
                        out_str
                    }
                    "extract_zip" => {
                        let zp = call.arguments.get("zip_path").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let dest = call.arguments.get("dest_dir").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id.clone(),
                                kind: "zip".into(),
                                label: format!("Estraggo archivio: {zp}"),
                                detail: None,
                                done: false,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        let (lbl, out_str) = match crate::harness::tool_extract_zip(&workspace_dir, &zp, &dest) {
                            Ok(msg) => (format!("Estratto archivio: {zp}"), msg),
                            Err(e) => (format!("Errore estrazione: {zp}"), e),
                        };
                        on_event(ChatDeltaEvent {
                            message_id: message_id.clone(),
                            content_delta: String::new(),
                            keep_as_note: false,
                            replace_content: None,
                            reasoning_delta: String::new(),
                            tokens_per_sec: None,
                            total_tokens: None,
                            cache_use: None,
                            prompt_tokens: None,
                            tool_step: Some(ToolStep {
                                id: step_id,
                                kind: "zip".into(),
                                label: lbl,
                                detail: Some(out_str.clone()),
                                done: true,
                            }),
                            sources: None,
                            created_files: None,
                            done: false,
                            error: None,
                        });
                        collected_tool_notes.push(format!("### Estrazione ZIP `{zp}`\n{out_str}"));
                        out_str
                    }
                    #[cfg(any(target_os = "linux", windows))]
                    "run_shell" | "shell_job" => {
                        use crate::shell;
                        let int = |k: &str| call.arguments.get(k).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|t| t.trim_start_matches('#').parse().ok())));
                        let action = call.arguments.get("action").and_then(|v| v.as_str()).unwrap_or("status").to_string();
                        let new = call.name == "run_shell";
                        let cmd = call.arguments.get("command").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let job = if new {
                            shell::start(&workspace_dir, &cmd).await
                        } else {
                            match int("id") { Some(n) => shell::job(n as u32), None => shell::latest() }.ok_or_else(|| "Errore: nessun comando con questo numero. Usa action \"list\".".to_string())
                        };
                        let out_str = if !new && action == "list" {
                            let l = shell::running();
                            if l.is_empty() { "Nessun comando in esecuzione.".to_string() } else { l.iter().map(|j| format!("#{} · {} s · {}", j.id, j.seconds, j.command)).collect::<Vec<_>>().join("\n") }
                        } else {
                            match job {
                                Err(e) => {
                                    on_event(step_event(&message_id, &step_id, "shell", format!("Errore comando: {}", cmd.chars().take(60).collect::<String>()), Some(e.clone()), true, None));
                                    e
                                }
                                Ok(job) => {
                                    let short: String = job.command.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
                                    let screen = |j: &shell::Job| {
                                        let t = j.output();
                                        let n = t.chars().count();
                                        format!("$ {}\n\n{}{}", j.command, if n > 3500 { "…" } else { "" }, t.chars().skip(n.saturating_sub(3500)).collect::<String>())
                                    };
                                    let label = match (new, action.as_str()) { (true, _) => "Eseguo comando", (_, "wait") => "Aspetto il comando", (_, "stop") => "Fermo il comando", _ => "Controllo il comando" };
                                    on_event(step_event(&message_id, &step_id, "shell", format!("{label}: {short}"), Some(screen(&job)), false, None));
                                    // a server only needs a moment, to see if it starts or fails at once
                                    let max = match (new, action.as_str()) {
                                        (true, _) if call.arguments.get("background").and_then(|v| v.as_bool()).unwrap_or(false) => 4,
                                        (true, _) => int("timeout").unwrap_or(shell::DEFAULT_WAIT).clamp(1, shell::MAX_WAIT),
                                        (_, "wait") => int("seconds").unwrap_or(shell::DEFAULT_WAIT).clamp(1, shell::MAX_WAIT),
                                        _ => 0,
                                    };
                                    if !new && action == "stop" { job.stop().await; }
                                    let end = std::time::Instant::now() + Duration::from_secs(max);
                                    let mut last = String::new();
                                    while !job.ended() && std::time::Instant::now() < end {
                                        if self.stop_asked(&rx) { job.stop().await; break; }
                                        job.wait(Duration::from_millis(400).min(end.saturating_duration_since(std::time::Instant::now()))).await;
                                        let now = screen(&job);
                                        if now != last && !job.ended() {
                                            on_event(step_event(&message_id, &step_id, "shell", format!("{label}: {short}"), Some(now.clone()), false, None));
                                            last = now;
                                        }
                                    }
                                    let r = job.report();
                                    let label = if r.starts_with("Exit code: 0") { "Eseguito" } else if r.starts_with("Exit code") { "Comando non riuscito" } else if r.contains("fermato dopo") { "Comando fermato" } else { "Continua in background" };
                                    on_event(step_event(&message_id, &step_id, "shell", format!("{label}: {short}"), Some(screen(&job)), true, None));
                                    collected_tool_notes.push(format!("### Comando `{short}`\n{}", crate::shell::head_tail(&r, 700, 1800, "")));
                                    r
                                }
                            }
                        };
                        out_str
                    }
                    "todo_write" => {
                        let (mut items, mut fixes) = normalize_todo(&call.arguments);
                        // a step already done does not go back to "to do" when the model rewrites the list
                        let mut back = 0;
                        for it in items.iter_mut() {
                            if it["status"] != "completed" && todo_state.iter().any(|o| o["status"] == "completed" && o["content"] == it["content"]) {
                                it["status"] = json!("completed");
                                back += 1;
                            }
                        }
                        if back > 0 {
                            fixes.push(format!("{back} passi erano già completati: li lascio completati (se vanno rifatti, riscrivili con un altro nome)"));
                            let (fixed, _) = normalize_todo(&json!({ "items": items }));
                            items = fixed;
                        }
                        if items.is_empty() {
                            "Lista vuota o non leggibile: passa `items` come elenco di {content, status} con status pending, in_progress o completed.".to_string()
                        } else {
                            let done_n = items.iter().filter(|i| i["status"] == "completed").count();
                            on_event(step_event(&message_id, "todo", "todo", format!("To-do · {done_n}/{} completati", items.len()), Some(Value::Array(items.clone()).to_string()), true, None));
                            todo_state = items.clone();
                            last_todo_seq = call_seq + 1;
                            let fix = if fixes.is_empty() { String::new() } else { format!(" Ho corretto: {}.", fixes.join("; ")) };
                            if done_n == items.len() {
                                format!("Lista aggiornata: tutti i {} passi completati.{fix} Verifica il risultato e scrivi la risposta finale.", items.len())
                            } else {
                                format!("Lista aggiornata ({}).{fix} Continua con il passo in corso e aggiorna la lista appena finisce.", todo_text(&items))
                            }
                        }
                    }
                    "run_subagent" => {
                        let task = call.arguments.get("task").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                        let short: String = task.chars().take(70).collect();
                        on_event(step_event(&message_id, &step_id, "agent", format!("Sotto-agente: {short}…"), Some(task.clone()), false, None));
                        let collected = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
                        let col2 = collected.clone();
                        let sub_prefix = step_id.clone();
                        {
                            let fwd = &mut on_event;
                            let cb: Box<dyn FnMut(ChatDeltaEvent) + Send + '_> = Box::new(move |ev: ChatDeltaEvent| {
                                if let Ok(mut c) = col2.lock() {
                                    if let Some(r) = &ev.replace_content { *c = r.clone(); }
                                    c.push_str(&ev.content_delta);
                                }
                                if let Some(mut st) = ev.tool_step.clone() {
                                    if st.kind != "user" && st.kind != "todo" {
                                        st.id = format!("{sub_prefix}-{}", st.id);
                                        st.label = format!("↳ {}", st.label);
                                        fwd(step_event(&ev.message_id, &st.id, &st.kind, st.label, st.detail, st.done, ev.sources.clone()));
                                    }
                                }
                            });
                            self.in_sub.store(true, std::sync::atomic::Ordering::SeqCst);
                            let fut = self.stream_chat_boxed(
                                base_url, model_alias,
                                vec![WireMessage::user(task.clone())],
                                reasoning_effort, effective_web, true, workspace_dir.clone(),
                                Some("Sei un sotto-agente: svolgi SOLO il compito ricevuto con gli strumenti, poi scrivi un resoconto conciso e completo dei risultati (percorsi, dati, fonti).".into()),
                                temperature, message_id.clone(), cb,
                            );
                            fut.await;
                            self.in_sub.store(false, std::sync::atomic::Ordering::SeqCst);
                        }
                        // the sub-run replaced our cancel channel: keep honouring Stop through the flag
                        let report = collected.lock().map(|c| c.clone()).unwrap_or_default();
                        on_event(step_event(&message_id, &step_id, "agent", format!("Sotto-agente finito: {short}"), Some(report.chars().take(3000).collect()), true, None));
                        if report.trim().is_empty() { "Il sotto-agente non ha prodotto un resoconto.".into() } else { report }
                    }
                    "run_subagents" => {
                        let tasks: Vec<(String, String)> = call.arguments.get("tasks").and_then(|v| v.as_array()).cloned().unwrap_or_default().iter()
                            .filter_map(|t| {
                                let task = t.get("task").and_then(|v| v.as_str()).or_else(|| t.as_str()).unwrap_or("").trim().to_string();
                                let role = t.get("role").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                                (!task.is_empty()).then_some((role, task))
                            })
                            .take(3)
                            .collect();
                        if tasks.is_empty() {
                            "Nessun compito ricevuto: passa `tasks` con 2-3 compiti {role, task}.".to_string()
                        } else {
                            self.run_swarm(&tasks, base_url, model_alias, reasoning_effort, effective_web, &workspace_dir, temperature, &message_id, &step_id, &mut rx, &mut on_event, true, &mut all_sources).await
                        }
                    }
                    other => {
                        if let Some(h) = self.options().host.filter(|h| h.tools().iter().any(|t| t.pointer("/function/name").and_then(|n| n.as_str()) == Some(other))) {
                            let (kind, label) = h.step_label(other, &call.arguments);
                            on_event(step_event(&message_id, &step_id, &kind, label.clone(), None, false, None));
                            let out = tokio::select! {
                                r = h.call(other, call.arguments.clone()) => match r {
                                    Ok(o) => o,
                                    Err(e) => format!("Errore: {e}"),
                                },
                                _ = self.until_stopped(&rx) => "Interrotto dall'utente.".to_string(),
                            };
                            let (out, img) = split_tool_image(&out);
                            pending_image = img;
                            on_event(step_event(&message_id, &step_id, &kind, label, Some(out.chars().take(3000).collect()), true, None));
                            collected_tool_notes.push(format!("### {other}\n{}", out.chars().take(2000).collect::<String>()));
                            out
                        } else {
                            format!("Tool sconosciuto: {other}")
                        }
                    }
                } };

                call_seq += 1;
                match call.name.as_str() {
                    "write_file" | "edit_file" | "extract_zip" => { last_modify_seq = call_seq; edit_epoch += 1; }
                    "run_shell" => { last_modify_seq = call_seq; last_check_seq = call_seq; }
                    "read_file" | "grep_search" | "glob_files" | "list_files" => last_check_seq = call_seq,
                    _ => {}
                }
                err_streak = if !repeated && looks_like_tool_error(&tool_output) { err_streak + 1 } else { 0 };
                // the browser screenshot reaches models that read images, right after the tool result
                let vision = sees_pictures(base_url, model_alias);
                let from_file = call.name == "read_file";
                if let Some(m) = pending_image.take().filter(|_| vision).map(|img| {
                    json!({ "role": "user", "content": [
                        { "type": "text", "text": if from_file { format!("[Immagine del file {}]", call.arguments["path"].as_str().unwrap_or("")) } else { format!("{SHOT_TAG} dopo `{}`: i riquadri arancioni con il numero sono gli elementi cliccabili.", call.name) } },
                        { "type": "image_url", "image_url": { "url": img } }
                    ] })
                }) {
                    if from_file { round_pics.push(m); } else { round_shot = Some(m); }
                }
                if used_native_tools {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call.id,
                        "name": call.name,
                        "content": tool_output,
                    }));
                } else {
                    messages.push(json!({
                        "role": "user",
                        "content": format!(
                            "Risultato dello strumento `{}`:\n{}\n\nSe ti serve altro, chiama di nuovo uno strumento (scrivi solo la chiamata). Altrimenti scrivi ora la risposta completa all'utente in Markdown, citando le fonti con [n].",
                            call.name, tool_output
                        )
                    }));
                }
            }
            if let Some(m) = round_shot.take() {
                drop_old_screenshots(&mut messages);
                messages.push(m);
            }
            messages.append(&mut round_pics);


            if !todo_state.is_empty() && todo_state.iter().any(|i| i["status"] != "completed") && call_seq >= last_todo_seq + 6 {
                // six tool calls without touching the plan: it is probably out of date
                last_todo_seq = call_seq;
                messages.push(json!({ "role": "user", "content": format!("[Promemoria] La lista dei passi non è aggiornata da un po' ({}). Aggiornala con todo_write: segna completed i passi finiti e metti in corso quello che stai facendo.", todo_text(&todo_state)) }));
            }
            if err_streak >= 3 {
                // three failures in a row: stop and rethink instead of burning the remaining rounds
                err_streak = 0;
                messages.push(json!({ "role": "user", "content": "[Controllo automatico] Gli ultimi 3 strumenti hanno dato errore. Fermati un momento: rileggi i messaggi d'errore, controlla percorsi e nomi (list_files, glob_files) e cambia approccio invece di riprovare allo stesso modo." }));
                step_counter += 1;
                on_event(step_event(&message_id, &format!("errs_{step_counter}"), "verify", "Tre errori di fila: chiedo di cambiare approccio".into(), None, true, None));
            }

            // Clear any pre-tool preamble before the next turn
            if used_native_tools && !res.turn_content.is_empty() {
                on_event(ChatDeltaEvent {
                    message_id: message_id.clone(),
                    content_delta: String::new(),
                    keep_as_note: true,
                    replace_content: Some(String::new()),
                    reasoning_delta: String::new(),
                    tokens_per_sec: None,
                    total_tokens: None,
            cache_use: None,
            prompt_tokens: None,
                    tool_step: None,
                    sources: None,
                    created_files: None,
                    done: false,
                    error: None,
                });
            }

            // On the last tool round, switch directly to the clean template-safe synthesis turn!
            if is_last_tool_round {
                need_clean_synthesis = true;
                break;
            }
        }

        // Deep Research without the agent tools: the model can't tick the list itself, the report closes it
        if opts.deep_research && !agent_mode && !cancelled && !todo_state.is_empty() {
            for it in todo_state.iter_mut() { it["status"] = json!("completed"); }
            on_event(step_event(&message_id, "todo", "todo", format!("To-do · {0}/{0} completati", todo_state.len()), Some(Value::Array(todo_state.clone()).to_string()), true, None));
        }

        // the steps of this answer, for the next message (the final text is in the chat itself)
        let steps_done = messages.len() > base_len || compacted;

        // Steps finished without an answer: ask for it in the SAME conversation. The request starts exactly like the
        // previous one (same tools, same effort), so the server reads only the new line, and the model has all its
        // work in front of it. A short clean request (below) re-reads everything: only if this one gives nothing.
        let mut synth_effort_off = false;
        if !cancelled && any_tools && messages.len() > base_len && (need_clean_synthesis || final_visible_text.is_empty()) {
            messages.push(json!({ "role": "user", "content": "[Fine dei passi] Non chiamare più strumenti. Scrivi ora la risposta finale all'utente, chiara e completa, in Markdown, basata sul lavoro fatto: cita le fonti web come [n] e indica i percorsi dei file creati o modificati. Se qualcosa è rimasto da fare, dillo." }));
            let mut body = json!({
                "model": model_alias,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
                "temperature": temperature.clamp(0.0, 2.0),
                "tools": self.all_tool_defs(effective_web, agent_mode),
                "tool_choice": "none",
            });
            apply_reasoning_for_model(&mut body, reasoning_effort, &effort_levels);
            on_event(ChatDeltaEvent { replace_content: Some(String::new()), ..step_event(&message_id, "", "", String::new(), None, true, None) }.without_step());
            let res = self
                .run_turn_resilient(&endpoint, body, reasoning_effort, false, &message_id, &mut rx, last_tps, &mut step_counter, &mut on_event)
                .await;
            last_tps = res.tps.or(last_tps);
            last_tokens = res.total_tokens.or(last_tokens);
            last_prompt_tokens = res.prompt_tokens.or(last_prompt_tokens);
            cache_use = CacheUse::add(cache_use, res.cache_tokens, res.prompt_tokens);
            final_visible_text = strip_tool_xml_for_display(&res.turn_content);
            cancelled = res.cancelled;
            need_clean_synthesis = final_visible_text.is_empty();
            if need_clean_synthesis {
                messages.pop(); // not part of the conversation: it had no answer
                // it only thought: next time without thinking. An error (context full, tools refused) says nothing on that
                synth_effort_off = res.fatal_error.is_none();
            }
        }

        // Guaranteed Clean Synthesis Turn:
        // Runs whenever we hit max tool rounds OR whenever the model returned 0 visible content
        // (e.g. exhausted reasoning budget or emitted only a tool tag).
        // Uses ONLY plain system/user/assistant messages (zero `tools` / `role: "tool"`),
        // so EVERY GGUF Jinja template is 100% guaranteed to produce a real Markdown answer!
        if !cancelled && (need_clean_synthesis || final_visible_text.is_empty()) {
            let mut synth_messages = base_messages;
            if !collected_tool_notes.is_empty() {
                let sources_blob = collected_tool_notes.join("\n\n");
                let clipped_blob: String = sources_blob.chars().take(12_000).collect();
                synth_messages.push(json!({
                    "role": "user",
                    "content": format!(
                        "Ecco i risultati degli strumenti usati (ricerche web, file letti/scritti, comandi) per rispondere alla richiesta precedente:\n\n{clipped_blob}\n\n\
                        ISTRUZIONI FINALI: NON chiamare più nessun tool e NON scrivere tag <tool_call>/<tool_use>. \
                        Scrivi ORA una risposta finale chiara, completa e ben formattata in Markdown basata sui risultati sopra (cita le fonti web come [1], [2] e indica i percorsi dei file creati o modificati)."
                    )
                }));
            } else {
                synth_messages.push(json!({
                    "role": "user",
                    "content": "Scrivi direttamente la risposta finale chiara e completa in Markdown per l'utente (senza chiamare tool)."
                }));
            }

            // If a non-tool turn previously burned its entire output inside thinking without emitting content,
            // disable thinking on the fallback synthesis so visible text is 100% guaranteed.
            let synth_effort = if synth_effort_off || collected_tool_notes.is_empty() {
                "off"
            } else {
                reasoning_effort
            };

            let mut body = json!({
                "model": model_alias,
                "messages": synth_messages,
                "stream": true,
                "stream_options": { "include_usage": true },
                "temperature": temperature.clamp(0.0, 2.0),
            });
            apply_reasoning_for_model(&mut body, synth_effort, &effort_levels);

            // Clear any blank/stale text before streaming final synthesis
            on_event(ChatDeltaEvent {
                message_id: message_id.clone(),
                content_delta: String::new(),
                keep_as_note: false,
                replace_content: Some(String::new()),
                reasoning_delta: String::new(),
                tokens_per_sec: last_tps,
                total_tokens: last_tokens,
            cache_use,
            prompt_tokens: last_prompt_tokens,
                tool_step: None,
                sources: None,
                created_files: None,
                done: false,
                error: None,
            });

            let mut synth_res = self
                .run_turn_resilient(
                    &endpoint,
                    body.clone(),
                    synth_effort,
                    false,
                    &message_id,
                    &mut rx,
                    last_tps,
                    &mut step_counter,
                    &mut on_event,
                )
                .await;

            last_tps = synth_res.tps.or(last_tps);
            last_tokens = synth_res.total_tokens.or(last_tokens);
            last_prompt_tokens = synth_res.prompt_tokens.or(last_prompt_tokens);
            cache_use = CacheUse::add(cache_use, synth_res.cache_tokens, synth_res.prompt_tokens);
            final_visible_text = strip_tool_xml_for_display(&synth_res.turn_content);

            // Ultra-safe second chance: if thinking STILL consumed everything on synthesis, retry with thinking OFF!
            if !synth_res.cancelled
                && synth_res.fatal_error.is_none()
                && final_visible_text.is_empty()
                && synth_effort != "off"
            {
                apply_reasoning_params(&mut body, "off");
                synth_res = self
                    .run_turn_resilient(
                        &endpoint,
                        body,
                        "off",
                        false,
                        &message_id,
                        &mut rx,
                        last_tps,
                        &mut step_counter,
                        &mut on_event,
                    )
                    .await;
                last_tps = synth_res.tps.or(last_tps);
                last_tokens = synth_res.total_tokens.or(last_tokens);
                last_prompt_tokens = synth_res.prompt_tokens.or(last_prompt_tokens);
                cache_use = CacheUse::add(cache_use, synth_res.cache_tokens, synth_res.prompt_tokens);
                final_visible_text = strip_tool_xml_for_display(&synth_res.turn_content);
            }
            cancelled |= synth_res.cancelled;

            if let Some(err) = synth_res.fatal_error {
                save_steps(&messages, base_len, compacted, &message_id);
                on_event(ChatDeltaEvent {
                    message_id,
                    content_delta: String::new(),
                    keep_as_note: false,
                    replace_content: None,
                    reasoning_delta: String::new(),
                    tokens_per_sec: last_tps,
                    total_tokens: last_tokens,
            cache_use,
            prompt_tokens: last_prompt_tokens,
                    tool_step: None,
                    sources: if all_sources.is_empty() { None } else { Some(all_sources) },
                    created_files: if all_created_files.is_empty() { None } else { Some(all_created_files) },
                    done: true,
                    error: Some(err),
                });
                let mut guard = self.cancel_tx.lock().await;
                *guard = None;
                return;
            }
        }

        // Guarantee final clean text is displayed if any XML tags were stripped
        let final_replace = if !final_visible_text.is_empty() {
            Some(final_visible_text)
        } else if !cancelled && !all_sources.is_empty() {
            let mut summary = String::from("Ecco le principali fonti trovate sul web:\n\n");
            for (i, s) in all_sources.iter().enumerate() {
                summary.push_str(&format!(
                    "- **[{}] [{}]({})** ({}) — {}\n",
                    i + 1,
                    s.title,
                    s.url,
                    s.domain,
                    s.snippet
                ));
            }
            Some(summary)
        } else {
            None
        };
        // never end on an empty bubble without saying why
        let empty_error = if final_replace.is_none() && !cancelled {
            Some("Il modello non ha scritto nessuna risposta (forse il contesto è troppo piccolo per questa chat, o il server si è bloccato). Premi Rigenera, oppure compatta la chat.".to_string())
        } else {
            None
        };

        let saved_id = message_id.clone();
        on_event(ChatDeltaEvent {
            message_id,
            content_delta: String::new(),
            keep_as_note: false,
            error: empty_error,
            replace_content: final_replace,
            reasoning_delta: String::new(),
            tokens_per_sec: last_tps,
            total_tokens: last_tokens,
            cache_use,
            prompt_tokens: last_prompt_tokens,
            tool_step: None,
            sources: if all_sources.is_empty() { None } else { Some(all_sources) },
            created_files: if all_created_files.is_empty() { None } else { Some(all_created_files) },
            done: true,
        });
        if steps_done {
            save_steps(&messages, base_len, compacted, &saved_id);
        }
        let mut guard = self.cancel_tx.lock().await;
        *guard = None;
    }
}

impl Default for LlmChatClient {
    fn default() -> Self {
        Self::new()
    }
}

/// The same request without thinking, with what was already thought (the end of it) as a note.
fn without_thinking(mut body: Value, reasoning: &str) -> Value {
    apply_reasoning_params(&mut body, "off");
    let n = reasoning.chars().count();
    let tail: String = reasoning.chars().skip(n.saturating_sub(6000)).collect();
    let note = format!("[L'utente ha premuto «Rispondi subito». Appunti del ragionamento già fatto:]\n{}\n\n[Ora scrivi subito la risposta, senza altro ragionamento.]", tail.trim());
    if let Some(msgs) = body["messages"].as_array_mut() {
        match msgs.last_mut() {
            Some(m) if m["role"] == "user" && m["content"].is_string() => m["content"] = json!(format!("{}\n\n{note}", m["content"].as_str().unwrap_or(""))),
            _ => msgs.push(json!({ "role": "user", "content": note })),
        }
    }
    body
}

/// Tokens per second over the last ~3 s (at least 1 s of samples): follows the real speed while the
/// answer streams, also when it slows down (long context, another chat on the same GPU).
fn live_rate(win: &mut std::collections::VecDeque<(std::time::Instant, u64)>, now: std::time::Instant, n: u64) -> Option<f64> {
    win.push_back((now, n));
    while win.len() > 2 && now.duration_since(win[1].0).as_secs_f64() >= 3.0 {
        win.pop_front();
    }
    let (t0, n0) = *win.front()?;
    let dt = now.duration_since(t0).as_secs_f64();
    (dt >= 1.0 && n > n0).then(|| (n - n0) as f64 / dt)
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("chat::strip_html_tags", |s| { strip_html_tags(s); }),
        ("chat::decode_entities", |s| { decode_entities(s); }),
        ("chat::html_to_text", |s| { html_to_text(s); }),
        ("chat::extract_readable", |s| { extract_readable(s); }),
        ("chat::extract_xml_tag", |s| { extract_xml_tag(s, "title"); }),
        ("chat::brave", |s| { parse_brave_search_html(s, 5); }),
        ("chat::rss", |s| { parse_rss_sources(s, 5); parse_google_news_rss(s, 5); }),
        ("chat::wikipedia", |s| { parse_wikipedia_sources(s, "it", 5); }),
        ("chat::hn", |s| { parse_hn_algolia_sources(s, 5); }),
        ("chat::ddg", |s| { parse_ddg_lite_html(s, 5); }),
        ("chat::arxiv", |s| { parse_arxiv_xml(s, 5); }),
        ("chat::openalex", |s| { parse_openalex_json(s, 5); }),
        ("chat::github", |s| { parse_github_repos_json(s, 5); }),
        ("chat::rerank", |s| { let mut l = parse_rss_sources(s, 9); l.extend(parse_ddg_lite_html(s, 9)); rerank_sources(s, l, 5); }),
        ("chat::tool_calls", |s| { extract_xml_tool_calls(s); extract_text_tool_calls(s, &["web_search", "read_file", "write_file", "run_shell"]); }),
        ("chat::strip_tool_xml", |s| { strip_tool_xml_for_display(s); }),
        ("chat::plan", |s| { parse_research_plan(s); }),
        ("chat::todo", |s| { let v: Value = serde_json::from_str(s).unwrap_or(json!(s)); let (l, _) = normalize_todo(&v); todo_text(&l); }),
        ("chat::split_tool_image", |s| { split_tool_image(s); }),
        ("chat::effort", |s| { pick_fallback_reasoning_effort("high", s); resolve_reasoning_effort(s, &[s.to_string()]); is_network_error(s); is_context_overflow(s); }),
        ("chat::props", |s| { let v: Value = serde_json::from_str(s).unwrap_or(json!(s)); parse_ctx_size(&v); parse_reasoning_levels(&v); cached_from_usage(&v); }),
        ("chat::without_thinking", |s| { without_thinking(json!({ "messages": [{ "role": "user", "content": s }] }), s); }),
    ]
}

#[cfg(test)]
mod live_rate_tests {
    use super::live_rate;
    use std::time::{Duration, Instant};
    #[test]
    fn follows_a_slowdown() {
        let mut w = std::collections::VecDeque::new();
        let t = Instant::now();
        let mut n = 0;
        let mut last = None;
        for i in 1..=100 { n += 4; last = live_rate(&mut w, t + Duration::from_millis(i * 100), n); } // 40 tok/s for 10 s
        assert!((last.unwrap() - 40.0).abs() < 1.5, "{last:?}");
        for i in 101..=200 { if i % 5 == 0 { n += 1; } last = live_rate(&mut w, t + Duration::from_millis(i * 100), n); } // then 2 tok/s
        assert!((last.unwrap() - 2.0).abs() < 0.6, "{last:?}");
    }
}

#[cfg(test)]
mod research_tests {
    use super::*;

    #[test]
    fn reader_mode_keeps_article_drops_chrome() {
        let html = r#"<html><head><title>Notizia &amp; prova &#8211; Sito</title><style>p{}</style></head>
        <body><header><nav><a>Home</a><a>Sport</a></nav></header>
        <script>var x = "<p>no</p>";</script>
        <article><h1>Titolo dell&#39;articolo</h1><p>Primo paragrafo con abbastanza testo per contare davvero qualcosa nella pagina, è importante.</p>
        <ul><li>uno</li><li>due</li></ul><p>Secondo paragrafo: altre informazioni utili &euro; 10, sempre dentro l'articolo principale della pagina web.</p>
        <p>Terzo paragrafo lungo per superare la soglia minima del testo principale e preferire l'articolo al corpo intero.</p>
        <p>Quarto paragrafo ancora più lungo, così l'estrazione considera l'articolo come contenuto principale e scarta il resto.</p></article>
        <aside>Pubblicità</aside><footer>© 2026 Cookie</footer></body></html>"#;
        let (title, text) = extract_readable(html);
        assert_eq!(title, "Notizia & prova – Sito");
        assert!(text.starts_with("Titolo dell'articolo\nPrimo paragrafo"));
        assert!(text.contains("- uno\n- due"));
        assert!(text.contains("€ 10"));
        for junk in ["Home", "Sport", "var x", "Pubblicità", "Cookie", "p{}"] {
            assert!(!text.contains(junk), "{junk} in {text}");
        }
    }

    #[test]
    fn entities_and_odd_input() {
        assert_eq!(decode_entities("a &amp; b &#x2019; &unknown; &"), "a & b \u{2019} &unknown; &");
        assert_eq!(decode_entities("è&#232;&egrave;"), "èèè");
        // non-ASCII next to tags must not panic
        let (_, t) = extract_readable("<p>İstanbul ÄÖ</p><HEADER>x</HEADER><p>ok</p>");
        assert_eq!(t, "İstanbul ÄÖ\nok");
    }

    /// Real network: parallel searches + reading the best pages. Run with --ignored.
    #[tokio::test]
    #[ignore]
    async fn live_search_and_read() {
        let c = LlmChatClient::new();
        let qs = vec!["llama.cpp ultima release".to_string(), "llama.cpp latest release notes".to_string()];
        let t0 = std::time::Instant::now();
        let found = c.search_many(&qs).await;
        let t_search = t0.elapsed();
        for s in found.iter().take(14) { println!("  src {} | {}", s.domain, s.url.chars().take(90).collect::<String>()); }
        let urls: Vec<String> = found.iter().filter(|s| readable_candidate(s)).take(4).map(|s| s.url.clone()).collect();
        let pages = c.read_many(&urls).await;
        println!("ricerca {:?}, {} fonti, lettura totale {:?}", t_search, found.len(), t0.elapsed());
        for (u, p) in urls.iter().zip(&pages) {
            println!("- {u}: {}", p.as_ref().map(|t| format!("{} caratteri: {}", t.chars().count(), t.chars().take(110).collect::<String>().replace('\n', " | "))).unwrap_or("non letta".into()));
        }
        assert!(!found.is_empty());
        assert!(pages.iter().any(|p| p.is_some()));
    }
}


#[cfg(test)]
mod brave_parse_tests {
    #[test]
    fn rebuilds_real_url_from_cite() {
        let html = r#"<div data-type="web" data-keynav="true"><a href="/go/v1/XYZ" class="l1"><div class="site-name-content"><div>GitHub</div><cite class="snippet-url"><!--[0-->https://<!--]-->github.com <span class="text-ellipsis">› ggml-org  › llama.cpp  › releases</span></cite></div><div class="title search-snippet-title line-clamp-1" title="Releases">Releases · ggml-org/llama.cpp · GitHub</div></a><div class="content desktop-default-regular t-primary">LLM inference in C/C++.</div></div>
        <div data-type="web"><a href="/go/v1/ABC"><cite class="snippet-url">datacamp.com <span>› it › tutorial › llama-cpp-tutorial…</span></cite><div class="title search-snippet-title">Tutorial</div></a></div>"#;
        let r = super::parse_brave_search_html(html, 5);
        assert_eq!(r[0].url, "https://github.com/ggml-org/llama.cpp/releases");
        assert_eq!(r[0].title, "Releases · ggml-org/llama.cpp · GitHub");
        assert_eq!(r[1].url, "https://datacamp.com/it/tutorial");
    }
}

#[cfg(test)]
mod live_agent_test {
    /// Whole agent loop against a running server: LIVE_URL=https://... LIVE_MODEL=alias cargo test --lib live_agent -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn live_agent() {
        let url = std::env::var("LIVE_URL").expect("LIVE_URL");
        let model = std::env::var("LIVE_MODEL").expect("LIVE_MODEL");
        let q = std::env::var("LIVE_Q").unwrap_or_else(|_| "Qual è l'ultima release di llama.cpp e cosa cambia? Rispondi in breve.".into());
        let c = super::LlmChatClient::new();
        c.set_options(super::ChatOptions {
            subagents: std::env::var("LIVE_SUB").is_ok(),
            goal: std::env::var("LIVE_GOAL").unwrap_or_default(),
            ..Default::default()
        });
        let t0 = std::time::Instant::now();
        let mut content = String::new();
        let mut steps: Vec<(String, bool)> = vec![];
        let mut n_sources = 0usize;
        c.stream_chat(
            &url, &model,
            vec![super::WireMessage::user(q)],
            "medium", std::env::var("LIVE_NOWEB").is_err(), std::env::var("LIVE_AGENT").is_ok(), std::env::var("LIVE_WS").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir()), None, 0.6, "m1".into(),
            |ev| {
                if let Some(st) = &ev.tool_step {
                    println!("[{:>5.1}s] passo[{}]: {} {}{}", t0.elapsed().as_secs_f32(), st.kind, if st.done { "✓" } else { "…" }, st.label, if st.kind == "todo" { format!(" {}", st.detail.clone().unwrap_or_default().chars().take(300).collect::<String>()) } else { String::new() });
                    steps.push((st.label.clone(), st.done));
                }
                if let Some(s) = &ev.sources { n_sources = s.len(); }
                if let Some(r) = &ev.replace_content { content = r.clone(); } else { content.push_str(&ev.content_delta); }
                if let Some(e) = &ev.error { println!("ERRORE: {e}"); }
                if ev.keep_as_note && !content.trim().is_empty() { println!("[{:>5.1}s] nota: {}", t0.elapsed().as_secs_f32(), content.trim().chars().take(160).collect::<String>()); }
                if ev.done { println!("[{:>5.1}s] fine, {} fonti, {:?} tok/s, cache {:?}", t0.elapsed().as_secs_f32(), n_sources, ev.tokens_per_sec, ev.cache_use); }
            },
        ).await;
        println!("--- RISPOSTA ---\n{content}");
        assert!(!content.is_empty());
    }
}

#[cfg(test)]
mod text_tool_call_tests {
    use super::*;
    const K: &[&str] = &["web_search", "fetch_url", "read_file", "write_file"];

    #[test]
    fn gemma_tool_code_block() {
        let t = "L'ultima release è la 0.2.2 [1].\n\n```tool_code\nweb_search(queries=[\"ultima release llama.cpp\", 'llama.cpp latest version'])\n```";
        let (clean, calls) = extract_text_tool_calls(t, K);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "web_search");
        assert_eq!(calls[0].arguments["queries"][1], "llama.cpp latest version");
        assert!(!clean.contains("tool_code"));
    }

    #[test]
    fn gemma_name_then_assignments() {
        let t = "Risposta inventata [1].\n\n```tool_code\nweb_search\nqueries = [\"a b\", \"c\"]\n```";
        let (_, calls) = extract_text_tool_calls(t, K);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].arguments["queries"][0], "a b");
    }

    #[test]
    fn json_positional_and_llama_style() {
        let (_, c) = extract_text_tool_calls("```json\n{\"name\": \"fetch_url\", \"arguments\": {\"url\": \"https://a.it\"}}\n```", K);
        assert_eq!(c[0].arguments["url"], "https://a.it");
        let (_, c) = extract_text_tool_calls("[fetch_url(\"https://b.it\")]", K);
        assert_eq!(c[0].arguments["url"], "https://b.it");
        let (_, c) = extract_text_tool_calls("```python\nwrite_file(path='a.py', content=\"\"\"print('x')\\nok\"\"\")\n```", K);
        assert_eq!(c[0].arguments["content"], "print('x')\nok");
    }

    #[test]
    fn command_style_in_tool_code() {
        let k = &["list_files", "web_search", "read_file"];
        let (clean, calls) = extract_text_tool_calls("Certo, controllo.\n\n```tool_code\nlist_files /home/user/Documents\n```", k);
        assert_eq!(calls[0].name, "list_files");
        assert_eq!(calls[0].arguments["path"], "/home/user/Documents");
        assert!(!clean.contains("tool_code"));
    }

    #[test]
    fn ordinary_code_is_not_a_tool_call() {
        let t = "Ecco un esempio:\n```python\nprint(sum([1, 2]))\nos.remove('x')\n```";
        let (clean, calls) = extract_text_tool_calls(t, K);
        assert!(calls.is_empty());
        assert_eq!(clean, t);
    }

    #[test]
    fn focus_parsers_and_reranker_work() {
        let ddg = r#"<table><tr><td><a rel="nofollow" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Frust" class="result-link">Rust Guide</a></td></tr><tr><td class="result-snippet">Complete Rust manual for developers</td></tr></table>"#;
        let d = parse_ddg_lite_html(ddg, 5);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].url, "https://example.org/rust");
        assert!(d[0].snippet.contains("Rust manual"));

        let arx = r#"<feed><entry><id>http://arxiv.org/abs/2501.00001</id><published>2025-01-10T00:00:00Z</published><title>Fast Local Reasoning</title><summary>We study local deep research.</summary></entry></feed>"#;
        let a = parse_arxiv_xml(arx, 5);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].domain, "arxiv.org");
        assert!(a[0].title.contains("Fast Local Reasoning"));

        let gh = r#"{"items":[{"full_name":"anomalyco/opencode","html_url":"https://github.com/anomalyco/opencode","stargazers_count":200000,"language":"Rust","license":{"spdx_id":"MIT"},"description":"Coding agent"}]}"#;
        let g = parse_github_repos_json(gh, 5);
        assert_eq!(g.len(), 1);
        assert!(g[0].snippet.contains("MIT") && g[0].snippet.contains("Rust"));

        // Reranker prioritizes query match and caps domain repetition at 2
        let src = vec![
            WebSource { title: "Unrelated 1".into(), url: "https://dup.com/1".into(), domain: "dup.com".into(), snippet: "foo".into() },
            WebSource { title: "Unrelated 2".into(), url: "https://dup.com/2".into(), domain: "dup.com".into(), snippet: "foo".into() },
            WebSource { title: "Unrelated 3".into(), url: "https://dup.com/3".into(), domain: "dup.com".into(), snippet: "foo".into() },
            WebSource { title: "Rust Deep Research Guide".into(), url: "https://good.dev/r".into(), domain: "good.dev".into(), snippet: "Local deep research with llama.cpp".into() },
        ];
        let rr = rerank_sources("rust deep research", src, 10);
        assert_eq!(rr[0].domain, "good.dev");
        assert_eq!(rr.iter().filter(|x| x.domain == "dup.com").count(), 2);
    }
}

#[cfg(test)]
mod reliability_tests {
    use super::*;

    #[test]
    fn todo_lists_are_cleaned_up() {
        // statuses in other words, two steps in progress together
        let (it, fixes) = normalize_todo(&json!({"items": [
            {"content": "Leggi il file", "status": "done"},
            {"content": "Correggi", "status": "in progress"},
            {"content": "Prova", "status": "in_progress"},
            {"content": "  ", "status": "pending"}
        ]}));
        assert_eq!(it.len(), 3);
        assert_eq!(it[0]["status"], "completed");
        assert_eq!(it[1]["status"], "in_progress");
        assert_eq!(it[2]["status"], "pending");
        assert!(fixes.iter().any(|f| f.contains("in corso insieme")));
        // a list sent as text, no step in progress: the first one to do starts
        let (it, _) = normalize_todo(&json!({"items": "1. Cerca\n2. Scrivi"}));
        assert_eq!(it.len(), 2);
        assert_eq!(it[0]["status"], "in_progress");
        assert_eq!(todo_text(&it), "0/2 completati · in corso: Cerca · da fare: Scrivi");
        // all done: nothing put back in progress
        let (it, _) = normalize_todo(&json!({"items": [{"content": "A", "status": "completed"}]}));
        assert_eq!(it[0]["status"], "completed");
    }

    #[test]
    fn errors_and_overflows_are_recognised() {
        assert!(looks_like_tool_error("File non trovato: /x/a.txt. File con un nome simile: b/a.txt."));
        assert!(looks_like_tool_error("Errore: timeout"));
        assert!(!looks_like_tool_error("Letto file: a.txt\n1 | ciao"));
        assert!(is_context_overflow("the request exceeds the available context size, try increasing it"));
        assert!(is_context_overflow("This model's maximum context length is 8192 tokens"));
        assert!(!is_context_overflow("HTTP 502 Bad Gateway"));
        assert_eq!(parse_ctx_size(&json!({"default_generation_settings": {"n_ctx": 262144}})), 262144);
    }

    #[test]
    fn closest_lines_help_fix_an_edit() {
        let txt = "fn main() {\n    let total = conta(&voci);\n    println!(\"{total}\");\n}";
        let hint = crate::harness::closest_lines(txt, "let totale = conta(&voci);");
        assert!(hint.contains("riga 2"), "{hint}");
    }

    #[test]
    fn research_plans_are_read() {
        let p = parse_research_plan("Ecco il piano:\n[\"Quanto costa X nel 2026?\", \"Chi lo produce?\", \"Alternative open source a X\"]");
        assert_eq!(p.len(), 3);
        assert_eq!(parse_research_plan("[\"a1 domanda lunga?\", \"b2 domanda lunga?\", \"c3 domanda lunga?\", \"d4 domanda lunga?\"]").len(), 3);
        let p = parse_research_plan("1. Quanto costa X nel 2026?\n2. Quali sono le alternative a X disponibili?");
        assert_eq!(p.len(), 2);
    }

    #[test]
    fn colab_requests_keep_llama_fields() {
        let b = json!({"model": "m", "reasoning_control": true, "reasoning_budget_tokens": 1024, "chat_template_kwargs": {"enable_thinking": true}});
        assert_eq!(body_for("http://127.0.0.1:1/v1/chat/completions", &b), b);
    }

    #[test]
    fn api_providers_get_their_reasoning_format() {
        let mut b = json!({"model": "m", "reasoning_control": true, "reasoning_budget_tokens": 8192, "chat_template_kwargs": {"enable_thinking": true}});
        apply_reasoning_params(&mut b, "high");
        let or = body_for_api("https://openrouter.ai/api/v1/chat/completions", &b);
        assert_eq!(or["reasoning"]["effort"], "high");
        assert!(or.get("reasoning_effort").is_none() && or.get("chat_template_kwargs").is_none());
        apply_reasoning_params(&mut b, "off");
        assert_eq!(body_for_api("https://openrouter.ai/api/v1/chat/completions", &b)["reasoning"]["effort"], "none");
        let g = body_for_api("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", &b);
        assert_eq!(g["reasoning_effort"], "none");
        apply_reasoning_params(&mut b, "max");
        assert_eq!(body_for_api("https://generativelanguage.googleapis.com/v1beta/openai/chat/completions", &b)["reasoning_effort"], "high");
        b["_no_reasoning"] = json!(true);
        let d = body_for_api("https://openrouter.ai/api/v1/chat/completions", &b);
        assert!(d.get("reasoning").is_none() && d.get("_no_reasoning").is_none());
    }
}

#[cfg(test)]
mod cache_tests {
    use super::{cached_from_usage, CacheUse};
    use serde_json::json;

    #[test]
    fn the_whole_answer_is_counted() {
        // three steps that reuse almost everything and one that reuses little: the sum, not the last one
        let mut u = None;
        for (c, p) in [(Some(0), Some(9_000)), (Some(9_000), Some(10_000)), (None, Some(50_000)), (Some(10_000), Some(11_000))] {
            u = CacheUse::add(u, c, p);
        }
        assert_eq!(u, Some(CacheUse { cached: 19_000, prompt: 30_000 }));
        assert_eq!(CacheUse::add(None, None, Some(10)), None); // a service that does not say it
    }

    #[test]
    fn cache_reported_by_each_service() {
        assert_eq!(cached_from_usage(&json!({"prompt_tokens": 100, "prompt_tokens_details": {"cached_tokens": 80}})), Some(80));
        assert_eq!(cached_from_usage(&json!({"prompt_tokens": 100, "prompt_cache_hit_tokens": 64})), Some(64));
        assert_eq!(cached_from_usage(&json!({"cache_read_input_tokens": 12})), Some(12));
        assert_eq!(cached_from_usage(&json!({"prompt_tokens_details": {"cached_tokens": 0}})), Some(0));
        assert_eq!(cached_from_usage(&json!({"prompt_tokens": 100, "prompt_tokens_details": null})), None);
    }
}

#[cfg(test)]
mod strip_tests {
    use super::strip_html_tags;

    #[test]
    fn letters_that_change_length_in_lowercase() {
        // "İ" takes 2 bytes, its lowercase 3: positions in the two texts no longer match
        assert_eq!(strip_html_tags("<b>İstanbul</b> è"), "İstanbul è");
        assert_eq!(strip_html_tags("İİİ <SCRIPT>x('İ')</Script>ok <Style>İ{}</STYLE>fine 🎄"), "İİİ ok fine 🎄");
        assert_eq!(strip_html_tags("K Å ẞ <br>Ⱥ"), "K Å ẞ Ⱥ");
    }
}
