//! The bot while the app is open, and what its page asks.
use super::*;
use crate::AppController;
use tauri::{AppHandle, Emitter, Manager, State};

pub(super) static APP: std::sync::OnceLock<(AppHandle, Arc<AppController>)> = std::sync::OnceLock::new();
/// What is going on, for a page that opens meanwhile: the title, and the system of the device that does it if it is another
static DOING: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
/// Something has changed here: the other devices have to know (`together`)
static LINK: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// How long a question waits for the user
pub(super) const PATIENCE: Duration = Duration::from_secs(25 * 60);

pub(super) struct App(pub AppHandle, pub Arc<AppController>);

impl App {
    /// Is the user looking at the window?
    fn in_front(&self) -> bool {
        self.0.get_window("main").is_some_and(|w| w.is_focused().unwrap_or(false))
    }
    /// The answers at work have changed: the strip of the page, and the service that keeps the phone awake.
    fn moved(&self) {
        let (app, ctrl) = (self.0.clone(), Arc::clone(&self.1));
        tauri::async_runtime::spawn(async move { ctrl.emit_snapshot(&app).await });
    }
}

impl Hands for App {
    fn brain<'a>(&'a self, target: &'a str) -> Later<'a, Option<Brain>> {
        Box::pin(async move {
            let m = crate::model_of(&self.1, target).await?;
            Some(Brain { name: m.name(), url: m.url, alias: m.alias })
        })
    }
    fn host<'a>(&'a self, chat: &'a str) -> Later<'a, Option<Arc<dyn ToolHost>>> {
        Box::pin(async move { crate::agent_tools::build_host((&self.0).into(), &self.1, chat, home(&self.1.data_dir), true, true).await })
    }
    fn effort(&self) -> Later<'_, String> {
        Box::pin(async move { self.1.inner.lock().await.snapshot.reasoning_effort.clone() })
    }
    fn search_key(&self) -> Later<'_, String> {
        Box::pin(async move { self.1.auth.get_search_api_key().await })
    }
    fn engine(&self) -> Option<&Arc<AppController>> {
        Some(&self.1)
    }
    fn doing(&self, title: &str, where_: &str) {
        *lock(&DOING) = (title.to_string(), where_.to_string());
        crate::agent_tools::browser_behind(&self.0, !title.is_empty() && where_.is_empty());
        if title.is_empty() { for c in [talk::CHAT, talk::JOB] { crate::agent_tools::browser_free(&self.0, c); } }
        let _ = self.0.emit("bot-doing", json!({ "title": title, "os": where_ }));
    }
    fn begins(&self, message: &Value) {
        let _ = self.0.emit("bot-begins", message);
        self.moved();
    }
    fn heard(&self, ev: &ChatDeltaEvent) {
        // Coalesce rapid plain text/reasoning bursts (~16 ms) so fast Bot streaming never floods WebView IPC,
        // with zero added latency at normal speeds and a one-shot timer so trailing tokens never wait.
        static BOT_DELTA: Mutex<(Option<ChatDeltaEvent>, Option<std::time::Instant>, bool)> = Mutex::new((None, None, false));
        const WIN: Duration = Duration::from_millis(if cfg!(target_os = "android") { 32 } else { 16 });
        let plain = !ev.done
            && ev.error.is_none()
            && ev.tool_step.is_none()
            && ev.replace_content.is_none()
            && ev.sources.is_none()
            && ev.created_files.is_none()
            && ev.cache_use.is_none()
            && ev.think_tokens.is_none()
            && ev.written.is_none();
        let now = std::time::Instant::now();
        let (emit_first, emit_second, spawn_wait): (Option<ChatDeltaEvent>, Option<ChatDeltaEvent>, Option<Duration>) = {
            let mut guard = lock(&BOT_DELTA);
            if !plain {
                let pending = guard.0.take();
                guard.1 = Some(now);
                (pending, Some(ev.clone()), None)
            } else if guard.0.is_none() && guard.1.is_none_or(|t| now.duration_since(t) >= WIN) {
                guard.1 = Some(now);
                (Some(ev.clone()), None, None)
            } else {
                let mut prev_out = None;
                match &mut guard.0 {
                    Some(p) if p.message_id == ev.message_id => {
                        p.content_delta.push_str(&ev.content_delta);
                        p.reasoning_delta.push_str(&ev.reasoning_delta);
                        if ev.tokens_per_sec.is_some() { p.tokens_per_sec = ev.tokens_per_sec; }
                        if ev.total_tokens.is_some() { p.total_tokens = ev.total_tokens; }
                        if ev.prompt_tokens.is_some() { p.prompt_tokens = ev.prompt_tokens; }
                    }
                    Some(p) => {
                        prev_out = Some(std::mem::replace(p, ev.clone()));
                        guard.1 = Some(now);
                    }
                    None => guard.0 = Some(ev.clone()),
                }
                let mut flush_out = None;
                let mut wait_out = None;
                if guard.1.is_none_or(|t| now.duration_since(t) >= WIN) {
                    if let Some(pending) = guard.0.take() {
                        flush_out = Some(pending);
                        guard.1 = Some(now);
                    }
                } else if guard.0.is_some() && !guard.2 {
                    guard.2 = true;
                    let elapsed = guard.1.map(|t| now.duration_since(t)).unwrap_or(Duration::ZERO);
                    wait_out = Some(WIN.saturating_sub(elapsed));
                }
                (prev_out, flush_out, wait_out)
            }
        };
        if let Some(first) = emit_first { let _ = self.0.emit("chat-delta", first); }
        if let Some(second) = emit_second { let _ = self.0.emit("chat-delta", second); }
        if !plain && ev.done { self.moved(); }
        if let Some(wait) = spawn_wait {
            let app = self.0.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(wait).await;
                let pending = {
                    let mut g = lock(&BOT_DELTA);
                    g.2 = false;
                    let p = g.0.take();
                    if p.is_some() { g.1 = Some(std::time::Instant::now()); }
                    p
                };
                if let Some(pending) = pending {
                    let _ = app.emit("chat-delta", pending);
                }
            });
        }
    }
    fn patience(&self) -> Option<Duration> {
        Some(PATIENCE)
    }
    fn asks(&self, q: &Ask) {
        let _ = self.0.emit("bot-asks", q);
        if cfg!(target_os = "android") { phone::show("asks", &json!(q)); } else if !self.in_front() { crate::storage::notify_desktop("Prometio aspetta un tuo sì", &cut(&q.label, 300)); }
    }
    fn asked(&self, id: &str) {
        let _ = self.0.emit("bot-asked", id);
        if cfg!(target_os = "android") { phone::show("asked", &json!({ "id": id })); }
    }
}

/// What the bot has said, for who is not looking.
fn show(hands: &App, said: Vec<Said>) {
    for s in said {
        // on a phone Kotlin knows if the app is in front
        if cfg!(target_os = "android") { phone::show("says", &json!(s)); } else if !s.hushed && (s.remind || !hands.in_front()) { crate::storage::notify_desktop(&s.title, &cut(&s.text, 400)); }
    }
}

/// True when the Tauri UI app is running in this process (not Android headless `BotService`).
pub(super) fn app_running() -> bool {
    APP.get().is_some()
}

/// On a computer the bot looks at the time by itself. On a phone it also watches while the app is open so reminders and
/// memory consolidation never wait on an alarm; with the app closed, Android alarms wake `BotService`.
pub fn start(ctrl: Arc<AppController>, app: AppHandle) {
    let dir = ctrl.data_dir.clone();
    talk::absorb(&dir);
    present(&dir, false);
    allowed_before(&dir);
    let page = app.clone();
    on_change(move || { let _ = page.emit("bot-changed", ()); moved(); });
    let _ = APP.set((app.clone(), ctrl.clone()));
    let (a, c) = (app.clone(), ctrl.clone());
    tauri::async_runtime::spawn(async move {
        let hands = App(a, c.clone());
        together(&c, |l| show(&hands, l)).await;
    });
    tauri::async_runtime::spawn(async move {
        let hands = App(app, ctrl.clone());
        tokio::time::sleep(Duration::from_secs(if cfg!(debug_assertions) { 2 } else { 12 })).await; // the page first
        watch(&ctrl.data_dir, &hands, LOOK, |l| show(&hands, l)).await;
    });
}

/// Keeps the copy of this device and the one of the others together: at once when something changes here; what changes there
/// is seen by who looks at Drive for another reason (`look_there`), and in any case every few minutes.
pub(super) async fn together(ctrl: &Arc<AppController>, tell: impl Fn(Vec<Said>)) {
    let dir = &ctrl.data_dir;
    let mut swept = false;
    loop {
        if let Some(access) = access(ctrl).await {
            if !swept { link::sweep(&access).await; swept = true; }
            match link::meet(dir, &access).await {
                Ok(m) => { if m.moved { CLOCK.notify_one(); if let Some((app, _)) = APP.get() { crate::tray::follow(app, dir); let _ = app.emit("bot-changed", ()); } } tell(news(dir, &m.news)); }
                Err(e) => crate::storage::log_event("WARN", "bot", &format!("il bot non si allinea con gli altri dispositivi: {e}")),
            }
        }
        tokio::select! {
            _ = LINK.notified() => tokio::time::sleep(Duration::from_millis(900)).await, // what changes together goes together
            _ = tokio::time::sleep(Duration::from_secs(180)) => {}
        }
    }
}

/// Something has changed here: the other devices are told, and who looks at the time looks again (a task can be for now).
pub(super) fn moved() {
    LINK.notify_one();
    CLOCK.notify_one();
}
static CLOCK: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// How often the time is looked at in any case: a computer can have been asleep, another device can have made a task.
pub(super) const LOOK: Duration = Duration::from_secs(if cfg!(debug_assertions) { 2 } else { 15 });

/// Does every thing when it is due, as long as the program is open. It wakes up at the moment of the next one, or when
/// something changes.
pub(super) async fn watch(dir: &Path, hands: &dyn Hands, look: Duration, tell: impl Fn(Vec<Said>)) {
    let left = || next_at(dir).map(|t| t - chrono::Utc::now().timestamp_millis());
    loop {
        if left().is_some_and(|ms| ms <= 0) {
            tell(work(dir, hands).await);
            // still due, whatever the reason: not again at once
            if left().is_some_and(|ms| ms <= 0) { tokio::time::sleep(look).await; continue; }
        } else if is_home(dir) && settings(dir).on && !hands.tired() && memory::dream_due(dir) && memory::dream(dir, hands).await {
            changed();
            share(hands);
        }
        let wait = left().map_or(look, |ms| Duration::from_millis(ms.max(0) as u64).min(look));
        tokio::select! {
            _ = CLOCK.notified() => {}
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// Somebody has seen on Drive that the others have something new.
pub fn look_there() {
    LINK.notify_one();
}

/// A message, or a job to try, from another device: this is where the bot lives.
pub async fn told(ctrl: &Arc<AppController>, app: Option<&AppHandle>, v: &Value) {
    let (ctrl, v, app) = (Arc::clone(ctrl), v.clone(), app.cloned());
    tauri::async_runtime::spawn(async move {
        let hands: Box<dyn Hands> = match app { Some(a) => Box::new(App(a, ctrl.clone())), None => Box::new(phone::Alone::with(ctrl.clone())) };
        let dir = &ctrl.data_dir;
        if v["kind"] == "try" { let _ = try_now(dir, &*hands, v["task"].as_str().unwrap_or("")).await; return; }
        for m in v["messages"].as_array().into_iter().flatten().filter(|m| m["role"] == "user" && m["id"].is_string()) { hear(dir, &*hands, m.clone()); }
        answer(dir, &*hands, true).await;
    });
}

// ---------------------------------------------------------------- what the user has allowed
const GRANTS: &str = "bot_grants.json";

/// A yes in the chat of the bot is good for its jobs too, also tomorrow: the folders to read and the sites. Not the programs
/// of this computer.
pub fn remember(chat: &str, grants: &[String]) {
    let Some(dir) = crate::providers::data_dir().filter(|_| is_chat(chat)) else { return };
    let mut l = grants_in(&dir);
    let n = l.len();
    for g in grants.iter().filter(|g| !g.starts_with("localhost")) { if !l.contains(g) { l.push(g.clone()); } }
    if l.len() == n { return; }
    let _ = crate::storage::atomic_write_str(&dir.join(GRANTS), &json!(l).to_string(), true);
    allowed_before(&dir);
}
fn grants_in(dir: &Path) -> Vec<String> {
    crate::storage::read_json_with_backup(&dir.join(GRANTS)).unwrap_or_default()
}
pub(super) fn allowed_before(dir: &Path) {
    for g in grants_in(dir) { for c in [talk::CHAT, talk::JOB] { crate::fence::sites::grant(c, &g); } }
}

// ---------------------------------------------------------------- the page
fn view(dir: &Path) -> Value {
    let me = device(dir);
    let (_, st) = plan(dir, Local::now());
    let l: Vec<Value> = tasks(dir).into_iter().map(|t| {
        let p = st.tasks.get(&t.id).cloned().unwrap_or_default();
        let mut v = json!(t);
        for (k, x) in [("next", json!(p.next)), ("last", json!(p.last)), ("failed", json!(p.failed)), ("trouble", json!(p.trouble)), ("said", json!(cut(&first_line(&p.said), 120)))] { v[k] = x; }
        v
    }).collect();
    let (s, home_) = (settings(dir), home_of(dir));
    let homes: Vec<Value> = places(dir).into_iter().map(|p| {
        let id = p.id.trim_start_matches(PLACE).to_string();
        json!({ "id": id, "os": p.os, "name": p.name, "server": p.server, "seen": p.updated_at, "me": id == me })
    }).collect();
    let (doing, doing_os) = lock(&DOING).clone();
    json!({
        "device": me, "home": home_, "here": home_ == me, "homeOn": home_ == me || link::home_on() || !link::looked(), "homeAt": link::home_at(), "places": homes,
        "chat": talk::CHAT, "folder": home(dir), "lastApi": s.api, "settings": s, "tasks": l, "next": next_at(dir).unwrap_or(0),
        "doing": doing, "doingOs": doing_os, "backup": crate::providers::backup_in(&crate::storage::read_list(&prefs(dir))),
        "grants": grants_in(dir), "asks": crate::permissions::mode_alone() == crate::permissions::Mode::Ask, "knows": crate::sync::active_memories_dir(dir).len(), "starts": autostart::is_on(dir), "stays": crate::tray::stays(dir),
    })
}

#[tauri::command]
pub async fn bot_state(ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    Ok(view(&ctrl.data_dir))
}

#[tauri::command]
pub async fn bot_set(settings: Settings, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let mut s = settings;
    if s.brain.contains('|') { s.api = s.brain.clone(); }
    (s.from, s.to, s.wake, s.list) = (s.from.min(23), s.to.min(23), s.wake.min(2), cut(s.list.trim(), heartbeat::LIST_MOST));
    if s.home != super::settings(&ctrl.data_dir).home { link::forget_home(); } // the new one has to be heard
    save_settings(&ctrl.data_dir, &s)?;
    crate::tray::follow(&app, &ctrl.data_dir); // who never chose: it stays where the bot lives
    Ok(view(&ctrl.data_dir))
}

#[tauri::command]
pub async fn bot_put(task: Task, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    save(&ctrl.data_dir, task)?;
    Ok(view(&ctrl.data_dir))
}

#[tauri::command]
pub async fn bot_remove(id: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    remove(&ctrl.data_dir, &id)?;
    Ok(view(&ctrl.data_dir))
}

/// A job now: where the bot lives, or here if its home does not answer. "there" = its home does it; None = it has done it
/// here and has nothing to tell.
#[tauri::command]
pub async fn bot_try(id: String, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Option<Value>, String> {
    let dir = &ctrl.data_dir;
    if !is_home(dir) && link::home_on() {
        if let Some(access) = access(&ctrl).await {
            let _ = link::meet(dir, &access).await;
            if link::hand(&access, &home_of(dir), &json!({ "chat": talk::JOB, "kind": "try", "task": id })).await.unwrap_or(false) { return Ok(Some(json!("there"))); }
        }
    }
    Ok(try_now(dir, &App(app, Arc::clone(&ctrl)), &id).await?.map(|s| json!(s)))
}

/// The chat, and the answers being written now.
#[tauri::command]
pub async fn bot_chat(ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let runs = ctrl.runs.list();
    let live: Vec<Value> = runs.iter().filter(|r| is_chat(&r.chat)).filter_map(|r| {
        let state = ctrl.runs.states().into_iter().rfind(|s| s.message_id == r.message)?;
        Some(json!({ "chat": r.chat, "state": state, "waiting": r.waiting }))
    }).collect();
    let t = talk::read(&ctrl.data_dir);
    let waiting = !t.waiting().is_empty();
    Ok(json!({ "messages": t.messages, "read": t.read, "waiting": waiting, "live": live }))
}

/// The user has written. The answer comes with the events, from here or from where the bot lives.
#[tauri::command]
pub async fn bot_say(text: String, images: Vec<Value>, files: Vec<Value>, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    if text.trim().is_empty() && images.is_empty() && files.is_empty() { return Err("Scrivi qualcosa.".into()); }
    let hands = App(app, Arc::clone(&ctrl));
    let dir = ctrl.data_dir.clone();
    // writing to it switches it on
    let s = settings(&dir);
    if !s.on { save_settings(&dir, &Settings { on: true, ..s })?; }
    hear(&dir, &hands, talk::asked(&dir, &text, images, files));
    tauri::async_runtime::spawn(async move { let l = answer(&dir, &hands, false).await; show(&hands, l); });
    Ok(())
}

/// The answer that did not succeed, once more.
#[tauri::command]
pub async fn bot_again(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let (hands, dir) = (App(app, Arc::clone(&ctrl)), ctrl.data_dir.clone());
    again(&dir);
    tauri::async_runtime::spawn(async move { let l = answer(&dir, &hands, false).await; show(&hands, l); });
    Ok(())
}

/// Takes messages away from the chat, on all the devices. None = all of them.
#[tauri::command]
pub async fn bot_unsay(ids: Option<Vec<String>>, ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    match ids { Some(l) => talk::take_away(&ctrl.data_dir, &l), None => talk::clear(&ctrl.data_dir) }
    Ok(())
}

/// The user has seen the chat until now: nobody notifies it any more.
#[tauri::command]
pub async fn bot_read(ctrl: State<'_, Arc<AppController>>) -> Result<(), String> {
    let last = talk::read(&ctrl.data_dir).messages.iter().map(talk::at).max().unwrap_or(0);
    talk::change(&ctrl.data_dir, |t| t.read = t.read.max(last));
    if cfg!(target_os = "android") { phone::show("read", &json!({})); }
    Ok(())
}

/// "Parte con il computer".
#[tauri::command]
pub async fn bot_starts(on: bool, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let dir = &ctrl.data_dir;
    autostart::set(dir, on)?;
    // without a window from the beginning: it must be able to stay without it
    if on && !crate::tray::stays(dir) { crate::tray::choose(&app, dir, true)?; }
    Ok(view(dir))
}

/// "Esci del tutto": the window, and the bot with it.
#[tauri::command]
pub fn bot_quit(app: AppHandle) {
    app.exit(0);
}

/// The bot is on and this computer is its home: without the app it would stop.
pub fn lives_here(dir: &Path) -> bool {
    let s = settings(dir);
    s.on && s.stay && is_home(dir) && !cfg!(target_os = "android")
}

/// The app is opened a second time while it is there without its window (or behind the others). A newer version takes the
/// place of the old one, if nothing is going on.
#[cfg(not(target_os = "android"))]
pub fn opened_again(app: &AppHandle, args: &[String]) {
    let Some(ctrl) = app.try_state::<Arc<AppController>>() else { return };
    if autostart::hidden(args.iter().cloned()) { return; } // the system, not the user
    let new = std::fs::read_to_string(ctrl.data_dir.join(OPENED)).unwrap_or_default();
    if !new.is_empty() && new != env!("CARGO_PKG_VERSION") && lock(&DOING).0.is_empty() && ctrl.runs.states().iter().all(|s| s.done) {
        if let Some(exe) = args.first() {
            let _ = std::process::Command::new(exe).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).env("DAEMON_AFTER", std::process::id().to_string()).spawn();
            app.exit(0);
            return;
        }
    }
    crate::tray::show(app);
}
/// The version of the program that was opened last
pub const OPENED: &str = "opened_version.txt";

/// Something it may not do any more without asking.
#[tauri::command]
pub async fn bot_forget(what: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let dir = &ctrl.data_dir;
    let l: Vec<String> = grants_in(dir).into_iter().filter(|g| *g != what).collect();
    crate::storage::atomic_write_str(&dir.join(GRANTS), &json!(l).to_string(), true).map_err(|e| e.to_string())?;
    for c in [talk::CHAT, talk::JOB] { crate::fence::sites::forget(c, &what); }
    Ok(view(dir))
}
