//! What the agent did in the previous answers (tool calls and their results), kept so that at the next message
//! the model still has it: it does not read the same files again, and since the conversation starts exactly as
//! the server already saw it, the KV cache stays valid.
//!
//! The exact messages stay on this device (they can be big); the other devices, and answers whose log is gone,
//! use the short list of steps saved with the synced chat (`WireMessage::steps`).
use crate::chat::WireMessage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const MAX_LOGS: usize = 400;
/// Share of the context the old steps may take; above it the oldest ones become short lists, down to `LOW`.
const HIGH_PCT: usize = 55;
const LOW_PCT: usize = 35;
/// The same limits when the size of the context is unknown (some APIs), in tokens.
const UNKNOWN_CTX: usize = 110_000;

#[derive(Serialize, Deserialize, Default)]
pub struct Log {
    /// The answer as shown, to recognise it (another version of the answer has other steps)
    pub answer: String,
    /// The context was compacted during this answer: `messages` replace everything before them, and this is
    /// the summary that was in the system prompt (empty when long results were only moved to files)
    #[serde(default)]
    pub summary: Option<String>,
    pub messages: Vec<Value>,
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

pub fn save(data_dir: &Path, id: &str, log: &Log) {
    if log.messages.is_empty() || id.is_empty() {
        return;
    }
    let p = file(data_dir, id);
    let l = Log { answer: log.answer.clone(), summary: log.summary.clone(), messages: log.messages.iter().map(without_pictures).collect() };
    if let Ok(t) = serde_json::to_string(&l) {
        let _ = crate::storage::atomic_write_str(&p, &t, false);
    }
    // the oldest logs go
    let mut all: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(p.parent().unwrap_or(data_dir)).into_iter().flatten().flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if all.len() > MAX_LOGS {
        all.sort();
        for (_, p) in &all[..all.len() - MAX_LOGS] {
            let _ = std::fs::remove_file(p);
        }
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

/// The chat as it goes to the model. Returns the summary to add to the system prompt (after a compaction) and
/// the messages. `tools`: the model has tools in this request (without them only the short lists are used).
pub fn expand(history: &[WireMessage], data_dir: Option<&Path>, ctx: usize, tools: bool) -> (Option<String>, Vec<Value>) {
    let mut logs: Vec<Option<Log>> = history.iter().map(|m| match data_dir {
        Some(d) if tools && m.role == "assistant" => load(d, m),
        _ => None,
    }).collect();
    let size = |l: &Log| crate::compact::approx_tokens(&l.messages);
    let ctx = if ctx == 0 { UNKNOWN_CTX } else { ctx };
    // from the last compaction on: what is before it is not sent
    let from = logs.iter().rposition(|l| l.as_ref().map(|l| l.summary.is_some()).unwrap_or(false)).unwrap_or(0);
    let mut total: usize = logs[from..].iter().flatten().map(size).sum();
    if total > ctx * HIGH_PCT / 100 {
        for i in from..logs.len() {
            if total <= ctx * LOW_PCT / 100 { break; }
            // one that holds a compacted conversation cannot be shortened without losing it
            if logs[i].as_ref().map(|l| l.summary.is_none()).unwrap_or(false) {
                total -= logs[i].take().map(|l| size(&l)).unwrap_or(0);
                // for good: the next requests start the same way, so the cache stays valid
                if let (Some(d), Some(id)) = (data_dir, history[i].id.as_deref()) {
                    let _ = std::fs::remove_file(file(d, id));
                }
            }
        }
    }
    let mut summary = None;
    let mut out: Vec<Value> = Vec::with_capacity(history.len());
    let mut note = String::new(); // steps of the previous answer, told at the end of the next message
    for (m, log) in history.iter().zip(logs) {
        if m.role == "assistant" {
            let mut text = m.content.clone();
            if text.as_str().map(|t| t.trim().is_empty()).unwrap_or(false) {
                text = json!("(risposta interrotta)");
            }
            if let Some(l) = log {
                if l.summary.is_some() {
                    out.clear();
                    summary = l.summary.filter(|s| !s.is_empty());
                }
                out.extend(l.messages);
            } else if let Some(s) = m.steps.as_deref().filter(|s| !s.trim().is_empty()) {
                note = format!("\n\n[Passi già fatti dall'assistente nella risposta precedente]\n{}", s.trim());
            }
            out.push(json!({ "role": "assistant", "content": text }));
            continue;
        }
        let mut content = m.content.clone();
        if m.role == "user" {
            if !note.is_empty() {
                append_text(&mut content, &std::mem::take(&mut note));
            }
            // when it was sent: here, and not in the system prompt, so the start of the conversation never changes
            if let Some(t) = &m.sent {
                append_text(&mut content, &format!("\n\n[Inviato: {t}]"));
            }
        }
        out.push(json!({ "role": m.role, "content": content }));
    }
    (summary, out)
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
        WireMessage { role: role.into(), content: json!(text), id: Some(id.into()), sent: (role == "user").then(|| "2026-12-22 10:00".into()), steps: (role == "assistant").then(|| "- Letto file: a.txt".into()) }
    }
    fn tool_msgs(n: usize) -> Vec<Value> {
        vec![json!({"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"read_file","arguments":"{}"}}]}), json!({"role":"tool","tool_call_id":"c1","content":"x".repeat(n)})]
    }

    #[test]
    fn the_next_request_starts_like_the_previous_one() {
        let d = dir();
        let h1 = [msg("user", "leggi a.txt", "u1")];
        let (_, first) = expand(&h1, Some(&d), 100_000, true);
        let sent: Vec<Value> = first.iter().cloned().chain(tool_msgs(50)).collect(); // what the server saw
        save(&d, "a1", &Log { answer: "Fatto".into(), summary: None, messages: tool_msgs(50) });
        let h2 = [h1[0].clone(), msg("assistant", "Fatto", "a1"), msg("user", "e ora?", "u2")];
        let (_, second) = expand(&h2, Some(&d), 100_000, true);
        assert_eq!(second[..sent.len()], sent[..]);
        assert_eq!(second.len(), sent.len() + 2);
        // another version of the answer, no tools, or another device: the short list instead
        for (h, dd, tools) in [([h1[0].clone(), msg("assistant", "Altra", "a1"), h2[2].clone()], Some(d.as_path()), true), (h2.clone(), Some(d.as_path()), false), (h2.clone(), None, true)] {
            let (_, m) = expand(&h, dd, 100_000, tools);
            assert_eq!(m.len(), 3);
            assert!(m[2]["content"].as_str().unwrap().contains("[Passi già fatti") && m[2]["content"].as_str().unwrap().contains("a.txt"));
        }
    }

    #[test]
    fn old_steps_are_shortened_once_and_the_start_stays_the_same() {
        let d = dir();
        let mut h = Vec::new();
        for i in 0..6 {
            h.push(msg("user", "domanda", &format!("u{i}")));
            h.push(msg("assistant", "ok", &format!("a{i}")));
            save(&d, &format!("a{i}"), &Log { answer: "ok".into(), summary: None, messages: tool_msgs(8000) });
        }
        h.push(msg("user", "fine", "u9"));
        let (_, a) = expand(&h, Some(&d), 16_000, true);
        assert!(crate::compact::approx_tokens(&a) < 16_000 * 45 / 100);
        assert!(a.iter().any(|m| m["role"] == "tool"), "the recent ones are whole");
        let (_, b) = expand(&h, Some(&d), 16_000, true);
        assert_eq!(a, b);
    }

    #[test]
    fn a_compacted_answer_replaces_what_was_before() {
        let d = dir();
        save(&d, "a2", &Log { answer: "ok".into(), summary: Some("RIASSUNTO".into()), messages: vec![json!({"role":"user","content":"seconda"})] });
        let h = [msg("user", "prima", "u1"), msg("assistant", "x", "a1"), msg("user", "seconda", "u2"), msg("assistant", "ok", "a2"), msg("user", "terza", "u3")];
        let (s, m) = expand(&h, Some(&d), 100_000, true);
        assert_eq!(s.as_deref(), Some("RIASSUNTO"));
        assert_eq!(m.len(), 3);
        assert_eq!(m[0]["content"], "seconda");
    }

    #[test]
    fn stopped_and_failed_answers() {
        let d = dir();
        save(&d, "a1", &Log { answer: "".into(), summary: None, messages: tool_msgs(5) });
        let (_, m) = expand(&[msg("user", "x", "u"), msg("assistant", "⚠ errore", "a1")], Some(&d), 0, true);
        assert_eq!(m.len(), 4);
        let (_, m) = expand(&[msg("user", "x", "u"), msg("assistant", "", "zz")], Some(&d), 0, true);
        assert_eq!(m[1]["content"], "(risposta interrotta)");
    }
}
