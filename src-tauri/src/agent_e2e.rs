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
    /// The text, how many times, every how many milliseconds, and how many tokens they were in all
    Bunches(&'static str, u64, u64, u64),
    Call(&'static str, String),
    Say(&'static str),
    /// Thinks this, then says or calls
    Thinks(String, Box<Turn>),
    /// More calls in one message
    Calls(Vec<(&'static str, String)>),
    /// Cut in the middle by the limit of tokens
    Cut(&'static str),
    CutCall(&'static str, String),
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
    /// It is FreeToken: the levels of its model
    pub gears: Mutex<Value>,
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
    let gears = seen.gears.lock().unwrap().clone();
    if !gears.is_null() && !path.ends_with("/completions") {
        let r = if path.ends_with("/v1/cache/status") { reply("200 OK", json!({ "geometry": { "reasoning": { "gears": gears } } })) } else { reply("404 Not Found", json!({ "detail": "Not Found" })) };
        let _ = s.write_all(r.as_bytes()).await;
        return;
    }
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
    if let Turn::Bunches(t, pieces, every, tokens) = turn {
        for i in 0..pieces {
            // the tokens in bunches, as many services send them; when it writes a file they are the arguments of the call
            let _ = s.write_all(chunk(json!({ "content": t }), Value::Null).as_bytes()).await;
            if i + 1 < pieces { tokio::time::sleep(Duration::from_millis(every)).await; }
        }
        let usage = json!({ "choices": [], "usage": { "prompt_tokens": total, "completion_tokens": tokens } });
        let _ = s.write_all((chunk(json!({}), json!("stop")) + &format!("data: {usage}\n\ndata: [DONE]\n\n")).as_bytes()).await;
        seen.leave(n);
        return;
    }
    let (thoughts, turn) = match turn { Turn::Thinks(t, x) => (chunk(json!({ "reasoning_content": t }), Value::Null), *x), x => (String::new(), x) };
    let out = thoughts + &match turn {
        Turn::Thinks(..) | Turn::Bunches(..) => unreachable!(),
        Turn::Calls(l) => l.iter().enumerate().map(|(i, (n, a))| chunk(json!({ "tool_calls": [{ "index": i, "id": "", "function": { "name": n, "arguments": a } }] }), Value::Null)).collect::<String>() + &chunk(json!({}), json!("tool_calls")),
        Turn::CutCall(n, a) => chunk(json!({ "tool_calls": [{ "index": 0, "id": "", "function": { "name": n, "arguments": a } }] }), Value::Null) + &chunk(json!({}), json!("length")),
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
    /// Reasoning level of the requests
    pub level: &'static str,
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
    Rig { url, seen, client, events: Default::default(), root, level: "medium" }
}

impl Rig {
    pub async fn send(&self, history: Vec<WireMessage>, id: &str) -> String {
        self.ask(history, id, true).await
    }
    pub async fn ask(&self, history: Vec<WireMessage>, id: &str, agent: bool) -> String {
        let ev = self.events.clone();
        ev.lock().unwrap().clear();
        let e2 = ev.clone();
        let work = self.client.stream_chat(&self.url, "m", history, self.level, false, agent, self.root.join("ws"), None, 0.5, id.into(), move |e| e2.lock().unwrap().push(e));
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
        Rig { url: self.url.clone(), seen: self.seen.clone(), client, events: Default::default(), root: self.root.clone(), level: self.level }
    }
    fn labels(&self) -> Vec<String> {
        self.events.lock().unwrap().iter().filter_map(|e| e.tool_step.as_ref()).map(|s| s.label.clone()).collect()
    }
    pub fn body(&self, i: usize) -> Value { self.seen.bodies.lock().unwrap()[i].clone() }
}

pub(crate) fn m(role: &str, text: &str, id: &str) -> WireMessage {
    WireMessage { role: role.into(), content: json!(text), id: Some(id.into()), sent: (role == "user").then(|| "2026-12-22 10:00".into()), steps: None, short: vec![] }
}

/// The speed on the screen is of tokens, not of the pieces they come in, and the total is of the whole answer.
#[tokio::test]
async fn the_speed_is_of_tokens_not_of_pieces() {
    // ten pieces a second of 22 tokens each: 220 a second
    let r = rig(vec![Turn::Bunches("la casa sul mare ha una porta rossa e due finestre ", 25, 100, 550), Turn::Bunches("la casa sul mare ha una porta rossa e due finestre ", 25, 100, 550), Turn::Call("write_file", json!({ "path": "a.txt", "content": "uno" }).to_string()), Turn::Say("Fatto.")], true).await;
    let speeds = |r: &Rig| r.events.lock().unwrap().iter().filter(|e| !e.content_delta.is_empty()).filter_map(|e| e.tokens_per_sec).collect::<Vec<f64>>();
    let end = |r: &Rig| r.events.lock().unwrap().iter().rfind(|e| e.done).map(|e| (e.tokens_per_sec, e.written, e.total_tokens)).unwrap();
    r.ask(vec![m("user", "ciao", "u1")], "e2e-pace1", false).await;
    let (speed, written, last) = end(&r);
    assert!((150.0..=230.0).contains(&speed.unwrap()), "{speed:?}");
    assert_eq!((written, last), (Some(550), Some(550)));
    r.ask(vec![m("user", "ancora", "u2")], "e2e-pace2", false).await; // now the weight of this model is known: right also while it writes
    let live = speeds(&r);
    assert!(live.len() > 5 && live.iter().all(|v| (150.0..=240.0).contains(v)), "{live:?}");
    r.send(vec![m("user", "scrivi a.txt", "u3")], "e2e-pace3").await;
    let asked = r.seen.bodies.lock().unwrap().len() as u64 - 2;
    assert!(asked >= 2);
    assert_eq!((end(&r).1, end(&r).2), (Some(7 * asked), Some(7)), "7 for each request");
}

/// The API has too much to do: asked again, without the user seeing an error.
#[tokio::test]
async fn an_api_with_too_much_to_do_is_asked_again() {
    let r = rig(vec![Turn::Refuse(429, "temporarily rate-limited upstream. Please retry shortly"), Turn::Refuse(429, "retry in 2s"), Turn::Say("eccomi")], false).await;
    assert_eq!(r.send(vec![m("user", "ciao", "u1")], "e2e-busy").await, "eccomi");
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 3);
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
    // a step of the agent has what fits in 40 seconds, a chat without it the whole limit of the level
    assert_eq!([&r.body(0)["reasoning_budget_tokens"], &last["reasoning_budget_tokens"]], [1200, 1200]);
    let chat = rig(vec![Turn::Say("Ciao.")], true).await;
    chat.ask(vec![m("user", "ciao", "u1")], "e2e-a0", false).await;
    assert_eq!(chat.body(0)["reasoning_budget_tokens"], 3072);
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
    assert!(b["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().contains("not valid JSON"));
}

fn thinks(t: impl Into<String>, then: Turn) -> Turn {
    Turn::Thinks(t.into(), Box::new(then))
}
fn call(name: &'static str, args: Value) -> Turn {
    Turn::Call(name, args.to_string())
}
fn messages(b: &Value) -> Vec<Value> {
    b["messages"].as_array().unwrap().clone()
}

/// What the model thought at each step is in front of it at the next one, and at the next message too; another model
/// does not get it.
#[tokio::test]
async fn the_model_keeps_its_thoughts() {
    let mut r = rig(vec![
        thinks("Prima scrivo il file.", call("write_file", json!({ "path": "a.txt", "content": "uno" }))),
        thinks("Ora lo rileggo.", call("read_file", json!({ "path": "a.txt" }))),
        thinks("È giusto.", Turn::Say("Scritto.")),
        thinks("Un saluto.", Turn::Say("Ciao.")),
        Turn::Say("Fine."),
        Turn::Say("Altro."),
    ], true).await;
    r.level = "max";
    let mut h = vec![m("user", "scrivi a.txt", "u1")];
    r.send(h.clone(), "e2e-t1").await;
    let thoughts = |b: &Value| messages(b).iter().filter(|m| m["role"] == "assistant").map(|m| m["reasoning_content"].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>();
    assert_eq!(thoughts(&r.body(2)), ["Prima scrivo il file.", "Ora lo rileggo."]);
    let last = messages(&r.body(2));
    assert!(last[1..].iter().filter(|m| m["role"] == "user").count() == 1, "the turn is one: {last:?}");
    // the call goes back exactly as the model wrote it, in its order
    assert_eq!(last[2]["tool_calls"][0]["function"]["arguments"], r#"{"path":"a.txt","content":"uno"}"#);

    h.extend([m("assistant", "Scritto.", "e2e-t1"), m("user", "ciao", "u2")]);
    r.send(h.clone(), "e2e-t2").await;
    assert_eq!(thoughts(&r.body(3)), ["Prima scrivo il file.", "Ora lo rileggo.", "È giusto."]);
    assert_eq!(messages(&r.body(3))[..last.len()], last[..], "all of it is in the cache");
    // an answer without steps too
    h.extend([m("assistant", "Ciao.", "e2e-t2"), m("user", "fine", "u3")]);
    r.send(h.clone(), "e2e-t3").await;
    assert_eq!(thoughts(&r.body(4)).last().unwrap(), "Un saluto.");
    // the same chat with another model
    let e = r.events.clone();
    r.client.stream_chat(&r.url, "altro", h, "max", false, true, r.root.join("ws"), None, None, "e2e-t4".into(), move |x| e.lock().unwrap().push(x)).await;
    assert!(thoughts(&r.body(5)).iter().all(|t| t == "-"), "{:?}", thoughts(&r.body(5)));
    assert!(r.body(5).get("temperature").is_none() && r.body(4)["temperature"] == 0.5, "without a choice the server uses the one of the model");
}

/// The limit of length is not the end: the text goes on from where it was, and at the next message it is one answer.
#[tokio::test]
async fn an_answer_cut_by_the_limit_goes_on() {
    let r = rig(vec![Turn::Cut("La prima parte e "), Turn::Cut("la seconda"), Turn::Say(", poi la fine."), Turn::Say("ok")], true).await;
    let h = vec![m("user", "racconta", "u1")];
    let all = "La prima parte e la seconda, poi la fine.";
    assert_eq!(r.send(h.clone(), "e2e-g1").await, all);
    let b = messages(&r.body(2));
    assert_eq!((b[2]["content"].as_str(), b[4]["content"].as_str()), (Some("La prima parte e "), Some("la seconda")));
    assert!(b[5]["content"].as_str().unwrap().contains("exactly from where it stopped"));
    r.send(vec![h[0].clone(), m("assistant", all, "e2e-g1"), m("user", "e poi?", "u2")], "e2e-g2").await;
    let b = messages(&r.body(3));
    assert_eq!((b.len(), b[2]["content"].as_str()), (4, Some(all)));
    // sent back to check: the answer is the new one, not the two together
    let r = rig(vec![call("write_file", json!({ "path": "a.txt", "content": "x" })), Turn::Cut("Prima "), Turn::Say("versione."), call("read_file", json!({ "path": "a.txt" })), Turn::Say("Versione controllata.")], true).await;
    assert_eq!(r.send(vec![m("user", "scrivi", "u1")], "e2e-g4").await, "Versione controllata.");
    // in a chat without tools too
    let r = rig(vec![Turn::Cut("uno "), Turn::Say("due")], true).await;
    assert_eq!(r.ask(vec![m("user", "conta", "u1")], "e2e-g3", false).await, "uno due");
}

/// On the user's own GPU the thoughts of the steps before go back only at the highest levels; the ones stopped by the
/// limit of the step always.
#[tokio::test]
async fn below_the_top_level_only_stopped_thoughts_go_back() {
    let r = rig(vec![
        thinks("Vediamo.", call("write_file", json!({ "path": "a.txt", "content": "x" }))),
        thinks(format!("{}\nQuindi scelgo la seconda strada. So, I have thought enough for this step. What is not sure yet I check with a tool instead of going on in my head: now I act.", "Un giro di pensieri.\n".repeat(200)), call("read_file", json!({ "path": "a.txt" }))),
        thinks("Bene.", Turn::Say("Fatto.")),
        Turn::Say("Ciao."),
    ], true).await;
    r.send(vec![m("user", "x", "u1")], "e2e-l1").await;
    let thoughts = |b: &Value| messages(b).iter().filter(|m| m["role"] == "assistant").map(|m| m["reasoning_content"].as_str().unwrap_or("-").to_string()).collect::<Vec<_>>();
    let t = thoughts(&r.body(2));
    // where it had arrived, not the whole way
    assert!(t[0] == "-" && t[1].starts_with("[…] Un giro di pensieri.\n") && t[1].contains("Quindi scelgo la seconda strada.") && t[1].len() < 1000, "{t:?}");
    // the next message starts with what the server has in its cache
    r.send(vec![m("user", "x", "u1"), m("assistant", "Fatto.", "e2e-l1"), m("user", "ciao", "u2")], "e2e-l2").await;
    assert_eq!(thoughts(&r.body(3)), ["-", &t[1], "-"]);
    let before = messages(&r.body(2));
    assert_eq!(messages(&r.body(3))[..before.len()], before[..]);
}

/// The request names a file, the model makes it with another name (small models translate them): it is told, once.
#[tokio::test]
async fn a_file_named_in_the_request_has_to_be_there() {
    let r = rig(vec![
        call("write_file", json!({ "path": "response.json", "content": "{}" })),
        call("read_file", json!({ "path": "response.json" })),
        Turn::Say("Fatto."),
        call("write_file", json!({ "path": "risposta.json", "content": "{}" })),
        call("read_file", json!({ "path": "risposta.json" })),
        Turn::Say("Fatto davvero."),
    ], true).await;
    let ask = "Con Node.js leggi https://example.org/dati.csv, example.org/altri.csv e l'allegato note.txt, poi scrivi il totale in «risposta.json».\n\n--- File: note.txt ---\nuno";
    assert_eq!(r.send(vec![m("user", ask, "u1")], "e2e-n1").await, "Fatto davvero.");
    let last = r.body(3)["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
    assert!(last.starts_with("[App] The request names `risposta.json`,"), "{last}");
    // a file that was there and has been taken away, one in another folder, a question: nothing to say
    std::fs::write(r.root.join("ws/vecchio.txt"), "x").unwrap();
    assert_eq!(crate::harness::named_and_missing(&r.root.join("ws"), "sposta vecchio.txt, crea conti/nuovo.txt e nuovo.txt. Vue.js? v1.2.txt"), ["conti/nuovo.txt", "nuovo.txt", "v1.2.txt"]);
    std::fs::create_dir_all(r.root.join("ws/altrove")).unwrap();
    std::fs::write(r.root.join("ws/altrove/Nuovo.txt"), "x").unwrap();
    assert_eq!(crate::harness::nowhere(&r.root.join("ws"), vec!["conti/nuovo.txt".into(), "nuovo.txt".into(), "manca.md".into()]), ["manca.md"]);
}

/// A server that does not know the thoughts in the messages: they are taken out, and not sent to it again.
#[tokio::test]
async fn a_server_that_refuses_the_thoughts() {
    let mut r = rig(vec![
        thinks("Vediamo.", call("write_file", json!({ "path": "a.txt", "content": "x" }))),
        Turn::Refuse(422, "messages.2.reasoning_content: Extra inputs are not permitted"),
        thinks("Bene.", call("read_file", json!({ "path": "a.txt" }))),
        Turn::Say("Fatto."),
    ], true).await;
    r.level = "max";
    assert_eq!(r.send(vec![m("user", "x", "u1")], "e2e-r1").await, "Fatto.");
    let has = |i: usize| r.body(i)["messages"].to_string().contains("reasoning_content");
    assert_eq!((has(1), has(2), has(3)), (true, false, false));
    assert!(r.body(3)["tools"].is_array());
}

/// Thoughts up to the limit, an empty message, a call cut in the middle: none of them closes the work.
#[tokio::test]
async fn a_stumble_does_not_end_the_work() {
    let r = rig(vec![
        call("write_file", json!({ "path": "a.txt", "content": "uno" })),
        Turn::Think,
        Turn::CutCall("write_file", json!({ "path": "b.txt", "content": "taglia" }).to_string()),
        Turn::Say(""),
        call("write_file", json!({ "path": "b.txt", "content": "intero" })),
        call("read_file", json!({ "path": "b.txt" })),
        Turn::Say("Fatti tutti e due."),
    ], true).await;
    assert_eq!(r.send(vec![m("user", "due file", "u1")], "e2e-s1").await, "Fatti tutti e due.");
    assert_eq!(std::fs::read_to_string(r.root.join("ws/b.txt")).unwrap(), "intero");
    let last = |i: usize| last_text(&r.body(i));
    assert!(last(2).contains("still thinking") && last(2).contains("penso e ripenso") && last(2).starts_with("File salvato"), "{}", last(2));
    assert!(last(3).contains("length limit") && last(4).contains("was empty"), "{} | {}", last(3), last(4));
    let b = messages(&r.body(6));
    assert_eq!(b.iter().filter(|m| m["role"] == "user").count(), 1, "nothing was put in the middle of the turn");
    assert_eq!(r.body(6)["tools"], r.body(0)["tools"]);
}

/// Names and arguments learned in other harnesses work, and the model is told the right ones.
#[cfg(any(target_os = "linux", windows))]
#[tokio::test]
async fn calls_of_other_harnesses_are_understood() {
    let r = rig(vec![
        Turn::Calls(vec![("Write", json!({ "file_path": "x.txt", "content": "uno\ndue\ntre" }).to_string()), ("bash", json!({ "command": "echo ciao" }).to_string())]),
        Turn::Calls(vec![("Read", json!({ "file_path": "x.txt", "offset": "2", "limit": 1 }).to_string()), ("volare", "{}".into())]),
        Turn::Say("ok"),
    ], true).await;
    r.send(vec![m("user", "x", "u1")], "e2e-h1").await;
    let b = messages(&r.body(2));
    let said: Vec<&str> = b.iter().filter(|m| m["role"] == "tool").map(|m| m["content"].as_str().unwrap()).collect();
    assert!(said[0].contains("`write_file`") && said[1].contains("Exit code: 0") && said[1].contains("ciao"), "{said:?}");
    assert!(said[2].contains("    2 | due") && !said[2].contains("tre"), "{}", said[2]);
    assert!(said[3].contains("no tool `volare`") && said[3].contains("run_shell"), "{}", said[3]);
    assert_eq!(b[2]["tool_calls"][1]["function"]["name"], "run_shell", "the right name stays in the conversation");
    let ids: std::collections::HashSet<&str> = b.iter().filter_map(|m| m["tool_call_id"].as_str()).collect();
    assert_eq!(ids.len(), 4);
}

/// A file nobody has read is not replaced at the first try; a mistake in the syntax comes back at once.
#[tokio::test]
async fn writing_is_careful() {
    let r = rig(vec![
        call("write_file", json!({ "path": "dell-utente.json", "content": "{}" })),
        call("read_file", json!({ "path": "dell-utente.json" })),
        call("write_file", json!({ "path": "dell-utente.json", "content": "{\"a\": 1,}" })),
        call("edit_file", json!({ "path": "dell-utente.json", "old_string": ",}", "new_string": "}" })),
        Turn::Say("Fatto."),
    ], true).await;
    let f = r.root.join("ws/dell-utente.json");
    std::fs::write(&f, "{\n\"mio\": true\n}\n").unwrap();
    r.send(vec![m("user", "cambia", "u1")], "e2e-w1").await;
    assert!(last_text(&r.body(1)).contains("esiste già (4 righe)"), "{}", last_text(&r.body(1)));
    assert!(last_text(&r.body(3)).contains("errore di sintassi") && last_text(&r.body(3)).contains("line 1 column 9"), "{}", last_text(&r.body(3)));
    assert!(!last_text(&r.body(4)).contains("sintassi"));
    assert_eq!(std::fs::read_to_string(f).unwrap(), "{\"a\": 1}");
    // the change was not checked after: one word about it
    assert!(last_text(&r.body(5)).contains("Nothing was checked after your last change"));
    // seen in the list of the folder only, and then printed by a command that does not name it
    let r = rig(vec![
        call("list_files", json!({ "path": "." })),
        call("write_file", json!({ "path": "uno.md", "content": "nuovo" })),
        #[cfg(target_os = "linux")]
        call("run_shell", json!({ "command": "for f in d*.md; do echo \"== $f\"; cat \"$f\"; done" })),
        #[cfg(not(target_os = "linux"))]
        call("read_file", json!({ "path": "due.md" })),
        call("write_file", json!({ "path": "due.md", "content": "nuovo" })),
        call("read_file", json!({ "path": "due.md" })),
        Turn::Say("Fatto."),
    ], true).await;
    for n in ["uno.md", "due.md"] { std::fs::write(r.root.join("ws").join(n), "mio\n").unwrap(); }
    r.send(vec![m("user", "cambia", "u1")], "e2e-w2").await;
    assert!(last_text(&r.body(2)).contains("esiste già"), "{}", last_text(&r.body(2)));
    assert!(last_text(&r.body(4)).starts_with("File salvato"), "{}", last_text(&r.body(4)));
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

/// An API that refuses a level: what the model takes is learned from its words, used at once and remembered. The provider is
/// one that nobody knows, so at first the three usual levels are tried.
#[tokio::test]
async fn a_refused_level_teaches_the_ones_of_the_model() {
    let dir = std::env::temp_dir().join(format!("daemon-providers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::providers::init(&dir);
    for (n, (why, wanted, sent, menu)) in [
        ("Unsupported value: 'low' is not supported with the 'm' model. Supported values are: 'medium', 'high', and 'xhigh'.", "low", [Some("low"), Some("medium"), Some("medium")], "medium high xhigh"),
        ("`reasoning_effort` must be one of `low`, `medium`, or `high`", "off", [Some("none"), Some("low"), Some("low")], "low medium high"),
        ("Unrecognized request argument supplied: reasoning_effort", "high", [Some("high"), None, None], ""),
    ].into_iter().enumerate() {
        let mut r = rig(vec![Turn::Refuse(400, why), Turn::Say("uno"), Turn::Say("due")], false).await;
        r.level = wanted;
        let id = format!("p{n}");
        crate::providers::providers_put(json!({ "id": id, "name": "prova", "base": r.url, "key": "k", "models": ["m"] })).await.unwrap();
        assert_eq!(r.ask(vec![m("user", "ciao", "u1")], "e2e-l1", false).await, "uno");
        assert_eq!(r.ask(vec![m("user", "ciao", "u1")], "e2e-l2", false).await, "due");
        assert_eq!([0, 1, 2].map(|i| r.body(i)["reasoning_effort"].as_str().map(String::from)), sent.map(|s| s.map(String::from)), "{why}");
        assert!(r.body(0).get("chat_template_kwargs").is_none() && r.body(0).get("reasoning_budget_tokens").is_none());
        // and the menu of the chat shows them
        let seen = crate::providers::providers_get().await.unwrap();
        let p = seen["providers"].as_array().unwrap().iter().find(|p| p["id"] == id.as_str()).unwrap().clone();
        assert_eq!((p["think"]["m"].as_str(), p.get("learned"), p.get("key")), (Some(menu), None, None));
    }
}

/// The pictures go to the API models that look at them. Where the provider says nothing they are tried: one that refuses
/// them goes on with the words, in the same answer, and is not sent any more.
#[tokio::test]
async fn pictures_go_to_the_api_models_that_see() {
    use base64::Engine;
    let dir = std::env::temp_dir().join(format!("daemon-providers-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    crate::providers::init(&dir);
    let dot = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==").unwrap();
    let look = || Turn::Call("read_file", json!({ "path": "foto.png" }).to_string());
    for (n, (says, turns, pictures, known)) in [
        (Some(true), vec![look(), Turn::Say("fatto")], vec![0, 1], Some(true)),
        (None, vec![look(), Turn::Say("fatto")], vec![0, 1], None),
        (Some(false), vec![look(), Turn::Say("fatto")], vec![0, 0], Some(false)),
        // said clearly: also against its own list
        (None, vec![look(), Turn::Refuse(404, "No endpoints found that support image input"), look(), Turn::Say("fatto")], vec![0, 1, 0, 0], Some(false)),
        (Some(true), vec![look(), Turn::Refuse(400, "content type 'image_url' is not supported by this model"), Turn::Say("fatto")], vec![0, 1, 0], Some(false)),
        // not clear: without the picture it works, so it was that; where the list says that it sees, nothing is learned
        (None, vec![look(), Turn::Refuse(400, "invalid request"), Turn::Say("fatto")], vec![0, 1, 0], Some(false)),
        (Some(true), vec![look(), Turn::Refuse(400, "invalid request"), Turn::Say("fatto")], vec![0, 1, 0], Some(true)),
    ].into_iter().enumerate() {
        let r = rig(turns, false).await;
        std::fs::write(r.root.join("ws/foto.png"), &dot).unwrap();
        crate::providers::providers_put(json!({ "id": format!("s{n}"), "name": "prova", "base": r.url, "key": "k", "models": ["m"] })).await.unwrap();
        let list = crate::providers::look::Look { names: vec!["m".into()], sees: says.map(|s| ("m".to_string(), json!(s))).into_iter().collect(), ..Default::default() };
        crate::providers::remember(&format!("s{n}"), Some(&list), None, false).unwrap();
        assert_eq!(r.send(vec![m("user", "guarda foto.png", "u1")], &format!("e2e-see-{n}")).await, "fatto", "case {n}");
        let sent: Vec<usize> = r.seen.bodies.lock().unwrap().iter().map(|b| b["messages"].as_array().unwrap().iter().filter(|x| x["content"].as_array().is_some_and(|c| c.iter().any(|p| p["type"] == "image_url"))).count()).collect();
        assert_eq!(sent, pictures, "case {n}");
        assert_eq!(crate::providers::sees(&r.url, "m"), known, "case {n}");
        let end = r.body(sent.len() - 1)["messages"].to_string();
        assert_eq!(end.contains("does not see pictures") || end.contains("non si possono guardare"), pictures.last() == Some(&0), "a model that does not see is told so: case {n}");
    }
}

/// FreeToken obeys the level only when nothing else about thinking is in the request.
#[tokio::test]
async fn freetoken_gets_the_level_alone() {
    for (wanted, sent) in [("medium", "high"), ("max", "max"), ("off", "none")] {
        let mut r = rig(vec![Turn::Say("ok")], false).await;
        *r.seen.gears.lock().unwrap() = json!(["off", "low", "high", "max"]);
        r.level = wanted;
        assert_eq!(r.ask(vec![m("user", "ciao", "u1")], "e2e-ft", false).await, "ok");
        let b = r.body(0);
        assert_eq!(b["reasoning_effort"], sent);
        assert!(["chat_template_kwargs", "reasoning_budget_tokens", "reasoning_budget_message", "reasoning_control"].iter().all(|k| b.get(k).is_none()), "{b}");
        let (t, limits) = r.client.choices(&r.url, "m").await.unwrap();
        assert_eq!((t.text().as_str(), limits), ("low high max none", false));
    }
}

/// Two helpers without credit at the same time: their work does not go from one to the other, it goes to the one that leads.
#[tokio::test]
async fn the_work_of_two_that_cannot_goes_to_the_leader() {
    use crate::chat::team::Helper;
    let jobs = json!({ "tasks": [{ "role": "uno", "task": "scrivi", "helper": "Alfa" }, { "role": "due", "task": "leggi", "helper": "Beta" }] }).to_string();
    let r = rig(vec![Turn::Call("run_subagents", jobs), Turn::Refuse(401, "no key"), Turn::Refuse(401, "no key"), Turn::Say("fatto dal capo"), Turn::Say("fatto dal capo"), Turn::Say("Tutto pronto.")], true).await;
    let team = ["Alfa", "Beta"].map(|n| Helper { name: n.into(), url: r.url.clone(), alias: n.to_lowercase(), about: "x".into(), places: 1 }).to_vec();
    r.client.set_options(ChatOptions { team, data_dir: Some(r.root.join("data")), ..Default::default() });
    assert_eq!(r.send(vec![m("user", "dividi il lavoro", "u1")], "e2e-squadra").await, "Tutto pronto.");
    let mut models: Vec<String> = r.seen.bodies.lock().unwrap().iter().map(|b| b["model"].as_str().unwrap().to_string()).collect();
    models[1..3].sort();
    assert_eq!(models, ["m", "alfa", "beta", "m", "m", "m"]);
}

/// With a goal it does not stop at the first "done": it is sent back to prove it, and the line about the goal is not for the user.
#[tokio::test]
async fn a_goal_is_reached_or_it_goes_on() {
    let write = json!({ "path": "a.txt", "content": "uno" }).to_string();
    let r = rig(vec![Turn::Say("Fatto."), Turn::Call("write_file", write), Turn::Say("Ora ho fatto."), Turn::Say("Il file c'è.\n\nGOAL: REACHED")], true).await;
    r.client.set_options(ChatOptions { goal: "a.txt dice uno".into(), data_dir: Some(r.root.join("data")), ..Default::default() });
    assert_eq!(r.send(vec![m("user", "comincia", "u1")], "e2e-goal").await, "Il file c'è.");
    let b = r.body(1).to_string();
    assert!(b.contains("a.txt dice uno") && b.contains("GOAL: REACHED"), "{b}");
    // who only repeats the same is not asked for ever
    let r = rig((0..9).map(|_| Turn::Say("Ho finito.")).collect(), true).await;
    r.client.set_options(ChatOptions { goal: "x".into(), data_dir: Some(r.root.join("data")), ..Default::default() });
    assert_eq!(r.send(vec![m("user", "vai", "u1")], "e2e-goal2").await, "Ho finito.");
    assert_eq!(r.seen.bodies.lock().unwrap().len(), 3);
}
