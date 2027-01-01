//! The phone with the app closed. An alarm, an answer written on a notification, a look at what has changed on the other
//! devices: Kotlin (Bot.kt) gives an order and gets back what there is to say. The tools are the ones of the app: its
//! browser too, on a page that is in no window.
use super::hands::{App, APP};
use super::*;
use crate::agent_tools::Ui;
use crate::AppController;

/// Nothing of the app is on the screen: only its files, and an engine made for this work. A phone asleep, or a computer
/// without a window (server.rs).
pub struct Alone {
    ctrl: Arc<AppController>,
    tired: bool,
}

/// The engine of a phone with the app closed: one, for as long as the system keeps the program there.
static ENGINE: std::sync::OnceLock<Arc<AppController>> = std::sync::OnceLock::new();

impl Alone {
    pub fn new(dir: &Path, tired: bool) -> Self {
        let make = || {
            crate::journal::global().set_dir(dir.join("undo"));
            talk::absorb(dir);
            Arc::new(AppController::new(dir.to_path_buf()))
        };
        let ctrl = Arc::clone(ENGINE.get_or_init(make));
        ready(dir);
        Self { ctrl, tired }
    }
    pub fn with(ctrl: Arc<AppController>) -> Self {
        Self { ctrl, tired: false }
    }

    async fn server(&self) -> Option<Brain> {
        let (dir, api) = (&self.ctrl.data_dir, &self.ctrl.api);
        let of = |url: String, model: &str| { let m = crate::catalog::model_by_id(model); m.is_llm().then(|| Brain { url, name: crate::catalog::model_name(&m.alias), alias: m.alias }) };
        if let Some((url, model)) = last_server(dir) {
            if api.probe_llm_models(&url).await { return of(url, &model); }
        }
        // it may have another address now: Colab knows the machine, and the machine its address
        for a in api.list_assignments().await.ok()? {
            let (url, model) = match crate::ask_machine(&self.ctrl.jupyter, &a).await.1.map(|j| crate::parse_discover(&j)) { Some((true, _, url, model, _)) if !url.is_empty() => (url, model), _ => continue };
            if api.probe_llm_models(&url).await { server_ready(dir, &url, &model); return of(url, &model); }
        }
        None
    }
}

/// What the user has chosen for the agent, for a program that has no page to say it.
pub(super) fn ready(dir: &Path) {
    let mode = crate::storage::read_list(&prefs(dir)).into_iter().find(|e| e["id"] == "permission").and_then(|e| e["mode"].as_str().map(String::from));
    if let Some(m) = mode { crate::permissions::start_mode(&m); }
    hands::allowed_before(dir);
}

impl Hands for Alone {
    fn brain<'a>(&'a self, target: &'a str) -> Later<'a, Option<Brain>> {
        Box::pin(async move {
            if let Some((url, alias)) = crate::providers::api_of(target) {
                return Some(Brain { name: alias.rsplit('/').next().unwrap_or(&alias).trim_end_matches(":free").to_string(), url, alias });
            }
            if target.contains('|') { None } else { self.server().await }
        })
    }
    fn host<'a>(&'a self, chat: &'a str) -> Later<'a, Option<Arc<dyn ToolHost>>> {
        Box::pin(async move { crate::agent_tools::build_host(Ui(None), &self.ctrl, chat, home(&self.ctrl.data_dir), true, true).await })
    }
    fn effort(&self) -> Later<'_, String> {
        let v = crate::storage::read_list(&prefs(&self.ctrl.data_dir)).into_iter().find(|e| e["id"] == "choice:reasoningEffort").and_then(|e| e["value"].as_str().map(String::from)).unwrap_or_else(|| "medium".into());
        Box::pin(async move { v })
    }
    fn search_key(&self) -> Later<'_, String> {
        Box::pin(async move { self.ctrl.auth.get_search_api_key().await })
    }
    fn engine(&self) -> Option<&Arc<AppController>> {
        Some(&self.ctrl)
    }
    fn tired(&self) -> bool {
        self.tired
    }
    fn patience(&self) -> Option<Duration> {
        // a phone shows the question by itself; the one of a server is seen on the devices of the user, if they can reach it
        Some(if cfg!(target_os = "android") { Duration::from_secs(300) } else { hands::PATIENCE })
    }
    fn asks(&self, q: &Ask) {
        show("asks", &json!(q));
    }
    fn asked(&self, id: &str) {
        show("asked", &json!({ "id": id }));
    }
}

/// An order of the phone: { do: "due" | "remind" | "reply" | "look" | "next" | "snooze" | "yes", … } → what there is to say, when to
/// wake up next, and if the bot is on.
pub async fn order(dir: &Path, o: &Value) -> Value {
    if o["do"] == "yes" { return yes(dir, o).await; }
    if !matches!(o["do"].as_str(), Some("due" | "reply" | "look")) { return carry_out(dir, o, None).await; }
    // the page is what makes the app: a window swiped away leaves the program there, without it
    let page = APP.get().filter(|_| o["page"] != false);
    let tired = o["charging"] == false && o["battery"].as_i64().is_some_and(|b| (0..15).contains(&b));
    let (app, alone) = match page { Some((a, c)) => (Some(App(a.clone(), c.clone())), None), None => (None, Some(Alone::new(dir, tired))) };
    let hands: &dyn Hands = match (&app, &alone) { (Some(a), _) => a, (_, Some(x)) => x, _ => return json!({}) };
    if let Some(a) = &alone { machine::leftover(dir, &a.ctrl.api).await; }
    // what is new on the other devices: a task taken away on the computer is not done, what the bot has said there is told here
    let is_look = o["do"] == "look";
    let quick = o["quick"] == true; // true only inside BroadcastReceiver goAsync() 10s fallback
    let (mut said, cached_access) = meet(dir, hands, quick).await;
    let mut r = carry_out(dir, o, Some(hands)).await;
    if !is_look { said.extend(meet(dir, hands, false).await.0); }
    if let Some(l) = r["said"].as_array_mut() { for s in said { l.push(json!(s)); } }
    let (next, look) = next_look(dir, hands, quick, cached_access).await;
    // the chats at work on the computer: their questions are shown here too, also without the bot
    let (next, look, follow) = follow(dir, hands, quick, next, look).await;
    (r["next"], r["look"], r["follow"]) = (json!(next), json!(look), json!(follow));
    // the program may sleep, or end, from here on
    if let Some(a) = &alone { machine::off(dir, &a.ctrl.api).await; }
    r
}

/// Meets the other devices, with a phone that may have no network: returns any new notifications and the Drive token
/// so `next_look` does not repeat the OAuth roundtrip.
/// `quick` = called from BroadcastReceiver `goAsync` fallback (~10s Android limit); `BotLook` JobService passes `false`.
async fn meet(dir: &Path, hands: &dyn Hands, quick: bool) -> (Vec<Said>, Option<link::Access>) {
    let (auth_s, sync_s) = if quick { (4, 5) } else { (12, 22) };
    let Some(access) = tokio::time::timeout(Duration::from_secs(auth_s), drive(hands)).await.ok().flatten() else { return (vec![], None) };
    let said = match tokio::time::timeout(Duration::from_secs(sync_s), link::meet(dir, &access)).await { Ok(Ok(m)) => news(dir, &m.news), _ => vec![] };
    (said, Some(access))
}

/// How often a phone looks at a bot that lives elsewhere: while it is at work, now and then, and when it is night or the battery is low.
const WORKING: i64 = 60_000;
const OFTEN: i64 = 3 * 60_000;
const SELDOM: i64 = 15 * 60_000;

/// When to wake up, and if it is only to look: what the bot asks or finds where it lives has to be told while it is still of
/// use, also with the phone asleep. The jobs of the system for this (BotLook) can be put off for hours.
async fn next_look(dir: &Path, hands: &dyn Hands, quick: bool, cached_access: Option<link::Access>) -> (i64, bool) {
    let next = next_at(dir).unwrap_or(0);
    if !settings(dir).on { return (0, false); }
    let now = chrono::Utc::now().timestamp_millis();
    // Even when the bot lives on this phone, wake periodically to pick up tasks/messages created on PC
    if is_home(dir) {
        let sync_at = now + SELDOM;
        return if next > 0 && next <= sync_at { (next, false) } else { (sync_at, true) };
    }
    let home = home_of(dir);
    let access = match cached_access {
        Some(a) => Some(a),
        None if quick => None, // already timed out in meet(); don't burn another roundtrip inside goAsync
        None => tokio::time::timeout(Duration::from_secs(10), drive(hands)).await.ok().flatten(),
    };
    let live = match access {
        Some(a) => tokio::time::timeout(Duration::from_secs(if quick { 3 } else { 10 }), link::live(&a, &home)).await.ok().flatten(),
        None => None,
    };
    let busy = live.as_ref().is_some_and(|(v, age)| *age < 100_000 && v["chats"].as_array().is_some_and(|l| l.iter().any(|c| c["chat"]["id"].as_str().is_some_and(is_chat) && c["state"]["done"] == false)));
    if let Some((v, _)) = &live { questions(v, &home, hands, &mut lock(&SHOWN)); }
    sooner(next, now, busy, hands.tired() || settings(dir).hushed(Local::now()) || !link::home_on())
}
/// (when, only to look)
pub(super) fn sooner(next: i64, now: i64, busy: bool, slowly: bool) -> (i64, bool) {
    let look = now + if busy { WORKING } else if slowly { SELDOM } else { OFTEN };
    if next > 0 && next <= look { (next, false) } else { (look, true) }
}
/// The questions of another device shown here
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// …and the ones of its chats
static OF_CHATS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// What the agent asks in a chat of another device becomes a notification with its answers. (when to wake up, only to look,
/// is there somebody to follow at all).
async fn follow(dir: &Path, hands: &dyn Hands, quick: bool, next: i64, look: bool) -> (i64, bool, bool) {
    let Some(ctrl) = hands.engine() else { return (next, look, false) };
    if !cfg!(target_os = "android") && !cfg!(test) || !crate::live::shared(dir) || !ctrl.auth.is_signed_in().await { return (next, look, false); }
    let found = tokio::time::timeout(Duration::from_secs(if quick { 3 } else { 14 }), async { crate::live::elsewhere(ctrl, &drive(hands).await?).await }).await.ok().flatten();
    let busy = found.as_ref().is_some_and(|f| f.0);
    if let Some((_, asks)) = found {
        let id = |q: &Value| q["id"].as_str().unwrap_or("").to_string();
        let mut shown = lock(&OF_CHATS);
        shown.retain(|s| { let still = asks.iter().any(|q| id(q) == *s); if !still { show("asked", &json!({ "id": s })); } still });
        for q in &asks { if !shown.contains(&id(q)) { show("asks", q); shown.push(id(q)); } }
    }
    let (at, only) = sooner(next, chrono::Utc::now().timestamp_millis(), busy, true);
    (at, if at == next { look } else { only }, true)
}

/// Yes or no, from a notification: to who has asked, here or where the bot lives.
async fn yes(dir: &Path, o: &Value) -> Value {
    let (id, device) = (o["id"].as_str().unwrap_or(""), o["device"].as_str().unwrap_or(""));
    // a question has an answer in words, a permission a yes or a no
    let words = o["text"].as_str();
    if device.is_empty() || device == super::device(dir) { match words { Some(t) => crate::permissions::reply(id, t), None => crate::permissions::answer(id, o["yes"] == true) } return json!({}); }
    let ctrl = match APP.get().filter(|_| o["page"] != false) { Some((_, c)) => Arc::clone(c), None => Arc::clone(&Alone::new(dir, false).ctrl) };
    let sent = crate::live::ask(&ctrl, device, &json!({ "chat": o["chat"], "kind": if words.is_some() { "reply" } else { "allow" }, "id": id, "yes": o["yes"] == true, "text": words.unwrap_or("") })).await;
    for l in [&SHOWN, &OF_CHATS] { lock(l).retain(|x| x != id); }
    // it did not leave: the question comes back at the next look
    json!({ "sent": sent.is_ok() })
}

pub(super) async fn carry_out(dir: &Path, o: &Value, hands: Option<&dyn Hands>) -> Value {
    let said = match (o["do"].as_str().unwrap_or(""), hands) {
        ("snooze", _) => { let _ = again_in(dir, o["task"].as_str().unwrap_or(""), 10); vec![] }
        ("due", Some(h)) => work(dir, h).await,
        ("remind", _) => remind(dir).await,
        ("reply", Some(h)) => { hear(dir, h, talk::asked(dir, o["text"].as_str().unwrap_or(""), vec![], vec![])); answer(dir, h, false).await }
        _ => vec![],
    };
    json!({ "said": said, "next": next_at(dir).unwrap_or(0), "on": settings(dir).on, "away": !is_home(dir) })
}

// ---------------------------------------------------------------- Kotlin
#[cfg(target_os = "android")]
mod java {
    use super::*;
    use jni::objects::{GlobalRef, JClass, JString, JValue};
    use jni::{JNIEnv, JavaVM};

    /// The class of Bot.kt: a thread of Rust would not find it by its name.
    static BOT: std::sync::OnceLock<(JavaVM, GlobalRef)> = std::sync::OnceLock::new();

    fn text(env: &mut JNIEnv, s: &JString) -> String {
        env.get_string(s).map(String::from).unwrap_or_default()
    }

    /// `Bot.run`: an order, and its answer. It can take minutes: never on the thread of the screen.
    #[no_mangle]
    pub extern "system" fn Java_com_colabaiserver_rust_Bot_run<'a>(mut env: JNIEnv<'a>, class: JClass<'a>, dir: JString<'a>, order_: JString<'a>) -> jni::sys::jstring {
        if BOT.get().is_none() {
            if let (Ok(vm), Ok(c)) = (env.get_java_vm(), env.new_global_ref(&class)) { let _ = BOT.set((vm, c)); }
        }
        static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
        let (d, o) = (PathBuf::from(text(&mut env, &dir)), serde_json::from_str::<Value>(&text(&mut env, &order_)).unwrap_or_default());
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let rt = RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(3).enable_all().build().expect("a runtime"));
            rt.block_on(async { order(&d, &o).await }).to_string()
        })).unwrap_or_else(|_| "{}".into());
        env.new_string(out).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
    }

    /// `Bot.done`: what the page without a window has answered.
    #[no_mangle]
    pub extern "system" fn Java_com_colabaiserver_rust_Bot_done<'a>(mut env: JNIEnv<'a>, _: JClass<'a>, req: jni::sys::jlong, ok: jni::sys::jboolean, data: JString<'a>) {
        let data = text(&mut env, &data);
        crate::agent_tools::agent_browser_reply(req as u64, ok != 0, data);
    }

    /// `Bot.hello`: the app is open, and its class can be called from now on.
    #[no_mangle]
    pub extern "system" fn Java_com_colabaiserver_rust_Bot_hello<'a>(env: JNIEnv<'a>, class: JClass<'a>) {
        if let (Ok(vm), Ok(c)) = (env.get_java_vm(), env.new_global_ref(&class)) { let _ = BOT.set((vm, c)); }
    }

    /// `Bot.show(what, json)`: something for the notifications.
    pub fn show(what: &str, arg: &str) -> Result<(), jni::errors::Error> {
        let Some((vm, class)) = BOT.get() else { return Err(jni::errors::Error::NullPtr("Bot")) };
        let mut env = vm.attach_current_thread()?;
        let (what, arg) = (env.new_string(what)?, env.new_string(arg)?);
        let r = env.call_static_method(<&JClass>::from(class.as_obj()), "show", "(Ljava/lang/String;Ljava/lang/String;)V", &[JValue::Object(&what), JValue::Object(&arg)]);
        if r.is_err() { let _ = env.exception_clear(); }
        r.map(|_| ())
    }

    pub fn browser(req: u64, op: &str, arg: &str) -> Result<(), jni::errors::Error> {
        let Some((vm, class)) = BOT.get() else { return Err(jni::errors::Error::NullPtr("Bot")) };
        let mut env = vm.attach_current_thread()?;
        let (op, arg) = (env.new_string(op)?, env.new_string(arg)?);
        let r = env.call_static_method(<&JClass>::from(class.as_obj()), "browser", "(JLjava/lang/String;Ljava/lang/String;)V", &[JValue::Long(req as i64), JValue::Object(&op), JValue::Object(&arg)]);
        if r.is_err() { let _ = env.exception_clear(); }
        r.map(|_| ())
    }
}

/// Something for the page without a window; its answer comes back with the same number.
pub fn browser(req: u64, op: &str, arg: &str) {
    #[cfg(target_os = "android")]
    if java::browser(req, op, arg).is_ok() { return; }
    let _ = (op, arg);
    crate::agent_tools::agent_browser_reply(req, false, "Il browser non è disponibile con l'app chiusa.".into());
}

/// On a phone: a notification ("says"), a question ("asks") and its end ("asked"), or the user has read ("read").
pub fn show(what: &str, v: &Value) {
    #[cfg(target_os = "android")]
    let _ = java::show(what, &v.to_string());
    let _ = (what, v);
}
