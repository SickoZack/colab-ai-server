//! The chat with the bot: one, the same on all the devices of the user. Each keeps a copy (bot_chat.json) and joins it with
//! the others message by message, so what is written on two of them at the same time is never lost. It is written here and
//! not by the page: the bot also speaks with the window closed, and on a computer that has none.
use super::*;
use crate::chat::{step_event, WebSource};

/// The chat, and the jobs that go on next to it.
pub const CHAT: &str = "bot-main";
pub const JOB: &str = "bot-job";
const FILE: &str = "bot_chat.json";
/// It never ends: the oldest words go.
const KEEP: usize = 240;
/// What a model reads of it, at most; the rest is in the memo (memory.rs)
pub const WINDOW: usize = 40;
const WINDOW_CHARS: usize = 60_000;
/// A message taken away is remembered for so long, for a device that has not been switched on since.
const GONE_MS: i64 = 90 * 86_400_000;

pub fn is_chat(chat: &str) -> bool {
    chat == CHAT || chat == JOB
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Talk {
    /// By time. The same fields as in the other chats, plus: `at`, `by` (device), `to` (of an answer: the messages it answers),
    /// `task` and `title` (of a job), `own` (it has written by itself), `remind`, `failed`
    pub messages: Vec<Value>,
    /// Taken away by the user: when
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub gone: BTreeMap<String, i64>,
    pub memo: Memo,
    /// Read until here, on any device
    pub read: i64,
    /// The long-term memory has been gone over until here (memory.rs)
    pub dreamt: i64,
}

/// What was said before the messages a model still reads.
#[derive(Debug, Clone, Default, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Memo {
    pub upto: i64,
    pub text: String,
}

fn id(m: &Value) -> &str { m["id"].as_str().unwrap_or("") }
pub fn at(m: &Value) -> i64 { m["at"].as_i64().unwrap_or(0) }
fn words(m: &Value) -> &str { m["content"].as_str().unwrap_or("").trim() }
fn ids(v: &Value) -> impl Iterator<Item = &str> { v.as_array().into_iter().flatten().filter_map(Value::as_str) }

impl Talk {
    /// In order, without what was taken away, no longer than it can be.
    fn tidy(&mut self) {
        let now = chrono::Utc::now().timestamp_millis();
        self.gone.retain(|_, t| now - *t < GONE_MS);
        self.messages.retain(|m| !id(m).is_empty() && !self.gone.contains_key(id(m)));
        self.messages.sort_by(|a, b| (at(a), id(a)).cmp(&(at(b), id(b))));
        let n = self.messages.len();
        self.messages.drain(..n.saturating_sub(KEEP));
    }

    /// Two copies become one, the same one whoever does it. Of a message they both have the fuller copy stays; if a job was
    /// done twice (its home came back in the meantime), the first of the two.
    pub fn join(mut self, other: Talk) -> Talk {
        for m in other.messages {
            match self.messages.iter_mut().find(|x| id(x) == id(&m)) {
                None => self.messages.push(m),
                Some(x) if (at(&m), words(&m)) < (at(x), words(x)) => *x = m,
                Some(_) => {}
            }
        }
        for (k, t) in other.gone {
            let e = self.gone.entry(k).or_insert(t);
            *e = (*e).max(t);
        }
        if other.memo > self.memo { self.memo = other.memo; }
        self.read = self.read.max(other.read);
        self.dreamt = self.dreamt.max(other.dreamt);
        self.tidy();
        self
    }

    /// As it travels: the words, the names of the steps and of the files; no pictures, no long outputs.
    pub fn light(&self) -> Talk {
        Talk { messages: self.messages.iter().map(light).collect(), ..self.clone() }
    }

    /// What the user has written and nobody has answered.
    pub fn waiting(&self) -> Vec<&Value> {
        let answered: std::collections::HashSet<&str> = self.messages.iter().flat_map(|m| ids(&m["to"])).collect();
        // chats of before had no `to`: what comes before an answer counts as answered
        let from = self.messages.iter().rposition(|m| m["role"] == "assistant" && m["to"].is_null() && m["own"] != true).map_or(0, |i| i + 1);
        self.messages[from..].iter().filter(|m| m["role"] == "user" && !answered.contains(id(m))).collect()
    }
}

fn light(m: &Value) -> Value {
    let mut v = m.clone();
    let Some(o) = v.as_object_mut() else { return v };
    let pictures = o.get("images").and_then(Value::as_array).map_or(0, Vec::len);
    o.remove("images");
    o.remove("reasoning");
    if pictures > 0 { o.insert("pictures".into(), json!(pictures)); }
    for f in o.get_mut("files").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(f) = f.as_object_mut() { f.retain(|k, _| k == "name"); }
    }
    for s in o.get_mut("sources").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(s) = s.as_object_mut() { s.retain(|k, _| matches!(k.as_str(), "title" | "url" | "domain")); }
    }
    for s in o.get_mut("toolSteps").and_then(Value::as_array_mut).into_iter().flatten() {
        let most = if matches!(s["kind"].as_str(), Some("todo" | "bot" | "image")) { 900 } else { 220 };
        if let Some(d) = s["detail"].as_str() { s["detail"] = json!(cut(d, most)); }
    }
    for t in o.get_mut("timeline").and_then(Value::as_array_mut).into_iter().flatten() {
        if let Some(x) = t["text"].as_str() { t["text"] = json!(cut(x, 400)); }
    }
    v
}

// ---------------------------------------------------------------- the file
static FILES: Mutex<()> = Mutex::new(());

pub fn read(dir: &Path) -> Talk {
    crate::storage::read_json_with_backup(&dir.join(FILE)).unwrap_or_default()
}

/// Changes the chat, and says so to who has to know (the page, the other devices).
pub fn change<R>(dir: &Path, f: impl FnOnce(&mut Talk) -> R) -> R {
    let (r, moved) = {
        let _one = lock(&FILES);
        let before = read(dir);
        let mut t = before.clone();
        let r = f(&mut t);
        t.tidy();
        let moved = t != before;
        if moved { let _ = crate::storage::atomic_write_str(&dir.join(FILE), &serde_json::to_string(&t).unwrap_or_default(), true); }
        (r, moved)
    };
    if moved { changed(); }
    r
}

pub fn add(dir: &Path, m: Value) {
    change(dir, |t| if !t.messages.iter().any(|x| id(x) == id(&m)) { t.messages.push(m) });
}

pub fn take_away(dir: &Path, l: &[String]) {
    let now = chrono::Utc::now().timestamp_millis();
    change(dir, |t| t.gone.extend(l.iter().map(|i| (i.clone(), now))));
}

/// "Ricomincia da capo": the words go, what it knows of the user stays (it is in the memory of the app).
pub fn clear(dir: &Path) {
    let now = chrono::Utc::now().timestamp_millis();
    change(dir, |t| {
        t.gone.extend(t.messages.iter().map(|m| (id(m).to_string(), now)));
        t.memo = Memo { upto: now, text: String::new() };
    });
}

/// A message of the user, written here.
pub fn asked(dir: &Path, text: &str, images: Vec<Value>, files: Vec<Value>) -> Value {
    json!({ "id": format!("u-{}", uuid::Uuid::new_v4().simple()), "role": "user", "at": Local::now().timestamp_millis(), "by": device(dir), "content": text.trim(), "images": images, "files": files })
}

/// Until 1.0.103 every device had a bot, with its chat among the others.
pub fn of_before(chat: &Value) -> bool {
    chat["id"].as_str().is_some_and(|i| i.starts_with("bot-"))
}

/// Those chats become this one.
pub fn take_in(dir: &Path, old: &[Value]) {
    let mut all = Vec::new();
    for c in old {
        let l = c["messages"].as_array().cloned().unwrap_or_default();
        let last = c["updatedAt"].as_i64().unwrap_or(0);
        for (i, mut m) in l.iter().cloned().enumerate() {
            if !matches!(m["role"].as_str(), Some("user" | "assistant")) { continue; }
            // the names of before have the moment in them ("u-1766…"); else one after the other, before the last change
            let named = id(&m).rsplit('-').next().and_then(|n| n.parse::<i64>().ok()).filter(|n| (1_500_000_000_000..4_000_000_000_000).contains(n));
            if at(&m) == 0 { m["at"] = json!(named.unwrap_or(last - 1000 * (l.len() - i) as i64)); }
            if id(&m).is_empty() { m["id"] = json!(format!("old-{}-{i}", c["id"].as_str().unwrap_or(""))); }
            all.push(m);
        }
    }
    change(dir, |t| *t = std::mem::take(t).join(Talk { messages: all, ..Default::default() }));
}

/// The same for what is on this device, and for the box where the answers waited for the page.
pub fn absorb(dir: &Path) {
    let store = dir.join("chats_store.json");
    if crate::storage::read_list(&store).iter().any(of_before) {
        let old = crate::storage::update_list(&store, |l| {
            let (bots, others): (Vec<Value>, Vec<Value>) = std::mem::take(l).into_iter().partition(of_before);
            *l = others;
            Ok(bots)
        });
        take_in(dir, &old.unwrap_or_default());
    }
    let waiting = crate::storage::read_list(&dir.join(INBOX));
    if waiting.is_empty() { return; }
    let l = waiting.into_iter().map(|w| {
        let st: ChatStreamState = serde_json::from_value(w["state"].clone()).unwrap_or_default();
        let mut m = w.clone();
        if let Some(o) = m.as_object_mut() { o.remove("state"); }
        if m["role"] == "assistant" { dress(&mut m, &st, &[], ""); m["own"] = json!(!w["task"].is_null()); }
        m
    }).collect();
    change(dir, |t| *t = std::mem::take(t).join(Talk { messages: l, ..Default::default() }));
    let _ = crate::storage::update_list(&dir.join(INBOX), |l| { l.clear(); Ok(()) });
}
const INBOX: &str = "bot_inbox.json";

// ---------------------------------------------------------------- an answer becomes a message
/// What the work of an answer looks like, in order: thoughts, notes, steps. The page makes the same one while it is written.
#[derive(Default, Clone, Debug)]
pub struct Line(Vec<Value>, String);
impl Line {
    pub fn apply(&mut self, ev: &ChatDeltaEvent) {
        let last_is = |l: &[Value], t: &str| l.last().is_some_and(|x| x["t"] == t);
        if !ev.reasoning_delta.is_empty() {
            if !last_is(&self.0, "think") { self.0.push(json!({ "t": "think", "text": "" })); }
            if let Some(Value::String(s)) = self.0.last_mut().and_then(|x| x.get_mut("text")) { s.push_str(&ev.reasoning_delta); }
        }
        match &ev.tool_step {
            Some(s) if s.kind == crate::chat::draft::KIND => {}
            Some(s) if s.kind == "user" => self.0.push(json!({ "t": "user", "text": s.label })),
            Some(s) if !self.0.iter().any(|x| x["t"] == "step" && x["id"] == s.id.as_str()) => {
                let note = std::mem::take(&mut self.1);
                if !note.trim().is_empty() { self.0.push(json!({ "t": "note", "text": note })); }
                self.0.push(json!({ "t": "step", "id": s.id }));
            }
            _ => {}
        }
        match &ev.replace_content {
            Some(c) => {
                let was = std::mem::replace(&mut self.1, c.clone());
                if ev.keep_as_note && !was.trim().is_empty() { self.0.push(json!({ "t": "note", "text": was })); }
            }
            None => self.1.push_str(&ev.content_delta),
        }
        if let (Some(n), Some(t)) = (ev.think_tokens, self.0.iter_mut().rev().find(|x| x["t"] == "think")) {
            if t["n"].is_null() { t["n"] = json!(n); }
        }
    }
    pub fn all(&self) -> &[Value] { &self.0 }
}

/// Puts in a message what is known of how it was made.
pub fn dress(m: &mut Value, st: &ChatStreamState, line: &[Value], model: &str) {
    let steps: Vec<ToolStep> = st.tool_steps.iter().map(|s| ToolStep { done: true, ..s.clone() }).collect();
    let line = if line.is_empty() { steps.iter().map(|s| json!({ "t": "step", "id": s.id })).collect() } else { line.to_vec() };
    let sources: &[WebSource] = &st.sources;
    for (k, v) in [
        ("toolSteps", json!(steps)), ("timeline", json!(line)), ("sources", json!(sources)), ("createdFiles", json!(st.created_files)), ("reasoning", json!(st.reasoning)),
        ("tps", json!(st.tokens_per_sec)), ("totalTokens", json!(st.total_tokens)), ("written", json!(st.written)), ("promptTokens", json!(st.prompt_tokens)), ("cacheUse", json!(st.cache_use)),
    ] { if !v.is_null() && v != json!([]) && v != json!("") { m[k] = v; } }
    if !model.is_empty() { m["model"] = json!(model); }
}

/// The bot tells that it goes on somewhere else, or without something: a line above its answer.
pub fn note(message: &str, id: &str, label: impl Into<String>) -> ChatDeltaEvent {
    step_event(message, id, "switch", label.into(), None, true, None)
}

// ---------------------------------------------------------------- what a model reads
/// The last words, after the ones the memo tells.
pub fn history(dir: &Path) -> Vec<WireMessage> {
    let t = read(dir);
    let open: Vec<String> = t.waiting().iter().map(|m| id(m).to_string()).collect();
    let l: Vec<&Value> = t.messages.iter().filter(|m| at(m) > t.memo.upto && matches!(m["role"].as_str(), Some("user" | "assistant")) && (!words(m).is_empty() || m["images"].as_array().is_some_and(|i| !i.is_empty()))).collect();
    // what still has no answer comes last, also when it was written during the answer before
    let (asks, mut said): (Vec<&Value>, Vec<&Value>) = l.into_iter().partition(|m| open.iter().any(|i| i == id(m)));
    said.extend(asks.iter().copied());
    let mut room = WINDOW_CHARS;
    let mut out: Vec<WireMessage> = Vec::new();
    for m in said.iter().rev().take(WINDOW) {
        let w = wire(m, asks.iter().any(|a| id(a) == id(m)));
        let n = w.content.as_str().map_or(2000, str::len);
        if n > room && !out.is_empty() { break; }
        room = room.saturating_sub(n);
        out.push(w);
    }
    out.reverse();
    in_turns(out)
}

/// A message as the model gets it. `now` = it is the one to answer: with its pictures and the text of its files.
fn wire(m: &Value, now: bool) -> WireMessage {
    let mut text = cut(words(m), 6000);
    if let Some(t) = m["title"].as_str().filter(|t| !t.is_empty()) { text = format!("[Job «{t}»]\n{text}"); }
    // what the user added while it was at work is part of the conversation
    let added: Vec<&str> = m["timeline"].as_array().into_iter().flatten().filter(|x| x["t"] == "user").filter_map(|x| x["text"].as_str()).collect();
    if !added.is_empty() { text = format!("[While you were working the user added: {}]\n\n{text}", added.join(" / ")); }
    for f in m["files"].as_array().into_iter().flatten() {
        let (name, body) = (f["name"].as_str().unwrap_or("file"), f["textContent"].as_str().unwrap_or(""));
        let place = f["localPath"].as_str().filter(|p| !p.is_empty()).map(|p| format!(" (on this device: {p})")).unwrap_or_default();
        text.push_str(&if now && !body.is_empty() { format!("\n\n--- File: {name}{place} ---\n{body}") } else { format!("\n\n[File: {name}{place}]") });
    }
    let pictures: Vec<&Value> = m["images"].as_array().into_iter().flatten().filter(|i| i.is_string()).collect();
    let content = if now && !pictures.is_empty() {
        let mut l = if text.is_empty() { vec![] } else { vec![json!({ "type": "text", "text": text })] };
        l.extend(pictures.iter().take(6).map(|u| json!({ "type": "image_url", "image_url": { "url": u } })));
        Value::Array(l)
    } else { Value::String(text) };
    // when it was written: of the last one it is the time now, and the model needs no other clock
    let sent = Local.timestamp_millis_opt(at(m)).single().filter(|_| m["role"] == "user" && at(m) > 0).map(|d| d.format("%Y-%m-%d %H:%M").to_string());
    WireMessage { role: m["role"].as_str().unwrap_or("user").into(), content, id: m["id"].as_str().map(String::from), sent, ..WireMessage::user("") }
}

/// The bot also speaks first, and twice in a row; many models want one message each, and the user to begin. What starts a
/// job is put in between.
pub fn in_turns(l: Vec<WireMessage>) -> Vec<WireMessage> {
    let mut out: Vec<WireMessage> = Vec::with_capacity(l.len() + 2);
    for m in l {
        if m.role == "assistant" && out.last().is_none_or(|p| p.role == "assistant") {
            // the same name as the message after it: a compaction that keeps from here on finds its place
            out.push(WireMessage { sent: None, id: m.id.clone(), ..WireMessage::user("[App] You have written by yourself.") });
        }
        match out.last_mut() {
            Some(p) if p.role == "user" && m.role == "user" => (p.content, p.sent) = (both(&p.content, &m.content), m.sent.or(p.sent.take())),
            _ => out.push(m),
        }
    }
    out
}

/// Two messages of the user, one after the other: one, with the pictures of both.
fn both(a: &Value, b: &Value) -> Value {
    if let (Some(a), Some(b)) = (a.as_str(), b.as_str()) { return Value::String(format!("{a}\n\n{b}")); }
    let parts = |v: &Value| match v { Value::Array(l) => l.clone(), Value::String(s) if !s.is_empty() => vec![json!({ "type": "text", "text": s })], _ => vec![] };
    Value::Array(parts(a).into_iter().chain(parts(b)).collect())
}
