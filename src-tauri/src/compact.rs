//! Context compaction that does not lose information (used by the agent at ~80% of the context and by the
//! "Compatta" button of the chat). Four layers, from cheapest to most expensive:
//!
//! 1. Old tool results (searches, file reads, command output) are cleared first: the full text is saved to a
//!    file in the workspace and the message keeps one line plus the file path, so the agent can read it back.
//!    Reasoning, decisions and tool calls stay untouched. Often this alone frees enough space.
//! 2. What is left is summarised into fixed sections (goal, decisions, files, errors, facts, state, to-do,
//!    next step): the model cannot "forget" a part because it has to fill each one in.
//! 3. The summary is anchored: a later compaction updates the previous summary instead of starting again,
//!    so the beginning of a long session is never dropped. Long transcripts are summarised chunk by chunk.
//! 4. Some things are never summarised: the user's own messages are kept word for word, and the paths, URLs
//!    and errors of the compacted part that the summary does not mention are appended to it.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Headings of the sections the code adds itself (the model is told not to write them).
pub const USER_HEAD: &str = "## Messaggi dell'utente (testo originale)";
pub const REFS_HEAD: &str = "## Riferimenti da non perdere";

const SYSTEM: &str = "Sei il motore di compattazione del contesto di un assistente. Il tuo riassunto sostituirà la parte vecchia della conversazione: tutto ciò che non scrivi andrà perso. Scrivi in italiano, a punti, denso ma completo. Conserva alla lettera percorsi di file, nomi di funzioni, comandi, URL, numeri, versioni, messaggi di errore e frammenti di codice indispensabili. Non inventare nulla e non aggiungere commenti tuoi.";

const SECTIONS: &str = "Usa esattamente queste sezioni (scrivi «—» in quelle vuote):
## Obiettivo e richieste dell'utente
## Decisioni prese e preferenze dell'utente
## File, codice e comandi (percorsi esatti, cosa è stato fatto in ognuno, frammenti indispensabili)
## Errori incontrati e come sono stati risolti
## Fatti e risultati trovati (con URL o fonte)
## Stato attuale: a che punto è il lavoro
## Cose ancora da fare
## Prossimo passo
Non scrivere le sezioni «Messaggi dell'utente» e «Riferimenti da non perdere»: le aggiunge il programma.";

/// The two messages of a summary request. `previous` = the summary made at the last compaction (sections
/// added by the code removed), updated with `transcript` instead of being rewritten from scratch.
pub fn prompt(previous: &str, transcript: &str) -> (String, String) {
    let user = if previous.trim().is_empty() {
        format!("{SECTIONS}\n\nRiassumi questa parte della conversazione:\n\n<conversazione>\n{transcript}\n</conversazione>")
    } else {
        format!(
            "{SECTIONS}\n\nQui sotto c'è il riassunto già fatto e poi la parte nuova della conversazione. Restituisci il riassunto AGGIORNATO: tieni tutto ciò che è ancora valido, aggiungi le novità nella sezione giusta, correggi ciò che è cambiato, sposta tra le cose fatte ciò che è stato completato. Non togliere informazioni del riassunto vecchio se non sono superate.\n\n<riassunto_precedente>\n{previous}\n</riassunto_precedente>\n\n<parte_nuova>\n{transcript}\n</parte_nuova>"
        )
    };
    (SYSTEM.to_string(), user)
}

/// Splits a stored summary into (model text, user messages, references) — the last two are the sections the
/// code appends, so they can be merged with the new ones instead of being summarised again.
pub fn split_summary(summary: &str) -> (String, Vec<String>, Vec<String>) {
    let (mut body, mut users, mut refs) = (summary.to_string(), Vec::new(), Vec::new());
    if let Some(i) = body.find(REFS_HEAD) {
        refs = body[i + REFS_HEAD.len()..].lines().filter_map(|l| l.trim().strip_prefix("- ")).map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
        body.truncate(i);
    }
    if let Some(i) = body.find(USER_HEAD) {
        users = body[i + USER_HEAD.len()..].split("\n> ---\n").map(|b| b.lines().map(|l| l.strip_prefix("> ").unwrap_or(l.strip_prefix('>').unwrap_or(l))).collect::<Vec<_>>().join("\n").trim().to_string()).filter(|b| !b.is_empty()).collect();
        body.truncate(i);
    }
    (body.trim().to_string(), users, refs)
}

/// The full stored summary: model text, then the user's messages word for word (the oldest are shortened
/// first when they get too long), then the references the model left out.
pub fn join_summary(body: &str, users: &[String], refs: &[String]) -> String {
    let mut out = body.trim().to_string();
    if !users.is_empty() {
        const EACH: usize = 2500;
        const ALL: usize = 14_000;
        let mut kept: Vec<String> = Vec::new();
        let mut total = 0usize;
        for (k, u) in users.iter().enumerate().rev() {
            let room = ALL.saturating_sub(total);
            let limit = if k + 3 >= users.len() { EACH * 2 } else { EACH }.min(room.max(200));
            let t: String = if u.chars().count() > limit { format!("{}…", u.chars().take(limit).collect::<String>()) } else { u.clone() };
            total += t.chars().count();
            kept.push(t);
            if total >= ALL { break; }
        }
        kept.reverse();
        let skipped = users.len() - kept.len();
        out.push_str(&format!("\n\n{USER_HEAD}\n"));
        if skipped > 0 {
            out.push_str(&format!("> ({skipped} messaggi più vecchi sono nelle sezioni sopra)\n> ---\n"));
        }
        out.push_str(&kept.iter().map(|u| u.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n")).collect::<Vec<_>>().join("\n> ---\n"));
    }
    if !refs.is_empty() {
        out.push_str(&format!("\n\n{REFS_HEAD}\n"));
        out.push_str(&refs.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n"));
    }
    out
}

fn trim_punct(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | ')' | '(' | '"' | '\'' | '`' | '»' | '«' | ']' | '[' | '>' | '<' | '*'))
}

/// Things a summary must not lose, found in the compacted text: URLs, file paths, and error lines.
pub fn anchors(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: String| {
        if s.chars().count() >= 4 && !out.contains(&s) {
            out.push(s);
        }
    };
    for raw in text.split_whitespace() {
        let w = trim_punct(raw);
        if w.starts_with("http://") || w.starts_with("https://") {
            push(w.chars().take(200).collect());
            continue;
        }
        // a path: has a slash or a file extension of a few letters, and no spaces (split already)
        let ext = w.rsplit_once('.').map(|(a, e)| !a.is_empty() && (1..=5).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic())).unwrap_or(false);
        let looks_path = (w.contains('/') && w.chars().filter(|c| *c == '/').count() >= 1 && !w.contains("//") && w.len() > 3 && w.chars().all(|c| c.is_alphanumeric() || "/._-~".contains(c)))
            || (ext && w.chars().all(|c| c.is_alphanumeric() || "/._-".contains(c)) && !w.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true));
        if looks_path {
            push(w.to_string());
        }
    }
    for line in text.lines() {
        let l = line.trim();
        let low = l.to_lowercase();
        if (low.starts_with("error") || low.starts_with("errore") || low.contains("error:") || low.contains("errore:") || low.contains("panicked") || low.contains("traceback") || low.contains("exception")) && l.len() > 8 {
            push(l.chars().take(220).collect());
        }
    }
    out
}

/// The anchors of the compacted part that the summary does not contain (compared without case), at most `max`.
pub fn missing(anchors: &[String], summary: &str, max: usize) -> Vec<String> {
    let low = summary.to_lowercase();
    anchors.iter().filter(|a| {
        let al = a.to_lowercase();
        // a path counts as present when its file name is there; an error line when its first words are
        let probe = if al.starts_with("http") { al.clone() } else if al.contains(' ') { al.chars().take(60).collect() } else { al.rsplit('/').next().unwrap_or(&al).to_string() };
        !low.contains(&probe)
    }).take(max).cloned().collect()
}

/// A message's text, for the transcript given to the summariser: long texts keep their beginning and end.
pub fn message_text(m: &Value, limit: usize) -> String {
    let role = m["role"].as_str().unwrap_or("");
    let c = match &m["content"] {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    };
    let calls = m.get("tool_calls").and_then(|t| t.as_array()).map(|a| a.iter().map(|c| format!("{}({})", c.pointer("/function/name").and_then(|n| n.as_str()).unwrap_or("?"), c.pointer("/function/arguments").and_then(|n| n.as_str()).unwrap_or("").chars().take(600).collect::<String>())).collect::<Vec<_>>().join("; ")).unwrap_or_default();
    let n = c.chars().count();
    let body = if n > limit {
        let v: Vec<char> = c.chars().collect();
        let head = limit * 2 / 3;
        format!("{}\n[… {} caratteri omessi …]\n{}", v[..head].iter().collect::<String>(), n - limit, v[n - (limit - head)..].iter().collect::<String>())
    } else {
        c
    };
    let who = match role { "user" => "Utente", "assistant" => "Assistente", "tool" => "Strumento", r => r };
    format!("[{who}] {}{body}", if calls.is_empty() { String::new() } else { format!("chiama {calls} ") })
}

/// Splits a long transcript into chunks of about `size` characters, at line ends.
pub fn chunks(text: &str, size: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in text.split_inclusive('\n') {
        if cur.len() + line.len() > size && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if line.len() > size {
            // one huge line: cut it
            let v: Vec<char> = line.chars().collect();
            for part in v.chunks(size.max(1)) {
                out.push(part.iter().collect());
            }
            continue;
        }
        cur.push_str(line);
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn is_tool_result(m: &Value) -> bool {
    m["role"] == "tool" || (m["role"] == "user" && m["content"].as_str().unwrap_or("").starts_with("Risultato dello strumento"))
}

/// Layer 1: the tool results in `messages[from..to]` longer than `min_chars` are saved to files in `dir` and
/// replaced by one line + the path. Returns how many characters were freed.
pub fn clear_old_tool_results(messages: &mut [Value], from: usize, to: usize, dir: &Path, min_chars: usize) -> usize {
    let to = to.min(messages.len());
    if from >= to {
        return 0;
    }
    let _ = std::fs::create_dir_all(dir);
    prune_old_files(dir);
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let mut freed = 0usize;
    for (k, m) in messages[from..to].iter_mut().enumerate() {
        if !is_tool_result(m) {
            continue;
        }
        let Some(c) = m["content"].as_str().map(String::from) else { continue };
        if c.starts_with("[Risultato salvato") || c.contains("\n[Risultato salvato") || c.chars().count() <= min_chars {
            continue;
        }
        let path: PathBuf = dir.join(format!("risultato-{stamp}-{k}.txt"));
        if std::fs::write(&path, &c).is_err() {
            continue;
        }
        let lines = c.lines().count();
        let first: String = c.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(180).collect();
        let prefix = if c.starts_with("Risultato dello strumento") { c.lines().next().unwrap_or("").to_string() + "\n" } else { String::new() };
        let short = format!("{prefix}[Risultato salvato per liberare spazio: {} righe, {} caratteri. Inizio: «{first}». Testo completo in {} — rileggilo con read_file (anche a pezzi con start_line/end_line) se ti serve]", lines, c.chars().count(), path.display());
        freed += c.chars().count().saturating_sub(short.chars().count());
        m["content"] = json!(short);
    }
    freed
}

/// Saved results older than 7 days are deleted.
fn prune_old_files(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let week = std::time::Duration::from_secs(7 * 24 * 3600);
    for e in rd.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).map(|d| d > week).unwrap_or(false);
        if old && e.file_name().to_string_lossy().starts_with("risultato-") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Rough token count of a message list (about 3.5 characters a token).
pub fn approx_tokens(messages: &[Value]) -> usize {
    messages.iter().map(|m| m.to_string().chars().count()).sum::<usize>() * 2 / 7
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("compact::prompt", |s| { prompt(s, s); }),
        ("compact::join", |s| { join_summary(s, &[s.to_string()], &[s.to_string()]); }),
        ("compact::anchors", |s| { trim_punct(s); anchors(s); }),
        ("compact::message", |s| { let m = serde_json::json!({ "role": "tool", "content": s }); message_text(&m, 50); is_tool_result(&m); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_sections_survive_a_round_trip() {
        let users = vec!["Correggi il bug in src/main.rs".to_string(), "usa la versione 2\nnon la 1".to_string()];
        let refs = vec!["src/main.rs".to_string(), "https://x.dev/a".to_string()];
        let s = join_summary("## Obiettivo\n- fix", &users, &refs);
        let (body, u, r) = split_summary(&s);
        assert_eq!(body, "## Obiettivo\n- fix");
        assert_eq!(u, users);
        assert_eq!(r, refs);
    }

    #[test]
    fn anchored_prompt_carries_the_previous_summary() {
        let (_, first) = prompt("", "ciao");
        assert!(!first.contains("riassunto_precedente"));
        let (_, upd) = prompt("## Obiettivo\n- vecchio", "nuovo");
        assert!(upd.contains("- vecchio") && upd.contains("nuovo") && upd.contains("AGGIORNATO"));
    }

    #[test]
    fn anchors_and_missing_ones_are_found() {
        let t = "Ho letto src-tauri/src/chat.rs e config.toml, vedi https://docs.rs/serde.\nerror[E0308]: mismatched types\nfine";
        let a = anchors(t);
        assert!(a.contains(&"src-tauri/src/chat.rs".to_string()));
        assert!(a.contains(&"config.toml".to_string()));
        assert!(a.contains(&"https://docs.rs/serde".to_string()));
        assert!(a.iter().any(|x| x.starts_with("error[E0308]")));
        assert!(!a.iter().any(|x| x == "fine" || x == "3.5"));
        let m = missing(&a, "Modificato chat.rs; letta la doc https://docs.rs/serde", 10);
        assert!(m.contains(&"config.toml".to_string()));
        assert!(!m.contains(&"src-tauri/src/chat.rs".to_string()));
    }

    #[test]
    fn old_tool_results_go_to_files() {
        let dir = std::env::temp_dir().join(format!("compact_test_{}", std::process::id()));
        let big = "riga\n".repeat(500);
        let mut msgs = vec![
            json!({"role": "system", "content": "s"}),
            json!({"role": "assistant", "content": "", "tool_calls": []}),
            json!({"role": "tool", "content": big.clone()}),
            json!({"role": "tool", "content": "corto"}),
            json!({"role": "tool", "content": big.clone()}),
        ];
        let freed = clear_old_tool_results(&mut msgs, 1, 4, &dir, 800);
        assert!(freed > 2000);
        let c = msgs[2]["content"].as_str().unwrap();
        assert!(c.starts_with("[Risultato salvato"));
        let path = c.split("Testo completo in ").nth(1).unwrap().split(" — ").next().unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), big);
        assert_eq!(msgs[3]["content"], "corto");
        assert_eq!(msgs[4]["content"].as_str().unwrap(), big); // outside the range: kept
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_texts_are_chunked_and_clipped_at_both_ends() {
        let t = "a\n".repeat(1000);
        let c = chunks(&t, 300);
        assert!(c.len() >= 6 && c.iter().all(|x| x.len() <= 300));
        assert_eq!(c.concat(), t);
        let m = json!({"role": "tool", "content": format!("INIZIO{}FINE", "x".repeat(5000))});
        let s = message_text(&m, 600);
        assert!(s.contains("INIZIO") && s.contains("FINE") && s.contains("omessi"));
    }
}
