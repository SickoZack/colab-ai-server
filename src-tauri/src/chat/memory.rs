//! Compacting a conversation: the requests to the model and what is sent afterwards. What a memory holds and why is
//! in compact.rs.
use super::*;
use crate::compact::{self, Budget};
use crate::steplog;

const STOPPED: &str = "Compattazione interrotta.";

/// What the next request of a conversation starts with. The chat and its compaction both use it, so the server finds
/// the same beginning in its cache.
pub(super) struct Setup {
    pub endpoint: String,
    pub model: String,
    /// None = the one the model is made for (the server knows it)
    pub temperature: Option<f64>,
    /// Reasoning level, among those of the model
    pub effort: String,
    /// The thoughts of the steps before go back to the model
    pub thoughts: bool,
    pub levels: Vec<String>,
    /// 0 = unknown
    pub ctx: usize,
    pub web: bool,
    pub agent: bool,
    pub any_tools: bool,
    pub system: String,
    pub wire: steplog::Wire,
}

impl Setup {
    pub fn messages(&self) -> Vec<Value> {
        let mut v = Vec::with_capacity(self.wire.messages.len() + 1);
        v.push(json!({ "role": "system", "content": self.system }));
        v.extend(self.wire.messages.iter().cloned());
        v
    }
}

/// A chat after "Compatta": the page puts `memory` before the message `keep`; nothing is deleted.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Compacted {
    pub memory: String,
    /// The first message still sent word for word (none: the memory goes last)
    pub keep: Option<String>,
    /// Answers after it with too many steps: only their short list is sent
    pub short: Vec<String>,
    pub before: usize,
    pub after: usize,
}

/// The conversation of an answer being written.
pub(super) struct Running<'a> {
    pub messages: &'a mut Vec<Value>,
    /// Where the request being answered is in `messages`
    pub req: &'a mut usize,
    /// The steps of this answer taken out so far
    pub gone: &'a mut Vec<Value>,
    /// Tokens in use now
    pub used: usize,
    /// The server refused the request: too long
    pub full: bool,
    pub todo: &'a [Value],
    pub recall: bool,
}

/// What the user wrote in a message as it was sent: without the documents and what the app adds.
fn typed(m: &Value) -> Option<String> {
    let t = steplog::text_of(&m["content"]);
    let t = t.strip_prefix("[Messaggio aggiunto dall'utente mentre lavoravi]\n").unwrap_or(&t);
    if m["role"] != "user" || t.starts_with('[') || t.starts_with("Risultato dello strumento") {
        return None;
    }
    let files: Vec<&str> = t.lines().filter_map(|l| l.strip_prefix("--- File: ")).map(|l| l.trim_end_matches("---").split(" (Percorso").next().unwrap_or("").trim()).collect();
    let end = ["--- File: ", "[Passi già fatti dall'assistente", "[Dal testo originale di prima", "[Inviato: "].iter().filter_map(|x| t.find(x)).min().unwrap_or(t.len());
    let words = t[..end].trim();
    let files = if files.is_empty() { String::new() } else { format!("(allegati: {})", files.join(", ")) };
    let all = [words, &files].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    (!all.is_empty()).then_some(all)
}

/// The paths, links and errors the summary may have left out: from what the two said and did, not from every page read.
fn references(messages: &[Value]) -> Vec<String> {
    let t: Vec<String> = messages.iter().filter(|m| m["role"] != "tool" && !compact::is_checkpoint(m)).map(|m| compact::message_text(m, 8000)).collect();
    compact::anchors(&t.join("\n"))
}

/// The whole memory: the model's text, the user's own words, the references it left out.
fn finish(text: &str, users: &[String], mut refs: Vec<String>, gone: &[Value], budget: Budget) -> String {
    refs.extend(references(gone));
    refs.reverse(); // the newest first
    let mut seen = HashSet::new();
    refs.retain(|r| seen.insert(r.clone()));
    // commands and errors first, but never only them
    let (lines, names): (Vec<String>, Vec<String>) = refs.into_iter().partition(|r| r.contains(' '));
    let known = format!("{text}\n{}", users.join("\n"));
    let mut left = compact::missing(&lines, &known, 12);
    left.extend(compact::missing(&names, &known, 25 - left.len()));
    left.reverse();
    compact::join_summary(text, users, &left, budget.words)
}

impl LlmChatClient {
    /// `body` with the conversation as it is now.
    pub(super) fn chat_body(&self, su: &Setup, messages: &[Value], tools: bool, recall: bool) -> Value {
        let mut body = json!({
            "model": su.model,
            "messages": messages,
            "stream": true,
            "stream_options": { "include_usage": true },
        });
        if let Some(t) = su.temperature { body["temperature"] = json!(t.clamp(0.0, 2.0)); }
        apply_reasoning_for_model(&mut body, &su.effort, &su.levels);
        // without thinking the makers of Qwen want another setting than the one the server starts with
        if su.temperature.is_none() && body["reasoning_budget_tokens"] == 0 && su.model.to_lowercase().contains("qwen") {
            body["temperature"] = json!(0.7);
            body["top_p"] = json!(0.8);
        }
        // thoughts longer than the context would leave no room for the answer
        if let Some(n) = body["reasoning_budget_tokens"].as_i64().filter(|n| su.ctx > 0 && *n > su.ctx as i64 / 3) { body["reasoning_budget_tokens"] = json!(n.min(su.ctx as i64 / 3)); }
        if tools {
            body["tools"] = self.all_tool_defs(su.web, su.agent, recall);
            body["tool_choice"] = json!("auto");
        }
        body
    }

    /// One text of the model for the memory, whole: when it was cut it goes on, when essential sections are missing
    /// they are asked for. `room` = tokens for each piece, `think` for the reasoning before it.
    #[allow(clippy::too_many_arguments)]
    async fn memory_text(&self, endpoint: &str, mut body: Value, effort: &str, room: usize, think: usize, rx: &mut watch::Receiver<bool>, on: &mut (dyn FnMut(String) + Send)) -> Result<String, String> {
        body["temperature"] = json!(0.3);
        body["max_tokens"] = json!(room + think);
        if body["reasoning_budget_tokens"].as_i64().is_some_and(|n| n < 0 || n > think as i64) {
            body["reasoning_budget_tokens"] = json!(think);
        }
        let asked = body["messages"].as_array().map(Vec::len).unwrap_or(0);
        let (mut text, mut was_cut, mut nudged, mut more, mut free) = (String::new(), false, false, 0, false);
        let mut counter = 0usize;
        loop {
            let written = compact::word_count(&text);
            let mut now = String::new();
            let mut last: Option<std::time::Instant> = None;
            let mut show = |ev: ChatDeltaEvent| {
                let label = match &ev.tool_step {
                    Some(s) if s.label.starts_with("Lettura del prompt: ") => format!("Rileggo la conversazione: {}%", s.label["Lettura del prompt: ".len()..].split('%').next().unwrap_or("")),
                    Some(s) if s.kind == "net" || s.kind == "wait" && !s.done => s.label.clone(),
                    Some(_) => return,
                    None if !ev.content_delta.is_empty() => {
                        now.push_str(&ev.content_delta);
                        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) { return; }
                        format!("Scrivo la memoria: {} parole", written + compact::word_count(&now))
                    }
                    None if !ev.reasoning_delta.is_empty() => {
                        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) { return; }
                        "Decido cosa ricordare…".into()
                    }
                    None => return,
                };
                last = Some(std::time::Instant::now());
                on(label);
            };
            let r = self.run_turn_resilient(endpoint, body.clone(), effort, true, "memoria", rx, None, &mut counter, &mut show).await;
            if r.cancelled {
                return Err(STOPPED.into());
            }
            if let Some(e) = r.fatal_error {
                if e.contains("max_tokens") && !free {
                    // this API has its own name or limit for it: it decides
                    free = true;
                    if let Some(o) = body.as_object_mut() { o.remove("max_tokens"); }
                    continue;
                }
                if text.is_empty() || is_network_error(&e) { return Err(e); }
                break; // what is written is good
            }
            let cut = r.finish == "length";
            let piece = compact::clean(&r.turn_content);
            if piece.is_empty() || compact::is_tool_call(&piece) {
                if nudged { break; }
                nudged = true;
                if r.raw_tool_calls.is_empty() && piece.is_empty() {
                    // it only thought: without, and with more room for the models that cannot help it
                    apply_reasoning_params(&mut body, "off");
                    if !free { body["max_tokens"] = json!((room + think) * 3); }
                }
                if let Some(m) = body["messages"].as_array_mut().and_then(|a| a.last_mut()) {
                    let t = format!("{}\n\n{}", m["content"].as_str().unwrap_or(""), compact::NUDGE);
                    m["content"] = json!(t);
                }
                continue;
            }
            text = compact::merge(&text, &if cut { compact::whole_lines(&piece) } else { piece });
            was_cut |= cut;
            let missing = if was_cut { compact::missing_sections(&text) } else { compact::missing_essential(&text) };
            if more == 3 || !cut && missing.is_empty() {
                break;
            }
            more += 1;
            let next = if cut { compact::go_on(&text) } else { compact::ask_missing(&missing) };
            if let Some(a) = body["messages"].as_array_mut() {
                a.truncate(asked);
                a.push(json!({ "role": "assistant", "content": text }));
                a.push(json!({ "role": "user", "content": next }));
            }
        }
        if compact::usable(&text) { Ok(text) } else { Err("Il modello non ha scritto un riassunto utilizzabile.".into()) }
    }

    /// The memory of the conversation in `messages`, written by the model with all of it in front: the request is the
    /// one the chat would send now, so the server has already read it and only the instructions are new. When there is
    /// no room for them, the conversation is read as text, a part at a time.
    #[allow(clippy::too_many_arguments)]
    async fn write_memory(&self, su: &Setup, messages: &[Value], recall: bool, previous: &str, used: usize, budget: Budget, rx: &mut watch::Receiver<bool>, on: &mut (dyn FnMut(String) + Send)) -> Result<String, String> {
        let think = if su.ctx == 0 { 1024 } else { (su.ctx / 32).min(1024) };
        let room = budget.summary * 3 / 2;
        let focus = self.options().focus;
        let ask = format!("{}{}", compact::instructions(budget.summary, !previous.is_empty()), if focus.is_empty() { String::new() } else { format!("\n\nThe user asks to keep above all: {focus}") });
        if su.ctx == 0 || used + 900 + think + room <= su.ctx {
            let mut m = messages.to_vec();
            match m.last_mut() {
                // two messages in a row from the same side are refused by some models
                Some(l) if l["role"] == "user" && l["content"].is_string() => l["content"] = json!(format!("{}\n\n{ask}", l["content"].as_str().unwrap_or(""))),
                _ => m.push(json!({ "role": "user", "content": ask })),
            }
            let body = self.chat_body(su, &m, su.any_tools, recall);
            match self.memory_text(&su.endpoint, body, &su.effort, room, think, rx, on).await {
                Ok(t) => return Ok(t),
                // a refused request may only be too long, or in an order the model does not accept: then a part at a time
                Err(e) if e == STOPPED || is_network_error(&e) || e.starts_with("HTTP ") && !["400", "413", "422", "500"].iter().any(|c| e[5..].starts_with(c)) => return Err(e),
                Err(_) => {}
            }
        }
        let text = messages.iter().skip(1).filter(|m| !compact::is_checkpoint(m))
            .map(|m| compact::message_text(m, if m["role"] == "user" { 60_000 } else { 8000 })).collect::<Vec<_>>().join("\n\n");
        let ctx = if su.ctx == 0 { 32_000 } else { su.ctx };
        let size = (ctx.saturating_sub(2 * room + 1300).max(1500) * 5 / 2).min(400_000);
        let mut parts: std::collections::VecDeque<String> = compact::chunks(&text, size).into();
        while parts.len() > 12 {
            // very long: of the oldest part only the beginning and the end
            let two = format!("{}{}", parts.pop_front().unwrap_or_default(), parts.pop_front().unwrap_or_default());
            parts.push_front(compact::middle_out(&two, size));
        }
        let mut memory = previous.to_string();
        let (mut done, mut all) = (0, parts.len());
        while let Some(p) = parts.pop_front() {
            let head = if all > 1 { format!("Parte {} di {all} · ", done + 1) } else { String::new() };
            let mut body = json!({
                "model": su.model,
                "messages": [{ "role": "system", "content": compact::READER }, { "role": "user", "content": compact::part_prompt(&memory, &p, done + 1, all, budget.summary) }],
                "stream": true,
                "stream_options": { "include_usage": true },
            });
            apply_reasoning_for_model(&mut body, "off", &su.levels);
            match self.memory_text(&su.endpoint, body, "off", room, 0, rx, &mut |l| on(format!("{head}{l}"))).await {
                Ok(t) => { memory = t; done += 1; }
                Err(e) if is_context_overflow(&e) && p.len() > 3000 => {
                    let half = compact::chunks(&p, p.len() / 2 + 200);
                    all += half.len() - 1;
                    for h in half.into_iter().rev() { parts.push_front(h); }
                }
                Err(e) => return Err(e),
            }
        }
        if done == 0 { return Err("Non c'è niente da riassumere.".into()); }
        Ok(memory)
    }

    /// The "Compatta" button, and by itself between two messages. `used` = tokens in use as the page knows them.
    #[allow(clippy::too_many_arguments)]
    pub async fn compact_chat(&self, base_url: &str, model_alias: &str, history: Vec<WireMessage>, reasoning_effort: &str, web_search: bool, agent_mode: bool, workspace_dir: std::path::PathBuf, custom_system_prompt: Option<String>, temperature: impl Into<Option<f64>> + Send, used: usize, on: &mut (dyn FnMut(String) + Send)) -> Result<Compacted, String> {
        let (tx, mut rx) = watch::channel(false);
        *self.cancel_tx.lock().await = Some(tx);
        let su = self.prepare(base_url, model_alias, &history, reasoning_effort, web_search, agent_mode, &workspace_dir, custom_system_prompt, temperature.into()).await;
        let recall = su.any_tools && su.wire.archive.is_some();
        let messages = su.messages();
        let tools = if su.any_tools { compact::tokens_of(&self.all_tool_defs(su.web, su.agent, recall)) } else { 0 };
        let fixed = compact::tokens_of(&messages[0]) + tools;
        // the server's own count is exact, the estimate is not
        let used = if used > 0 { used } else { fixed + compact::approx_tokens(&messages[1..]) };
        let budget = Budget::new(su.ctx, used);

        // tokens of each message of the chat, with the steps of its answer
        let mut at = 1;
        let mut spans = Vec::with_capacity(history.len());
        for n in &su.wire.counts {
            spans.push(at..at + n);
            at += n;
        }
        let sizes: Vec<usize> = spans.iter().map(|r| compact::approx_tokens(&messages[r.clone()])).collect();
        let from = su.wire.counts.iter().position(|n| *n > 0).unwrap_or(0);
        // an answer that holds a compaction of its own stands for its question too
        let asks = |i: usize| history[i].role == "user" && (i >= from || i + 1 == from);
        let starts: Vec<bool> = (0..history.len()).map(asks).collect();
        let is_talk = |m: &WireMessage| m.role == "user" || m.role == "assistant";
        let keep = compact::keep_from(&starts, &sizes, budget.tail).filter(|k| *k > from && history[from..*k].iter().any(is_talk));
        // nothing older than the last exchange, or that one too big by itself: its steps go, then all of it
        let last = keep.or_else(|| starts.iter().rposition(|s| *s)).unwrap_or(0);
        let bare = |i: usize| compact::tokens_of(&json!({ "content": history[i].content }));
        let too_big = |n: usize| n > budget.tail * 3 / 2;
        let (last, short, answer) = if !too_big(sizes[last..].iter().sum()) {
            (last, vec![], None)
        } else if !too_big((last..history.len()).map(bare).sum()) {
            let with_steps = |i: &usize| history[*i].role == "assistant" && su.wire.counts[*i] > 1;
            (last, (last..history.len()).filter(with_steps).filter_map(|i| history[i].id.clone()).collect(), None)
        } else {
            (history.len(), vec![], history.last().filter(|m| m.role == "assistant").map(|m| steplog::text_of(&m.content)))
        };
        if keep.is_none() && short.is_empty() && last < history.len() {
            return Err("La conversazione è già corta: non c'è niente da compattare.".into());
        }

        let previous = messages.get(1).filter(|m| compact::is_checkpoint(m)).map(compact::memory_of).unwrap_or_default();
        let (old_text, old_users, old_refs) = compact::split_summary(&previous);
        let mut text = self.write_memory(&su, &messages, recall, &old_text, used, budget, &mut rx, on).await?;
        if let Some(a) = answer {
            text.push_str(&format!("\n\n## Ultima risposta (testo originale)\n{}", compact::middle_out(&a, budget.tail * 3)));
        }
        // the user's words from the original messages; a chat compacted by an old version no longer has them
        let mut users: Vec<String> = if history.first().is_some_and(|m| m.role == "compacted") { old_users } else { vec![] };
        users.extend(history[..last].iter().filter(|m| m.role == "user").filter_map(|m| typed(&json!({ "role": "user", "content": m.content }))));
        let is_short = |i: usize| short.iter().any(|s| Some(s) == history[i].id.as_ref());
        let gone: Vec<Value> = (0..history.len()).filter(|i| *i < last || is_short(*i)).flat_map(|i| messages[spans[i].clone()].to_vec()).collect();
        let memory = finish(&text, &users, old_refs, &gone, budget);
        let left: usize = (last..history.len()).map(|i| if is_short(i) { bare(i) } else { sizes[i] }).sum();
        let after = fixed + compact::approx_tokens(&compact::checkpoint(&memory, "", su.any_tools)) + left;
        Ok(Compacted { memory, keep: history.get(last).and_then(|m| m.id.clone()), short, before: used, after })
    }

    /// The context is nearly full in the middle of an answer. The long results of old calls go to files, if that is
    /// enough; otherwise the model writes its memory and goes on from there: the request and the latest steps stay
    /// word for word, and the exchanges before it that fit. Returns what was done (for the timeline), None when there
    /// was nothing to free.
    pub(super) async fn compact_running(&self, su: &Setup, run: Running<'_>, workspace: &std::path::Path, rx: &mut watch::Receiver<bool>, on: &mut (dyn FnMut(String) + Send)) -> Option<String> {
        let Running { messages, req, gone, used, full, todo, recall } = run;
        let dir = workspace.join(".daemon").join("contesto");
        let budget = Budget::new(su.ctx, used);
        let first = *req + 1;
        // the newest rounds stay whole: each starts with the assistant, never with a result cut off from its call
        let starts: Vec<bool> = messages[first..].iter().map(|m| m["role"] == "assistant").collect();
        let sizes: Vec<usize> = messages[first..].iter().map(compact::tokens_of).collect();
        let tail = first + compact::keep_from(&starts, &sizes, budget.tail * 2 / 3).unwrap_or(0);

        // the old thoughts too: what came out of them is in the steps
        let thoughts: usize = messages[1..tail].iter().map(|m| { let mut bare = m.clone(); if drop_thoughts(&mut bare) { compact::tokens_of(m) - compact::tokens_of(&bare) } else { 0 } }).sum();
        let could = compact::clearable(&messages[1..tail], 1200) + thoughts;
        if could > 0 && (full || used.saturating_sub(could) < su.ctx * 55 / 100) {
            let had = messages[1..tail].iter_mut().fold(false, |h, m| drop_thoughts(m) | h);
            let n = compact::clear_old_tool_results(messages, 1, tail, &dir, 1200);
            if n > 0 {
                return Some(format!("Risultati vecchi salvati in file ({n} caratteri liberati): continuo"));
            } else if had {
                return Some("Ragionamenti vecchi tolti dal contesto: continuo".into());
            }
        }
        // the exchanges before this request, as many as still fit
        let mut left = budget.tail.saturating_sub(messages[tail..].iter().map(compact::tokens_of).sum());
        let mut back = *req;
        for i in (1..*req).rev() {
            let n = compact::tokens_of(&messages[i]);
            if n > left || compact::is_checkpoint(&messages[i]) { break; }
            left -= n;
            if typed(&messages[i]).is_some() { back = i; }
        }
        let head = if compact::is_checkpoint(&messages[1]) { 3 } else { 1 };
        if back <= head && tail == first {
            // nothing old: the big results of the latest steps go to files too
            let end = messages.len();
            let n = compact::clear_old_tool_results(messages, first, end, &dir, 6000);
            return (n > 0).then(|| format!("Risultati lunghi salvati in file ({n} caratteri liberati): continuo"));
        }

        let previous = if head == 3 { compact::memory_of(&messages[1]) } else { String::new() };
        let (old_text, old_users, old_refs) = compact::split_summary(&previous);
        let old: Vec<Value> = messages[1..back].iter().chain(&messages[first..tail]).cloned().collect();
        let users: Vec<String> = old_users.into_iter().chain(old.iter().filter(|m| !compact::is_checkpoint(m)).filter_map(typed)).collect();
        let (text, how) = match self.write_memory(su, messages, recall, &old_text, used, budget, rx, on).await {
            Ok(t) => (t, "Conversazione riassunta, gli ultimi passi restano interi: continuo"),
            Err(e) if e == STOPPED => return None,
            Err(_) => {
                // the model could not: what it knew, and one line for each step
                let lines = old.iter().filter(|m| !compact::is_checkpoint(m)).map(|m| compact::message_text(m, 240)).collect::<Vec<_>>().join("\n");
                (format!("{old_text}\n\n## Passi fatti\n{}", compact::middle_out(&lines, budget.summary * 3)), "Riassunto non riuscito: tengo l'elenco dei passi e continuo")
            }
        };
        let memory = finish(&text, &users, old_refs, &old, budget);
        let mut out = vec![messages[0].clone()];
        out.extend(compact::checkpoint(&memory, &if todo.is_empty() { String::new() } else { todo_text(todo) }, su.any_tools));
        out.extend(messages[back..first].iter().cloned().map(|mut m| { drop_thoughts(&mut m); m }));
        out.extend(messages[tail..].iter().cloned());
        gone.extend(messages[first..tail].iter().cloned());
        *req = 3 + (*req - back);
        *messages = out;
        Some(how.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_e2e::{last_text, m, rig, Rig, Turn, MEMORY};

    /// A chat with an exact detail in each exchange, long answers and a document.
    fn chat() -> Vec<WireMessage> {
        long_chat(12)
    }
    fn long_chat(n: u64) -> Vec<WireMessage> {
        let mut h = vec![m("user", "Il gatto si chiama Briciola e la password del wifi è lampone77\n\n--- File: contratto.pdf ---\nIl canone è di 743 euro al mese.", "u-1"), m("assistant", "Me lo ricordo.", "a-2")];
        for i in 1..n {
            h.push(m("user", &format!("Domanda {i}: quanto misura il pezzo numero {i}?"), &format!("u-{}", i * 10)));
            h.push(m("assistant", &format!("Il pezzo {i} misura {} millimetri. {}", 1000 + i * 37, "Spiegazione lunga e dettagliata sul pezzo. ".repeat(40)), &format!("a-{}", i * 10 + 1)));
        }
        h
    }
    async fn compact(r: &Rig, h: &[WireMessage]) -> (Result<Compacted, String>, Vec<String>) {
        let mut said = vec![];
        let c = r.client.compact_chat(&r.url, "m", h.to_vec(), "medium", false, true, r.root.join("ws"), None, 0.5, 0, &mut |l| said.push(l)).await;
        (c, said)
    }
    fn with_marker(h: &[WireMessage], c: &Compacted) -> Vec<WireMessage> {
        let mut k = m("compacted", &c.memory, "cmp-5000");
        k.short = c.short.clone();
        let at = c.keep.as_ref().map(|id| h.iter().position(|m| m.id.as_ref() == Some(id)).unwrap()).unwrap_or(h.len());
        [&h[..at], &[k], &h[at..]].concat()
    }
    fn msgs(b: &Value) -> Vec<Value> {
        b["messages"].as_array().unwrap().clone()
    }

    #[tokio::test]
    async fn after_a_compaction_the_model_still_knows() {
        let r = rig(vec![Turn::Say("ciao"), Turn::Call("chat_history", json!({ "query": "canone contratto" }).to_string()), Turn::Say("743 euro."), Turn::Say("Certo.")], true).await;
        let h = chat();
        let mut next = h.clone();
        next.push(m("user", "ciao", "u-900"));
        r.send(next, "e2e-m0").await; // what the server has read
        let (c, said) = compact(&r, &h).await;
        let c = c.unwrap();
        let (chat_req, mem_req) = (r.body(0), r.body(1));
        let (a, b) = (msgs(&chat_req), msgs(&mem_req));
        assert_eq!(b[..b.len() - 1], a[..b.len() - 1], "the server has already read all of it");
        assert_eq!(chat_req["tools"], mem_req["tools"]);
        assert_eq!(chat_req["reasoning_effort"], mem_req["reasoning_effort"]);
        assert!(mem_req["reasoning_budget_tokens"] == 1024 && mem_req["max_tokens"].as_u64().unwrap() > 1600, "{}", mem_req["max_tokens"]);
        assert!(said.iter().any(|l| l.starts_with("Scrivo la memoria")), "{said:?}");
        // the memory: the model's text, the user's own words, and the last exchanges word for word outside it
        assert!(c.memory.starts_with("## Obiettivo") && c.memory.contains("lampone77") && c.memory.contains("(allegati: contratto.pdf)"), "{}", c.memory);
        assert!(c.keep.as_ref().is_some_and(|k| k.starts_with("u-")) && c.short.is_empty());
        assert!(c.after < c.before * 7 / 10, "{} → {}", c.before, c.after);

        let mut h2 = with_marker(&h, &c);
        h2.push(m("user", "quanto misurava il pezzo numero 3?", "u-6000"));
        assert_eq!(r.send(h2.clone(), "a-6001").await, "743 euro.");
        let q = msgs(&r.body(2));
        assert_eq!(q[0], a[0], "the instructions did not change: they stay in the cache");
        assert!(compact::is_checkpoint(&q[1]) && q[2]["role"] == "assistant" && q[3]["content"].as_str().unwrap().starts_with("Domanda"));
        assert!(q.windows(2).all(|w| w[0]["role"] != w[1]["role"]), "the two sides alternate");
        let asked = last_text(&r.body(2));
        assert!(asked.contains("1111 millimetri"), "the original that concerns the question: {asked}");
        assert!(r.body(2)["tools"].to_string().contains("chat_history") && !chat_req["tools"].to_string().contains("chat_history"));
        let found = last_text(&r.body(3));
        assert!(found.contains("743 euro") && found.contains("#1 · utente"), "{found}");
        // the message after: the same beginning, so the cache is good
        h2.push(m("assistant", "743 euro.", "a-6001"));
        h2.push(m("user", "e adesso?", "u-7000"));
        r.send(h2, "a-7001").await;
        let (was, now) = (msgs(&r.body(3)), msgs(&r.body(4)));
        assert_eq!(now[..was.len()], was[..]);
    }

    #[tokio::test]
    async fn a_memory_cut_in_the_middle_goes_on() {
        let r = rig(vec![], true).await;
        *r.seen.memories.lock().unwrap() = vec![Turn::Cut("Ecco:\n## Obiettivo\n- vendere la casa\n## Stato attuale\n- tre visite fatte, la quarta è sab"), Turn::Say("- la quarta è sabato alle 10\n## Prossimo passo\n- chiamare il notaio\n## Cose ancora da fare\n- le foto")];
        let c = compact(&r, &chat()).await.0.unwrap();
        assert!(c.memory.starts_with("## Obiettivo\n- vendere la casa\n## Stato attuale\n- la quarta è sabato alle 10\n## Prossimo passo"), "{}", c.memory);
        let again = msgs(&r.body(1));
        assert_eq!(again[again.len() - 2]["role"], "assistant");
        assert!(last_text(&r.body(1)).contains("Prossimo passo") && !last_text(&r.body(1)).contains("quarta"));
        // it went on, and what is still missing after a cut is asked for
        assert!(last_text(&r.body(2)).contains("Decisioni prese"));
    }

    #[tokio::test]
    async fn a_model_that_does_something_else_is_asked_again() {
        let r = rig(vec![], true).await;
        let full = MEMORY;
        *r.seen.memories.lock().unwrap() = vec![Turn::Call("run_shell", json!({ "command": "touch brutto" }).to_string()), Turn::Say("## Obiettivo\n- uno"), Turn::Say(full)];
        let c = compact(&r, &chat()).await.0.unwrap();
        assert!(last_text(&r.body(1)).contains("Non hai scritto il riassunto"));
        assert!(!r.root.join("ws/brutto").exists(), "no tool runs");
        assert!(last_text(&r.body(2)).contains("mancano queste sezioni: Stato attuale, Prossimo passo"));
        assert!(c.memory.contains("- a metà"));
        // only thoughts: once more without them
        let r = rig(vec![], true).await;
        *r.seen.memories.lock().unwrap() = vec![Turn::Think];
        assert!(compact(&r, &chat()).await.0.is_ok());
        assert_eq!(r.body(1)["reasoning_budget_tokens"], 0);
    }

    #[tokio::test]
    async fn a_failed_compaction_says_why_and_changes_nothing() {
        let r = rig(vec![], true).await;
        *r.seen.memories.lock().unwrap() = vec![Turn::Refuse(401, "chiave errata")];
        assert!(compact(&r, &chat()).await.0.unwrap_err().contains("401"));
        *r.seen.memories.lock().unwrap() = vec![Turn::Say("ok"); 9];
        assert!(compact(&r, &chat()).await.0.unwrap_err().contains("utilizzabile"));
        assert!(compact(&r, &chat()[..2]).await.0.unwrap_err().contains("già corta"));
        // an API that does not want the limit of tokens
        *r.seen.memories.lock().unwrap() = vec![Turn::Refuse(400, "Unsupported parameter: max_tokens")];
        assert!(compact(&r, &chat()).await.0.is_ok());
        assert!(r.seen.bodies.lock().unwrap().last().unwrap()["max_tokens"].is_null());
        // Stop
        let c = r.client.clone();
        tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(300)).await; c.cancel().await; });
        *r.seen.memories.lock().unwrap() = vec![Turn::ThinkUntilTold("mai")];
        assert_eq!(compact(&r, &chat()).await.0.unwrap_err(), STOPPED);
    }

    #[tokio::test]
    async fn a_conversation_longer_than_the_context_is_read_in_parts() {
        let r = rig(vec![Turn::Say("Eccomi.")], true).await;
        r.seen.ctx.store(16_000, std::sync::atomic::Ordering::SeqCst);
        let mut h = chat();
        h.insert(2, m("user", &format!("leggi\n\n--- File: lungo.txt ---\n{}", "riga del documento lungo da ricordare\n".repeat(2500)), "u-3"));
        h.insert(3, m("assistant", "letto", "a-4"));
        let (c, said) = compact(&r, &h).await;
        let c = c.unwrap();
        assert!(said.iter().any(|l| l.starts_with("Parte 2 di ")), "{said:?}");
        let b = r.body(1);
        assert_eq!(b["messages"][0]["content"], compact::READER);
        assert!(last_text(&b).contains("<memoria_scritta_finora>") && b["tools"].is_null());
        let mut h2 = with_marker(&h, &c);
        h2.push(m("user", "ci sei?", "u-6000"));
        assert_eq!(r.send(h2, "a-6001").await, "Eccomi.", "now it fits");
        assert!(!r.root.join("data/agent_steps/a-6001.json").exists() && c.after < 12_000, "{}", c.after);
    }

    #[tokio::test]
    async fn the_steps_of_a_long_answer_become_a_memory_too() {
        let r = rig(vec![Turn::Call("read_file", json!({ "path": "a.txt" }).to_string()), Turn::Say("Letto."), Turn::Say("7788.")], true).await;
        std::fs::write(r.root.join("ws/a.txt"), format!("codice cassaforte 7788\n{}", "riga qualsiasi del registro di cassa\n".repeat(400))).unwrap();
        let mut h = vec![m("user", "leggi a.txt", "u-1")];
        r.send(h.clone(), "a-2").await;
        h.push(m("assistant", "Letto.", "a-2"));
        let c = compact(&r, &h).await.0.unwrap();
        assert_eq!((c.keep.as_deref(), &c.short), (Some("u-1"), &vec!["a-2".to_string()]), "the exchange stays, its steps go");
        let mut h2 = with_marker(&h, &c);
        h2.push(m("user", "qual era il codice della cassaforte?", "u-6000"));
        r.send(h2, "a-6001").await;
        let b = r.seen.bodies.lock().unwrap().last().unwrap().clone();
        assert!(!msgs(&b).iter().any(|m| m["role"] == "tool") && last_text(&b).contains("7788"), "{}", last_text(&b));
    }

    #[tokio::test]
    async fn the_agent_makes_room_and_goes_on() {
        let read = |i: usize| Turn::Call("read_file", json!({ "path": format!("f{i}.txt") }).to_string());
        let r = rig((0..9).map(read).chain([Turn::Say("Finito: la somma è 36."), Turn::Say("Il terzo.")]).collect(), true).await;
        r.seen.ctx.store(45_000, std::sync::atomic::Ordering::SeqCst);
        for i in 0..9 {
            std::fs::write(r.root.join(format!("ws/f{i}.txt")), format!("valore{i} = {i}\n{}", format!("riga del file {i} con parole diverse\n").repeat(260))).unwrap();
        }
        let mut h = long_chat(50);
        h.push(m("user", "somma i valori dei nove file", "u-900"));
        assert_eq!(r.send(h.clone(), "a-901").await, "Finito: la somma è 36.");
        let all = r.seen.bodies.lock().unwrap().clone();
        let last = msgs(all.last().unwrap());
        assert!(compact::is_checkpoint(&last[1]) && all.iter().any(|b| last_text(b).contains("[Richiesta dell'app")));
        assert_eq!(last.iter().filter(|m| m["content"].as_str().is_some_and(|t| t.starts_with("somma i valori"))).count(), 1, "the request is still there, once");
        // every result still has its call
        for (i, m) in last.iter().enumerate().filter(|(_, m)| m["role"] == "tool") {
            assert!(last[..i].iter().any(|c| c["tool_calls"].to_string().contains(m["tool_call_id"].as_str().unwrap())));
        }
        let steps: Vec<String> = r.events.lock().unwrap().iter().filter_map(|e| e.tool_step.clone()).filter(|s| s.kind == "compact").map(|s| s.label).collect();
        assert!(steps.iter().any(|l| l.contains("riassunta")), "{steps:?}");
        // the next message: the same conversation, and what was taken out can be found
        h.push(m("assistant", "Finito: la somma è 36.", "a-901"));
        h.push(m("user", "quanto misurava il pezzo numero 3?", "u-950"));
        r.send(h, "a-951").await;
        let next = r.seen.bodies.lock().unwrap().last().unwrap().clone();
        assert_eq!(msgs(&next)[..last.len()], last[..]);
        assert!(last_text(&next).contains("1111 millimetri"), "{}", last_text(&next));
    }

    #[tokio::test]
    async fn many_small_steps_become_a_memory_and_can_be_found() {
        let read = |i: usize| Turn::Call("read_file", json!({ "path": format!("f{i}.txt") }).to_string());
        let r = rig((0..26).map(read).chain([Turn::Say("Fatto."), Turn::Call("chat_history", json!({ "query": "valore3" }).to_string()), Turn::Say("In f3.txt.")]).collect(), true).await;
        for i in 0..26 {
            std::fs::write(r.root.join(format!("ws/f{i}.txt")), format!("valore{i} = {}\n{}", i * 7, "riga breve del file\n".repeat(50))).unwrap();
        }
        let mut h = vec![m("user", "leggi i file uno alla volta", "u-1")];
        // just enough for the tools and half of the steps
        r.seen.ctx.store(1_000_000, std::sync::atomic::Ordering::SeqCst);
        let su = r.client.prepare(&r.url, "m", &h, "medium", false, true, &r.root.join("ws"), None, Some(0.5)).await;
        let base = compact::approx_tokens(&su.messages()) + compact::tokens_of(&r.client.all_tool_defs(false, true, false));
        r.seen.ctx.store((base + 5000) * 10 / 8, std::sync::atomic::Ordering::SeqCst);
        CTX_SIZES.lock().unwrap().retain(|k, _| !k.starts_with(&r.url));
        assert_eq!(r.send(h.clone(), "a-2").await, "Fatto.");
        let log = std::fs::read_to_string(r.root.join("data/agent_steps/a-2.json")).unwrap();
        let log: steplog::Log = serde_json::from_str(&log).unwrap();
        assert!(compact::is_checkpoint(&log.messages[0]) && log.messages[log.own - 1]["content"].as_str().unwrap().starts_with("leggi i file"));
        assert!(log.archive.iter().any(|m| m.to_string().contains("valore3 = 21")));
        h.push(m("assistant", "Fatto.", "a-2"));
        h.push(m("user", "dove stava valore3?", "u-950"));
        assert_eq!(r.send(h, "a-951").await, "In f3.txt.");
        let all = r.seen.bodies.lock().unwrap().clone();
        assert!(last_text(&all[all.len() - 2]).contains("valore3 = 21") && last_text(&all[all.len() - 1]).contains("#2 · assistente"));
    }

    #[tokio::test]
    async fn a_plain_chat_that_is_too_long_answers_anyway() {
        let r = rig(vec![Turn::Say("Il primo misura 1037.")], true).await;
        r.seen.ctx.store(5_000, std::sync::atomic::Ordering::SeqCst);
        let mut h = chat();
        h.push(m("user", "quanto misura il primo?", "u-900"));
        assert_eq!(r.ask(h.clone(), "a-901", false).await, "Il primo misura 1037.");
        let last = r.seen.bodies.lock().unwrap().last().unwrap().clone();
        assert!(compact::is_checkpoint(&last["messages"][1]) && last_text(&last).starts_with("quanto misura il primo?"));
        h.push(m("assistant", "Il primo misura 1037.", "a-901"));
        h.push(m("user", "grazie", "u-950"));
        r.ask(h, "a-951", false).await;
        let next = r.seen.bodies.lock().unwrap().last().unwrap().clone();
        assert!(compact::is_checkpoint(&next["messages"][1]), "the memory is used by the next messages too");
    }

    #[test]
    fn the_words_of_the_user_without_what_the_app_adds() {
        let u = |t: &str| typed(&json!({ "role": "user", "content": t }));
        assert_eq!(u("ciao\n\n[Inviato: 2026-12-22 10:00]").as_deref(), Some("ciao"));
        assert_eq!(u("riassumi\n\n--- File: a.pdf (Percorso locale modificabile: /x/a.pdf) ---\ntesto\n\n[Inviato: x]").as_deref(), Some("riassumi (allegati: a.pdf)"));
        assert_eq!(u("e il prezzo?\n\n[Dal testo originale di prima, aggiunto]\n#1 · utente\nx").as_deref(), Some("e il prezzo?"));
        assert_eq!(u("[Messaggio aggiunto dall'utente mentre lavoravi]\nfermo").as_deref(), Some("fermo"));
        for t in ["[Controllo automatico] x", "Risultato dello strumento a:\nb", "", "[Memoria della conversazione] x"] {
            assert_eq!(u(t), None, "{t}");
        }
        assert_eq!(typed(&json!({ "role": "assistant", "content": "a" })), None);
        assert_eq!(typed(&json!({ "role": "user", "content": [{ "type": "text", "text": "guarda" }, { "type": "image_url" }] })).as_deref(), Some("guarda"));
    }

    #[test]
    fn references_come_from_what_was_said_and_done() {
        let gone = [json!({ "role": "user", "content": "correggi src/main.rs" }), json!({ "role": "tool", "content": "https://pubblicita.example/a" }), json!({ "role": "assistant", "content": "fatto anche lib/util.py" })];
        let m = finish("## Obiettivo\n- main.rs", &["ciao".into()], vec!["old/x.txt".into()], &gone, Budget::new(0, 50_000));
        let (_, users, refs) = compact::split_summary(&m);
        assert_eq!(users, ["ciao"]);
        assert_eq!(refs, ["old/x.txt", "lib/util.py"]);
    }
}
