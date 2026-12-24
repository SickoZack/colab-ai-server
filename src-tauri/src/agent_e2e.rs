//! The whole agent loop against a scripted model server: what is sent at each request, commands, Stop,
//! "Rispondi subito".
use crate::chat::{ChatDeltaEvent, ChatOptions, LlmChatClient, WireMessage};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One scripted answer of the model.
#[derive(Clone)]
pub(crate) enum Turn {
    Call(&'static str, String),
    Say(&'static str),
    /// Cut in the middle by the limit of tokens
    Cut(&'static str),
    /// Only thoughts, until the limit
    Think,
    /// Refused, with this HTTP code
    Refuse(u16, &'static str),
    /// Writes this, then an error in the stream
    Fail(&'static str, &'static str),
    /// Thinks until told to stop (`/control`), then says this
    ThinkUntilTold(&'static str),
}

#[derive(Default)]
pub(crate) struct Seen {
    pub bodies: Mutex<Vec<Value>>,
    controls: Mutex<Vec<Value>>,
    told: AtomicBool,
    /// The context of a server that counts for real and refuses what is too long (0 = one that says any number)
    pub ctx: AtomicUsize,
    /// How many times /health still says that the model is loading, and what happens to a request meanwhile: it is
    /// kept waiting (Strata) or refused (llama-server)
    pub loading: AtomicUsize,
    pub keeps: AtomicBool,
    /// Its answers when it is asked for the memory of the conversation; none left = a good one
    pub memories: Mutex<Vec<Turn>>,
    /// More chats together: the script of each one, by the first words of its first message
    pub scripts: Mutex<HashMap<&'static str, Vec<Turn>>>,
    /// Like llama-server: how many requests it follows together (0 = all), the others get no word until one is over…
    pub slots: AtomicUsize,
    /// …the memory they share (0 = no limit), and how much more than its text a request takes
    pub pool: AtomicUsize,
    pub heavier: AtomicUsize,
    /// How long it writes, in ms
    pub writes_for: AtomicUsize,
    /// The requests at work with their size, and the ones dropped because together they were too big
    working: Mutex<Vec<(u64, usize)>>,
    pub dropped: AtomicUsize,
    /// The most requests ever at work together
    pub together: AtomicUsize,
}

impl Seen {
    /// The request takes a place. When all of them together do not fit any more, every one is dropped.
    async fn enter(&self, n: u64, size: usize) {
        loop {
            {
                let mut w = self.working.lock().unwrap();
                let slots = self.slots.load(Ordering::SeqCst);
                if slots == 0 || w.len() < slots {
                    w.push((n, size + size * self.heavier.load(Ordering::SeqCst) / 100));
                    self.together.fetch_max(w.len(), Ordering::SeqCst);
                    let pool = self.pool.load(Ordering::SeqCst);
                    if pool > 0 && w.len() > 1 && w.iter().map(|x| x.1).sum::<usize>() > pool {
                        self.dropped.fetch_add(w.len(), Ordering::SeqCst);
                        w.clear();
                    }
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    fn at_work(&self, n: u64) -> bool { self.working.lock().unwrap().iter().any(|x| x.0 == n) }
    fn leave(&self, n: u64) { self.working.lock().unwrap().retain(|x| x.0 != n) }
}

pub(crate) const MEMORY: &str = "## Obiettivo\n- finire il lavoro\n## Stato attuale\n- a metà\n## Prossimo passo\n- leggere ancora\n## Cose ancora da fare\n—\n## Richieste e preferenze dell'utente\n—\n## Decisioni prese\n—\n## Fatti e risultati trovati\n- la porta è 8812\n## File, codice e comandi\n—\n## Errori e soluzioni\n—";

pub(crate) fn last_text(body: &Value) -> String {
    body["messages"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_str()).unwrap_or("").to_string()
}
fn asks_memory(body: &Value) -> bool {
    let t = last_text(body);
    ["[Richiesta dell'app, non dell'utente]", "Ti sei fermato a metà.", "Nel riassunto mancano"].iter().any(|x| t.contains(x))
}

fn chunk(delta: Value, fin: Value) -> String {
    format!("data: {}\n\n", json!({ "id": "chatcmpl-1", "choices": [{ "index": 0, "delta": delta, "finish_reason": fin }] }))
}

async fn serve(mut s: TcpStream, turns: Arc<Mutex<Vec<Turn>>>, seen: Arc<Seen>, control: bool) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let (head, body) = loop {
        let n = s.read(&mut tmp).await.unwrap_or(0);
        if n == 0 { return; }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..i]).to_string();
            let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
            if buf.len() >= i + 4 + len { break (head, buf[i + 4..i + 4 + len].to_vec()); }
        }
    };
    let path = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let reply = |code: &str, j: Value| { let t = j.to_string(); format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{t}", t.len()) };
    if path.ends_with("/props") {
        let _ = s.write_all(reply("200 OK", json!({ "default_generation_settings": { "n_ctx": match (seen.ctx.load(Ordering::SeqCst), seen.pool.load(Ordering::SeqCst)) { (0, 0) => 100_000, (0, n) | (n, _) => n } }, "total_slots": seen.slots.load(Ordering::SeqCst) })).as_bytes()).await;
        return;
    }
    let (loading, keeps) = (seen.loading.load(Ordering::SeqCst) > 0, seen.keeps.load(Ordering::SeqCst));
    let busy = || reply("503 Service Unavailable", json!({ "error": { "code": 503, "message": "Loading model", "type": "unavailable_error" } }));
    if path.ends_with("/health") {
        if loading { seen.loading.fetch_sub(1, Ordering::SeqCst); }
        let r = if loading && !keeps { busy() } else { reply("200 OK", json!({ "status": "ok", "loaded": !loading })) };
        let _ = s.write_all(r.as_bytes()).await;
        return;
    }
    if loading && path.ends_with("/completions") {
        if keeps { tokio::time::sleep(Duration::from_secs(30)).await; } else { let _ = s.write_all(busy().as_bytes()).await; }
        return;
    }
    if path.ends_with("/control") {
        let r = if control {
            seen.controls.lock().unwrap().push(body);
            seen.told.store(true, Ordering::SeqCst);
            reply("200 OK", json!({ "success": true }))
        } else {
            reply("404 Not Found", json!({ "error": "no" }))
        };
        let _ = s.write_all(r.as_bytes()).await;
        return;
    }
    // the number of the last command, for the scripted calls that need it
    let job = body["messages"].as_array().and_then(|a| a.last()).and_then(|m| m["content"].as_str()).and_then(|t| t.split('#').nth(1).or(t.split("id ").nth(1))).map(|t| t.chars().take_while(|c| c.is_ascii_digit()).collect::<String>()).unwrap_or_default();
    // like llama-server: how much it has to read at the start, the usage at the end; each request is 100 tokens longer
    let (memory, size) = (asks_memory(&body), crate::compact::approx_tokens(body["messages"].as_array().unwrap()) + crate::compact::tokens_of(&body["tools"]));
    let n = { let mut b = seen.bodies.lock().unwrap(); b.push(body); b.len() as u64 };
    let ctx = seen.ctx.load(Ordering::SeqCst);
    let (total, cached) = if ctx > 0 { (size as u64, 0) } else { (900 + n * 100, if n == 1 { 0 } else { 800 + n * 100 }) };
    if ctx > 0 && size > ctx {
        let e = json!({ "error": { "code": 400, "message": format!("request ({size} tokens) exceeds the available context size ({ctx} tokens), try increasing it"), "type": "exceed_context_size_error" } });
        let _ = s.write_all(reply("400 Bad Request", e).as_bytes()).await;
        return;
    }
    let (list, or) = if memory { (&seen.memories, MEMORY) } else { (&*turns, "(fine)") };
    let first = { let b = seen.bodies.lock().unwrap(); b[n as usize - 1]["messages"].as_array().unwrap().iter().find(|m| m["role"] == "user").and_then(|m| m["content"].as_str()).unwrap_or("").to_string() };
    let own = if memory { None } else { seen.scripts.lock().unwrap().iter_mut().find(|(k, _)| first.starts_with(*k)).map(|(_, t)| if t.is_empty() { Turn::Say(or) } else { t.remove(0) }) };
    let turn = own.unwrap_or_else(|| { let mut t = list.lock().unwrap(); if t.is_empty() { Turn::Say(or) } else { t.remove(0) } });
    if let Turn::Refuse(code, why) = turn {
        let _ = s.write_all(reply(&format!("{code} No"), json!({ "error": why })).as_bytes()).await;
        return;
    }
    seen.enter(n, size).await;
    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await;
    let _ = s.write_all(format!("data: {}\n\n", json!({ "choices": [], "prompt_progress": { "total": total, "cache": cached, "processed": 0 } })).as_bytes()).await;
    let until = Instant::now() + Duration::from_millis(seen.writes_for.load(Ordering::SeqCst) as u64);
    while Instant::now() < until && seen.at_work(n) {
        if s.write_all(chunk(json!({ "content": "bozza " }), Value::Null).as_bytes()).await.is_err() { seen.leave(n); return; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    if !seen.at_work(n) {
        // the turn it was writing is still to be said
        if let Some((_, t)) = seen.scripts.lock().unwrap().iter_mut().find(|(k, _)| first.starts_with(*k)) { t.insert(0, turn); }
        let _ = s.write_all(format!("data: {}\n\n", json!({ "error": { "code": 500, "message": "Context size has been exceeded.", "type": "server_error" } })).as_bytes()).await;
        return;
    }
    let out = match turn {
        Turn::Say(t) => chunk(json!({ "content": t }), Value::Null) + &chunk(json!({}), json!("stop")),
        Turn::Cut(t) => chunk(json!({ "content": t }), Value::Null) + &chunk(json!({}), json!("length")),
        Turn::Think => chunk(json!({ "reasoning_content": "penso e ripenso" }), Value::Null) + &chunk(json!({}), json!("length")),
        Turn::Refuse(..) => unreachable!(),
        Turn::Fail(t, why) => {
            let text = if t.is_empty() { String::new() } else { chunk(json!({ "content": t }), Value::Null) };
            let _ = s.write_all(format!("{text}data: {}\n\n", json!({ "error": { "code": 500, "message": why } })).as_bytes()).await;
            seen.leave(n);
            return;
        }
        Turn::Call(n, a) => chunk(json!({ "tool_calls": [{ "index": 0, "id": "", "function": { "name": n, "arguments": a.replace("JOB", &job) } }] }), Value::Null) + &chunk(json!({}), json!("tool_calls")),
        Turn::ThinkUntilTold(t) => {
            while !seen.told.load(Ordering::SeqCst) {
                if s.write_all(chunk(json!({ "reasoning_content": "mmh " }), Value::Null).as_bytes()).await.is_err() { seen.leave(n); return; }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            chunk(json!({ "content": t }), Value::Null) + &chunk(json!({}), json!("stop"))
        }
    };
    let usage = format!("data: {}\n\n", json!({ "choices": [], "usage": { "prompt_tokens": total, "completion_tokens": 7, "prompt_tokens_details": { "cached_tokens": cached } } }));
    let _ = s.write_all((out + &usage + "data: [DONE]\n\n").as_bytes()).await;
    seen.leave(n);
}

pub(crate) struct Rig {
    pub url: String,
    pub seen: Arc<Seen>,
    pub client: Arc<LlmChatClient>,
    pub events: Arc<Mutex<Vec<ChatDeltaEvent>>>,
    pub root: PathBuf,
}

pub(crate) async fn rig(turns: Vec<Turn>, control: bool) -> Rig {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let seen = Arc::new(Seen::default());
    let (t, s2) = (Arc::new(Mutex::new(turns)), seen.clone());
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await { tokio::spawn(serve(s, t.clone(), s2.clone(), control)); }
    });
    let root = std::env::temp_dir().join(format!("daemon-e2e-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(root.join("ws")).unwrap();
    let client = Arc::new(LlmChatClient::new_no_proxy());
    client.set_options(ChatOptions { data_dir: Some(root.join("data")), ..Default::default() });
    Rig { url, seen, client, events: Default::default(), root }
}

impl Rig {
    pub async fn send(&self, history: Vec<WireMessage>, id: &str) -> String {
        self.ask(history, id, true).await
    }
    pub async fn ask(&self, history: Vec<WireMessage>, id: &str, agent: bool) -> String {
        let ev = self.events.clone();
        ev.lock().unwrap().clear();
        let e2 = ev.clone();
        let work = self.client.stream_chat(&self.url, "m", history, "medium", false, agent, self.root.join("ws"), None, 0.5, id.into(), move |e| e2.lock().unwrap().push(e));
        crate::journal::for_answer(id, work).await;
        let mut st = crate::chat::ChatStreamState::start(id);
        for e in ev.lock().unwrap().iter() { st.apply(e); }
        assert!(st.done, "the answer ended");
        st.content
    }
    /// Another answer, as the app does it: a client of its own on the same server. `chat` = the chat it belongs to.
    pub fn answer(&self, chat: &str) -> Rig {
        let client = Arc::new(self.client.for_answer());
        client.set_options(ChatOptions { chat: chat.into(), data_dir: Some(self.root.join("data")), ..Default::default() });
        Rig { url: self.url.clone(), seen: self.seen.clone(), client, events: Default::default(), root: self.root.clone() }
    }
    fn labels(&self) -> Vec<String> {
        self.events.lock().unwrap().iter().filter_map(|e| e.tool_step.as_ref()).map(|s| s.label.clone()).collect()
    }
    pub fn body(&self, i: usize) -> Value { self.seen.bodies.lock().unwrap()[i].clone() }
}

pub(crate) fn m(role: &str, text: &str, id: &str) -> WireMessage {
    WireMessage { role: role.into(), content: json!(text), id: Some(id.into()), sent: (role == "user").then(|| "2026-12-22 10:00".into()), steps: None, short: vec![] }
}

#[tokio::test]
async fn the_next_message_continues_the_same_conversation() {
    let r = rig(vec![
        Turn::Call("write_file", json!({ "path": "a.txt", "content": "uno" }).to_string()),
        Turn::Call("read_file", json!({ "path": "a.txt" }).to_string()),
        Turn::Say("Scritto."),
        Turn::Say("Contiene uno."),
    ], true).await;
    let h1 = vec![m("user", "scrivi a.txt", "u1")];
    assert_eq!(r.send(h1.clone(), "e2e-a1").await, "Scritto.");
    let last = r.body(2);
    assert_eq!(last["reasoning_budget_tokens"], 3072);
    assert_eq!(last["reasoning_control"], true);
    let ids: Vec<String> = last["messages"].as_array().unwrap().iter().filter_map(|m| m["tool_call_id"].as_str().map(String::from)).collect();
    assert!(ids.len() == 2 && ids[0] != ids[1], "{ids:?}");

    let h2 = vec![h1[0].clone(), m("assistant", "Scritto.", "e2e-a1"), m("user", "cosa contiene?", "u2")];
    r.send(h2, "e2e-a2").await;
    let next = r.body(3);
    let (a, b) = (last["messages"].as_array().unwrap(), next["messages"].as_array().unwrap());
    assert_eq!(b[..a.len()], a[..], "the server finds the whole previous conversation in its cache");
    assert_eq!(last["tools"], next["tools"]);
    assert!(!b[0]["content"].as_str().unwrap().contains("2026-"), "no time in the system prompt");
}

#[tokio::test]
async fn the_context_grows_on_screen_while_the_agent_works() {
    let r = rig(vec![
        Turn::Call("write_file", json!({ "path": "a.txt", "content": "uno" }).to_string()),
        Turn::Call("read_file", json!({ "path": "a.txt" }).to_string()),
        Turn::Say("Fatto."),
    ], true).await;
    r.send(vec![m("user", "scrivi a.txt", "u1")], "e2e-ctx").await;
    let ev = r.events.lock().unwrap();
    let mut during: Vec<u64> = ev.iter().filter(|e| !e.done).filter_map(|e| e.prompt_tokens).collect();
    during.dedup();
    assert_eq!(during, [1000, 1100, 1200], "known at every step, before the end");
    // the first one arrives before the first tool runs
    let (ctx, step) = (ev.iter().position(|e| e.prompt_tokens.is_some()), ev.iter().position(|e| e.tool_step.is_some()));
    assert!(ctx < step, "{ctx:?} {step:?}");
    // the cache figure is the sum of the three requests
    assert_eq!(ev.last().unwrap().cache_use, Some(crate::chat::CacheUse { cached: 2100, prompt: 3300 }));
}

/// The engine had closed: while the model goes back in memory the answer waits, says so, and then arrives.
#[tokio::test]
async fn a_model_that_is_loading_is_waited_for() {
    for keeps in [true, false] {
        let r = rig(vec![Turn::Say("Eccomi")], false).await;
        r.seen.loading.store(5, Ordering::SeqCst);
        r.seen.keeps.store(keeps, Ordering::SeqCst);
        let t = Instant::now();
        assert_eq!(r.send(vec![m("user", "ci sei?", "u1")], "a1").await, "Eccomi");
        assert!(t.elapsed() < Duration::from_secs(5), "keeps {keeps}: {:?}", t.elapsed());
        let labels: Vec<String> = r.events.lock().unwrap().iter().filter_map(|e| e.tool_step.as_ref()).map(|s| s.label.clone()).collect();
        assert!(labels.iter().any(|l| l.starts_with("Il motore si è riacceso")), "{labels:?}");
        assert!(!labels.iter().any(|l| l.contains("Connessione")), "it was never lost: {labels:?}");
        assert_eq!(labels.last().unwrap(), "Modello di nuovo in memoria");
    }
}

#[tokio::test]
async fn broken_arguments_do_not_run() {
    let r = rig(vec![Turn::Call("write_file", r#"{"path":"b.txt","content":"tagl"#.into()), Turn::Say("ok")], true).await;
    r.send(vec![m("user", "x", "u1")], "e2e-b1").await;
    assert!(!r.root.join("ws/b.txt").exists());
    let b = r.body(1);
    assert!(b["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().contains("non sono un JSON valido"));
}

#[tokio::test]
async fn answer_now_with_the_command_of_llama_server() {
    let r = rig(vec![Turn::ThinkUntilTold("Eccomi.")], true).await;
    assert!(r.client.answer_now().await.is_err(), "nothing is thinking yet");
    let c = r.client.clone();
    tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(500)).await; c.answer_now().await.unwrap(); });
    let t = Instant::now();
    assert_eq!(r.send(vec![m("user", "pensa", "u1")], "e2e-c1").await, "Eccomi.");
    assert!(t.elapsed() < Duration::from_secs(4));
    assert_eq!(*r.seen.controls.lock().unwrap(), [json!({ "id": "chatcmpl-1", "action": "reasoning_end" })]);
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 1, "the same request goes on");
}

#[tokio::test]
async fn answer_now_without_that_command_asks_again() {
    let r = rig(vec![Turn::ThinkUntilTold("mai"), Turn::Say("Subito.")], false).await;
    let c = r.client.clone();
    tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(500)).await; c.answer_now().await.unwrap(); });
    assert_eq!(r.send(vec![m("user", "pensa", "u1")], "e2e-d1").await, "Subito.");
    let b = r.body(1);
    assert_eq!(b["reasoning_budget_tokens"], 0);
    let last = b["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
    assert!(last.starts_with("pensa") && last.contains("Rispondi subito") && last.contains("mmh mmh"), "{last}");
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn stop_ends_a_running_command_and_the_next_message_knows() {
    let cmd = if cfg!(windows) { "'parto'; Start-Sleep 61" } else { "echo parto; sleep 61" };
    let r = rig(vec![Turn::Call("run_shell", json!({ "command": cmd }).to_string()), Turn::Say("dopo")], true).await;
    let c = r.client.clone();
    // stopped as soon as its output is seen: how long the shell takes to start depends on the computer
    let events = r.events.clone();
    let shown = move || events.lock().unwrap().iter().filter_map(|e| e.tool_step.as_ref()).any(|s| !s.done && s.detail.as_deref().unwrap_or_default().contains("\nparto"));
    let seen = shown.clone();
    let stopped = tokio::spawn(async move {
        for _ in 0..300 {
            if seen() { break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        c.cancel().await;
        Instant::now()
    });
    r.send(vec![m("user", "avvia", "u1")], "e2e-e1").await;
    let t = stopped.await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
    assert!(!crate::shell::running().iter().any(|j| j.command == cmd));
    assert!(shown(), "the output is shown while it runs");
    r.answer("").send(vec![m("user", "avvia", "u1"), m("assistant", "", "e2e-e1"), m("user", "allora?", "u2")], "e2e-e2").await;
    let b = r.body(1);
    assert!(b["messages"].to_string().contains("fermato dopo"), "{b}");
}

#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn a_long_command_goes_to_the_background_and_is_waited_for() {
    let cmd = if cfg!(windows) { "Start-Sleep 3; 'pronto'" } else { "sleep 3; echo pronto" };
    let r = rig(vec![
        Turn::Call("run_shell", json!({ "command": cmd, "timeout": 1 }).to_string()),
        Turn::Call("shell_job", json!({ "action": "wait", "id": "JOB", "seconds": 40 }).to_string()),
        Turn::Say("Finito."),
    ], true).await;
    r.send(vec![m("user", "x", "u1")], "e2e-f1").await;
    let msgs = r.body(2)["messages"].as_array().unwrap().clone();
    let tools: Vec<&str> = msgs.iter().filter(|m| m["role"] == "tool").map(|m| m["content"].as_str().unwrap()).collect();
    assert!(tools[0].contains("ancora in esecuzione"), "{}", tools[0]);
    assert!(tools[1].starts_with("Exit code: 0") && tools[1].contains("pronto"), "{}", tools[1]);
}

// ---------------------------------------------------------------- more chats at the same time

/// Two agents on the same model: each has its script, its files, its commands, its added messages and its Stop.
#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn two_chats_work_together_without_touching_each_other() {
    let r = rig(vec![], true).await;
    let long = if cfg!(windows) { "'parto'; Start-Sleep 62" } else { "echo parto; sleep 62" };
    let write = |f: &str| Turn::Call("write_file", json!({ "path": f, "content": f }).to_string());
    *r.seen.scripts.lock().unwrap() = HashMap::from([
        ("prima", vec![write("prima.txt"), Turn::Call("run_shell", json!({ "command": long }).to_string()), Turn::Say("mai")]),
        ("seconda", vec![write("seconda.txt"), Turn::Call("shell_job", json!({ "action": "list" }).to_string()), Turn::Call("shell_job", json!({ "action": "stop" }).to_string()), Turn::Call("read_file", json!({ "path": "seconda.txt" }).to_string()), Turn::Say("Finita.")]),
    ]);
    let (a, b) = (r.answer("chat-a"), r.answer("chat-b"));
    let running = || a.labels().iter().any(|l| l.starts_with("Eseguo comando"));
    let second = async {
        while !running() { tokio::time::sleep(Duration::from_millis(20)).await; }
        a.client.push_steer("solo per la prima".into());
        b.client.push_steer("solo per la seconda".into());
        let text = b.send(vec![m("user", "seconda: scrivi un file", "u2")], "e2e-due-b").await;
        assert_eq!(text, "Finita.");
        assert!(!crate::shell::running().iter().all(|j| j.chat != "chat-a"), "the command of the first chat is still running");
        a.client.cancel().await;
        crate::shell::stop_of("chat-a").await;
        Instant::now()
    };
    let (_, stopped) = tokio::join!(a.send(vec![m("user", "prima: avvia il server", "u1")], "e2e-due-a"), second);
    assert!(stopped.elapsed() < Duration::from_secs(5), "{:?}", stopped.elapsed());
    assert!(!crate::shell::running().iter().any(|j| j.chat == "chat-a"));
    // what the second one could see: not the command of the first
    let last = r.seen.bodies.lock().unwrap().iter().rfind(|b| b["messages"].to_string().contains("seconda: scrivi")).unwrap()["messages"].to_string();
    assert!(last.contains("Nessun comando in esecuzione") && last.contains("nessun comando con questo numero"), "{last}");
    assert!(last.contains("solo per la seconda") && !last.contains("solo per la prima"));
    // each change belongs to its own answer
    let j = crate::journal::global();
    assert_eq!((j.count(&["e2e-due-a".into()]), j.count(&["e2e-due-b".into()])), (1, 1));
    j.undo_last(&["e2e-due-a".into()]).unwrap();
    assert!(!r.root.join("ws/prima.txt").exists() && r.root.join("ws/seconda.txt").exists());
}

/// Two long chats do not fit together in the memory of the model: they take turns, a request each, and the server
/// never has to drop them.
#[tokio::test]
async fn two_long_chats_take_turns_at_the_memory() {
    let r = rig(vec![], true).await;
    r.seen.slots.store(2, Ordering::SeqCst);
    r.seen.pool.store(26_000, Ordering::SeqCst);
    r.seen.writes_for.store(1200, Ordering::SeqCst);
    *r.seen.scripts.lock().unwrap() = HashMap::from([("uno", vec![Turn::Say("Primo.")]), ("due", vec![Turn::Say("Secondo.")]), ("tre", vec![Turn::Say("Terzo.")])]);
    let long = |who: &str| vec![m("user", &format!("{who} {}", "parole ".repeat(6000)), "u1")]; // about 12000 tokens
    let (a, b, c) = (r.answer("a"), r.answer("b"), r.answer("c"));
    let (x, y) = tokio::join!(a.ask(long("uno"), "e2e-turni-a", false), b.ask(long("due"), "e2e-turni-b", false));
    assert!(x.ends_with("Primo.") && y.ends_with("Secondo."), "{x} {y}");
    assert_eq!((r.seen.dropped.load(Ordering::SeqCst), r.seen.together.load(Ordering::SeqCst)), (0, 1), "one after the other");
    let said: Vec<String> = [a.labels(), b.labels()].concat();
    assert_eq!(said, ["Memoria del modello occupata: aspetto…", "Ha aspettato la memoria del modello"]);
    // a short one has room next to a long one
    let (a, short) = (r.answer("a"), vec![m("user", "tre parole", "u1")]);
    tokio::join!(a.ask(long("uno"), "e2e-turni-c", false), c.ask(short, "e2e-turni-d", false));
    assert_eq!((r.seen.dropped.load(Ordering::SeqCst), r.seen.together.load(Ordering::SeqCst)), (0, 2), "together");
}

/// The texts took more room than expected (or a phone is using the model too): the server drops the two chats in the
/// middle of the answer. They do it again one at a time; nothing is compacted, no half answer stays on the screen.
#[tokio::test]
async fn chats_dropped_by_a_full_memory_start_again_by_themselves() {
    let r = rig(vec![], true).await;
    r.seen.slots.store(2, Ordering::SeqCst);
    r.seen.pool.store(44_000, Ordering::SeqCst);
    r.seen.heavier.store(100, Ordering::SeqCst); // twice as many tokens
    r.seen.writes_for.store(300, Ordering::SeqCst);
    *r.seen.scripts.lock().unwrap() = HashMap::from([("uno", vec![Turn::Say("Primo.")]), ("due", vec![Turn::Say("Secondo.")])]);
    let long = |who: &str| vec![m("user", &format!("{who} {}", "parole ".repeat(6000)), "u1")];
    let (a, b) = (r.answer("a"), r.answer("b"));
    let (x, y) = tokio::join!(a.ask(long("uno"), "e2e-piena-a", false), b.ask(long("due"), "e2e-piena-b", false));
    assert_eq!(r.seen.dropped.load(Ordering::SeqCst), 2);
    let clean = |t: &str, end: &str| t.strip_suffix(end).is_some_and(|d| d.len() < 300 / 20 * 6 + 60 && d.replace("bozza ", "").is_empty());
    assert!(clean(&x, "Primo.") && clean(&y, "Secondo."), "{x} | {y}");
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 4, "the same two requests, twice");
    assert!(r.seen.bodies.lock().unwrap().iter().all(|b| !asks_memory(b)));
}

/// All the places of the model are taken by other devices: the request waits, and it is not a lost connection.
#[tokio::test]
async fn a_busy_model_is_waited_for() {
    let r = rig(vec![Turn::Say("Eccomi.")], true).await;
    r.seen.slots.store(1, Ordering::SeqCst);
    r.seen.enter(999, 10).await; // the phone
    let seen = r.seen.clone();
    tokio::spawn(async move { tokio::time::sleep(Duration::from_millis(2500)).await; seen.leave(999); });
    let t = Instant::now();
    assert_eq!(r.send(vec![m("user", "ci sei?", "u1")], "e2e-occupato").await, "Eccomi.");
    assert!(t.elapsed() > Duration::from_millis(2400), "{:?}", t.elapsed());
    assert_eq!(r.labels(), ["Modello occupato: aspetto il mio turno…", "Ha aspettato il suo turno"]);
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 1, "never sent twice");
}

/// Cloudflare closes the requests that wait too long: with the engine there it is not a lost connection, however many
/// times it happens.
#[tokio::test]
async fn a_request_closed_while_it_waited_is_sent_again() {
    let mut turns = vec![Turn::Refuse(524, "error code: 524"); 8];
    turns.push(Turn::Say("Eccomi."));
    let r = rig(turns, true).await;
    assert_eq!(r.send(vec![m("user", "ci sei?", "u1")], "e2e-524").await, "Eccomi.");
    assert_eq!(r.labels(), Vec::<String>::new());
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 9);
}

/// An error in the middle of the answer: with nothing written yet it is told, a text already begun goes on.
#[tokio::test]
async fn an_error_in_the_middle_is_not_taken_for_the_end() {
    let r = rig(vec![Turn::Fail("", "il modello è caduto")], true).await;
    r.send(vec![m("user", "ciao", "u1")], "e2e-err-a").await;
    let e = r.events.lock().unwrap().last().unwrap().error.clone().unwrap_or_default();
    assert!(e.contains("Il server ha interrotto la risposta: il modello è caduto"), "{e}");
    let r = rig(vec![Turn::Fail("La capitale è ", "Provider disconnected"), Turn::Say("Roma.")], true).await;
    assert_eq!(r.send(vec![m("user", "capitale?", "u1")], "e2e-err-b").await, "La capitale è Roma.");
    assert_eq!(last_text(&r.body(1)), "La capitale è ", "it goes on from where it was");
}

/// The same address (Tailscale) with a model started again: its context and its places are the new ones.
#[tokio::test]
async fn a_restarted_model_is_asked_again_what_it_can_do() {
    use crate::chat::{fetch_ctx_size, forget_server, slots_of};
    let r = rig(vec![], true).await;
    let set = |slots, ctx| { r.seen.slots.store(slots, Ordering::SeqCst); r.seen.ctx.store(ctx, Ordering::SeqCst); };
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(slots_of(&r.url, "m"), None);
    set(2, 32_000);
    assert_eq!((fetch_ctx_size(&http, &r.url, "m").await, slots_of(&r.url, "m")), (32_000, Some(2)));
    set(4, 128_000);
    assert_eq!(fetch_ctx_size(&http, &r.url, "m").await, 32_000, "remembered while it is the same");
    forget_server(&r.url[..r.url.len() - 1]); // another address, that starts the same way
    assert_eq!(slots_of(&r.url, "m"), Some(2));
    forget_server(&format!("{}/", r.url));
    assert_eq!((fetch_ctx_size(&http, &r.url, "m").await, slots_of(&r.url, "m")), (128_000, Some(4)));
}
