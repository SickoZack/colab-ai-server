//! Chat models from API providers (OpenRouter, DeepSeek, Groq, Mistral, OpenAI or any OpenAI-compatible
//! server): the chat works without a Colab GPU. Stored in prefs.json (entry "apiProviders"), so it is synced to
//! the user's other devices through their own Google Drive like the other preferences; keys never reach the UI.

use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

pub mod ask;
pub mod door;
pub mod facts;
pub mod known;
pub mod look;
#[cfg(test)]
#[path = "providers/tests.rs"]
mod unknown;

static DATA_DIR: OnceLock<std::path::PathBuf> = OnceLock::new();
const PREF_ID: &str = "apiProviders";
/// Who is asking, for the services that want to know the program and its version.
pub const US: &str = concat!("Prometio/", env!("CARGO_PKG_VERSION"));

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

/// Full URL of an API path ("chat/completions", "models"). Where the service really is was found when it was added
/// (`door`); for the ones saved before, "/v1" is the usual place.
pub fn api_url(base: &str, path: &str) -> String {
    let b = base.trim_end_matches('/');
    if let Some(root) = provider_for(b).and_then(|p| p["root"].as_str().filter(|r| !r.is_empty()).map(String::from)) { return format!("{root}/{path}"); }
    if b.contains("/v1beta") { format!("{b}/{path}") } else { format!("{b}/v1/{path}") }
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

/// The provider an endpoint belongs to (None = the Colab server). Of two at the same site, the one with the nearest address.
fn provider_for(url: &str) -> Option<Value> {
    let of = |p: &Value| normalize_base(p["base"].as_str().unwrap_or(""));
    providers().into_iter().filter(|p| { let b = of(p); !b.is_empty() && (url == b || url.starts_with(&format!("{b}/"))) }).max_by_key(|p| of(p).len())
}

/// The key of the provider an endpoint belongs to and how it is shown. None = the Colab server; an empty key = it wants none.
pub fn pass_for(url: &str) -> Option<(String, String)> {
    provider_for(url).map(|p| (p["key"].as_str().unwrap_or("").to_string(), p["say"].as_str().unwrap_or("").to_string()))
}

/// The header where the provider of this endpoint wants to be told which conversation it is.
pub fn session_for(url: &str) -> Option<String> {
    let p = provider_for(url)?;
    p["session"].as_str().filter(|h| !h.is_empty()).map(String::from).or_else(|| door::session_known(url).map(String::from))
}

/// A refusal asks for that header: from now on it gets it. True = the next try will be different.
pub fn learn_session(url: &str, err: &str) -> bool {
    let (Some(h), Some(p)) = (door::session_told(err), provider_for(url)) else { return false };
    session_for(url).as_deref() != Some(h.as_str()) && write_in(&p["id"], |p| p["session"] = json!(h)).is_ok()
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

/// The context window of an API model, in tokens. Who counts more comes first: the user, a refusal of the provider ("maximum
/// context length is…"), its list of models, the size typed for the whole provider, the public catalogue. None = unknown.
/// The page does the same (`ctxOf` in providers.js).
pub fn ctx_for(url: &str, model: &str) -> Option<u64> {
    ctx_in(&provider_for(url)?, model)
}
fn ctx_in(p: &Value, model: &str) -> Option<u64> {
    let of = |k: &str| p[k][model].as_u64().filter(|n| *n > 0);
    of("ctxMine").or_else(|| of("ctxSeen")).or_else(|| of("ctx")).or_else(|| p["ctxManual"].as_u64().filter(|n| *n > 0)).or_else(|| of("ctxKnown"))
}

/// A provider said how much a model holds. True = it was not known.
pub fn learn_size(url: &str, model: &str, n: u64) -> bool {
    let Some(p) = provider_for(url).filter(|p| ctx_in(p, model) != Some(n) && p["ctxMine"][model].is_null()) else { return false };
    write_in(&p["id"], |p| p["ctxSeen"][model] = json!(n)).is_ok()
}

/// Does an API model look at pictures? What it has refused counts more than its list. None = not known: it is tried.
pub fn sees(url: &str, model: &str) -> Option<bool> {
    let p = provider_for(url)?;
    ["seesSeen", "sees"].iter().find_map(|k| p[*k][model].as_bool())
}

/// A model has refused the pictures.
pub fn learn_blind(url: &str, model: &str) {
    let Some(p) = provider_for(url).filter(|p| p["seesSeen"][model].is_null()) else { return };
    let _ = write_in(&p["id"], |p| p["seesSeen"][model] = json!(false));
}

/// Changes one provider, without making it "newer" for the sync.
fn write_in(id: &Value, change: impl Fn(&mut Value)) -> Result<Value, String> {
    update_entry(false, |e| e["providers"].as_array_mut().into_iter().flatten().filter(|p| p["id"] == *id).for_each(change))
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

/// The kind of what is saved of a provider: the page reads again the ones of an older kind (`freshen` in providers.js).
pub(crate) const FOUND: u64 = 2;

pub(crate) const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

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
/// else the levels, with "none" when it can be switched off. Two forms say more than their words do: OpenRouter's
/// ("supported_parameters" and "reasoning") and Google's ("thinking"); the others are read by `facts`. None = not declared.
fn thinking_of_model(m: &Value, id: &str) -> Option<String> {
    let join = |l: Vec<&str>, off: bool| Some(l.into_iter().chain(off.then_some("none")).collect::<Vec<_>>().join(" "));
    if m["supportedGenerationMethods"].is_array() {
        return if m["thinking"] == true { Some(facts::REASONS.into()) } else { Some("-".into()) };
    }
    let Some(params) = m["supported_parameters"].as_array().filter(|_| m["reasoning"].is_null() || m["reasoning"].get("supported_efforts").is_some() || m["reasoning"].get("mandatory").is_some()) else { return facts::think_of(m) };
    let (r, off) = (&m["reasoning"], m["reasoning"]["mandatory"] != true);
    if r.is_null() {
        // the routers ("openrouter/free") pick another model each time: the level is made fit for that one there
        let any = id.starts_with("openrouter/") || params.iter().any(|p| p == "reasoning");
        return if any { facts::think_of(m).filter(|t| t != "-").or_else(|| Some(facts::REASONS.into())) } else { facts::think_of(m).or(Some("-".into())) };
    }
    match &r["supported_efforts"] {
        Value::Array(said) => join(LEVELS.into_iter().filter(|l| said.iter().any(|s| s == l)).collect(), off),
        // null = every level. Not there = the model has none, but a level can become a budget of tokens where it takes one
        Value::Null if r.get("supported_efforts").is_some() => join(LEVELS.to_vec(), off),
        _ if r["supports_max_tokens"] == true => join(vec!["low", "medium", "high"], off),
        _ => join(vec![], off),
    }
}

/// The levels as the providers' own guides gave them on 25 Dec 2026: only for when neither their list nor the catalogue tells (no
/// network, a name too new), because a guide copied here grows old. Who is not here gets the three usual ones, and what a model refuses is learned from its answer (`learn`).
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

/// What is known of a model: a refusal says more than all, then its list or the catalogue when they name the levels, then what its
/// server has answered when it was asked (ask.rs), then the guides.
fn thinking_said(p: &Value, url: &str, model: &str) -> Option<String> {
    let of = |k: &str| p[k][model].as_str().map(String::from);
    let listed = of("think");
    of("learned").or_else(|| listed.clone().filter(|t| t == "-" || t.split(' ').any(|l| LEVELS.contains(&l))))
        .or_else(|| p["asked"][model]["think"].as_str().filter(|_| listed.is_none()).map(String::from)).or_else(|| documented(url, model).map(String::from)).or(listed)
}

/// The houses whose guides want a switch of its own for the thoughts (read on 1 Jan 2027). Of the others it is asked to the server.
fn switch_of_house(url: &str) -> Option<&'static str> {
    let host = door::host(url)?;
    let of = |l: &[&str]| l.iter().any(|h| host == *h || host.ends_with(&format!(".{h}")));
    if of(&["aliyuncs.com"]) { return Some("enable_thinking"); }
    of(&["deepseek.com", "xiaomimimo.com", "z.ai", "bigmodel.cn", "moonshot.ai", "moonshot.cn", "kimi.ai"]).then_some("thinking")
}

/// What turns the thoughts of a model on and off: "thinking", "enable_thinking", "template"; "effort" = the level "none".
pub fn switch_for(url: &str, model: &str) -> String {
    let asked = provider_for(url).and_then(|p| p["asked"][model]["switch"].as_str().filter(|s| !s.is_empty()).map(String::from));
    asked.or_else(|| switch_of_house(url).map(String::from)).unwrap_or_else(|| "effort".into())
}

/// Nobody has told how this model thinks, or how its thoughts are turned off: its server is asked, until it answers. True = something is known now
/// that was not.
pub async fn ask_how_it_thinks(url: &str, model: &str) -> bool {
    static NOW: std::sync::LazyLock<tokio::sync::Mutex<std::collections::HashMap<String, u8>>> = std::sync::LazyLock::new(Default::default);
    let Some(p) = provider_for(url) else { return false };
    let base = normalize_base(p["base"].as_str().unwrap_or(""));
    // these two say everything in their lists, and have words of their own
    if model.is_empty() || ["openrouter.ai", "googleapis.com"].iter().any(|h| door::host(&base).is_some_and(|x| x.ends_with(h))) || cfg!(test) && p["asks"] != true { return false; }
    let known = |p: &Value| p["asked"][model].is_object();
    let told = p["think"][model].as_str().or_else(|| p["learned"][model].as_str());
    if known(&p) || told == Some("-") || told.is_some() && (!thinking_for(url, model).off || switch_of_house(&base).is_some()) { return false; }
    let mut done = NOW.lock().await; // one at a time: the page and an answer can ask together
    let tries = done.entry(format!("{base}|{model}")).or_default(); // no answer (the network, the credit): another time, not for ever
    if provider_for(url).is_none_or(|p| known(&p)) || *tries >= 3 { return false; }
    *tries += 1;
    let Ok(http) = http() else { return false };
    let root = api_url(&base, "").trim_end_matches('/').to_string();
    let who = ask::Who { http: &http, root: &root, sign: p["say"].as_str().unwrap_or(""), key: p["key"].as_str().unwrap_or(""), session: session_for(url), model };
    let Some(w) = who.ways().await else { return false };
    write_in(&p["id"], |p| p["asked"][model] = json!({ "think": w.think, "switch": w.switch })).is_ok()
}

/// The same for the model chosen in the page, that shows its levels.
#[tauri::command]
pub async fn providers_thinking(target: String) -> Result<Value, String> {
    let (id, model) = target.split_once('|').ok_or("Modello sconosciuto.")?;
    let (base, _) = place_of(id).ok_or("Provider non trovato")?;
    Ok(if ask_how_it_thinks(&base, model).await { public_view(&entry()) } else { Value::Null })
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

/// Who makes the pictures (or the films) asked for in the chat, chosen by the user ("" = the GPU).
pub fn media_target(video: bool) -> Option<String> {
    entry()[if video { "videoTarget" } else { "imageTarget" }].as_str().filter(|t| t.contains('|')).map(String::from)
}

/// The API model of the chat, when it is a picture model: the chat then makes pictures from the message instead of answering.
pub fn chat_image_target() -> Option<String> {
    let t = target();
    let (pid, model) = t.split_once('|')?;
    saved(pid)?["img"].as_array()?.iter().any(|m| m == model).then_some(t.clone())
}

/// "" = the GPU; "<provider id>|<model>" = the model that makes pictures (or films) for the chat, the agent and the bot.
#[tauri::command]
pub async fn providers_set_media_target(target: String, video: bool) -> Result<Value, String> {
    if !(target.is_empty() || target.contains('|')) { return Err("Modello sconosciuto.".into()); }
    update_entry(true, |e| e[if video { "videoTarget" } else { "imageTarget" }] = json!(target))
}

/// Address and key of a provider.
pub fn place_of(id: &str) -> Option<(String, String)> {
    let p = saved(id)?;
    Some((normalize_base(p["base"].as_str().unwrap_or("")), p["key"].as_str().unwrap_or("").to_string())).filter(|x| !x.0.is_empty())
}
pub fn name_of(id: &str) -> String {
    saved(id).and_then(|p| p["name"].as_str().filter(|n| !n.is_empty()).map(String::from)).unwrap_or_else(|| "Il provider".into())
}

/// What was found of a provider, saved with it: so the model list is there on the other devices too. `chat` = its models for
/// the chat, `made` = who makes pictures and films there.
/// Has the app already found models to talk to, at the address it has now?
pub fn has_chat(id: &str) -> bool { saved(id).is_some_and(|p| p["models"].as_array().is_some_and(|l| !l.is_empty())) }

pub fn remember(id: &str, chat: Option<&look::Look>, made: Option<&crate::makers::Shelf>, asked: bool) -> Result<Value, String> {
    let names = |video: bool| {
        let mut l: Vec<String> = made.into_iter().flat_map(|s| s.makers.iter()).filter(|m| m.video == video).map(|m| m.id.clone()).collect();
        if made.is_none_or(|s| s.makers.is_empty()) { l.extend(chat.into_iter().flat_map(|c| if video { c.vid.iter() } else { c.img.iter() }).cloned()); }
        l.sort();
        l.dedup();
        json!(l)
    };
    update_entry(asked, |e| {
        for q in e["providers"].as_array_mut().into_iter().flatten().filter(|q| q["id"] == id) {
            if let Some(l) = chat { l.save(q); }
            (q["img"], q["vid"]) = (names(false), names(true));
            if asked { for k in ["learned", "asked", "ctxSeen", "seesSeen"] { q[k] = json!({}); } } // asked by hand: what the refusals taught is learned again
        }
    })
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
            o.remove("asked");
            if o.contains_key("think") || !think.is_empty() {
                o.insert("think".into(), json!(think));
            }
            o.insert("hasKey".into(), json!(!key.is_empty()));
            o.insert("keyEnd".into(), json!(key_end(&key)));
        }
        p
    }).collect();
    json!({ "providers": list, "target": e.get("target").cloned().unwrap_or(json!("")), "imageTarget": e.get("imageTarget").cloned().unwrap_or(json!("")), "videoTarget": e.get("videoTarget").cloned().unwrap_or(json!("")), "backup": e.get("backup").cloned().unwrap_or(json!("")), "team": { "on": e["team"]["on"] == true, "helpers": e["team"]["helpers"].as_array().cloned().unwrap_or_default() } })
}

#[tauri::command]
pub async fn providers_get() -> Result<Value, String> {
    Ok(public_view(&entry()))
}

/// Adds or updates a provider. An empty `key` keeps the saved one, and what was found of it stays while the address is the same.
#[tauri::command]
pub async fn providers_put(provider: Value) -> Result<Value, String> {
    let name = provider["name"].as_str().unwrap_or("").trim().to_string();
    let base = normalize_base(&door::tidy(provider["base"].as_str().unwrap_or("")));
    if door::host(&base).is_none_or(|h| h.is_empty()) || !base.starts_with("http") { return Err("Indirizzo non valido: incolla quello che trovi nella guida del provider, per esempio https://api.esempio.com/v1".into()); }
    let id = provider["id"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| format!("p{}", chrono::Utc::now().timestamp_millis()));
    let new_key = provider["key"].as_str().unwrap_or("").trim().to_string();
    let ctx_manual = provider["ctxManual"].as_u64().or_else(|| provider["ctxManual"].as_str().and_then(|s| s.trim().parse().ok())).unwrap_or(0);
    update_entry(true, |e| {
        let mut list = e["providers"].as_array().cloned().unwrap_or_default();
        let old = list.iter().find(|p| p["id"] == id.as_str()).cloned().unwrap_or(json!({}));
        let mut p = if old["base"] == base.as_str() { old.clone() } else { json!({ "id": id, "key": old["key"].as_str().unwrap_or(""), "models": provider["models"].as_array().cloned().unwrap_or_default(), "ctx": {}, "img": [], "learned": {}, "cost": {} }) };
        for (k, v) in [("name", json!(if name.is_empty() { door::host(&base).unwrap_or_else(|| base.clone()) } else { name.clone() })), ("base", json!(base)), ("ctxManual", json!(ctx_manual))] { p[k] = v; }
        if !new_key.is_empty() { p["key"] = json!(new_key); }
        list.retain(|p| p["id"] != id.as_str());
        list.push(p);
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
    for k in ["target", "imageTarget", "videoTarget", "backup"] {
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

fn http() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| crate::http_client_builder().user_agent(US).connect_timeout(Duration::from_secs(10)).build().map_err(|e| e.to_string()))
        .clone()
}

fn saved(id: &str) -> Option<Value> {
    providers().into_iter().find(|p| p["id"] == id)
}

/// Everything about a provider's chat, looked for again and saved with it: where it answers, its models, what is known of each.
/// `quiet` = the app does it by itself, once a day. What it makes besides is looked for by `studio_models`.
#[tauri::command]
pub async fn providers_models(id: String, quiet: Option<bool>) -> Result<Vec<String>, String> {
    let asked = quiet != Some(true);
    if place_of(&id).is_some_and(|p| crate::makers::houses::only_media(&p.0)) { crate::makers::studio::refresh(&id, asked).await?; return Ok(vec![]); }
    Ok(crate::makers::studio::chat_of(&id, asked).await?.names.clone())
}

/// The size of a model that no list tells: asked to who made it, to the server, and at last by asking it for too much. Once
/// for each model while the app is open.
#[tauri::command]
pub async fn providers_size(target: String) -> Result<Value, String> {
    static ASKED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::LazyLock::new(Default::default);
    let (id, model) = target.split_once('|').ok_or("Modello sconosciuto.")?;
    let p = saved(id).ok_or("Provider non trovato")?;
    if ctx_in(&p, model).is_some() || !ASKED.lock().unwrap_or_else(|e| e.into_inner()).insert(target.clone()) { return providers_get().await; }
    let base = normalize_base(p["base"].as_str().unwrap_or(""));
    let root = api_url(&base, "").trim_end_matches('/').to_string();
    let found = known::look_for(&http()?, &base, &root, p["say"].as_str().unwrap_or(""), p["key"].as_str().unwrap_or(""), model).await;
    let Some((n, from)) = found else { return providers_get().await };
    write_in(&p["id"], |p| p[if from == "page" { "ctxKnown" } else { "ctxSeen" }][model] = json!(n))
}

/// The size of a model as the user knows it (0 = as the app finds it).
#[tauri::command]
pub async fn providers_set_size(target: String, tokens: u64) -> Result<Value, String> {
    let (id, model) = target.split_once('|').ok_or("Modello sconosciuto.")?;
    if tokens > 0 && !(1024..=100_000_000).contains(&tokens) { return Err("Scrivi una misura tra 1.024 e 100 milioni di token.".into()); }
    update_entry(true, |e| {
        for p in e["providers"].as_array_mut().into_iter().flatten().filter(|p| p["id"] == id) {
            if tokens > 0 { p["ctxMine"][model] = json!(tokens); } else if let Some(o) = p["ctxMine"].as_object_mut() { o.shift_remove(model); }
        }
    })
}

/// The providers of the public catalogue, for the search of the page where one is added.
#[tauri::command]
pub async fn providers_catalogue() -> Result<Vec<Value>, String> {
    Ok(known::book(&http()?, 72).await.map(|b| b.names()).unwrap_or_default())
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("providers::urls", |s| { api_url(s, "models"); normalize_base(s); normalize_base(&door::tidy(s)); door::same_house(s, "https://x.dev"); let v: Value = serde_json::from_str(s).unwrap_or(Value::String(s.into())); thinking_of_model(&v, s); public_view(&v); }),
        ("providers::facts", |s| { let v: Value = serde_json::from_str(s).unwrap_or(Value::String(s.into())); facts::list_of(&v); facts::ctx_of(&v); facts::think_of(&v); facts::cost_of(&v); facts::sees_of(&v); facts::makes_of(&v).settle(s, s); known::size_in(s); }),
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
    fn reasoning_levels_are_the_models_own() {
        let t = |m: Value| thinking_of_model(&m, m["id"].as_str().unwrap_or("x"));
        let all = json!(["max_tokens", "reasoning"]);
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": true, "supported_efforts": ["max", "high", "low"]}})).unwrap(), "low high max");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false, "supported_efforts": ["high", "none"]}})).unwrap(), "high none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": true}})).unwrap(), "");
        assert_eq!(t(json!({"id": "a", "supported_parameters": ["max_tokens"], "reasoning": null})).unwrap(), "-");
        assert_eq!(t(json!({"id": "openrouter/free", "supported_parameters": all})).unwrap(), facts::REASONS);
        // only on and off, a budget of tokens in place of the levels, every level
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false}})).unwrap(), "none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"mandatory": false, "supports_max_tokens": true}})).unwrap(), "low medium high none");
        assert_eq!(t(json!({"id": "a", "supported_parameters": all, "reasoning": {"supported_efforts": null, "mandatory": true}})).unwrap(), "minimal low medium high xhigh max");
        assert_eq!(t(json!({"id": "g", "supportedGenerationMethods": ["generateContent"], "thinking": true})).unwrap(), facts::REASONS);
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
        // levels that are told today win over the guide copied here; "it goes on and off" does not say them
        assert_eq!(thinking_said(&json!({ "think": { "gpt-5.6": "low medium high xhigh max none", "gemini-2.5-flash": "none" } }), "https://api.openai.com", "gpt-5.6").unwrap(), "low medium high xhigh max none");
        assert_eq!(thinking_said(&json!({ "think": { "gemini-2.5-flash": "none" } }), g, "gemini-2.5-flash").unwrap(), "low medium high none");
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
}
