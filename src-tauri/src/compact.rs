//! Compaction of a conversation, so that the model does not forget it (the "Compatta" button, by itself at 80% of
//! the context, and the agent in the middle of a task).
//!
//! Nothing is deleted: the old messages stay in the chat, only what is sent to the model changes. It gets:
//! 1. its memory: a summary it wrote itself with the whole conversation in front of it (tool results and attached
//!    documents too), in fixed sections that are checked: one that was cut or left out is asked for again;
//! 2. the user's own words, and the links, paths and errors the summary left out, added here by the code;
//! 3. the last exchanges, word for word;
//! 4. the pieces of the original text that match each new question, and a tool to look up the rest (recall.rs).
//!
//! In the middle of a task the long results of old tool calls go to files first: often that is enough.
//! Ideas from pi, opencode, deepagents and lossless-claw (MIT).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// Headings of the sections the code adds itself (the model is told not to write them).
pub const USER_HEAD: &str = "## Messaggi dell'utente (testo originale)";
pub const REFS_HEAD: &str = "## Riferimenti da non perdere";

/// The sections of the summary, the most important first: a model that runs out of room loses the least.
const SECTIONS: [(&str, &str); 9] = [
    ("Obiettivo", "cosa vuole ottenere l'utente, in una o due frasi"),
    ("Stato attuale", "a che punto siamo: l'ultima cosa chiesta o fatta, cosa è già finito, cosa è a metà"),
    ("Prossimo passo", "la prima cosa da fare adesso, oppure «aspetto l'utente»"),
    ("Cose ancora da fare", "anche le domande dell'utente rimaste senza risposta"),
    ("Richieste e preferenze dell'utente", "vincoli, gusti, correzioni, cose che ha rifiutato"),
    ("Decisioni prese", "dall'utente o da te, con il motivo; anche le strade scartate"),
    ("Fatti e risultati trovati", "nomi, numeri, date, versioni, link: quello che è stato scoperto, con la fonte"),
    ("File, codice e comandi", "percorsi esatti, cosa è cambiato in ognuno, i comandi che hanno funzionato, frammenti che servono ancora"),
    ("Errori e soluzioni", "messaggio, causa, come è stato risolto"),
];
/// Without these the model does not know where it was.
const ESSENTIAL: usize = 3;

/// The context when nobody says how big it is (some APIs).
const UNKNOWN_CTX: usize = 128_000;

/// How many tokens each part may take after a compaction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budget {
    pub summary: usize,
    /// The last exchanges, word for word
    pub tail: usize,
    /// The user's own messages of the compacted part
    pub words: usize,
}

impl Budget {
    /// `ctx` = context window (0 = unknown), `used` = tokens in use now. In proportion to both: a long conversation
    /// deserves a long memory, a short one compacted by hand must get shorter too.
    pub fn new(ctx: usize, used: usize) -> Self {
        let ctx = if ctx == 0 { UNKNOWN_CTX } else { ctx };
        Self {
            summary: (ctx / 20).min(used / 4).clamp(600, 7000),
            tail: (ctx * 15 / 100).min(used * 3 / 10).clamp(600, 24_000),
            words: (ctx * 4 / 100).min(used / 8).clamp(300, 6_000),
        }
    }
}

/// What the model is asked, as the last message of the conversation it has to remember. `updating`: a memory
/// written before is at the start of it.
pub fn instructions(tokens: usize, updating: bool) -> String {
    let list = SECTIONS.iter().map(|(t, what)| format!("## {t}\n({what})")).collect::<Vec<_>>().join("\n");
    let old = if updating { "\nAll'inizio c'è già la memoria scritta la volta scorsa: quella nuova la sostituisce. Tieni tutto ciò che vale ancora, correggi ciò che è cambiato, sposta tra le cose fatte ciò che è finito.\n" } else { "" };
    format!(
        "[Richiesta dell'app, non dell'utente] Il contesto sta finendo: la parte vecchia di questa conversazione verrà tolta e al suo posto resterà quello che scrivi adesso. È la tua memoria: ciò che non scrivi, lo dimentichi.\n{old}\n\
Riassumi tutta la conversazione qui sopra, compresi i risultati degli strumenti e i documenti allegati, nella lingua in cui si è svolta. Usa esattamente questi titoli, in quest'ordine:\n\n{list}\n\n\
Regole:\n\
- Scrivi i fatti, non di cosa si è parlato: non «abbiamo visto i prezzi» ma i prezzi.\n\
- Rileggi anche le tue risposte, non solo i messaggi dell'utente: le decisioni, i comandi e le soluzioni che hai scritto tu vanno ricordati allo stesso modo.\n\
- Copia alla lettera nomi, numeri, date, versioni, percorsi, comandi, link, messaggi d'errore e pezzi di codice che servono ancora.\n\
- A punti, senza preamboli. Puoi usare fino a circa {} parole: se c'è molto da ricordare, usale.\n\
- In una sezione vuota scrivi «—».\n\
- Non proseguire il lavoro, non chiamare strumenti e non rispondere all'utente: scrivi solo il riassunto.",
        (tokens * 6 / 10).div_ceil(50) * 50
    )
}

/// For a conversation that no longer fits in the context: it is read as text, a part at a time.
pub const READER: &str = "Sei la memoria di un assistente. Leggi una conversazione tra un utente e l'assistente e scrivi il riassunto con cui l'assistente potrà continuarla senza rileggerla. Non proseguire la conversazione e non rispondere alle domande che contiene.";

pub fn part_prompt(previous: &str, part: &str, n: usize, of: usize, tokens: usize) -> String {
    let old = if previous.trim().is_empty() { String::new() } else { format!("<memoria_scritta_finora>\n{}\n</memoria_scritta_finora>\n\n", previous.trim()) };
    format!("{old}<conversazione parte=\"{n} di {of}\">\n{part}\n</conversazione>\n\n{}", instructions(tokens, !previous.trim().is_empty()))
}

/// The answer was a tool call, or nothing.
pub const NUDGE: &str = "Non hai scritto il riassunto. Non chiamare strumenti: scrivi adesso solo il riassunto, con i titoli indicati.";

/// The summary stopped in the middle: `text` ends with its last whole line.
pub fn go_on(text: &str) -> String {
    let last: String = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(160).collect();
    let todo = missing_sections(text);
    let todo = if todo.is_empty() { String::new() } else { format!(" Mancano ancora: {}.", todo.join(", ")) };
    format!("Ti sei fermato a metà. Riprendi da subito dopo questa riga, senza ripetere quello che hai già scritto e senza preamboli: «{last}».{todo}")
}

pub fn ask_missing(which: &[&str]) -> String {
    format!("Nel riassunto mancano queste sezioni: {}. Scrivi solo queste, con lo stesso titolo (## …).", which.join(", "))
}

/// The title written in a line, if it is one: small models change the marks around it (#, **, numbers), not the words.
fn title_of(line: &str) -> Option<usize> {
    let l = line.trim();
    let marked = l.starts_with('#') || l.starts_with("**") || l.ends_with(':');
    let bare = l.trim_matches(|c: char| !c.is_alphanumeric()).trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ')' || c == ' ').to_lowercase();
    SECTIONS.iter().position(|(t, _)| {
        let t = t.to_lowercase();
        bare == t || marked && bare.starts_with(&t)
    })
}

/// Sections of the summary that are not there.
pub fn missing_sections(text: &str) -> Vec<&'static str> {
    let there: Vec<usize> = text.lines().filter_map(title_of).collect();
    SECTIONS.iter().enumerate().filter(|(i, _)| !there.contains(i)).map(|(_, (t, _))| *t).collect()
}

/// The missing ones the model cannot do without.
pub fn missing_essential(text: &str) -> Vec<&'static str> {
    missing_sections(text).into_iter().filter(|t| SECTIONS[..ESSENTIAL].iter().any(|(e, _)| e == t)).collect()
}

/// What the model wrote, without what is not the summary: thinking out loud, a code fence around it, words before
/// the first title, and a line said over and over (small models get stuck).
pub fn clean(text: &str) -> String {
    let t = match text.rfind("</think>") { Some(i) => &text[i + 8..], None => text };
    let mut t = t.trim();
    if t.starts_with("```") && t.ends_with("```") && t.len() > 6 {
        t = t[3..t.len() - 3].split_once('\n').map(|x| x.1).unwrap_or("").trim();
    }
    let lines: Vec<&str> = t.lines().collect();
    let point = |l: &str| l.trim_start().starts_with(['-', '*', '•', '|', '>', '#']) || l.trim_start().starts_with(|c: char| c.is_ascii_digit());
    let from = lines.iter().position(|l| title_of(l).is_some()).filter(|i| *i <= 4 && !lines[..*i].iter().any(|l| point(l))).unwrap_or(0);
    let mut out: Vec<&str> = Vec::new();
    let mut seen: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for l in &lines[from..] {
        let k = l.trim();
        if k.chars().count() > 12 {
            let n = seen.entry(k).or_insert(0);
            *n += 1;
            if *n > 2 {
                continue;
            }
        }
        out.push(l.trim_end());
    }
    out.join("\n").trim().to_string()
}

/// Adds what the model wrote next: a section it repeats is taken only if it was still empty.
pub fn merge(text: &str, more: &str) -> String {
    let filled = |lines: &[&str]| lines.iter().any(|l| l.chars().any(char::is_alphanumeric));
    let mut lines: Vec<&str> = text.lines().collect();
    let mut rest = more.lines().peekable();
    while let Some(l) = rest.next_if(|l| title_of(l).is_none()) {
        lines.push(l);
    }
    while let Some(title) = rest.next() {
        let mut body = Vec::new();
        while let Some(l) = rest.next_if(|l| title_of(l).is_none()) {
            body.push(l);
        }
        if let Some(i) = lines.iter().position(|l| title_of(l) == title_of(title)) {
            let end = (i + 1..lines.len()).find(|j| title_of(lines[*j]).is_some()).unwrap_or(lines.len());
            if filled(&lines[i + 1..end]) {
                continue;
            }
            lines.drain(i..end);
        }
        lines.push(title);
        lines.extend(body);
    }
    lines.join("\n").trim().to_string()
}

/// The model answered with a call to a tool written as text.
pub fn is_tool_call(text: &str) -> bool {
    let t = text.trim_start();
    ["<tool_call", "<tool_use", "<function", "```tool", "[TOOL_CALLS]", "<|tool", "{\"name\""].iter().any(|x| t.starts_with(x))
}

/// Something worth keeping: titles, or at least a few lines.
pub fn usable(text: &str) -> bool {
    word_count(text) >= 12 && (missing_sections(text).len() < SECTIONS.len() || text.chars().count() > 400)
}

pub fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// The beginning and the end of a text longer than `limit` characters.
pub fn middle_out(text: &str, limit: usize) -> String {
    let n = text.chars().count();
    if n <= limit {
        return text.to_string();
    }
    let head = limit * 2 / 3;
    let v: Vec<char> = text.chars().collect();
    format!("{}\n[… {} caratteri omessi …]\n{}", v[..head].iter().collect::<String>(), n - limit, v[n - (limit - head)..].iter().collect::<String>())
}

/// Everything but the last line, when the text was cut: that line is written again whole.
pub fn whole_lines(text: &str) -> String {
    text.rsplit_once('\n').map(|x| x.0.trim_end().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| text.to_string())
}

/// The memory as the model gets it, at the start of the conversation: a message of the user, and the answer that
/// keeps the turns alternating (some models refuse two messages in a row from the same side).
pub fn checkpoint(memory: &str, todo: &str, can_look_up: bool) -> [Value; 2] {
    let look = if can_look_up { " Il testo originale c'è ancora tutto: se ti serve un dettaglio esatto che qui manca (una frase, un comando, un link), cercalo con `chat_history` prima di dire che non lo sai o che non se n'è parlato." } else { " Un riassunto non dice tutto: se una cosa qui manca, di' che non la trovi, non che non se n'è mai parlato." };
    let todo = if todo.is_empty() { String::new() } else { format!("{TODO_HEAD}{todo}") };
    [
        json!({ "role": "user", "content": format!("{CHECKPOINT} Questa conversazione è cominciata molto prima di quello che vedi: la parte vecchia è riassunta qui sotto, quella recente segue parola per parola. Sono cose che sai: usale per rispondere, non dire che non le ricordi, non chiedere di ripeterle e non parlare di questo messaggio.{look}\n\n{}{todo}", memory.trim()) }),
        json!({ "role": "assistant", "content": "Ho presente tutto, continuo da dove eravamo." }),
    ]
}
/// How a checkpoint starts.
const CHECKPOINT: &str = "[Memoria della conversazione]";
const TODO_HEAD: &str = "\n\n## Lista dei passi (todo_write)\n";

pub fn is_checkpoint(m: &Value) -> bool {
    m["role"] == "user" && m["content"].as_str().is_some_and(|t| t.starts_with(CHECKPOINT))
}

/// The memory inside a checkpoint.
pub fn memory_of(m: &Value) -> String {
    let t = m["content"].as_str().unwrap_or("").split_once("\n\n").map(|x| x.1).unwrap_or("");
    t.split(TODO_HEAD).next().unwrap_or("").trim().to_string()
}

/// Where the part kept word for word begins: the newest exchanges that fit in `tail` tokens, at least the last one.
/// `starts` = an exchange can begin at that message; `sizes` = its tokens. None = there is nothing older.
pub fn keep_from(starts: &[bool], sizes: &[usize], tail: usize) -> Option<usize> {
    let mut keep = None;
    let mut sum = 0usize;
    for i in (0..starts.len()).rev() {
        sum += sizes[i];
        if keep.is_some() && sum > tail {
            break;
        }
        if starts[i] {
            keep = Some(i);
        }
    }
    keep.filter(|k| *k > 0)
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

/// The memory as it is stored: the model's summary, then the user's messages word for word (the first request and
/// the newest ones, within `words` tokens), then the references the summary left out.
pub fn join_summary(body: &str, users: &[String], refs: &[String], words: usize) -> String {
    let mut out = body.trim().to_string();
    if !users.is_empty() {
        let all = words * 7 / 2; // characters
        let short = |u: &String, limit: usize| if u.chars().count() > limit { format!("{}…", u.chars().take(limit).collect::<String>()) } else { u.clone() };
        let first = short(&users[0], (all / 3).max(200));
        let mut total = first.chars().count();
        let mut kept: Vec<String> = Vec::new();
        for (k, u) in users.iter().enumerate().skip(1).rev() {
            let t = short(u, if k + 3 >= users.len() { all / 2 } else { all / 5 }.max(200));
            total += t.chars().count();
            if total > all && !kept.is_empty() {
                break;
            }
            kept.push(t);
        }
        kept.reverse();
        let skipped = users.len() - 1 - kept.len();
        out.push_str(&format!("\n\n{USER_HEAD}\n"));
        let quote = |u: &String| u.lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n");
        let mut parts = vec![quote(&first)];
        if skipped > 0 {
            parts.push(format!("> ({skipped} messaggi in mezzo: il loro contenuto è nelle sezioni sopra)"));
        }
        parts.extend(kept.iter().map(quote));
        out.push_str(&parts.join("\n> ---\n"));
    }
    if !refs.is_empty() {
        out.push_str(&format!("\n\n{REFS_HEAD}\n"));
        out.push_str(&refs.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n"));
    }
    out
}

fn trim_punct(s: &str) -> &str {
    s.trim_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | ')' | '(' | '"' | '\'' | '`' | '»' | '«' | ']' | '[' | '>' | '<' | '*' | '|' | '…'))
}

/// A file or folder path, not two words with a slash between ("sì/no", "NSFW/SFW") nor the name of a site ("itch.io").
fn is_path(w: &str) -> bool {
    if w.len() < 4 || w.contains("//") || !w.chars().all(|c| c.is_alphanumeric() || "/\\._-~:+@".contains(c)) {
        return false;
    }
    let slashes = w.chars().filter(|c| *c == '/' || *c == '\\').count();
    let name = w.rsplit(['/', '\\']).next().unwrap_or(w);
    let ext = name.rsplit_once('.').is_some_and(|(a, e)| !a.is_empty() && (1..=6).contains(&e.len()) && e.chars().all(|c| c.is_ascii_alphanumeric()) && e.chars().any(|c| c.is_ascii_alphabetic()));
    let rooted = w.starts_with(['/', '~']) || w.starts_with("./") || w.starts_with("../") || w.as_bytes().get(1) == Some(&b':') && w.as_bytes()[0].is_ascii_alphabetic();
    if slashes > 0 {
        return ext || slashes > 1 || rooted && name.len() > 1;
    }
    const SITES: [&str; 16] = ["com", "org", "net", "io", "it", "dev", "ai", "co", "app", "gg", "me", "tv", "eu", "uk", "de", "info"];
    ext && !w.chars().next().is_some_and(|c| c.is_ascii_digit()) && !SITES.contains(&name.rsplit('.').next().unwrap_or("").to_lowercase().as_str())
}

/// What is written `between these signs`, when it is more than a word: a command, a message. Not the code blocks.
fn code_spans(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut block = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            block = !block;
        } else if !block {
            let parts: Vec<&str> = line.split('`').collect();
            let closed = parts.len() - 1; // the last piece is after the last sign
            out.extend(parts[..closed].iter().skip(1).step_by(2).map(|s| s.trim()).filter(|s| s.contains(' ') && (8..=200).contains(&s.chars().count())));
        }
    }
    out
}

/// The files and folders named in a text.
pub fn paths(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split_whitespace().map(trim_punct).filter(|w| is_path(w)).map(String::from)
}

/// Things a summary must not lose, found in the compacted text: URLs, file paths, commands and error lines.
pub fn anchors(text: &str) -> Vec<String> {
    let spans = code_spans(text);
    let mut out: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |s: String| {
        if s.chars().count() >= 4 && seen.insert(s.clone()) {
            out.push(s);
        }
    };
    for raw in text.split_whitespace() {
        let w = trim_punct(raw);
        if w.starts_with("http://") || w.starts_with("https://") {
            push(w.chars().take(200).collect());
        } else if is_path(w) && !spans.iter().any(|s| s.contains(w)) {
            push(w.to_string());
        }
    }
    spans.iter().for_each(|s| push(s.to_string()));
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
        // a file counts as present when its name is there (the last word of a folder's path may be any word); a
        // command or an error when its first words are
        let name = al.rsplit(['/', '\\']).next().unwrap_or(&al);
        let probe = if al.starts_with("http") { al.clone() } else if al.contains(' ') { al.chars().take(60).collect() } else if name.contains('.') { name.to_string() } else { al.clone() };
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
    let body = middle_out(&c, limit);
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

/// The text of a tool result longer than `min_chars` and still whole.
fn long_result(m: &Value, min_chars: usize) -> Option<&str> {
    let c = m["content"].as_str().filter(|_| is_tool_result(m))?;
    (!c.starts_with("[Risultato salvato") && !c.contains("\n[Risultato salvato") && c.chars().count() > min_chars).then_some(c)
}

/// The tokens that `clear_old_tool_results` would free (the line left in place of a result is about 100).
pub fn clearable(messages: &[Value], min_chars: usize) -> usize {
    messages.iter().filter_map(|m| long_result(m, min_chars)).map(|c| (c.chars().count() * 2 / 7).saturating_sub(100)).sum()
}

/// The most a single result may take of the context: what is longer goes whole to a file, with the beginning and the end here.
pub fn fit(text: String, ctx: usize, workspace: &Path) -> String {
    let max = if ctx == 0 { 48_000 } else { ctx.clamp(6_000, 48_000) };
    if text.chars().count() <= max {
        return text;
    }
    let dir = workspace.join(".daemon").join("contesto");
    prune_old_files(&dir);
    let path = dir.join(format!("risultato-{}.txt", chrono::Utc::now().format("%Y%m%d-%H%M%S%3f")));
    let whole = if crate::fence::put(workspace, &path, text.as_bytes()).is_ok() { format!("{} (leggilo a pezzi con read_file e start_line, o cercaci con grep_search)", path.display()) } else { "non salvato".into() };
    crate::shell::head_tail(&text, max / 2, max / 3, &whole)
}

/// Layer 1: the tool results in `messages[from..to]` longer than `min_chars` are saved to files in `dir` and
/// replaced by one line + the path. Returns how many characters were freed.
pub fn clear_old_tool_results(messages: &mut [Value], from: usize, to: usize, dir: &Path, min_chars: usize) -> usize {
    let to = to.min(messages.len());
    if from >= to {
        return 0;
    }
    // `.daemon/contesto` of the work folder
    let folder = dir.parent().and_then(|d| d.parent()).unwrap_or(dir);
    prune_old_files(dir);
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
    let mut freed = 0usize;
    for (k, m) in messages[from..to].iter_mut().enumerate() {
        let Some(c) = long_result(m, min_chars).map(String::from) else { continue };
        let path: PathBuf = dir.join(format!("risultato-{stamp}-{k}.txt"));
        if crate::fence::put(folder, &path, c.as_bytes()).is_err() {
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
    messages.iter().map(tokens_of).sum()
}
fn value_char_len(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(b) => if *b { 4 } else { 5 },
        Value::Number(_) => 8,
        Value::String(s) => s.chars().count() + 2,
        Value::Array(a) => a.iter().map(value_char_len).sum::<usize>() + a.len() + 2,
        Value::Object(o) => o.iter().map(|(k, val)| k.chars().count() + 4 + value_char_len(val)).sum::<usize>() + 2,
    }
}

pub fn tokens_of(m: &Value) -> usize {
    // a picture is not its characters
    if let Some(a) = m["content"].as_array() {
        return a.iter().map(|p| if p["type"] == "image_url" { 1024 } else { p["text"].as_str().unwrap_or("").chars().count() * 2 / 7 }).sum::<usize>() + 8;
    }
    value_char_len(m) * 2 / 7
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("compact::prompt", |s| { part_prompt(s, s, 1, 2, 500); go_on(s); }),
        ("compact::clean", |s| { clean(s); merge(s, s); merge("## Obiettivo", s); whole_lines(s); missing_essential(s); }),
        ("compact::join", |s| { let t = join_summary(s, &[s.to_string(), s.to_string()], &[s.to_string()], 300); split_summary(&t); split_summary(s); }),
        ("compact::anchors", |s| { trim_punct(s); is_path(s); anchors(s); missing(&[s.to_string()], s, 5); }),
        ("compact::message", |s| { let m = serde_json::json!({ "role": "tool", "content": s }); message_text(&m, 50); is_tool_result(&m); tokens_of(&m); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_in_proportion_to_the_context_and_to_the_conversation() {
        // the conversation that was forgotten: 129k tokens became 3.6k (a fixed limit of 3000 for the summary)
        let b = Budget::new(262_144, 129_053);
        assert_eq!(b, Budget { summary: 7000, tail: 24_000, words: 6_000 });
        for (ctx, used) in [(4096, 3300), (8192, 6500), (32_768, 26_000), (131_072, 105_000), (262_144, 210_000), (1_048_576, 800_000), (0, 100_000)] {
            let b = Budget::new(ctx, used);
            let all = b.summary + b.tail + b.words;
            assert!(all * 100 < used * 60, "{ctx} {used} {b:?}: it must free room");
            assert!(ctx == 0 || all * 100 / ctx <= 40, "{ctx} {b:?}");
        }
        // compacted by hand when short: shorter still
        let b = Budget::new(262_144, 12_000);
        assert!(b.summary + b.tail + b.words < 9_000, "{b:?}");
    }

    #[test]
    fn the_summary_that_was_cut_is_recognised() {
        // the end of a real one: the last three sections never came and nobody noticed
        let cut = "## Obiettivo e richieste dell'utente\n- a\n## Fatti e risultati trovati (con URL o fonte)\n| Ditta Uno | 95 € | non";
        assert_eq!(missing_essential(cut), ["Stato attuale", "Prossimo passo"]);
        assert_eq!(whole_lines(cut).lines().last(), Some("## Fatti e risultati trovati (con URL o fonte)"));
        let ask = go_on(&whole_lines(cut));
        assert!(ask.contains("Prossimo passo") && ask.contains("con URL o fonte"));
        let whole: String = SECTIONS.iter().map(|(t, _)| format!("## {t}\n- x\n")).collect();
        assert!(missing_sections(&whole).is_empty());
        // the same titles with other marks around, and words that are not titles
        for t in ["**Stato attuale**", "### 2. Stato attuale:", "Stato attuale", "# STATO ATTUALE (oggi)"] {
            assert!(!missing_sections(t).contains(&"Stato attuale"), "{t}");
        }
        assert!(missing_sections("Lo stato attuale è buono").contains(&"Stato attuale"));
        let (first, last) = (instructions(1000, false), instructions(1000, true));
        assert!(first.find("## Obiettivo").unwrap() < first.find("## Errori").unwrap());
        assert!(!first.contains("volta scorsa") && last.contains("volta scorsa"));
    }

    #[test]
    fn only_the_summary_is_kept() {
        assert_eq!(clean("<think>ragiono</think>\nEcco il riassunto:\n\n## Obiettivo\n- a"), "## Obiettivo\n- a");
        assert_eq!(clean("```markdown\n## Obiettivo\n- a\n```"), "## Obiettivo\n- a");
        let stuck = format!("## Obiettivo\n{}", "- la stessa riga detta di nuovo\n".repeat(40));
        assert_eq!(clean(&stuck).lines().count(), 3);
        assert_eq!(clean("Testo senza titoli\nma utile"), "Testo senza titoli\nma utile");
        // the rest of a section that was cut is not an introduction
        assert_eq!(clean("- la quarta sabato\n## Prossimo passo\n- x"), "- la quarta sabato\n## Prossimo passo\n- x");
    }

    #[test]
    fn what_comes_after_a_cut_joins_the_rest() {
        let a = "## Obiettivo\n- casa\n## Stato attuale";
        assert_eq!(merge(a, "- tre visite\n## Prossimo passo\n- notaio"), "## Obiettivo\n- casa\n## Stato attuale\n- tre visite\n## Prossimo passo\n- notaio");
        // the title written again, and a section already there
        assert_eq!(merge(a, "## Stato attuale\n- tre visite\n## Obiettivo\n- altro"), "## Obiettivo\n- casa\n## Stato attuale\n- tre visite");
        assert_eq!(merge("", "## Obiettivo\n- casa"), "## Obiettivo\n- casa");
    }

    #[test]
    fn summary_sections_survive_a_round_trip() {
        let users = vec!["Correggi il bug in src/main.rs".to_string(), "usa la versione 2\nnon la 1".to_string()];
        let refs = vec!["src/main.rs".to_string(), "https://x.dev/a".to_string()];
        let s = join_summary("## Obiettivo\n- fix", &users, &refs, 1000);
        let (body, u, r) = split_summary(&s);
        assert_eq!(body, "## Obiettivo\n- fix");
        assert_eq!(u, users);
        assert_eq!(r, refs);
    }

    #[test]
    fn the_first_request_and_the_newest_words_stay() {
        let users: Vec<String> = (0..60).map(|i| format!("messaggio numero {i} {}", "parole ".repeat(60))).collect();
        let s = join_summary("x", &users, &[], 1500);
        assert!(s.contains("numero 0 ") && s.contains("numero 59 ") && s.contains("numero 58 ") && !s.contains("numero 20 "));
        assert!(s.contains("messaggi in mezzo"));
        assert!(s.chars().count() < 1500 * 5);
        assert!(join_summary("x", &["y".repeat(90_000)], &[], 1500).chars().count() < 1500 * 5);
    }

    #[test]
    fn what_stays_word_for_word() {
        let starts = |n: usize| (0..n).map(|i| i % 2 == 0).collect::<Vec<_>>();
        // user, answer, user, answer, user, answer
        assert_eq!(keep_from(&starts(6), &[10, 10, 10, 10, 10, 10], 25), Some(4));
        assert_eq!(keep_from(&starts(6), &[10, 10, 10, 10, 10, 10], 40), Some(2));
        assert_eq!(keep_from(&starts(6), &[10, 10, 10, 10, 10, 9000], 40), Some(4), "the last exchange always stays");
        assert_eq!(keep_from(&starts(6), &[1; 6], 900), None, "all of it fits: nothing to compact");
        assert_eq!(keep_from(&starts(2), &[900, 900], 10), None);
        assert_eq!(keep_from(&[], &[], 10), None);
    }

    #[test]
    fn the_memory_is_given_back_as_known_things() {
        let [m, a] = checkpoint("## Obiettivo\n- x", "2/5 completati", true);
        assert!(is_checkpoint(&m) && a["role"] == "assistant");
        let t = m["content"].as_str().unwrap();
        assert!(t.contains("- x") && t.contains("chat_history") && t.contains("2/5"));
        assert!(!checkpoint("x", "", false)[0]["content"].as_str().unwrap().contains("chat_history"));
        assert_eq!(memory_of(&m), "## Obiettivo\n- x", "without the to-do list: it is written again each time");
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
        // commands and messages said in the middle of a sentence; the name of a folder is not enough to say it is there
        let t = "Ha funzionato `ffmpeg -i in.mkv -crf 19 out.mp4`, l'errore era `ENOSPC: no space left` in /var/cache/falco. Usa `x` e `non chiuso qui\n```\nlet a = `b c d e f g`;\n```";
        let a = anchors(t);
        assert_eq!(a, ["/var/cache/falco", "ffmpeg -i in.mkv -crf 19 out.mp4", "ENOSPC: no space left"]);
        assert_eq!(missing(&a, "Il progetto Falco: `ffmpeg -i in.mkv -crf 19 out.mp4`", 10), ["/var/cache/falco", "ENOSPC: no space left"]);
        for p in ["~/Documenti/a", "/etc/x", "C:\\Users\\x\\a.txt", "usr/local/bin", "./run", "a.tar.gz", "config.yml"] {
            assert!(is_path(p), "{p}");
        }
        // words with a slash or a dot that are not files
        for p in ["SI/NO", "caldo/freddo", "NomeUno/NomeDue", "sito.io", "example.com", "3.5", "e/o"] {
            assert!(!is_path(p), "{p}");
        }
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
