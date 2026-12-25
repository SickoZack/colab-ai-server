//! What the agent did in the previous answers (tool calls and their results), kept so that at the next message
//! the model still has it: it does not read the same files again, and since the conversation starts exactly as
//! the server already saw it, the KV cache stays valid.
//!
//! The exact messages stay on this device (they can be big); the other devices, and answers whose steps are too
//! many, use the short list of steps saved with the synced chat (`WireMessage::steps`).
//!
//! It is also where a compacted conversation (compact.rs) becomes what the model gets: the memory, the messages
//! after it, and next to each new question the pieces of the original text that concern it (recall.rs).
use crate::chat::WireMessage;
use crate::compact::{approx_tokens, checkpoint, message_text};
use crate::recall::{Archive, Originals};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_LOGS: usize = 1000;
/// Share of the context the old steps may take; above it the oldest ones become short lists, down to `LOW`.
const HIGH_PCT: usize = 55;
const LOW_PCT: usize = 35;
/// The same limits when the size of the context is unknown (some APIs), in tokens.
const UNKNOWN_CTX: usize = 110_000;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Log {
    /// The answer as shown, to recognise it (another version of the answer has other steps)
    pub answer: String,
    /// The context was compacted during this answer: `messages` replace everything before them. Up to 1.0.93 the
    /// text here was the summary, then part of the system prompt; now it is empty and the memory is in `messages`.
    #[serde(default)]
    pub summary: Option<String>,
    pub messages: Vec<Value>,
    /// Where the steps of this answer begin in `messages`
    #[serde(default)]
    pub own: usize,
    /// The steps of this answer that the compaction took out: not sent, still searched
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub archive: Vec<Value>,
    /// Only the short list of these steps is sent from now on
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short: bool,
    /// What the model thought before the final text (the thoughts of the steps are in `messages`), and which model it was
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thought: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
}

impl Log {
    /// The thoughts are for the model that had them. True = there were some.
    fn forget_thoughts(&mut self) -> bool {
        let had = !std::mem::take(&mut self.thought).is_empty();
        self.messages.iter_mut().fold(had, |h, m| crate::chat::drop_thoughts(m) | h)
    }
}

fn file(data_dir: &Path, id: &str) -> PathBuf {
    let safe: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(80).collect();
    data_dir.join("agent_steps").join(format!("{safe}.json"))
}

/// Pictures are not kept: they cost a lot and the page has changed anyway.
fn without_pictures(m: &Value) -> Value {
    let mut m = m.clone();
    if let Some(parts) = m["content"].as_array() {
        let t: Vec<&str> = parts.iter().filter_map(|p| p["text"].as_str()).collect();
        m["content"] = json!(format!("{} [immagine non conservata]", t.join(" ")));
    }
    m
}

fn write(data_dir: &Path, id: &str, log: &Log) {
    if let Ok(t) = serde_json::to_string(log) {
        let _ = crate::storage::atomic_write_str(&file(data_dir, id), &t, false);
    }
}

pub fn save(data_dir: &Path, id: &str, mut log: Log) {
    if log.messages.is_empty() && log.thought.is_empty() || id.is_empty() {
        return;
    }
    for l in [&mut log.messages, &mut log.archive] {
        *l = l.iter().map(without_pictures).collect();
    }
    write(data_dir, id, &log);
    // the oldest logs go
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(data_dir.join("agent_steps")).into_iter().flatten().flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if all.len() > MAX_LOGS {
        all.sort();
        for (_, p) in &all[..all.len() - MAX_LOGS] {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// The messages were deleted: their steps go too.
pub fn forget(data_dir: &Path, ids: &[String]) {
    for id in ids.iter().filter(|id| !id.is_empty()) {
        let _ = std::fs::remove_file(file(data_dir, id));
    }
}

fn load(data_dir: &Path, m: &WireMessage) -> Option<Log> {
    let l: Log = serde_json::from_str(&std::fs::read_to_string(file(data_dir, m.id.as_deref()?)).ok()?).ok()?;
    let shown = m.content.as_str()?.trim().to_string();
    let saved = l.answer.trim();
    // an answer that ended with an error has the error written after the text
    let same = shown == saved || saved.is_empty() && shown.starts_with('⚠') || !saved.is_empty() && shown.strip_prefix(saved).map(|r| r.trim_start().starts_with('⚠')).unwrap_or(false);
    same.then_some(l)
}

fn append_text(content: &mut Value, add: &str) {
    let join = |t: &str| format!("{t}{add}");
    if let Some(t) = content.as_str() {
        *content = json!(join(t));
    } else if let Some(a) = content.as_array_mut() {
        match a.iter_mut().find(|p| p["type"] == "text") {
            Some(p) => p["text"] = json!(join(p["text"].as_str().unwrap_or(""))),
            None => a.insert(0, json!({ "type": "text", "text": add.trim() })),
        }
    }
}

pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// What the user typed, without the documents attached to it.
fn question(m: &WireMessage) -> String {
    typed(&m.content).chars().take(1500).collect()
}
pub fn typed(content: &Value) -> String {
    let t = text_of(content);
    if t.starts_with("--- File: ") { String::new() } else { t.split("\n\n--- File: ").next().unwrap_or("").to_string() }
}

/// Steps as text, for the search in the original conversation.
pub fn steps_text(messages: &[Value]) -> String {
    messages.iter().map(|m| message_text(m, 20_000)).collect::<Vec<_>>().join("\n")
}

/// When a message was made, from its id ("u-1766400000000").
fn made(m: &WireMessage) -> Option<u64> {
    m.id.as_deref()?.rsplit('-').next()?.parse().ok()
}

/// The part of the last conversation that is no longer sent: the same at every message until the next compaction, so
/// its logs are read and searched through once.
static OLD: Mutex<Option<(u64, Arc<Archive>)>> = Mutex::new(None);

/// The chat word for word, whatever is sent of it. `sent` = message i is in front of the model, and its steps too.
fn originals(history: &[WireMessage], log: impl Fn(usize) -> Option<Log>, sent: impl Fn(usize) -> (bool, bool)) -> Originals {
    let mut key = std::hash::DefaultHasher::new();
    for (i, m) in history.iter().enumerate() {
        let s = sent(i);
        s.hash(&mut key);
        if s != (true, true) {
            (&m.id, &m.role, text_of(&m.content), &m.steps).hash(&mut key);
        }
        if m.role == "compacted" { m.id.hash(&mut key); }
    }
    let key = key.finish();
    let ready = OLD.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|o| o.0 == key).map(|o| o.1);
    let (mut old, mut recent, mut n) = (Archive::default(), Archive::default(), 0);
    for (i, m) in history.iter().enumerate() {
        if m.role != "user" && m.role != "assistant" { continue; }
        n += 1;
        let (seen, steps_seen) = sent(i);
        let said = text_of(&m.content);
        if m.role == "user" {
            if seen || ready.is_none() {
                if seen { &mut recent } else { &mut old }.add(n, "utente", m.sent.as_deref().unwrap_or(""), &[&said]);
            }
            continue;
        }
        // an answer all in the old part is already there
        if !seen && !steps_seen && ready.is_some() { continue; }
        let (gone, steps) = match log(i) {
            Some(l) => (steps_text(&l.archive), steps_text(l.messages.get(l.own..).unwrap_or(&[]))),
            None => (String::new(), m.steps.clone().unwrap_or_default()),
        };
        if ready.is_none() {
            old.add(n, "assistente", "", &[&gone, if steps_seen { "" } else { &steps }, if seen { "" } else { &said }]);
        }
        if seen {
            recent.add(n, "assistente", "", &[if steps_seen { &steps } else { "" }, &said]);
        }
    }
    let old = ready.unwrap_or_else(|| Arc::new(old));
    *OLD.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, Arc::clone(&old)));
    Originals { old, recent }
}

/// All of the chat, for a compaction in the middle of an answer.
pub fn archive(history: &[WireMessage], data_dir: Option<&Path>) -> Originals {
    originals(history, |i| data_dir.filter(|_| history[i].role == "assistant").and_then(|d| load(d, &history[i])), |_| (false, false))
}

/// The chat as it goes to the model, after the system prompt.
#[derive(Default)]
pub struct Wire {
    pub messages: Vec<Value>,
    /// How many of `messages` come from each message of the chat (0 = it is not sent)
    pub counts: Vec<usize>,
    /// The original text of the chat, when a part of it is not sent
    pub archive: Option<Originals>,
}

/// `tools`: the model has tools in this request (without them only the short lists of steps are used). `by`: the model
/// that answers (`thinker` in chat.rs).
pub fn expand(history: &[WireMessage], data_dir: Option<&Path>, ctx: usize, tools: bool, by: &str) -> Wire {
    let ctx = if ctx == 0 { UNKNOWN_CTX } else { ctx };
    let read = |m: &WireMessage| if m.role == "assistant" { data_dir.and_then(|d| load(d, m)) } else { None };
    // the last compaction asked by hand or made between two messages: what is before it is not sent
    let marker = history.iter().rposition(|m| m.role == "compacted");
    let start = marker.unwrap_or(0);
    let brief: &[String] = marker.map(|i| history[i].short.as_slice()).unwrap_or(&[]);
    let mut logs: Vec<Option<Log>> = history.iter().enumerate().map(|(i, m)| if i >= start { read(m) } else { None }).collect();
    for l in logs.iter_mut().flatten().filter(|l| l.by != by) { l.forget_thoughts(); }
    let mut whole: Vec<bool> = history.iter().zip(&logs).map(|(m, l)| {
        l.as_ref().is_some_and(|l| !l.short && (tools || l.summary.is_some())) && !m.id.as_ref().is_some_and(|id| brief.contains(id))
    }).collect();
    // or one in the middle of an answer
    let inside = (start..history.len()).rev().find(|i| whole[*i] && logs[*i].as_ref().is_some_and(|l| l.summary.is_some()));
    let from = inside.unwrap_or(start);

    let size = |l: &Option<Log>| l.as_ref().map(|l| approx_tokens(&l.messages)).unwrap_or(0);
    let mut total: usize = (from..history.len()).filter(|i| whole[*i]).map(|i| size(&logs[i])).sum();
    if total > ctx * HIGH_PCT / 100 {
        // the old thoughts go first: what came out of them is in the steps
        for i in from..history.len() {
            if total <= ctx * LOW_PCT / 100 { break; }
            let was = size(&logs[i]);
            let Some(l) = logs[i].as_mut().filter(|_| whole[i]) else { continue };
            if l.forget_thoughts() {
                if let (Some(d), Some(id)) = (data_dir, history[i].id.as_deref()) { write(d, id, l); }
                total -= was - size(&logs[i]);
            }
        }
    }
    if total > ctx * HIGH_PCT / 100 {
        for i in from..history.len() {
            if total <= ctx * LOW_PCT / 100 { break; }
            // one that holds a compacted conversation cannot be shortened without losing it
            if !whole[i] || Some(i) == inside { continue; }
            whole[i] = false;
            total -= size(&logs[i]);
            // for good: the next requests start the same way, so the cache stays valid
            if let (Some(d), Some(id), Some(l)) = (data_dir, history[i].id.as_deref(), logs[i].as_mut()) {
                l.short = true;
                write(d, id, l);
            }
        }
    }

    let hidden = from > 0 || logs.iter().zip(&whole).any(|(l, w)| l.is_some() && !w);
    let archive = hidden.then(|| {
        let log = |i: usize| if i < start { read(&history[i]) } else { logs[i].clone() };
        originals(history, log, |i| (i >= from || inside == Some(i + 1), i >= from && whole[i]))
    }).filter(|a| !a.old.is_empty());

    let mut out: Vec<Value> = Vec::with_capacity(history.len());
    let mut counts = vec![0; history.len()];
    let mut note = String::new(); // steps of the previous answer, told at the end of the next message
    let mut given = std::collections::HashSet::new();
    let mut spare = ctx / 5; // characters of original text added in all: about 6% of the context
    for (i, m) in history.iter().enumerate().skip(from) {
        let had = out.len();
        let mut content = m.content.clone();
        match m.role.as_str() {
            "compacted" => out.extend(checkpoint(&text_of(&content), "", tools)),
            "assistant" => {
                if content.as_str().map(|t| t.trim().is_empty()).unwrap_or(false) {
                    content = json!("(risposta interrotta)");
                }
                let mut thought = String::new();
                match logs[i].take().filter(|_| whole[i]) {
                    Some(l) => {
                        // a provider wants back only the ones of the steps
                        if !by.starts_with("api:") { thought = l.thought; }
                        if let Some(old) = l.summary.as_deref().filter(|s| !s.is_empty()) {
                            out.extend(checkpoint(old.split_once("]\n").map(|x| x.1).unwrap_or(old), "", tools));
                        }
                        // without tools only what was said: a tool call would be refused
                        let said = |m: &Value| m["content"].is_string() && m["role"] != "tool" && m["tool_calls"].is_null();
                        out.extend(l.messages.into_iter().filter(|m| tools || said(m)));
                    }
                    None => if let Some(s) = m.steps.as_deref().filter(|s| !s.trim().is_empty()) {
                        note = format!("\n\n[Passi già fatti dall'assistente nella risposta precedente]\n{}", s.trim());
                    },
                }
                let mut said = json!({ "role": "assistant", "content": content });
                if !thought.is_empty() { said[crate::chat::THOUGHTS[0]] = json!(thought); }
                out.push(said);
            }
            role => {
                if role == "user" {
                    if !note.is_empty() {
                        append_text(&mut content, &std::mem::take(&mut note));
                    }
                    // a question asked after the compaction: the original text that concerns it
                    let later = match (inside, marker) {
                        (Some(k), _) => i > k,
                        (None, Some(k)) => made(m).zip(made(&history[k])).is_none_or(|(a, b)| a > b),
                        _ => false,
                    };
                    if let Some(a) = archive.as_ref().filter(|_| later) {
                        let hint = a.old.hints(&question(m), if tools { 3 } else { 5 }, &mut given);
                        if hint.chars().count() <= spare {
                            spare -= hint.chars().count();
                            append_text(&mut content, &hint);
                        }
                    }
                    // when it was sent: here, and not in the system prompt, so the start of the conversation never changes
                    if let Some(t) = &m.sent {
                        append_text(&mut content, &format!("\n\n[Inviato: {t}]"));
                    }
                }
                out.push(json!({ "role": role, "content": content }));
            }
        }
        counts[i] = out.len() - had;
    }
    Wire { messages: out, counts, archive }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("daemon-steps-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn msg(role: &str, text: &str, id: &str) -> WireMessage {
        WireMessage { role: role.into(), content: json!(text), id: Some(id.into()), sent: (role == "user").then(|| "2026-12-22 10:00".into()), steps: (role == "assistant").then(|| "- Letto file: a.txt".into()), short: vec![] }
    }
    fn tool_msgs(n: usize) -> Vec<Value> {
        vec![json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"read_file","arguments":"{}"}}]}), json!({"role":"tool","tool_call_id":"c1","content":"x".repeat(n)})]
    }
    fn log(answer: &str, messages: Vec<Value>) -> Log {
        Log { answer: answer.into(), messages, ..Default::default() }
    }
    fn text(m: &Value) -> &str {
        m["content"].as_str().unwrap()
    }

    /// `cargo test --lib long_chat_times -- --ignored --nocapture`: how long a message waits in a very long chat.
    #[test]
    #[ignore]
    fn long_chat_times() {
        let d = dir();
        let page = |n: usize| (0..6_000).map(|i| format!("parola{} dato{} riga ", (i * 7 + n) % 9_000, i % 700)).collect::<String>();
        let mut h = vec![];
        for i in 0..150 {
            h.push(msg("user", &format!("domanda {i}: cosa dice il documento {i}?"), &format!("u{i}")));
            let steps: Vec<Value> = (0..2)
                .flat_map(|k| {
                    let call = json!({"id":format!("c{k}"),"type":"function","function":{"name":"read_file","arguments":"{}"}});
                    [json!({"role":"assistant","content":null,"tool_calls":[call]}), json!({"role":"tool","tool_call_id":format!("c{k}"),"content":page(i * 2 + k)})]
                })
                .collect();
            save(&d, &format!("a{i}"), log("Letto", steps));
            h.push(msg("assistant", "Letto", &format!("a{i}")));
        }
        h.push(msg("compacted", "## Obiettivo\n- leggere tutto", "k1"));
        h.push(msg("user", "cosa diceva dato12 con parola4400?", "u-ultima"));
        let mb: u64 = std::fs::read_dir(d.join("agent_steps")).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum::<u64>() >> 20;
        for turn in ["prima domanda", "seconda", "terza"] {
            let t = std::time::Instant::now();
            let w = expand(&h, Some(&d), 100_000, true, "");
            println!("{turn}: {} ms su {mb} MB di passi, {} messaggi inviati", t.elapsed().as_millis(), w.messages.len());
        }
    }

    #[test]
    fn the_next_request_starts_like_the_previous_one() {
        let d = dir();
        let h1 = [msg("user", "leggi a.txt", "u1")];
        let first = expand(&h1, Some(&d), 100_000, true, "").messages;
        let sent: Vec<Value> = first.iter().cloned().chain(tool_msgs(50)).collect(); // what the server saw
        save(&d, "a1", log("Fatto", tool_msgs(50)));
        let h2 = [h1[0].clone(), msg("assistant", "Fatto", "a1"), msg("user", "e ora?", "u2")];
        let second = expand(&h2, Some(&d), 100_000, true, "");
        assert_eq!(second.messages[..sent.len()], sent[..]);
        assert_eq!(second.messages.len(), sent.len() + 2);
        assert_eq!(second.counts, [1, 3, 1]);
        assert!(second.archive.is_none(), "all of it is sent: nothing to look up");
        // another version of the answer, no tools, or another device: the short list instead
        for (h, dd, tools) in [([h1[0].clone(), msg("assistant", "Altra", "a1"), h2[2].clone()], Some(d.as_path()), true), (h2.clone(), Some(d.as_path()), false), (h2.clone(), None, true)] {
            let m = expand(&h, dd, 100_000, tools, "").messages;
            assert_eq!(m.len(), 3);
            assert!(text(&m[2]).contains("[Passi già fatti") && text(&m[2]).contains("a.txt"));
        }
    }

    #[test]
    fn old_steps_are_shortened_once_and_the_start_stays_the_same() {
        let d = dir();
        let mut h = Vec::new();
        for i in 0..6 {
            h.push(msg("user", "domanda", &format!("u{i}")));
            h.push(msg("assistant", "ok", &format!("a{i}")));
            let mut t = tool_msgs(8000);
            t.push(json!({"role":"tool","tool_call_id":"c1","content":format!("codice segreto{i}")}));
            save(&d, &format!("a{i}"), log("ok", t));
        }
        h.push(msg("user", "fine", "u9"));
        let a = expand(&h, Some(&d), 16_000, true, "");
        assert!(approx_tokens(&a.messages) < 16_000 * 45 / 100);
        assert!(a.messages.iter().any(|m| m["role"] == "tool"), "the recent ones are whole");
        let b = expand(&h, Some(&d), 16_000, true, "");
        assert_eq!(a.messages, b.messages);
        // not sent any more, but not lost
        assert!(!a.messages.iter().any(|m| m.to_string().contains("segreto0")));
        assert!(b.archive.unwrap().call(&json!({ "query": "segreto0" })).contains("codice segreto0"));
    }

    #[test]
    fn a_compacted_answer_replaces_what_was_before() {
        let d = dir();
        let [memory, ok] = checkpoint("## Obiettivo\n- x", "", true);
        let after = vec![memory, ok, json!({"role":"user","content":"seconda"}), tool_msgs(9)[0].clone(), tool_msgs(9)[1].clone()];
        save(&d, "a2", Log { answer: "ok".into(), summary: Some(String::new()), messages: after.clone(), own: 3, archive: vec![json!({"role":"tool","content":"il codice è 4417"})], ..Default::default() });
        let h = [msg("user", "prima: il gatto si chiama Briciola", "u1"), msg("assistant", "x", "a1"), msg("user", "seconda", "u2"), msg("assistant", "ok", "a2"), msg("user", "come si chiama il gatto?", "u3")];
        let w = expand(&h, Some(&d), 100_000, true, "");
        assert_eq!(w.messages[..5], after[..]);
        assert_eq!(w.messages.len(), 7);
        assert_eq!(w.counts, [0, 0, 0, 6, 1]);
        assert!(text(&w.messages[6]).contains("Briciola"), "the original that concerns the question: {}", w.messages[6]);
        assert!(w.archive.as_ref().unwrap().call(&json!({ "query": "codice" })).contains("4417"));
        // no tools in this request: the memory stays, the calls go
        let plain = expand(&h, Some(&d), 100_000, false, "").messages;
        assert!(crate::compact::is_checkpoint(&plain[0]) && plain.iter().all(|m| m["role"] != "tool" && m["tool_calls"].is_null()));
        assert_eq!(plain.len(), 5);

        // as it was saved up to 1.0.93: the summary was in the system prompt
        save(&d, "a2", Log { answer: "ok".into(), summary: Some("\n\n[Riassunto automatico della conversazione]\nVECCHIO".into()), messages: vec![json!({"role":"user","content":"seconda"})], ..Default::default() });
        let m = expand(&h, Some(&d), 100_000, true, "").messages;
        assert!(crate::compact::is_checkpoint(&m[0]) && text(&m[0]).ends_with("VECCHIO"));
        assert_eq!(text(&m[2]), "seconda");
    }

    #[test]
    fn a_compacted_chat_sends_the_memory_and_what_follows() {
        let d = dir();
        save(&d, "a-20", log("fatto", tool_msgs(4000)));
        let mut cmp = msg("compacted", "## Obiettivo\n- casa", "cmp-100");
        cmp.sent = None;
        let h = [msg("user", "il codice del cancello è 7731", "u-1"), msg("assistant", "ok", "a-2"), cmp, msg("user", "apri il codice", "u-19"), msg("assistant", "fatto", "a-20"), msg("user", "qual è il codice del cancello?", "u-200")];
        let w = expand(&h, Some(&d), 100_000, true, "");
        assert!(crate::compact::is_checkpoint(&w.messages[0]) && text(&w.messages[0]).contains("- casa"));
        assert_eq!(w.counts, [0, 0, 2, 1, 3, 1]);
        assert!(text(w.messages.last().unwrap()).contains("7731"));
        assert!(!text(&w.messages[2]).contains("7731"), "it was asked before the compaction: as it was");
        assert!(w.archive.is_some());
        // its steps were too many to be kept: the short list
        let mut h2 = h.clone();
        h2[2].short = vec!["a-20".into()];
        assert_eq!(expand(&h2, Some(&d), 100_000, true, "").counts, [0, 0, 2, 1, 1, 1]);
        // the marker taken away: everything is back
        let all: Vec<WireMessage> = h.iter().filter(|m| m.role != "compacted").cloned().collect();
        let w = expand(&all, Some(&d), 100_000, true, "");
        assert!(w.archive.is_none() && w.counts == [1, 1, 1, 3, 1]);
    }

    #[test]
    fn stopped_and_failed_answers() {
        let d = dir();
        save(&d, "a1", log("", tool_msgs(5)));
        assert_eq!(expand(&[msg("user", "x", "u"), msg("assistant", "⚠ errore", "a1")], Some(&d), 0, true, "").messages.len(), 4);
        let m = expand(&[msg("user", "x", "u"), msg("assistant", "", "zz")], Some(&d), 0, true, "").messages;
        assert_eq!(m[1]["content"], "(risposta interrotta)");
    }

    #[test]
    fn the_question_without_its_documents() {
        assert_eq!(question(&msg("user", "riassumi\n\n--- File: a.pdf ---\ntesto lungo", "u")), "riassumi");
        assert_eq!(question(&msg("user", "--- File: a.pdf ---\ntesto lungo", "u")), "");
    }
}
