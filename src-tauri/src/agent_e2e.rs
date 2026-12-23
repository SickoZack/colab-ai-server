//! The whole agent loop against a scripted model server: what is sent at each request, commands, Stop,
//! "Rispondi subito".
use crate::chat::{ChatDeltaEvent, ChatOptions, LlmChatClient, WireMessage};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// One scripted answer of the model.
#[derive(Clone)]
enum Turn {
    Call(&'static str, String),
    Say(&'static str),
    /// Thinks until told to stop (`/control`), then says this
    ThinkUntilTold(&'static str),
}

#[derive(Default)]
struct Seen {
    bodies: Mutex<Vec<Value>>,
    controls: Mutex<Vec<Value>>,
    told: AtomicBool,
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
        let _ = s.write_all(reply("200 OK", json!({ "default_generation_settings": { "n_ctx": 100_000 } })).as_bytes()).await;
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
    let n = { let mut b = seen.bodies.lock().unwrap(); b.push(body); b.len() as u64 };
    let (total, cached) = (900 + n * 100, if n == 1 { 0 } else { 800 + n * 100 });
    let turn = { let mut t = turns.lock().unwrap(); if t.is_empty() { Turn::Say("(fine)") } else { t.remove(0) } };
    let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await;
    let _ = s.write_all(format!("data: {}\n\n", json!({ "choices": [], "prompt_progress": { "total": total, "cache": cached, "processed": 0 } })).as_bytes()).await;
    let out = match turn {
        Turn::Say(t) => chunk(json!({ "content": t }), Value::Null) + &chunk(json!({}), json!("stop")),
        Turn::Call(n, a) => chunk(json!({ "tool_calls": [{ "index": 0, "id": "", "function": { "name": n, "arguments": a.replace("JOB", &job) } }] }), Value::Null) + &chunk(json!({}), json!("tool_calls")),
        Turn::ThinkUntilTold(t) => {
            while !seen.told.load(Ordering::SeqCst) {
                if s.write_all(chunk(json!({ "reasoning_content": "mmh " }), Value::Null).as_bytes()).await.is_err() { return; }
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
            chunk(json!({ "content": t }), Value::Null) + &chunk(json!({}), json!("stop"))
        }
    };
    let usage = format!("data: {}\n\n", json!({ "choices": [], "usage": { "prompt_tokens": total, "completion_tokens": 7, "prompt_tokens_details": { "cached_tokens": cached } } }));
    let _ = s.write_all((out + &usage + "data: [DONE]\n\n").as_bytes()).await;
}

struct Rig {
    url: String,
    seen: Arc<Seen>,
    client: Arc<LlmChatClient>,
    events: Arc<Mutex<Vec<ChatDeltaEvent>>>,
    root: PathBuf,
}

async fn rig(turns: Vec<Turn>, control: bool) -> Rig {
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
    async fn send(&self, history: Vec<WireMessage>, id: &str) -> String {
        let ev = self.events.clone();
        ev.lock().unwrap().clear();
        let e2 = ev.clone();
        self.client.stream_chat(&self.url, "m", history, "medium", false, true, self.root.join("ws"), None, 0.5, id.into(), move |e| e2.lock().unwrap().push(e)).await;
        let mut st = crate::chat::ChatStreamState::start(id);
        for e in ev.lock().unwrap().iter() { st.apply(e); }
        assert!(st.done, "the answer ended");
        st.content
    }
    fn body(&self, i: usize) -> Value { self.seen.bodies.lock().unwrap()[i].clone() }
}

fn m(role: &str, text: &str, id: &str) -> WireMessage {
    WireMessage { role: role.into(), content: json!(text), id: Some(id.into()), sent: (role == "user").then(|| "2026-12-22 10:00".into()), steps: None }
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
    r.send(vec![m("user", "avvia", "u1"), m("assistant", "", "e2e-e1"), m("user", "allora?", "u2")], "e2e-e2").await;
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
