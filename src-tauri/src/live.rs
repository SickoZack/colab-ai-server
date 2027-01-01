//! The chats at work on one device of the user, live on the others: what the answer says, the steps, the questions. A Stop,
//! a yes or a message written there comes back here. It goes through small private files in the user's Drive, like the
//! chats (sync.rs): no door is opened on the computer, and it works from any network. A file is there only while there is
//! something to follow.
use crate::chat::ChatStreamState;
use crate::{sync, AppController};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};

/// What the device `<id>` is doing.
pub const NOW: &str = "daemon-live-";
/// What another device asks to the device `<id>`.
pub const ASK: &str = "daemon-do-";
/// Between two versions of the file, while something is written.
const PACE: Duration = Duration::from_millis(2300);
/// With nothing new to say, it still says that it is there.
const ALIVE: Duration = Duration::from_secs(25);
/// Where the bot lives, when nothing is going on: how often it looks for what the user has written elsewhere.
const LISTEN: Duration = Duration::from_secs(5);
/// Not heard for so long (closed all at once, no network): it is not at work any more.
const LOST_MS: i64 = 80_000;
/// A request older than this is not done any more.
const LATE_MS: i64 = 120_000;

/// A chat given to this device to work on (`start`): the app there may be opened some minutes later.
const LATE_START_MS: i64 = 600_000;
/// A computer with nothing at work: how often it looks for a chat given to it.
const EAR: Duration = Duration::from_secs(8);

/// The same, while somebody is reading the chat on another device.
const PACE_SEEN: Duration = Duration::from_millis(1000);
/// Who reads says so every now and then ("watch"): for this long it is believed.
const SEEN_FOR: Duration = Duration::from_secs(40);
/// Letters of the details of the steps that travel, from the last step back; the older ones only say what they were.
const DETAILS: usize = 32_000;

/// The chats of this device are shared with the others (the switch of the settings).
static SHARED: AtomicBool = AtomicBool::new(true);
/// What happens here has reached Drive: the other devices see it.
static HEARD: AtomicBool = AtomicBool::new(false);
static SEEN: Mutex<Option<Instant>> = Mutex::new(None);
/// Since when each open question waits, in milliseconds of the clock.
static SINCE: Mutex<Vec<(String, i64)>> = Mutex::new(Vec::new());

/// How long a question of the agent waits. A phone asleep looks every few minutes, or every quarter of an hour.
pub fn patience() -> Duration {
    Duration::from_secs(if SHARED.load(Ordering::SeqCst) && HEARD.load(Ordering::SeqCst) { 25 * 60 } else { 10 * 60 })
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The name of this device among the ones of the user: made once, it says nothing of who or what it is.
fn me(ctrl: &AppController) -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| device(&ctrl.data_dir))
}

pub fn device(dir: &std::path::Path) -> String {
    let p = dir.join("device_id.txt");
    if let Some(id) = std::fs::read_to_string(&p).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 8 && s.chars().all(|c| c.is_ascii_alphanumeric())) {
        return id;
    }
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let _ = std::fs::write(p, &id);
    id
}

fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) { Some((i, _)) => format!("{}…", &s[..i]), None => s.to_string() }
}

/// The answer as it travels: whole text, last thoughts, the details of the last steps only.
fn short(state: &ChatStreamState) -> Value {
    let mut v = serde_json::to_value(state).unwrap_or_default();
    let thoughts = state.reasoning.chars().count();
    if thoughts > 5000 { v["reasoning"] = json!(format!("…{}", state.reasoning.chars().skip(thoughts - 5000).collect::<String>())); }
    let mut left = DETAILS;
    for st in v["toolSteps"].as_array_mut().into_iter().flatten().rev() {
        // a question, a permission and the list of the steps are read whole
        let whole = st["kind"] == "todo" || st["kind"] == "agent" || st["done"] == false && (st["kind"] == "approval" || st["kind"] == "question");
        if let Some(d) = st["detail"].as_str().filter(|_| !whole).map(|d| cut(d, left.clamp(160, 6000))) { left = left.saturating_sub(d.chars().count()); st["detail"] = json!(d); }
    }
    // what it wrote between a step and the next, and its thoughts where they came
    let mut thoughts = 12_000usize;
    let mut line: Vec<Value> = state.line.all().iter().rev().map(|x| {
        let mut x = x.clone();
        if x["t"] == "think" {
            // of a long one the end: it is what it is thinking now
            let (t, most) = (x["text"].as_str().unwrap_or(""), thoughts.clamp(200, 5000));
            let n = t.chars().count();
            let t = if n > most { format!("…{}", t.chars().skip(n - most).collect::<String>()) } else { t.to_string() };
            thoughts = thoughts.saturating_sub(t.chars().count());
            x["text"] = json!(t);
        }
        x
    }).collect();
    line.reverse();
    v["timeline"] = json!(line);
    for s in v["sources"].as_array_mut().into_iter().flatten() {
        if let Some(o) = s.as_object_mut() { o.retain(|k, _| matches!(k.as_str(), "title" | "url" | "domain")); }
    }
    v
}

/// The chat of an answer, for who does not have its last message yet: from the last thing the user wrote on, without
/// pictures and attachments. `before` = how many messages come first.
fn tail(chat: &Value, message: &str) -> Option<Value> {
    let all = chat["messages"].as_array()?;
    let list: Vec<&Value> = all.iter().take_while(|m| m["id"] != message).collect();
    let from = list.iter().rposition(|m| m["role"] == "user")?;
    let some: Vec<Value> = list[from..].iter().map(|m| json!({ "id": m["id"], "role": m["role"], "content": cut(m["content"].as_str().unwrap_or(""), 20_000), "images": [], "files": [], "reasoning": "" })).collect();
    Some(json!({ "id": chat["id"], "title": chat["title"], "updatedAt": chat["updatedAt"], "before": from, "messages": some }))
}

/// What this device says of itself. `known`: the chats already read from the disk, by answer.
fn report(ctrl: &AppController, known: &mut HashMap<String, Value>) -> Vec<Value> {
    let runs = ctrl.runs.list();
    let states = ctrl.runs.states();
    // the ones at work, and the ones followed until now that have just ended
    let mut now: Vec<(String, bool)> = runs.iter().filter(|r| !r.message.is_empty()).map(|r| (r.message.clone(), r.waiting)).collect();
    now.extend(known.keys().filter(|m| !runs.iter().any(|r| r.message == **m)).map(|m| (m.clone(), false)).collect::<Vec<_>>());
    let of_bot = |id: &str| json!({ "id": id, "title": "Bot", "updatedAt": 0, "before": 0, "messages": [] }); // its chat travels by itself (bot/link.rs)
    for r in runs.iter().filter(|r| crate::bot::is_chat(&r.chat) && !r.message.is_empty()) { known.entry(r.message.clone()).or_insert_with(|| of_bot(&r.chat)); }
    if let Some(new) = Some(runs.iter().filter(|r| !r.message.is_empty() && !known.contains_key(&r.message)).collect::<Vec<_>>()).filter(|l| !l.is_empty()) {
        let saved = crate::storage::read_list(&ctrl.data_dir.join("chats_store.json"));
        for r in new {
            if let Some(t) = saved.iter().find(|c| c["id"] == r.chat.as_str()).and_then(|c| tail(c, &r.message)) { known.insert(r.message.clone(), t); }
        }
    }
    now.into_iter().filter_map(|(m, waiting)| {
        let state = states.iter().rfind(|s| s.message_id == m)?;
        let asked: serde_json::Map<String, Value> = open_questions(&state.tool_steps).map(|(id, _, _)| (id.to_string(), json!(since(id)))).collect();
        Some(json!({ "chat": known.get(&m)?, "state": short(state), "waiting": waiting, "asked": asked }))
    }).collect()
}

/// The questions and the permissions an answer waits for: (id, what comes after it, the step).
fn open_questions(steps: &[crate::chat::ToolStep]) -> impl Iterator<Item = (&str, &str, &crate::chat::ToolStep)> {
    steps.iter().filter(|s| !s.done && (s.kind == "approval" || s.kind == "question")).filter_map(|s| s.detail.as_deref()?.split_once('\u{1}').map(|(id, more)| (id, more, s)))
}

fn since(id: &str) -> i64 {
    let mut l = lock(&SINCE);
    if let Some(x) = l.iter().find(|x| x.0 == id) { return x.1; }
    let now = chrono::Utc::now().timestamp_millis();
    if l.len() > 40 { l.remove(0); }
    l.push((id.to_string(), now));
    now
}

/// With the user in front of the window where the question is, the phone waits a little before it rings.
const AT_THE_DESK: i64 = 45_000;

/// The chats at work on the other devices, for a phone with the app closed: is there any, and the questions to show here.
/// None = Drive did not answer: nothing is known, and what is shown stays.
pub async fn elsewhere(ctrl: &AppController, (token, qp): &(String, String)) -> Option<(bool, Vec<Value>)> {
    let mut out = (false, vec![]);
    let l = sync::find(token, Some(qp), &format!("name contains '{NOW}'")).await.ok()?;
    for f in l.iter().filter(|f| f.name.starts_with(NOW) && f.name[NOW.len()..] != *me(ctrl) && f.age_ms < LOST_MS) {
        let v = sync::download(token, Some(qp), &f.id).await.ok()?;
        let (busy, asks) = questions_of(&v, chrono::Utc::now().timestamp_millis());
        out.0 |= busy;
        out.1.extend(asks);
    }
    Some(out)
}

/// What a device says of itself → is a chat (not the bot, that has its own way) at work there, and what its agent asks.
fn questions_of(v: &Value, now: i64) -> (bool, Vec<Value>) {
    let (mut busy, mut asks) = (false, vec![]);
    for c in v["chats"].as_array().into_iter().flatten().filter(|c| c["state"]["done"] == false) {
        let Some(chat) = c["chat"]["id"].as_str().filter(|id| !crate::bot::is_chat(id)) else { continue };
        busy = true;
        let steps: Vec<crate::chat::ToolStep> = serde_json::from_value(c["state"]["toolSteps"].clone()).unwrap_or_default();
        for (id, more, s) in open_questions(&steps) {
            if v["front"] == true && c["asked"][id].as_i64().is_some_and(|t| now - t < AT_THE_DESK) { continue; }
            let mut q = json!({ "id": id, "chat": chat, "label": s.label, "device": v["device"], "open": format!("chat:{chat}") });
            if s.kind == "question" { q["choices"] = serde_json::from_str::<Value>(more).ok().filter(Value::is_array).unwrap_or(json!([])); }
            asks.push(q);
        }
    }
    (busy, asks)
}

/// Follows the work of this device for as long as the app is open. Where the bot lives it is always there: the others know
/// that it is on, and give it what the user writes.
pub fn start(ctrl: Arc<AppController>, app: Option<AppHandle>) {
    SHARED.store(shared(&ctrl.data_dir), Ordering::SeqCst);
    tauri::async_runtime::spawn(async move {
        let mut known: HashMap<String, Value> = HashMap::new();
        let (mut file, mut said, mut at, mut quiet, mut ear) = (None::<String>, String::new(), Instant::now(), None::<Instant>, None::<Instant>);
        loop {
            let at_work = ctrl.runs.list();
            let shared = SHARED.load(Ordering::SeqCst);
            let busy = shared && !at_work.is_empty();
            let home = shared && !cfg!(target_os = "android") && crate::bot::settings(&ctrl.data_dir).on && crate::bot::is_home(&ctrl.data_dir);
            if !busy && !home && file.is_none() {
                known.clear();
                // a phone listens only while its page is on the screen (`sync_look`): the battery is not ours
                if shared && app.is_some() && !cfg!(target_os = "android") && ear.is_none_or(|t| t.elapsed() > EAR) {
                    ear = Some(Instant::now());
                    if let Some(a) = sync::ready_access(&ctrl).await { hear(&ctrl, app.as_ref(), &a).await; }
                }
                tokio::time::sleep(Duration::from_millis(900)).await;
                continue;
            }
            let Some((token, qp)) = sync::ready_access(&ctrl).await else {
                tokio::time::sleep(Duration::from_secs(8)).await;
                continue;
            };
            let turn = Instant::now();
            let chats = report(&ctrl, &mut known);
            let front = app.as_ref().is_some_and(|a| tauri::Manager::get_window(a, "main").is_some_and(|w| w.is_focused().unwrap_or(false)));
            let text = format!("{home}{front}{}", serde_json::to_string(&chats).unwrap_or_default());
            let news = !chats.is_empty() && (text != said || at.elapsed() > ALIVE) || home && (file.is_none() || text != said || at.elapsed() > crate::bot::link::SIGN);
            let name = format!("{NOW}{}", me(&ctrl));
            let asks = if home { format!("name='{ASK}{}' or name='{}'", me(&ctrl), crate::bot::link::NAME) } else { format!("name='{ASK}{}'", me(&ctrl)) };
            let body = json!({ "device": me(&ctrl), "os": std::env::consts::OS, "home": home, "front": front, "chats": chats });
            // said and heard at the same time: each one is a second and a half away
            let (told, asked) = tokio::join!(async { if news { Some(leave(&token, &qp, file.as_deref(), &name, &body).await) } else { None } }, sync::find(&token, Some(&qp), &asks));
            match told {
                Some(Ok(id)) => { file = Some(id).filter(|i| !i.is_empty()); said = text; at = Instant::now(); HEARD.store(true, Ordering::SeqCst); }
                // gone from Drive (emptied by hand): a new one the next time
                Some(Err(_)) => { file = None; HEARD.store(false, Ordering::SeqCst); tokio::time::sleep(PACE).await; }
                None => {}
            }
            for f in asked.unwrap_or_default().iter().rev() {
                if f.name == crate::bot::link::NAME { if crate::bot::link::is_news(&ctrl.data_dir, &f.changed) { crate::bot::hands::look_there(); } continue; }
                if let Some(v) = take(&token, &qp, f).await { obey(&ctrl, app.as_ref(), &v).await; }
            }
            // over: the end of the answers stays to be read for a moment, then the chats go the usual way
            if busy { quiet = None; } else if quiet.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(14) {
                known.clear();
                if !home {
                    if let Some(id) = file.take() { sync::remove(&token, Some(&qp), &id).await; }
                    (said, quiet) = (String::new(), None);
                }
            }
            let seen = lock(&SEEN).is_some_and(|t| t.elapsed() < SEEN_FOR);
            let pace = if busy && seen { PACE_SEEN } else if busy || quiet.is_some_and(|q| q.elapsed() < Duration::from_secs(150)) { PACE } else { LISTEN };
            tokio::time::sleep(pace.saturating_sub(turn.elapsed()).max(Duration::from_millis(500))).await;
        }
    });
}

/// What was asked, taken away from Drive: who takes it away is the one that does it, and nobody does it twice.
async fn take(token: &str, qp: &str, f: &sync::Found) -> Option<Value> {
    let v = if f.age_ms < LATE_START_MS { Some(sync::download(token, Some(qp), &f.id).await.ok()?) } else { None };
    let taken = sync::remove(token, Some(qp), &f.id).await;
    v.filter(|v| taken && (f.age_ms < LATE_MS || v["kind"] == "start"))
}

/// The requests for this device, when it is not already reading them for its own work.
async fn hear(ctrl: &Arc<AppController>, app: Option<&AppHandle>, (token, qp): &(String, String)) {
    for f in sync::find(token, Some(qp), &format!("name='{ASK}{}'", me(ctrl))).await.unwrap_or_default().iter().rev() {
        if let Some(v) = take(token, qp, f).await { obey(ctrl, app, &v).await; }
    }
}

/// The file of this device. The first time it looks if there is one left from before.
async fn leave(token: &str, qp: &str, file: Option<&str>, name: &str, body: &Value) -> Result<String, String> {
    let left = if file.is_none() { sync::find(token, Some(qp), &format!("name='{name}'")).await.unwrap_or_default() } else { vec![] };
    for f in left.iter().skip(1) { sync::remove(token, Some(qp), &f.id).await; }
    sync::upload(token, Some(qp), file.or(left.first().map(|f| f.id.as_str())), name, body).await
}

/// Something asked from another device, about a chat at work here.
async fn obey(ctrl: &Arc<AppController>, app: Option<&AppHandle>, v: &Value) {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    let (chat, text) = (s("chat"), s("text"));
    let run = ctrl.runs.of(&chat).filter(|r| !r.client.is_stopped());
    match s("kind").as_str() {
        "stop" => {
            if let Some(r) = run { r.client.cancel().await; }
            #[cfg(any(target_os = "linux", windows))]
            crate::shell::stop_of(&chat).await;
            if let Some(a) = app { ctrl.emit_snapshot(a).await; }
        }
        "watch" => *lock(&SEEN) = Some(Instant::now()),
        "now" => if let Some(r) = run { let _ = r.client.answer_now().await; },
        // for the bot, that lives here
        "tell" | "try" => crate::bot::hands::told(ctrl, app, v).await,
        // only the questions of this chat that are open now
        "allow" | "reply" => {
            let id = s("id");
            let open = run.is_some_and(|r| lock(&r.state).tool_steps.iter().any(|t| !t.done && t.detail.as_deref().is_some_and(|d| d.split('\u{1}').next() == Some(id.as_str()))));
            if open && s("kind") == "allow" { crate::permissions::answer(&id, v["yes"] == true); } else if open { crate::permissions::reply(&id, text.trim()); }
        }
        // a chat to work on: the page has it, or gets it with the synchronisation (chat-remote.js)
        "start" if !text.trim().is_empty() && run.is_none() && !crate::bot::is_chat(&chat) => if let Some(a) = app { let _ = a.emit("live-start", v); },
        // the page shows it in line, and sends it as a new message if the answer has just ended
        "say" if !text.trim().is_empty() => {
            if let Some(r) = &run { r.client.push_steer(text.trim().to_string()); }
            if let Some(a) = app { let _ = a.emit("live-say", json!({ "chat": chat, "text": text.trim(), "late": run.is_none() })); }
        }
        _ => {}
    }
}

/// The switch "Sincronizza le chat" of the settings. It is written down for who has no page: a phone with the app closed.
#[tauri::command]
pub fn live_share(on: bool, ctrl: State<'_, Arc<AppController>>) {
    SHARED.store(on, Ordering::SeqCst);
    let p = ctrl.data_dir.join(APART);
    if on { let _ = std::fs::remove_file(p); } else { let _ = std::fs::write(p, "1"); }
}
const APART: &str = "not_shared.txt";

/// Do the devices of the user talk to each other?
pub fn shared(dir: &std::path::Path) -> bool {
    !dir.join(APART).exists()
}

/// One small question to Drive: has the shared file changed, and who is at work elsewhere? What they are doing is read only
/// when it has changed.
#[tauri::command]
pub async fn sync_look(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    static READ: Mutex<Vec<(String, String, Value)>> = Mutex::new(Vec::new());
    let Some((token, qp)) = sync::ready_access(&ctrl).await else { return Ok(json!({ "stamp": "", "live": [] })) };
    let l = sync::find(&token, Some(&qp), &format!("name='{}' or name='{}' or name contains '{NOW}' or name='{ASK}{}'", sync::FILE_NAME, crate::bot::link::NAME, me(&ctrl))).await?;
    if cfg!(target_os = "android") && SHARED.load(Ordering::SeqCst) && ctrl.runs.list().is_empty() {
        for f in l.iter().rev().filter(|f| f.name.starts_with(ASK)) {
            if let Some(v) = take(&token, &qp, f).await { obey(&ctrl, Some(&app), &v).await; }
        }
    }
    let stamp = l.iter().find(|f| f.name == sync::FILE_NAME).map(|f| f.changed.clone()).unwrap_or_default();
    // the bot: something new in its chat, and is its home on?
    if l.iter().any(|f| f.name == crate::bot::link::NAME && crate::bot::link::is_news(&ctrl.data_dir, &f.changed)) { crate::bot::hands::look_there(); }
    let home = crate::bot::home_of(&ctrl.data_dir);
    if home != *me(&ctrl) { crate::bot::link::heard(l.iter().filter(|f| f.name.starts_with(NOW) && f.name[NOW.len()..] == home).min_by_key(|f| f.age_ms).map(|f| (f.changed.as_str(), f.age_ms))); }
    let mut live = Vec::new();
    for f in l.iter().filter(|f| f.name.starts_with(NOW) && f.name[NOW.len()..] != *me(&ctrl)) {
        if f.age_ms > LOST_MS {
            // left behind by an app closed all at once
            if f.age_ms > 3_600_000 { sync::remove(&token, Some(&qp), &f.id).await; }
            continue;
        }
        let known = lock(&READ).iter().find(|r| r.0 == f.id && r.1 == f.changed).map(|r| r.2.clone());
        let v = match known {
            Some(v) => v,
            None => {
                let Ok(v) = sync::download(&token, Some(&qp), &f.id).await else { continue };
                let mut r = lock(&READ);
                r.retain(|x| x.0 != f.id);
                if r.len() > 8 { r.remove(0); }
                r.push((f.id.clone(), f.changed.clone(), v.clone()));
                v
            }
        };
        live.push(v);
    }
    Ok(json!({ "stamp": stamp, "live": live, "botOn": home == *me(&ctrl) || crate::bot::link::home_on() }))
}

/// Gives a chat to another device: { chat, kind: "start", id, text, prev, agent, web }. What comes back is the request, to take it back.
#[tauri::command]
pub async fn live_start(device: String, order: Value, ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    send(&ctrl, &device, &order).await
}
/// It has not been taken yet: it goes, and the work can be done here. False = the other device has it.
#[tauri::command]
pub async fn live_take_back(file: String, ctrl: State<'_, Arc<AppController>>) -> Result<bool, String> {
    let (token, qp) = sync::ready_access(&ctrl).await.ok_or("Accedi con Google per comandare l'altro dispositivo.")?;
    Ok(file.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c)) && sync::remove(&token, Some(&qp), &file).await)
}

/// Asks something to the device where a chat is at work: { chat, kind: stop | now | allow | reply | say | watch, id, yes, text }.
#[tauri::command]
pub async fn live_ask(device: String, order: Value, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    ask(&ctrl, &device, &order).await
}

pub async fn ask(ctrl: &AppController, device: &str, order: &Value) -> Result<(), String> { send(ctrl, device, order).await.map(|_| ()) }
async fn send(ctrl: &AppController, device: &str, order: &Value) -> Result<String, String> {
    if !device.chars().all(|c| c.is_ascii_alphanumeric()) || device.is_empty() { return Err("Dispositivo sconosciuto.".into()); }
    let (token, qp) = sync::ready_access(ctrl).await.ok_or("Accedi con Google per comandare l'altro dispositivo.")?;
    sync::upload(&token, Some(&qp), None, &format!("{ASK}{device}"), order).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolStep;

    fn step(id: &str, kind: &str, detail: &str, done: bool) -> ToolStep {
        serde_json::from_value(json!({ "id": id, "kind": kind, "label": id, "detail": detail, "done": done })).unwrap()
    }

    #[test]
    fn a_long_answer_travels_light() {
        let mut s = ChatStreamState::start("m");
        s.content = "è tutta".repeat(3000);
        s.reasoning = "x".repeat(40_000);
        s.tool_steps = (0..30).map(|i| step(&format!("s{i}"), "shell", &"é".repeat(9000), true)).collect();
        s.tool_steps.insert(3, step("todo", "todo", &"t".repeat(700), true));
        s.tool_steps.insert(5, step("ask", "approval", &format!("m:1\u{1}{}", "d".repeat(3000)), false));
        let v = short(&s);
        assert_eq!(v["content"], s.content);
        assert!(v["reasoning"].as_str().unwrap().chars().count() <= 5001);
        let len = |i: usize| v["toolSteps"][i]["detail"].as_str().unwrap().chars().count();
        assert_eq!((len(0), len(3), len(5), len(31), len(24)), (161, 700, 3004, 6001, 161));
        assert!(v.to_string().len() < 130_000, "{}", v.to_string().len());
    }

    #[test]
    fn what_is_written_between_the_steps_travels() {
        let mut s = ChatStreamState::start("m");
        let ev = |f: &dyn Fn(&mut crate::chat::ChatDeltaEvent)| { let mut e = crate::chat::ChatDeltaEvent { message_id: "m".into(), ..Default::default() }; f(&mut e); e };
        s.apply(&ev(&|e| e.reasoning_delta = format!("{}fine", "p".repeat(9000))));
        s.apply(&ev(&|e| e.content_delta = "Prima guardo i file.".into()));
        s.apply(&ev(&|e| e.tool_step = Some(step("a", "shell", "ls", false))));
        s.apply(&ev(&|e| e.content_delta = "Ora scrivo".into()));
        let l = short(&s)["timeline"].clone();
        assert_eq!((l[0]["t"].clone(), l[1].clone(), l[2].clone(), l.as_array().unwrap().len()), (json!("think"), json!({ "t": "note", "text": "Prima guardo i file." }), json!({ "t": "step", "id": "a" }), 3));
        assert!(l[0]["text"].as_str().unwrap().chars().count() == 5001 && l[0]["text"].as_str().unwrap().ends_with("fine"));
    }

    #[test]
    fn a_question_reaches_a_phone_with_the_app_closed() {
        let steps = json!([step("1", "shell", "x", true), step("2", "approval", "m:2:7\u{1}rm -r build", false), step("3", "question", "m:3:8\u{1}[\"Red\",\"Blue\"]", false), step("4", "question", "Red", true)]);
        let v = |front: bool, chat: &str, done: bool| json!({ "device": "pc1", "front": front, "chats": [{ "chat": { "id": chat }, "state": { "done": done, "toolSteps": steps }, "asked": { "m:2:7": 100_000, "m:3:8": 100_000 } }] });
        let (busy, l) = questions_of(&v(false, "c9", false), 101_000);
        assert!(busy);
        assert_eq!(l, vec![json!({ "id": "m:2:7", "chat": "c9", "label": "2", "device": "pc1", "open": "chat:c9" }), json!({ "id": "m:3:8", "chat": "c9", "label": "3", "device": "pc1", "open": "chat:c9", "choices": ["Red", "Blue"] })]);
        assert!(questions_of(&v(true, "c9", false), 101_000).1.is_empty(), "the user is there: they have a moment to answer");
        assert_eq!(questions_of(&v(true, "c9", false), 200_000).1.len(), 2);
        assert_eq!(questions_of(&v(false, "c9", true), 200_000), (false, vec![]), "it is over");
        assert_eq!(questions_of(&v(false, crate::bot::talk::CHAT, false), 200_000), (false, vec![]), "the bot asks by itself");
    }

    /// With the real Drive of who runs it: a small file of the app is made, found, changed and removed.
    /// `cargo test --lib live::tests::on_the_real_drive -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "network, the Drive of the user"]
    async fn on_the_real_drive() {
        let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust");
        let token = crate::auth::ColabAuth::new(dir.clone()).get_valid_access_token().await.unwrap();
        let qp = std::fs::read_to_string(dir.join("drive_quota_project.txt")).unwrap().trim().to_string();
        let name = format!("{NOW}prova{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let q = format!("name='{}' or name contains '{NOW}'", sync::FILE_NAME);
        let t = Instant::now();
        let id = sync::upload(&token, Some(&qp), None, &name, &json!({ "n": 1 })).await.unwrap();
        println!("made in {} ms", t.elapsed().as_millis());
        let mut seen = None;
        for _ in 0..30 {
            let l = sync::find(&token, Some(&qp), &q).await.unwrap();
            if let Some(f) = l.iter().find(|f| f.name == name) { seen = Some((t.elapsed(), f.age_ms, l.iter().any(|f| f.name == sync::FILE_NAME))); break; }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        println!("found after {seen:?}");
        let before = sync::find(&token, Some(&qp), &q).await.unwrap().into_iter().find(|f| f.name == name).unwrap().changed;
        for n in 2..5 {
            let t = Instant::now();
            sync::upload(&token, Some(&qp), Some(&id), &name, &json!({ "n": n })).await.unwrap();
            let up = t.elapsed().as_millis();
            let v = sync::download(&token, Some(&qp), &id).await.unwrap();
            println!("version {n}: written in {up} ms, read at {} ms: {v}", t.elapsed().as_millis());
            assert_eq!(v["n"], n);
        }
        assert_ne!(sync::find(&token, Some(&qp), &q).await.unwrap().into_iter().find(|f| f.name == name).unwrap().changed, before);
        sync::remove(&token, Some(&qp), &id).await;
        assert!(!sync::find(&token, Some(&qp), &q).await.unwrap().iter().any(|f| f.name == name), "removed");
    }

    #[test]
    fn the_last_question_goes_with_the_answer() {
        let m = |id: &str, role: &str| json!({ "id": id, "role": role, "content": id, "images": ["data:…"], "toolSteps": [1] });
        let c = json!({ "id": "c", "title": "T", "updatedAt": 5, "messages": [m("u1", "user"), m("a1", "assistant"), m("u2", "user"), m("a2", "assistant")] });
        let t = tail(&c, "a2").unwrap();
        assert_eq!((t["before"].clone(), t["messages"].as_array().unwrap().len(), t["messages"][0]["id"].clone(), t["messages"][0]["images"].clone()), (json!(2), 1, json!("u2"), json!([])));
        assert_eq!(tail(&c, "a1").unwrap()["messages"][0]["id"], "u1");
        // not saved yet: the last thing of the user is the question
        assert_eq!(tail(&c, "a9").unwrap()["messages"][0]["id"], "u2");
        assert!(tail(&json!({ "messages": [] }), "x").is_none());
    }
}
