//! The bot: an agent one writes to like to a person, that also works by itself. Reminders, jobs at a time or again and again,
//! things to keep an eye on; it writes first when it has a good reason (heartbeat.rs), and keeps what matters of a chat that
//! never ends (memory.rs, talk.rs).
//!
//! There is one for all the devices of the user, and it lives on one of them: the phone, a computer, a server without a
//! screen (server.rs). There it does its jobs and answers; the others talk to it through Drive (link.rs), and when its home
//! is off the phone takes its place. Reminders need nobody: every device rings by itself.
//!
//! The tasks and the settings are preferences (prefs.json). When a task is due next is worked out by each device
//! (bot_state.json).
//!
//! Some of it comes from projects under the MIT licence: the rounds from moltis, the memory from nanobot (see those files);
//! a job that starts without the chat behind it and the word for "nothing to tell" are ideas of nanobot and PicoClaw.
pub mod autostart;
pub mod hands;
pub mod heartbeat;
pub mod link;
pub mod machine;
pub mod memory;
pub mod phone;
pub mod server;
pub mod talk;
#[cfg(test)]
mod tests;

pub use talk::is_chat;
pub use crate::chat::Spare as Brain;
use crate::chat::{ChatDeltaEvent, ChatOptions, ChatStreamState, HostFuture, LlmChatClient, RiskFuture, ToolHost, ToolStep, WireMessage};
use chrono::{DateTime, Datelike, Duration as Span, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const STATE: &str = "bot_state.json";
/// Where the GPU answered last time (`server_ready`)
const SERVER: &str = "bot_server.json";
/// Jobs in a day. More are a mistake, and each one costs.
const MOST: u32 = 60;
/// Minutes between two runs of a job that goes on for ever, at least.
pub const LEAST: u32 = 15;
/// What a model answers when there is nothing to tell
const NOTHING: &str = "NOTHING_NEW";
/// A job of every day found late by more than this is left for the next day.
const TOO_LATE: i64 = 6 * 3_600_000;
const PAUSE: i64 = 10 * 60_000;
/// The longest job, with the time the user takes to say yes
const LONGEST: Duration = Duration::from_secs(40 * 60);
/// Something the user has asked for, and is waiting for
const LONGEST_ASKED: Duration = Duration::from_secs(3 * 3600);
/// Longer than the longest job
const LEASE: i64 = 45 * 60_000;
/// Where the bot does not live: when to look at what its home has done, and when to do it here if the home is off
const LOOK: i64 = 3 * 60_000;
const INSTEAD: i64 = 10 * 60_000;
/// Something said elsewhere more than this ago is only in the chat, without a notification.
const NEWS: i64 = 12 * 3_600_000;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- when
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct When {
    /// Once: milliseconds since 1970
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// "08:30", every day or only on `days` (1 = Monday)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub days: Vec<u8>,
    /// Again and again: minutes
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every: Option<u32>,
}

fn clock(s: &str) -> Option<NaiveTime> {
    let s = s.trim().replace('.', ":");
    NaiveTime::parse_from_str(&s, "%H:%M").or_else(|_| NaiveTime::parse_from_str(&format!("{s}:00"), "%H:%M")).ok()
}

/// A local time that does not exist (the night the clocks go forward) becomes the one an hour later.
fn moment(day: NaiveDateTime) -> Option<DateTime<Local>> {
    Local.from_local_datetime(&day).earliest().or_else(|| Local.from_local_datetime(&(day + Span::hours(1))).earliest())
}

impl When {
    /// The first time after `now`; `last` = when it was done.
    pub fn next(&self, now: DateTime<Local>, last: Option<i64>) -> Option<i64> {
        let ms = now.timestamp_millis();
        if let Some(at) = self.at {
            return (at > ms).then_some(at);
        }
        if let Some(n) = self.every {
            let step = i64::from(n.max(LEAST)) * 60_000;
            return Some(last.map(|l| l + step).filter(|t| *t > ms).unwrap_or(ms + step));
        }
        let t = clock(self.time.as_deref()?)?;
        (0..9).filter_map(|d| {
            let day: NaiveDate = now.date_naive() + Span::days(d);
            (self.days.is_empty() || self.days.contains(&(day.weekday().number_from_monday() as u8))).then(|| moment(day.and_time(t))).flatten()
        }).map(|d| d.timestamp_millis()).find(|t| *t > ms)
    }

    fn check(&self, now: DateTime<Local>) -> Result<(), String> {
        match (self.at, &self.time, self.every) {
            (Some(at), None, None) if at <= now.timestamp_millis() => Err(format!("that moment is over: now it is {}", now.format("%Y-%m-%d %H:%M"))),
            (Some(_), None, None) => Ok(()),
            (None, Some(t), None) if clock(t).is_none() => Err(format!("`{t}` is not a time like 08:30")),
            (None, Some(_), None) => Ok(()),
            (None, None, Some(n)) if n < LEAST => Err(format!("at least {LEAST} minutes between one time and the next")),
            (None, None, Some(_)) => Ok(()),
            _ => Err("give one of in_minutes, at, time, every_minutes".into()),
        }
    }

    /// For the model: the page has its own words.
    fn words(&self) -> String {
        const DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
        if let Some(at) = self.at.and_then(|a| Local.timestamp_millis_opt(a).single()) {
            return format!("once, {}", at.format("%A %d %B %Y at %H:%M"));
        }
        match (&self.time, self.every) {
            (Some(t), _) if self.days.is_empty() => format!("every day at {t}"),
            (Some(t), _) => format!("at {t} on {}", self.days.iter().filter_map(|d| DAYS.get(usize::from(*d).wrapping_sub(1))).copied().collect::<Vec<_>>().join(", ")),
            (_, Some(n)) if n % 60 == 0 => format!("every {} hours", n / 60),
            (_, n) => format!("every {} minutes", n.unwrap_or(0)),
        }
    }
}

// ---------------------------------------------------------------- tasks and settings, on all the devices
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    /// Who has written it (device_id.txt). Until 1.0.103 it was also who does it
    pub device: String,
    pub title: String,
    pub what: String,
    /// `what` is shown as it is: no model is needed, nor the network
    pub remind: bool,
    pub when: When,
    pub on: bool,
    /// It speaks only when there is something new
    pub news: bool,
}
const TASK: &str = "botTask:";

/// The bot, one for all the devices of the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub id: String,
    pub updated_at: i64,
    pub on: bool,
    /// Where it lives: the device that does its jobs and answers. "" = this one
    pub home: String,
    /// Who thinks: "gpu" = the server on Colab, "<provider id>|<model>" = an API model, "" = never chosen. When it cannot, the
    /// model of reserve of the whole app takes its place (providers.rs).
    pub brain: String,
    /// The last API model chosen: the page offers it again
    pub api: String,
    /// On a phone: it may switch on a small Linux machine of Colab for the programs (machine.rs)
    pub computer: bool,
    /// On a computer: closing the window leaves it at work
    pub stay: bool,
    /// It writes first, when it has a good reason (heartbeat.rs): 0 never, 1 some rounds a day, 2 every hour
    pub wake: u8,
    /// What it looks at when it does: written by the user, never by an agent
    #[serde(skip_serializing_if = "String::is_empty")]
    pub list: String,
    /// From one hour to the other the notifications make no sound
    pub quiet: bool,
    pub from: u8,
    pub to: u8,
}
const SETTINGS: &str = "bot";
impl Default for Settings {
    fn default() -> Self {
        Self { id: SETTINGS.into(), updated_at: 0, on: false, home: String::new(), brain: String::new(), api: String::new(), computer: false, stay: true, wake: 1, list: String::new(), quiet: true, from: 23, to: 7 }
    }
}
impl Settings {
    fn hushed(&self, now: DateTime<Local>) -> bool {
        use chrono::Timelike;
        let h = now.hour() as u8;
        self.quiet && if self.from <= self.to { (self.from..self.to).contains(&h) } else { h >= self.from || h < self.to }
    }
}

/// A device of the user with Daemon: where the bot can live.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Place {
    pub id: String,
    pub updated_at: i64,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    pub os: String,
    pub name: String,
    /// Without a window (server.rs)
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub server: bool,
}
const PLACE: &str = "botAt:";

fn prefs(dir: &Path) -> PathBuf {
    dir.join("prefs.json")
}

/// The name of this device among the ones of the user (live.rs makes it).
pub fn device(dir: &Path) -> String {
    crate::live::device(dir)
}

/// The name of this device for the user: the one of the computer, the model of the phone.
fn device_name() -> String {
    let n = if cfg!(target_os = "android") { phone_model() } else if cfg!(windows) { std::env::var("COMPUTERNAME").ok() } else { std::fs::read_to_string("/proc/sys/kernel/hostname").ok() };
    cut(n.unwrap_or_default().trim(), 40)
}
/// Asked to the system, without starting a program: on Android one started by the app may never come back.
fn phone_model() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        let mut b = [0u8; 128];
        let n = unsafe { libc::__system_property_get(c"ro.product.model".as_ptr(), b.as_mut_ptr().cast()) };
        return usize::try_from(n).ok().filter(|n| *n > 0).map(|n| String::from_utf8_lossy(&b[..n.min(b.len())]).into_owned());
    }
    #[cfg(not(target_os = "android"))]
    None
}

/// This device among the ones of the user, for the page where its home is chosen. Written once, and again every few days so
/// that one no longer used can be told apart.
pub fn present(dir: &Path, server: bool) {
    let id = format!("{PLACE}{}", device(dir));
    let p = Place { id: id.clone(), os: std::env::consts::OS.into(), name: device_name(), server, ..Default::default() };
    let known: Option<Place> = crate::storage::read_list(&prefs(dir)).into_iter().find(|e| e["id"] == id.as_str()).and_then(|e| serde_json::from_value(e).ok());
    let old = known.as_ref().is_none_or(|k| chrono::Utc::now().timestamp_millis() - k.updated_at > 3 * 86_400_000);
    if old || known.is_some_and(|k| Place { updated_at: 0, ..k } != p) { let _ = put(dir, json!(p)); }
}

/// The devices of the user, the last seen first.
pub fn places(dir: &Path) -> Vec<Place> {
    let mut l: Vec<Place> = crate::storage::read_list(&prefs(dir)).into_iter().filter(|e| e["id"].as_str().is_some_and(|i| i.starts_with(PLACE))).filter_map(|e| serde_json::from_value::<Place>(e).ok()).filter(|p| !p.deleted).collect();
    l.sort_by_key(|p| -p.updated_at);
    l
}

/// For the list of the chats, divided by device: who this one is, and the chats whose work was done here.
#[tauri::command]
pub fn chat_devices(ctrl: tauri::State<'_, std::sync::Arc<crate::AppController>>) -> Value {
    let logs = std::fs::read_dir(ctrl.data_dir.join("agent_steps")).into_iter().flatten().flatten();
    let here: Vec<String> = logs.filter_map(|f| f.file_name().to_str()?.strip_suffix(".json").map(String::from)).collect();
    let all: Vec<Value> = places(&ctrl.data_dir).into_iter().map(|p| json!({ "id": p.id.trim_start_matches(PLACE), "os": p.os, "name": p.name, "server": p.server, "seen": p.updated_at })).collect();
    json!({ "me": device(&ctrl.data_dir), "os": std::env::consts::OS, "here": here, "all": all })
}

/// The device where the bot lives.
pub fn home_of(dir: &Path) -> String {
    Some(settings(dir).home).filter(|h| !h.is_empty()).unwrap_or_else(|| device(dir))
}
pub fn is_home(dir: &Path) -> bool {
    home_of(dir) == device(dir)
}

/// The folder of the bot: what it makes and writes down stays there from one time to the next.
pub fn home(dir: &Path) -> PathBuf {
    let own = if cfg!(target_os = "android") || dir.starts_with(std::env::temp_dir()) { dir.join("workspace").join("Bot") } else { crate::harness::own_folder(&crate::harness::default_workspace_dir(dir)).join("Bot") };
    if std::fs::create_dir_all(&own).is_ok() { own } else { crate::harness::default_workspace_dir(dir) }
}

/// All the tasks, of every device.
pub fn tasks(dir: &Path) -> Vec<Task> {
    crate::storage::read_list(&prefs(dir)).into_iter().filter(|e| e["id"].as_str().is_some_and(|i| i.starts_with(TASK))).filter_map(|e| serde_json::from_value::<Task>(e).ok()).filter(|t| !t.deleted).collect()
}

pub fn settings(dir: &Path) -> Settings {
    settings_in(&crate::storage::read_list(&prefs(dir)))
}
fn settings_in(l: &[Value]) -> Settings {
    if let Some(s) = l.iter().find(|e| e["id"] == SETTINGS).and_then(|e| serde_json::from_value(e.clone()).ok()) { return s; }
    // until 1.0.103 every device had its own: the one that was on, and there it lives. The same answer on all of them
    let old = l.iter().filter(|e| e["id"].as_str().is_some_and(|i| i.starts_with("bot:"))).max_by_key(|e| (e["on"] == true, e["updatedAt"].as_i64()));
    let home = old.and_then(|e| e["id"].as_str()).map(|i| i.trim_start_matches("bot:").to_string()).unwrap_or_default();
    old.and_then(|e| serde_json::from_value::<Settings>(e.clone()).ok()).map(|s| Settings { id: SETTINGS.into(), home, ..s }).unwrap_or_default()
}

fn put(dir: &Path, mut e: Value) -> Result<(), String> {
    e["updatedAt"] = json!(chrono::Utc::now().timestamp_millis());
    crate::storage::update_list(&prefs(dir), |l| {
        l.retain(|x| x["id"] != e["id"]);
        l.push(e);
        Ok(())
    })
}

pub fn save_settings(dir: &Path, s: &Settings) -> Result<(), String> {
    let home = if s.home.is_empty() { device(dir) } else { s.home.clone() };
    put(dir, json!(Settings { id: SETTINGS.into(), home, ..s.clone() }))?;
    changed();
    Ok(())
}

pub fn save(dir: &Path, mut t: Task) -> Result<Task, String> {
    if t.what.trim().is_empty() { return Err("Scrivi che cosa deve fare.".into()); }
    if t.on { t.when.check(Local::now()).map_err(|_| "Scegli quando: un momento che deve ancora venire, un orario o ogni quanto.".to_string())?; }
    if t.id.is_empty() { t.id = format!("{TASK}{}", uuid::Uuid::new_v4().simple()); }
    if t.device.is_empty() { t.device = device(dir); }
    if t.title.trim().is_empty() { t.title = t.what.trim().lines().next().unwrap_or("").chars().take(40).collect(); }
    put(dir, json!(t))?;
    changed();
    Ok(t)
}

pub fn remove(dir: &Path, id: &str) -> Result<(), String> {
    let t = tasks(dir).into_iter().find(|t| t.id == id).ok_or("Questo compito non c'è più.")?;
    put(dir, json!(Task { deleted: true, ..t }))?;
    changed();
    Ok(())
}

// ---------------------------------------------------------------- what is known only here
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Past {
    pub next: Option<i64>,
    /// The version of the task `next` was worked out for
    of: i64,
    pub last: Option<i64>,
    pub failed: bool,
    /// What it said last time
    pub said: String,
    tries: u32,
    /// Why it will be tried again
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trouble: String,
    /// When what is above has changed (not `next`): the newest is the one of all the devices
    pub at: i64,
    /// Where the bot does not live: when to look again at what its home has done
    #[serde(skip_serializing_if = "Option::is_none")]
    look: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct State {
    pub tasks: BTreeMap<String, Past>,
    day: String,
    jobs: u32,
    /// The last round (heartbeat.rs), and what it has to tell
    round: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    events: Vec<String>,
    /// What this device has already notified
    #[serde(skip_serializing_if = "Vec::is_empty")]
    told: Vec<String>,
}

static STATES: Mutex<()> = Mutex::new(());

fn change<R>(dir: &Path, f: impl FnOnce(&mut State) -> R) -> R {
    let _one = lock(&STATES);
    let before: State = crate::storage::read_json_with_backup(&dir.join(STATE)).unwrap_or_default();
    let mut s = before.clone();
    let r = f(&mut s);
    if s != before {
        let _ = crate::storage::atomic_write_str(&dir.join(STATE), &serde_json::to_string(&s).unwrap_or_default(), false);
    }
    r
}

/// The tasks that are on, and when each one is due. One just made or changed is worked out again.
pub fn plan(dir: &Path, now: DateTime<Local>) -> (Vec<Task>, State) {
    let all = tasks(dir);
    let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
    let on: Vec<Task> = if settings(dir).on { all.iter().filter(|t| t.on).cloned().collect() } else { vec![] };
    let s = change(dir, |s| {
        s.tasks.retain(|id, _| ids.contains(&id.as_str()));
        for t in &on {
            let p = s.tasks.entry(t.id.clone()).or_default();
            if p.of != t.updated_at {
                (p.of, p.tries, p.look) = (t.updated_at, 0, None);
                // once, and its moment has come while nobody was here: it is due (if nobody has done it elsewhere)
                p.next = t.when.next(now, p.last).or(t.when.at.filter(|a| *a > t.updated_at && p.last.is_none_or(|l| l < *a)));
            }
        }
        s.clone()
    });
    (on, s)
}

/// Is it up to this device when the bot lives elsewhere and its home is off? Only the phone: it is the one always on.
fn stands_in() -> bool {
    cfg!(any(target_os = "android", test))
}

/// When this device has something to do for a task: at its time if it is a reminder or the bot lives here; else a phone looks
/// a moment later at what the home has done.
fn wake_for(t: &Task, p: &Past, here: bool, now: i64) -> Option<i64> {
    let next = p.next?;
    if t.remind || here { return Some(next); }
    if !stands_in() { return None; }
    Some(p.look.unwrap_or(next + LOOK).max(now.min(next + INSTEAD)))
}

/// When something is due next on this device.
pub fn next_at(dir: &Path) -> Option<i64> {
    let now = Local::now();
    let (on, s) = plan(dir, now);
    let here = is_home(dir);
    on.iter().filter_map(|t| wake_for(t, s.tasks.get(&t.id)?, here, now.timestamp_millis())).chain(heartbeat::next(dir, now)).min()
}

// ---------------------------------------------------------------- who thinks
pub type Later<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A question with a yes or a no, for who is not in front of the screen.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    pub id: String,
    pub chat: String,
    pub label: String,
    pub detail: String,
    /// The device where the answer is waited for, if it is not this one
    pub device: String,
}

/// What the app knows and a phone asleep does not, and the other way round.
pub trait Hands: Send + Sync {
    /// The model behind a choice, if it can answer now.
    fn brain<'a>(&'a self, target: &'a str) -> Later<'a, Option<Brain>>;
    /// The tools of the app.
    fn host<'a>(&'a self, chat: &'a str) -> Later<'a, Option<Arc<dyn ToolHost>>>;
    fn effort(&self) -> Later<'_, String>;
    fn search_key(&self) -> Later<'_, String>;
    /// The engine of the app.
    fn engine(&self) -> Option<&Arc<crate::AppController>> {
        None
    }
    /// The answers at work, for Stop, for what the user adds and for the other devices.
    fn runs(&self) -> Option<&crate::chat_runs::Runs> {
        self.engine().map(|c| &*c.runs)
    }
    /// Little battery: jobs wait, reminders do not.
    fn tired(&self) -> bool {
        false
    }
    /// Something is going on, for the page: the title of the job, "" = nothing. `where_` = the system of the device that does
    /// it, if it is another one.
    fn doing(&self, _title: &str, _where: &str) {}
    /// An answer begins: { id, chat, title, at, model }. Then its pieces.
    fn begins(&self, _message: &Value) {}
    fn heard(&self, _ev: &ChatDeltaEvent) {}
    /// How long a question waits for the user; None = there is no way to reach them.
    fn patience(&self) -> Option<Duration> {
        None
    }
    /// The user must say yes or no: shows it where they can see it.
    fn asks(&self, _q: &Ask) {}
    /// That question is over.
    fn asked(&self, _id: &str) {}
}

/// The access to Drive, if the user has signed in…
async fn drive(hands: &dyn Hands) -> Option<link::Access> {
    access(hands.engine()?).await
}
/// …and wants that the devices talk to each other.
async fn access(ctrl: &crate::AppController) -> Option<link::Access> {
    if !crate::live::shared(&ctrl.data_dir) { return None; }
    crate::sync::ready_access(ctrl).await
}

/// Who thinks for the bot, and who takes its place.
pub async fn brain(dir: &Path, hands: &dyn Hands) -> Result<(Brain, Option<Brain>), String> {
    let (s, backup) = (settings(dir), crate::providers::backup_in(&crate::storage::read_list(&prefs(dir))));
    let first = if s.brain.is_empty() { None } else { hands.brain(&s.brain).await };
    let other = if backup.is_empty() || backup == s.brain { None } else { hands.brain(&backup).await };
    if let Some(b) = first { return Ok((b, other)); }
    if let Some(b) = other { return Ok((b, None)); }
    Err(no_brain(&s.brain))
}

fn no_brain(own: &str) -> String {
    match own {
        "" => "Non so ancora con quale modello ragionare: sceglilo nelle mie impostazioni.",
        "gpu" => "Il server Colab è spento, e non c'è un modello di riserva: accendilo, oppure scegli un modello API nelle mie impostazioni.",
        _ => "Il mio modello non c'è più: scegline un altro nelle mie impostazioni.",
    }.into()
}

/// Where the GPU answers, for the phone asleep.
pub fn server_ready(dir: &Path, url: &str, model: &str) {
    let v = json!({ "url": url, "model": model });
    if crate::storage::read_json_with_backup::<Value>(&dir.join(SERVER)).as_ref() != Some(&v) {
        let _ = crate::storage::atomic_write_str(&dir.join(SERVER), &v.to_string(), false);
    }
}

pub fn last_server(dir: &Path) -> Option<(String, String)> {
    let v: Value = crate::storage::read_json_with_backup(&dir.join(SERVER))?;
    Some((v["url"].as_str().filter(|u| !u.is_empty())?.to_string(), v["model"].as_str()?.to_string()))
}

// ---------------------------------------------------------------- what it says
/// What the bot has to say.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Said {
    pub id: String,
    pub task: String,
    pub title: String,
    /// The first line of the notification, and the rest
    pub line: String,
    pub text: String,
    pub remind: bool,
    pub failed: bool,
    /// Without sound: it is night
    pub hushed: bool,
    pub at: i64,
}

/// The text of an answer in a notification: no marks of Markdown, no numbers of the sources.
pub fn plain(md: &str) -> String {
    static MARKS: std::sync::LazyLock<[(regex::Regex, &str); 7]> = std::sync::LazyLock::new(|| {
        [(r"(?s)```.*?(```|$)", "[…]"), (r"!?\[([^\]]*)\]\([^)\s]*\)", "$1"), (r"\s?\[\d{1,3}(?:\s*,\s*\d{1,3})*\]", ""), (r"(?m)^[ \t]{0,3}#{1,6}[ \t]+", ""), (r"\*\*|__|`", ""), (r"(?m)^[ \t]*[-*+][ \t]+", "• "), (r"\n{3,}", "\n\n")]
            .map(|(p, to)| (regex::Regex::new(p).expect("a pattern of this file"), to))
    });
    MARKS.iter().fold(md.trim().to_string(), |t, (re, to)| re.replace_all(&t, *to).into_owned()).trim().to_string()
}

fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) { Some((i, _)) => format!("{}…", s[..i].trim_end()), None => s.to_string() }
}

fn first_line(text: &str) -> String {
    cut(plain(text).lines().find(|l| !l.trim().is_empty()).unwrap_or(""), 140)
}

/// A message of the bot as a notification. If it had to do without something (its model, the computer for the programs) it
/// says so.
fn said_of(dir: &Path, m: &Value) -> Said {
    let s = |k: &str| m[k].as_str().unwrap_or("").to_string();
    let text = s("content");
    let notes: Vec<&str> = m["toolSteps"].as_array().into_iter().flatten().filter(|t| matches!(t["kind"].as_str(), Some("switch" | "less"))).filter_map(|t| t["label"].as_str()).collect();
    let body = cut(&plain(&text), 1500);
    let remind = m["remind"] == true;
    Said {
        id: s("id"), task: s("task"), title: Some(s("title")).filter(|t| !t.is_empty()).unwrap_or_else(|| "Prometio".into()), line: first_line(&text),
        text: if notes.is_empty() { body } else { format!("{body}\n\n{}", notes.join("\n")) },
        remind, failed: m["failed"] == true, hushed: !remind && settings(dir).hushed(Local::now()), at: talk::at(m),
    }
}

/// True the first time: this device has not notified it yet.
fn first_time(dir: &Path, id: &str) -> bool {
    change(dir, |s| {
        if s.told.iter().any(|t| t == id) { return false; }
        s.told.push(id.to_string());
        let n = s.told.len();
        s.told.drain(..n.saturating_sub(60));
        true
    })
}

/// What the bot has said on another device, that the user has not seen: by itself, or in answer to something written here
/// (the program that was waiting for it may have been closed). It is notified here too.
/// Reminders, replies to messages sent from this device, and (on Android) proactive Bot messages never get silenced just
/// because another device (e.g. an unattended PC left on the Bot tab) updated `t.read`: `first_time` still guarantees
/// each device notifies at most once.
pub fn news(dir: &Path, l: &[Value]) -> Vec<Said> {
    let (now, t, me) = (Local::now().timestamp_millis(), talk::read(dir), device(dir));
    let written_here = |m: &Value| m["to"].as_array().is_some_and(|to| t.messages.iter().any(|x| x["by"] == me.as_str() && to.contains(&x["id"])));
    l.iter()
        .filter(|m| {
            let reply_here = written_here(m);
            let remind = m["remind"] == true;
            let cutoff = if remind || reply_here || cfg!(target_os = "android") { now - NEWS } else { (now - NEWS).max(t.read) };
            m["role"] == "assistant" && m["by"] != me.as_str() && (m["own"] == true || reply_here) && talk::at(m) > cutoff
        })
        .filter(|m| first_time(dir, m["id"].as_str().unwrap_or("")))
        .map(|m| said_of(dir, m))
        .collect()
}

// ---------------------------------------------------------------- the work
/// Two alarms, or an alarm and the app, do not do the same things twice.
static AT_WORK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// Urgent reminders have their own lock so they never wait behind a long-running bot job.
static REMIND_WORK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Nobody to think with: enough for a reminder.
struct Nobody;
impl Hands for Nobody {
    fn brain<'a>(&'a self, _: &'a str) -> Later<'a, Option<Brain>> { Box::pin(async { None }) }
    fn host<'a>(&'a self, _: &'a str) -> Later<'a, Option<Arc<dyn ToolHost>>> { Box::pin(async { None }) }
    fn effort(&self) -> Later<'_, String> { Box::pin(async { String::new() }) }
    fn search_key(&self) -> Later<'_, String> { Box::pin(async { String::new() }) }
}

/// Only the reminders that are due: the phone has a few seconds, and does not let the bot do more.
pub async fn remind(dir: &Path) -> Vec<Said> {
    due(dir, &Nobody, true).await
}

/// Does what is due: the reminders, the jobs if the bot lives here (or if its home is off), a round if it is time.
pub async fn work(dir: &Path, hands: &dyn Hands) -> Vec<Said> {
    let mut out = due(dir, hands, false).await;
    if heartbeat::next(dir, Local::now()).is_some_and(|t| t <= Local::now().timestamp_millis()) {
        let _one = AT_WORK.lock().await;
        hands.doing("Il suo giro", "");
        out.extend(heartbeat::round(dir, hands).await);
        hands.doing("", "");
    }
    if is_home(dir) && settings(dir).on && !hands.tired() && memory::dream(dir, hands).await {
        changed();
        share(hands);
    }
    out
}

/// The memory of the app has changed: it reaches the other devices with the rest (sync.rs) and via `daemon-bot`.
fn share(hands: &dyn Hands) {
    // Only spawn on Tauri's runtime when the UI app is running; in Android background (`Alone`),
    // `phone::order` awaits `link::meet` right after, which already carries `agent_memory.json`.
    if !hands::app_running() { return; }
    let Some(ctrl) = hands.engine().cloned() else { return };
    tauri::async_runtime::spawn(async move { let _ = crate::sync::sync_core(&ctrl).await; });
}

/// What is due and is up to this device, the reminders first.
fn first_due(dir: &Path, now: DateTime<Local>, only_reminders: bool) -> Option<(Task, i64)> {
    let ms = now.timestamp_millis();
    let (on, s) = plan(dir, now);
    let here = is_home(dir);
    on.into_iter().filter(|t| t.remind || !only_reminders).filter_map(|t| {
        let p = s.tasks.get(&t.id)?;
        let at = p.next?;
        (at <= ms && wake_for(&t, p, here, ms)? <= ms).then_some((t, at))
    }).min_by_key(|(t, at)| (!t.remind, *at))
}

async fn due(dir: &Path, hands: &dyn Hands, only_reminders: bool) -> Vec<Said> {
    let _one = if only_reminders { REMIND_WORK.lock().await } else { AT_WORK.lock().await };
    let mut out = Vec::new();
    // one at a time, and looking again: a job can take minutes
    for _ in 0..20 {
        let now = Local::now();
        let ms = now.timestamp_millis();
        let Some((t, at)) = first_due(dir, now, only_reminders) else { break };
        let set = |f: &dyn Fn(&mut Past)| change(dir, |s| if let Some(p) = s.tasks.get_mut(&t.id) { f(p) });
        if t.when.time.is_some() && ms - at > TOO_LATE && !t.remind {
            set(&|p| { p.next = t.when.next(now, p.last); p.look = None; });
            continue;
        }
        // the bot lives elsewhere: done here only when its home is off, and has had the time to do it
        if !t.remind && !is_home(dir) && (link::home_on() || ms < at + INSTEAD) {
            set(&|p| p.look = Some(if ms < at + INSTEAD { at + INSTEAD } else { ms + 10 * 60_000 }));
            continue;
        }
        // marked before it starts: a second window of the app does not do it too, and one that was interrupted is found again
        set(&|p| p.next = Some(ms + LEASE));
        if let Some(said) = one(dir, hands, &t, Some(at)).await { out.push(said); }
    }
    hands.doing("", "");
    out
}

/// One task now, because the user wants to see it.
pub async fn try_now(dir: &Path, hands: &dyn Hands, id: &str) -> Result<Option<Said>, String> {
    let t = tasks(dir).into_iter().find(|t| t.id == id).ok_or("Questo compito non c'è più.")?;
    let _one = AT_WORK.lock().await;
    let said = one(dir, hands, &t, None).await;
    hands.doing("", "");
    Ok(said)
}

/// Another job today? Counted here.
fn another_job(dir: &Path) -> bool {
    let today = Local::now().format("%F").to_string();
    change(dir, |s| { if s.day != today { (s.day, s.jobs) = (today.clone(), 0); } s.jobs += 1; s.jobs <= MOST })
}

/// `due` = the moment it was for; None = the user has asked for it now.
async fn one(dir: &Path, hands: &dyn Hands, t: &Task, due: Option<i64>) -> Option<Said> {
    let ms = || Local::now().timestamp_millis();
    let by_hand = due.is_none();
    let later = |by: i64| change(dir, |s| if let Some(p) = s.tasks.get_mut(&t.id) { p.next = Some(ms() + by); });
    if !t.remind && !by_hand {
        if hands.tired() { later(30 * 60_000); return None; }
        if !another_job(dir) { later(6 * 3_600_000); return None; }
    }
    let past = plan(dir, Local::now()).1.tasks.get(&t.id).cloned().unwrap_or_default();
    // the same name on every device: what rings on two of them is one message in the chat
    let id = match due { Some(d) => format!("bot-{}-{d}", t.id.trim_start_matches(TASK)), None => new_id() };
    let mut hopeless = false;
    let (done, error) = if t.remind {
        (Done { state: ChatStreamState { content: t.what.clone(), ..ChatStreamState::start(&id) }, ..Default::default() }, None)
    } else {
        hands.doing(&t.title, "");
        match brain(dir, hands).await {
            Err(why) => (Done { state: ChatStreamState::start(&id), ..Default::default() }, Some(why)),
            Ok((b, other)) => {
                let last = other.clone().unwrap_or_else(|| b.clone());
                let d = think(dir, hands, b, other, Errand { chat: talk::JOB, id: id.clone(), title: t.title.clone(), history: vec![WireMessage::user(order(t, &past.said))], makes: false }).await;
                let why = failed(&d.state);
                hopeless = why.is_some() && crate::chat::lately_stuck(&last);
                (d, why)
            }
        }
    };
    // a phone in a tunnel, a service with too much to do: again in a while, and it is told only if it does not end. Without
    // credit it is told at once.
    if error.is_some() && !by_hand && !hopeless && past.tries < 2 {
        let why = error.unwrap_or_default();
        change(dir, |s| if let Some(p) = s.tasks.get_mut(&t.id) { p.tries += 1; p.trouble = why.split(". ").next().unwrap_or("").to_string(); p.next = Some(ms() + PAUSE * i64::from(p.tries)); p.at = ms(); });
        changed();
        return None;
    }
    let now = Local::now();
    let silent = error.is_none() && t.news && done.state.content.contains(NOTHING);
    let text = error.clone().map(|e| format!("Non ci sono riuscito. {e}")).unwrap_or_else(|| done.state.content.replace(NOTHING, "").trim().to_string());
    if error.is_some() { heartbeat::event(dir, format!("the job «{}» did not succeed: {}", t.title, error.as_deref().unwrap_or(""))); }
    change(dir, |s| {
        let p = s.tasks.entry(t.id.clone()).or_default();
        (p.last, p.tries, p.failed, p.look, p.at) = (Some(now.timestamp_millis()), 0, error.is_some(), None, now.timestamp_millis());
        p.trouble.clear();
        if !by_hand || p.next.is_none() { p.next = t.when.next(now, p.last); }
        if !silent && error.is_none() { p.said = cut(&text, 2500); }
    });
    // done once and for all: it stays in the list, switched off (if the user has not changed it meanwhile)
    if t.when.at.is_some() && !by_hand && tasks(dir).iter().any(|x| x == t) { let _ = put(dir, json!(Task { on: false, ..t.clone() })); }
    changed();
    if silent { return None; }
    // a reminder of this moment that has already been notified here: another device has rung first
    let known = !first_time(dir, &id);
    let said = tell(dir, &done, Tell { text, task: t.id.clone(), title: t.title.clone(), remind: t.remind, failed: error.is_some(), own: true, at: if t.remind { due } else { None }, ..Default::default() });
    (!known).then_some(said)
}

/// What is told of a work that is over.
#[derive(Default)]
struct Tell {
    text: String,
    task: String,
    title: String,
    remind: bool,
    failed: bool,
    own: bool,
    /// The messages it answers
    to: Vec<String>,
    at: Option<i64>,
    /// Stopped by the user
    halted: bool,
}

/// Puts it in the chat, where every device finds it, and makes its notification.
fn tell(dir: &Path, done: &Done, t: Tell) -> Said {
    let mut m = json!({ "id": done.state.message_id, "role": "assistant", "at": t.at.unwrap_or_else(|| Local::now().timestamp_millis()), "by": device(dir), "content": t.text });
    for (k, on) in [("remind", t.remind), ("failed", t.failed), ("own", t.own), ("halted", t.halted)] { if on { m[k] = json!(true); } }
    if !t.task.is_empty() { m["task"] = json!(t.task); }
    if !t.title.is_empty() { m["title"] = json!(t.title); }
    if !t.to.is_empty() { m["to"] = json!(t.to); }
    talk::dress(&mut m, &done.state, &done.line, &done.model);
    if done.ms > 1500 { m["workMs"] = json!(done.ms); }
    let said = said_of(dir, &m);
    if t.own { first_time(dir, &said.id); }
    talk::add(dir, m);
    said
}

fn failed(st: &ChatStreamState) -> Option<String> {
    let e = st.error.as_deref().map(|e| e.split("\n\n").next().unwrap_or(e).to_string());
    e.or_else(|| st.content.trim().is_empty().then(|| "Il modello non ha risposto.".to_string()))
}

fn new_id() -> String {
    format!("bot-{}", uuid::Uuid::new_v4().simple())
}

/// The job as the model reads it. It does not see the chat: everything is here.
fn order(t: &Task, said: &str) -> String {
    let news = if t.news { format!("\n- If there is nothing new, or its condition is not met, answer only {NOTHING}: the user is not disturbed. If you could not check, say it instead.") } else { String::new() };
    let before = if said.is_empty() { String::new() } else { format!("\n\nWhat you told the user the last time (do not repeat it as if it were new):\n<last_time>\n{}\n</last_time>", cut(said, 1500)) };
    format!("{}\n\n[App] This is the job «{}» of the user's bot, started by itself now: do it, do not plan it again. Nobody is in front of the screen, so nobody can answer a question.\n- Your answer arrives as a notification: the first line has the essential in at most 100 characters, then the details, short.{news}{before}", t.what.trim(), t.title)
}

/// A piece of work for a model.
struct Errand {
    /// The chat it belongs to: `talk::CHAT` = the user waits for it, `talk::JOB` = the bot does it by itself
    chat: &'static str,
    /// The name of the message it becomes
    id: String,
    title: String,
    history: Vec<WireMessage>,
    /// It may give itself tasks. Not in a job: one that makes others would never end
    makes: bool,
}

/// How it went.
#[derive(Default)]
struct Done {
    state: ChatStreamState,
    line: Vec<Value>,
    model: String,
    ms: i64,
    stopped: bool,
}

/// The line where the answers of a model wait for their turn, and how many it writes together: the same as in the other
/// chats (chat_runs.rs).
fn line_of(b: &Brain) -> (String, usize) {
    if crate::providers::is_external(&b.url) { return (b.url.clone(), crate::chat_runs::API_PLACES); }
    (format!("gpu|{}", b.alias), crate::chat::slots_of(&b.url, &b.alias).unwrap_or(1))
}

/// One answer of the bot, with all its tools and nobody in front of the screen: what needs a yes is asked with a
/// notification, and not done if nobody answers.
async fn think(dir: &Path, hands: &dyn Hands, b: Brain, spare: Option<Brain>, e: Errand) -> Done {
    let began = std::time::Instant::now();
    let own = crate::chat_runs::Runs::default();
    let (runs, client) = (hands.runs().unwrap_or(&own), hands.engine().map_or_else(LlmChatClient::new, |c| c.chat.for_answer()));
    client.set_search_key(&hands.search_key().await);
    let less = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let api = hands.engine().map(|c| Arc::clone(&c.api));
    let host: Arc<dyn ToolHost> = Arc::new(Tools { inner: hands.host(e.chat).await, makes: e.makes, computer: computer(dir, api), dir: dir.to_path_buf(), less: Arc::clone(&less) });
    client.set_options(ChatOptions { chat: e.chat.into(), data_dir: Some(dir.to_path_buf()), host: Some(host), model_name: b.name.clone(), search_focus: "all".into(), alone: true, wait: hands.patience(), spare, ..Default::default() });
    let (name, places) = line_of(&b);
    let run = runs.add(e.chat, &e.id, client, &name, places);
    let line = Mutex::new(talk::Line::default());
    hands.begins(&json!({ "id": e.id, "chat": e.chat, "title": e.title, "at": Local::now().timestamp_millis(), "model": b.name }));
    let open: Mutex<BTreeMap<String, String>> = Default::default(); // step → its question
    let hear = |ev: ChatDeltaEvent| {
        lock(&run.state).apply(&ev);
        lock(&line).apply(&ev);
        if let Some(s) = ev.tool_step.as_ref().filter(|s| s.kind == "approval") {
            match s.detail.as_deref().and_then(|d| d.split_once('\u{1}')) {
                Some((id, detail)) if !s.done => {
                    lock(&open).insert(s.id.clone(), id.into());
                    hands.asks(&Ask { id: id.into(), chat: e.chat.into(), label: s.label.clone(), detail: crate::permissions::unpacked(detail), device: String::new() });
                }
                _ => if let Some(id) = lock(&open).remove(&s.id) { hands.asked(&id); },
            }
        }
        hands.heard(&ev);
    };
    let mut ended = true;
    if runs.turn(&run, |_| {}).await {
        run.set_url(&b.url);
        let effort = hands.effort().await;
        let work = run.client.stream_chat(&b.url, &b.alias, e.history, &effort, true, true, home(dir), Some(persona(dir, e.chat)), None, e.id.clone(), &hear);
        ended = tokio::time::timeout(if e.chat == talk::CHAT { LONGEST_ASKED } else { LONGEST }, crate::journal::for_answer(&e.id, work)).await.is_ok();
        #[cfg(any(target_os = "linux", windows))]
        crate::shell::answer_ends(e.chat).await;
    }
    let mut st = lock(&run.state).clone();
    let stopped = run.client.is_stopped();
    if !ended && st.error.is_none() {
        st.error = Some("Ci ha messo troppo tempo.".into());
        hands.heard(&ChatDeltaEvent::end(&e.id, st.error.clone()));
    }
    st.done = true;
    if less.load(std::sync::atomic::Ordering::SeqCst) {
        st.tool_steps.push(ToolStep { id: "less".into(), kind: "less".into(), label: "Senza programmi: quelli dal telefono non sono partiti".into(), detail: None, done: true });
    }
    runs.end(&run);
    let line = lock(&line).all().to_vec();
    Done { state: st, line, model: b.name, ms: began.elapsed().as_millis() as i64, stopped }
}

/// Who it is, and what was said before the messages it reads.
fn persona(dir: &Path, chat: &str) -> String {
    let place = if cfg!(target_os = "android") { "on their phone" } else { "on their computer" };
    let mut p = format!(
        "You are Prometio, the user's personal AI assistant: one for all their devices, always there, now {place}. \
        Speak naturally, warmly, and concisely — like a capable friend texting back on a messaging app. \
        Never narrate your internal tools, reasoning steps, or technical plumbing unless the user specifically asks; just do the work quietly and give the clear result. \
        Remember the user proactively: whenever they share personal facts, preferences, routines, names, places, projects, or ask you to remember something, call `memory_save` immediately (and `memory_delete` when something is corrected or outdated) so you remember it across every future conversation and device. \
        Your workspace folder is yours and stays from one time to the next: keep larger notes, lists, or scripts there when useful. \
        When they ask you to remind them, check something later, or monitor something periodically, create a task with `{TOOL}`."
    );
    if chat == talk::CHAT { p.push_str(" When an action needs their approval, the app prompts them automatically (also with a notification): go ahead and act instead of asking in prose first."); }
    let memo = talk::read(dir).memo.text;
    if !memo.is_empty() { p.push_str(&format!("\n\nWhat you and the user said before the messages below, in short:\n{memo}")); }
    p
}

// ---------------------------------------------------------------- the user writes
/// What the user has added to an answer being written: name of the message and its words.
static ADDED: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The user has written, here or on another device: it is in the chat from now on. Who is writing an answer reads it at the
/// next step; else `answer` finds it.
pub fn hear(dir: &Path, hands: &dyn Hands, m: Value) {
    let text = m["content"].as_str().unwrap_or("").trim().to_string();
    let bare = m["images"].as_array().is_none_or(Vec::is_empty) && m["files"].as_array().is_none_or(Vec::is_empty);
    let run = hands.runs().and_then(|r| r.of(talk::CHAT)).filter(|r| !r.client.is_stopped());
    if let Some(r) = run.filter(|_| bare && !text.is_empty()) {
        lock(&ADDED).push((m["id"].as_str().unwrap_or("").to_string(), text.clone()));
        r.client.push_steer(text);
    }
    talk::add(dir, m);
}

/// Answers what the user has written and nobody has answered: where the bot lives, or here if its home is off. `here` = the
/// request comes from another device, that has already looked for its home.
pub async fn answer(dir: &Path, hands: &dyn Hands, here: bool) -> Vec<Said> {
    static TALKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = TALKING.lock().await; // what was written meanwhile is answered next
    let mut out = Vec::new();
    let mut away = !here && !is_home(dir);
    for _ in 0..6 {
        let asks: Vec<Value> = talk::read(dir).waiting().into_iter().cloned().collect();
        if asks.is_empty() { break; }
        if away {
            if let Some(said) = there(dir, hands, &asks).await { out.extend(said); continue; }
            away = false;
        }
        out.push(answer_here(dir, hands, &asks).await);
    }
    hands.doing("", "");
    if !out.is_empty() && !away { memory::consolidate(dir, hands).await; }
    out
}

fn names(l: &[Value]) -> Vec<String> {
    l.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect()
}

async fn answer_here(dir: &Path, hands: &dyn Hands, asks: &[Value]) -> Said {
    let words = asks.iter().filter_map(|m| m["content"].as_str()).find(|t| !t.trim().is_empty()).unwrap_or("").trim().to_string();
    hands.doing(&cut(&words, 40), "");
    lock(&ADDED).clear();
    let memories = std::fs::metadata(dir.join("agent_memory.json")).and_then(|m| m.modified()).ok();
    // after the question also when the clock of the other device is a little ahead
    let began = Local::now().timestamp_millis().max(asks.iter().map(talk::at).max().unwrap_or(0) + 1);
    let (done, error) = match brain(dir, hands).await {
        Ok((b, other)) => { let d = think(dir, hands, b, other, Errand { chat: talk::CHAT, id: new_id(), title: String::new(), history: talk::history(dir), makes: true }).await; let e = failed(&d.state); (d, e) }
        Err(e) => (Done { state: ChatStreamState::start(&new_id()), ..Default::default() }, Some(e)),
    };
    // what was added while it worked, and read
    let read: Vec<String> = lock(&ADDED).drain(..).filter(|(_, t)| done.state.tool_steps.iter().any(|s| s.kind == "user" && s.label == *t)).map(|(id, _)| id).collect();
    let at = if read.is_empty() { began } else { Local::now().timestamp_millis().max(began) };
    let to: Vec<String> = names(asks).into_iter().chain(read).collect();
    let content = done.state.content.trim().to_string();
    let (text, bad) = match error { Some(_) if done.stopped => (content, false), Some(e) if content.is_empty() => (format!("Non ci sono riuscito. {e}"), true), Some(e) => (format!("{content}\n\n⚠ {e}"), true), None => (content, false) };
    let said = tell(dir, &done, Tell { text, failed: bad, to, at: Some(at), halted: done.stopped, ..Default::default() });
    if std::fs::metadata(dir.join("agent_memory.json")).and_then(|m| m.modified()).ok() != memories {
        changed();
        share(hands);
    }
    said
}

/// The bot lives on another device: gives it what the user has written, and waits for the answer (and for what it says
/// meanwhile). None = its home is off, or it has stopped in the middle.
async fn there(dir: &Path, hands: &dyn Hands, asks: &[Value]) -> Option<Vec<Said>> {
    let access = drive(hands).await?;
    let (home, ids) = (home_of(dir), names(asks));
    let answered = || talk::read(dir).messages.iter().find(|m| m["to"].as_array().is_some_and(|l| l.iter().any(|x| ids.iter().any(|i| x == i.as_str())))).map(|m| said_of(dir, m));
    let mut said = news(dir, &link::meet(dir, &access).await.ok()?.news);
    // the answer comes first, once: somebody else here may have told it already
    let with = |mut said: Vec<Said>, s: Said| {
        let mine = said.iter().any(|x| x.id == s.id) || first_time(dir, &s.id) || cfg!(target_os = "android");
        said.retain(|x| x.id != s.id);
        if mine { said.insert(0, s); }
        said
    };
    if let Some(s) = answered() { return Some(with(said, s)); }
    if !link::home_on() { return None; }
    let os = places(dir).into_iter().find(|p| p.id.trim_start_matches(PLACE) == home).map(|p| p.os).unwrap_or_default();
    hands.doing("Lo passo", &os);
    if !link::hand(&access, &home, &json!({ "chat": talk::CHAT, "kind": "tell", "messages": asks })).await.unwrap_or(false) {
        link::silent();
        return None;
    }
    hands.doing("Ci pensa lui", &os);
    let (since, mut shown, mut lost) = (std::time::Instant::now(), Vec::<String>::new(), 0);
    while since.elapsed() < LONGEST_ASKED {
        tokio::time::sleep(Duration::from_secs(match since.elapsed().as_secs() { 0..60 => 3, 60..600 => 7, _ => 20 })).await;
        if let Ok(m) = link::meet(dir, &access).await { said.extend(news(dir, &m.news)); }
        if let Some(s) = answered() {
            for id in &shown { hands.asked(id); }
            return Some(with(said, s));
        }
        let Some((v, age)) = link::live(&access, &home).await else { lost += 1; if lost > 4 { return None; } continue };
        // at work it is heard every few seconds: silent for so long, it has been switched off in the middle
        lost = if age > 100_000 { lost + 1 } else { 0 };
        if lost > 4 { return None; }
        questions(&v, &home, hands, &mut shown);
    }
    None
}

/// The questions that are open where the bot lives are shown here too; the ones that are over go away.
fn questions(live: &Value, home: &str, hands: &dyn Hands, shown: &mut Vec<String>) {
    let open: Vec<Ask> = live["chats"].as_array().into_iter().flatten().filter(|c| c["chat"]["id"].as_str().is_some_and(is_chat)).flat_map(|c| {
        let chat = c["chat"]["id"].as_str().unwrap_or("").to_string();
        c["state"]["toolSteps"].as_array().into_iter().flatten().filter(|s| s["kind"] == "approval" && s["done"] == false).filter_map(move |s| {
            let (id, detail) = s["detail"].as_str()?.split_once('\u{1}')?;
            Some(Ask { id: id.into(), chat: chat.clone(), label: s["label"].as_str().unwrap_or("").into(), detail: crate::permissions::unpacked(detail), device: home.into() })
        }).collect::<Vec<_>>()
    }).collect();
    shown.retain(|id| { let still = open.iter().any(|q| q.id == *id); if !still { hands.asked(id); } still });
    for q in open { if !shown.contains(&q.id) { hands.asks(&q); shown.push(q.id); } }
}

/// The last answer that did not succeed goes away, and its question waits again.
pub fn again(dir: &Path) {
    let bad: Vec<String> = talk::read(dir).messages.iter().rev().find(|m| m["role"] == "assistant" && m["own"] != true).filter(|m| m["failed"] == true || m["halted"] == true).and_then(|m| m["id"].as_str().map(String::from)).into_iter().collect();
    talk::take_away(dir, &bad);
}

/// "In ten minutes" on a reminder.
pub fn again_in(dir: &Path, id: &str, minutes: i64) -> Result<(), String> {
    let t = tasks(dir).into_iter().find(|t| t.id == id).ok_or("Questo promemoria non c'è più.")?;
    let at = Local::now().timestamp_millis() + minutes.clamp(1, 1440) * 60_000;
    let once = Task { id: if t.when.at.is_some() { t.id.clone() } else { String::new() }, when: When { at: Some(at), ..Default::default() }, on: true, ..t };
    save(dir, once).map(|_| ())
}

// ---------------------------------------------------------------- the tool
/// The tools of the app, and the one that makes tasks.
pub struct Tools {
    pub dir: PathBuf,
    pub inner: Option<Arc<dyn ToolHost>>,
    /// Not in a job of the bot: one that makes others would never end
    pub makes: bool,
    /// The Linux machine for the programs, where this device cannot run them
    pub computer: Computer,
    /// It was needed, and could not be used
    pub less: Arc<std::sync::atomic::AtomicBool>,
}
const TOOL: &str = "bot_task";
const RUN: &str = "computer_run";

#[derive(Clone)]
pub enum Computer {
    /// This device runs the programs by itself
    Here,
    /// It could be there, but the user has not switched it on
    No,
    Yes(Arc<crate::colab_api::ColabApiClient>),
}

/// Where the programs of the bot run.
pub fn computer(dir: &Path, api: Option<Arc<crate::colab_api::ColabApiClient>>) -> Computer {
    if !cfg!(target_os = "android") { return Computer::Here; }
    match api { Some(a) if settings(dir).computer => Computer::Yes(a), _ => Computer::No }
}

fn day(s: &str) -> Option<u8> {
    let s = s.trim().to_lowercase();
    if let Ok(n) = s.parse::<u8>() { return (1..=7).contains(&n).then_some(n); }
    [["mon", "lun"], ["tue", "mar"], ["wed", "mer"], ["thu", "gio"], ["fri", "ven"], ["sat", "sab"], ["sun", "dom"]].iter().position(|l| l.iter().any(|d| s.starts_with(d))).map(|i| i as u8 + 1)
}

fn when_of(a: &Value, now: DateTime<Local>) -> Option<Result<When, String>> {
    let num = |k: &str| a[k].as_i64().or_else(|| a[k].as_f64().map(|n| n as i64)).or_else(|| a[k].as_str().and_then(|s| s.trim().parse().ok())).filter(|n| *n > 0);
    let text = |k: &str| a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let days: Vec<u8> = match &a["days"] { Value::Array(l) => l.iter().filter_map(|d| day(&d.as_str().map(String::from).unwrap_or_else(|| d.to_string()))).collect(), Value::String(s) => s.split([',', ' ']).filter_map(day).collect(), _ => vec![] };
    let w = if let Some(n) = num("in_minutes") {
        let mins = n.clamp(1, 525_600);
        When { at: Some(now.timestamp_millis().saturating_add(mins.saturating_mul(60_000))), ..Default::default() }
    } else if let Some(t) = text("at") {
        let t = t.replace('T', " ");
        let Some(d) = ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"].iter().find_map(|f| NaiveDateTime::parse_from_str(&t, f).ok()).and_then(moment) else { return Some(Err(format!("`at` is written like 2026-12-31 18:30, not `{t}`"))) };
        When { at: Some(d.timestamp_millis()), ..Default::default() }
    } else if let Some(n) = num("every_minutes") {
        When { every: Some(n.min(43_200) as u32), ..Default::default() }
    } else {
        When { time: Some(text("time")?), days, ..Default::default() }
    };
    Some(w.check(now).map(|()| w))
}

/// What the tool does, and what the model reads.
fn act(dir: &Path, a: &Value, now: DateTime<Local>) -> Result<String, String> {
    let text = |k: &str| a[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    let line = |t: &Task| format!("- id {}: «{}», {}{}{}", t.id.trim_start_matches(TASK), t.title, t.when.words(), if t.remind { ", a reminder" } else { "" }, if t.on { "" } else { ", off or already done" });
    let find = || {
        let id = text("id").ok_or("which one? Give its `id` (action `list`)")?;
        tasks(dir).into_iter().find(|t| t.id.trim_start_matches(TASK) == id.trim_start_matches(TASK)).ok_or(format!("there is no task {id}"))
    };
    match text("action").as_deref().unwrap_or("add") {
        "list" => {
            let l = tasks(dir);
            Ok(if l.is_empty() { "No tasks yet.".into() } else { l.iter().map(line).collect::<Vec<_>>().join("\n") })
        }
        "remove" => { let t = find()?; remove(dir, &t.id)?; Ok(format!("Removed: «{}».", t.title)) }
        "change" => {
            let mut t = find()?;
            if let Some(w) = when_of(a, now) { (t.when, t.on) = (w?, true); }
            if let Some(x) = text("title") { t.title = x; }
            if let Some(x) = text("what") { t.what = x; }
            if let Some(x) = a["on"].as_bool() { t.on = x; }
            if let Some(x) = a["only_if_new"].as_bool() { t.news = x; }
            Ok(format!("Changed:\n{}", line(&save(dir, t)?)))
        }
        _ => {
            let when = when_of(a, now).ok_or("when? Give one of in_minutes, at, time, every_minutes")??;
            let what = text("what").ok_or("`what` is empty")?;
            let t = save(dir, Task { title: text("title").map(|t| cut(&t, 60)).unwrap_or_default(), what, remind: a["kind"] == "remind", when, on: true, news: a["only_if_new"] == true, ..Default::default() })?;
            let mut s = settings(dir);
            if !s.on { s.on = true; save_settings(dir, &s)?; }
            Ok(format!("Done. The app does it by itself, also when it is closed:\n{}", line(&t)))
        }
    }
}

/// Told when the tasks change: the page draws them again, the phone sets its alarm.
static CHANGED: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();
pub fn on_change(f: impl Fn() + Send + Sync + 'static) {
    let _ = CHANGED.set(Box::new(f));
}
pub fn changed() {
    if let Some(f) = CHANGED.get() { f(); }
}

impl ToolHost for Tools {
    fn tools(&self) -> Vec<Value> {
        let mut v = self.inner.as_ref().map(|h| h.tools()).unwrap_or_default();
        if self.makes {
            let (t, n) = (|d: &str| json!({ "type": "string", "description": d }), |d: &str| json!({ "type": "integer", "description": d }));
            v.push(crate::chat::prompt::tool(TOOL, "Something for later, that the app does by itself: a reminder, a job at a time or again and again, something to keep an eye on. The user gets a notification.", json!({
                "action": { "type": "string", "enum": ["add", "list", "change", "remove"] },
                "id": t("For change and remove"),
                "title": t("2-5 words"),
                "kind": { "type": "string", "enum": ["remind", "work"], "description": "remind: `what` is shown as it is. work: an agent does it then, with web and files" },
                "what": t("remind: the words for the user. work: complete instructions, whoever does it does not see this chat"),
                "in_minutes": n("Once, from now"), "at": t("Once: 2026-12-31 18:30"), "time": t("Every day: 08:30"),
                "days": { "type": "array", "items": { "type": "string" }, "description": "With `time`, only on mon, tue…" },
                "every_minutes": n("Again and again, at least 15"),
                "only_if_new": { "type": "boolean", "description": "work: say nothing when there is nothing new" },
                "on": { "type": "boolean" }
            }), &["action"]));
        }
        if let Computer::Yes(_) = self.computer {
            v.push(crate::chat::prompt::tool(RUN, "Run a bash command on your Linux computer, in a copy of your folder: the files it makes come back here.", json!({
                "command": { "type": "string" },
                "seconds": { "type": "integer", "description": "How long it may take, default 120, up to 600" }
            }), &["command"]));
        }
        v
    }
    fn prompt_lines(&self) -> Vec<String> {
        let mut l = self.inner.as_ref().map(|h| h.prompt_lines()).unwrap_or_default();
        match self.computer {
            Computer::Yes(_) => l.push(format!("- Programs: this phone runs none, but you have a small Linux computer (`{RUN}`: Python, node, git, ffmpeg, `pip install`). It is switched on at the first command, which takes a while: use it when files and web tools are not enough. Only your folder stays, the rest is lost when it is switched off.")),
            Computer::No => l.push("- Programs cannot run here (Python, ffmpeg, scripts). If the work really needs one, do the rest, and say in the answer what is missing and that «Programmi dal telefono», in the settings of the bot, makes it possible (or that it can live on a computer).".into()),
            Computer::Here => {}
        }
        l
    }
    fn step_label(&self, name: &str, args: &Value) -> (String, String) {
        if name == RUN {
            let c = args["command"].as_str().unwrap_or("").trim();
            return ("shell".into(), format!("Programma: {}", cut(c.lines().next().unwrap_or(""), 90)));
        }
        if name != TOOL { return self.inner.as_ref().map(|h| h.step_label(name, args)).unwrap_or_default(); }
        let title = args["title"].as_str().unwrap_or("").trim();
        ("bot".into(), match args["action"].as_str() { Some("list") => "Guarda i compiti del bot".into(), Some("remove") => "Toglie un compito al bot".into(), Some("change") => "Cambia un compito del bot".into(), _ if title.is_empty() => "Dà un compito al bot".into(), _ => format!("Dà un compito al bot: {title}") })
    }
    fn call(&self, name: &str, args: Value) -> HostFuture {
        if let (RUN, Computer::Yes(api)) = (name, &self.computer) {
            let (dir, api, less) = (self.dir.clone(), Arc::clone(api), Arc::clone(&self.less));
            return Box::pin(async move {
                let cmd = args["command"].as_str().unwrap_or("").trim().to_string();
                if cmd.is_empty() { return Err("Error: `command` is empty.".into()); }
                let secs = args["seconds"].as_u64().unwrap_or(120).clamp(5, 600);
                machine::run(&dir, &api, &home(&dir), &cmd, secs, &mut |_| {}).await.map_err(|e| { less.store(true, std::sync::atomic::Ordering::SeqCst); format!("Error: the computer cannot be used now ({e}). Go on without programs, and say in the answer that you worked without them and what is missing.") })
            });
        }
        if name != TOOL || !self.makes {
            return match &self.inner { Some(h) => h.call(name, args), None => { let n = name.to_string(); Box::pin(async move { Err(format!("Error: there is no tool `{n}` now.")) }) } };
        }
        let dir = self.dir.clone();
        Box::pin(async move { act(&dir, &args, Local::now()).map_err(|e| format!("Error: {e}")) })
    }
    fn risk(&self, name: &str, args: &Value) -> RiskFuture {
        match &self.inner { Some(h) if name != TOOL => h.risk(name, args), _ => Box::pin(async { None }) }
    }
    fn busy(&self, name: &str) -> Option<String> {
        self.inner.as_ref().filter(|_| name != TOOL).and_then(|h| h.busy(name))
    }
}
