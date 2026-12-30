//! One bot on all the devices of the user. It lives on one of them, and the others talk to it through small private files in
//! the user's own Drive: no door is opened anywhere, and it works from any network.
//!
//! `daemon-bot`: the chat, the tasks and the settings, the same for everybody. Who changes something joins its own copy to
//! it, so whoever writes last takes nothing away. `daemon-live-<home>` (live.rs) says that the home is on, and what it is
//! writing; `daemon-do-<home>` is an order for it.
//!
//! (One place that is always on and the other devices that talk to it: the idea is the "gateway" of OpenClaw, MIT.)
use super::talk::Talk;
use super::*;
use crate::sync;

const FILE: &str = "daemon-bot";
const SEEN: &str = "bot_seen.txt";
/// The home says that it is there at least this often (live.rs)…
pub const SIGN: Duration = Duration::from_secs(270);
/// …and not heard for this long it is off.
const SILENT_MS: i64 = 11 * 60_000;
/// How long the home has to take an order: it looks every few seconds.
const TAKE_IT: Duration = Duration::from_secs(20);

/// The access to Drive: token and project.
pub type Access = (String, String);

/// What goes to the other devices of what is known of a task.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Went {
    pub at: i64,
    pub last: Option<i64>,
    pub failed: bool,
    pub said: String,
    pub trouble: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Shared {
    v: u32,
    talk: Talk,
    /// Tasks, settings, devices: entries of prefs.json
    prefs: Vec<Value>,
    done: BTreeMap<String, Went>,
    /// Long-term facts of the user (agent_memory.json), so every device remembers the same things
    memories: Vec<Value>,
}

fn ours(id: &str) -> bool {
    id == SETTINGS || id.starts_with(TASK) || id.starts_with(PLACE)
}

/// The copy of this device, as it travels.
fn mine(dir: &Path) -> Shared {
    let mut prefs: Vec<Value> = crate::storage::read_list(&prefs(dir)).into_iter().filter(|e| e["id"].as_str().is_some_and(ours)).collect();
    prefs.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let mut memories = crate::sync::read_memories_dir(dir);
    memories.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    let there: Vec<String> = tasks(dir).into_iter().map(|t| t.id).collect();
    let st: State = crate::storage::read_json_with_backup(&dir.join(STATE)).unwrap_or_default();
    let done = st.tasks.into_iter().filter(|(k, p)| p.at > 0 && there.contains(k)).map(|(k, p)| (k, Went { at: p.at, last: p.last, failed: p.failed, said: p.said, trouble: p.trouble })).collect();
    Shared { v: 1, talk: talk::read(dir).light(), prefs, done, memories }
}

#[cfg(test)]
pub(super) fn test_export(dir: &Path) -> Value {
    serde_json::to_value(mine(dir)).unwrap()
}

#[cfg(test)]
pub(super) fn test_import(dir: &Path, v: Value) {
    let s: Shared = serde_json::from_value(v).unwrap();
    let _ = take(dir, s);
}

/// Joins what the others say to the copy of this device. Returns the messages that were not here.
fn take(dir: &Path, s: Shared) -> Vec<Value> {
    let l: Vec<Value> = s.prefs.into_iter().filter(|e| e["id"].as_str().is_some_and(ours)).collect();
    let _ = crate::storage::update_list(&prefs(dir), |mine| {
        *mine = sync::merge_by_id(mine, &l, &Default::default());
        Ok(())
    });
    if !s.memories.is_empty() {
        let _ = crate::storage::update_list(&dir.join("agent_memory.json"), |mine| {
            *mine = sync::merge_by_id(mine, &s.memories, &Default::default());
            Ok(())
        });
    }
    let there: Vec<String> = tasks(dir).into_iter().map(|t| t.id).collect();
    super::change(dir, |st| for (id, d) in s.done.into_iter().filter(|(k, _)| there.contains(k)) {
        let p = st.tasks.entry(id).or_default();
        if d.at > p.at {
            // done there: here it is due the next time
            if d.last > p.last { (p.of, p.look) = (0, None); }
            (p.at, p.last, p.failed, p.said, p.trouble) = (d.at, d.last, d.failed, d.said, d.trouble);
        }
    });
    talk::change(dir, |t| {
        let known: std::collections::HashSet<String> = t.messages.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        *t = std::mem::take(t).join(s.talk);
        t.messages.iter().filter(|m| !m["id"].as_str().is_some_and(|i| known.contains(i))).cloned().collect()
    })
}

/// What a look at Drive has found.
#[derive(Debug, Default)]
pub struct Met {
    /// Messages written elsewhere
    pub news: Vec<Value>,
    /// Something is different from before
    pub moved: bool,
}

/// One meeting at a time: two together would write over each other.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Looks at the shared file, takes what is new in it and leaves there what is new here. Also: is the home on?
pub async fn meet(dir: &Path, (token, qp): &Access) -> Result<Met, String> {
    let _one = ONE.lock().await;
    let (home, me) = (home_of(dir), device(dir));
    let l = sync::find(token, Some(qp), &format!("name='{FILE}' or name='{}{home}'", crate::live::NOW)).await?;
    if home != me { heard(l.iter().filter(|f| f.name != FILE).min_by_key(|f| f.age_ms).map(|f| (f.changed.as_str(), f.age_ms))); }
    let file = l.iter().find(|f| f.name == FILE);
    let (seen, left) = seen(dir);
    let mut out = Met::default();
    let theirs: Option<Shared> = match file {
        Some(f) if f.changed != seen => {
            let s: Shared = serde_json::from_value(sync::download(token, Some(qp), &f.id).await?).unwrap_or_default();
            let before = mine(dir);
            out.news = take(dir, s.clone());
            out.moved = mine(dir) != before;
            Some(s)
        }
        _ => None,
    };
    // it has just moved, says the file: is it on, there where it lives now?
    let moved_to = home_of(dir);
    if moved_to != home {
        forget_home();
        if moved_to != me {
            let l = sync::find(token, Some(qp), &format!("name='{}{moved_to}'", crate::live::NOW)).await?;
            heard(l.iter().min_by_key(|f| f.age_ms).map(|f| (f.changed.as_str(), f.age_ms)));
        }
    }
    let now = mine(dir);
    // the same as there: nothing to write
    let same = match &theirs { Some(s) => *s == now, None => file.is_some() && left == mark(&now) };
    let changed = if same { file.map(|f| f.changed.clone()).unwrap_or_default() } else { sync::upload_told(token, Some(qp), file.map(|f| f.id.as_str()), FILE, &json!(now)).await?.1 };
    if !same || theirs.is_some() { let _ = std::fs::write(dir.join(SEEN), format!("{changed}\n{}", mark(&now))); }
    // two devices that began together have made one each: the older one goes, once it has been read
    for f in l.iter().filter(|f| f.name == FILE).skip(1) {
        if let Ok(v) = sync::download(token, Some(qp), &f.id).await { out.news.extend(take(dir, serde_json::from_value(v).unwrap_or_default())); }
        sync::remove(token, Some(qp), &f.id).await;
        out.moved = true;
    }
    Ok(out)
}

/// The version of the shared file already read, and what this device had to say then.
fn seen(dir: &Path) -> (String, String) {
    let s = std::fs::read_to_string(dir.join(SEEN)).unwrap_or_default();
    let mut l = s.lines();
    (l.next().unwrap_or("").to_string(), l.next().unwrap_or("").to_string())
}
fn mark(s: &Shared) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    json!(s).to_string().hash(&mut h);
    format!("{:x}", h.finish())
}

/// The stamp of the shared file, seen while looking at something else: is there something to go and take?
pub fn is_news(dir: &Path, stamp: &str) -> bool {
    !stamp.is_empty() && seen(dir).0 != stamp
}
pub const NAME: &str = FILE;

// ---------------------------------------------------------------- is its home on?
/// When the home has said last that it is there. Not saved: every program looks before it needs it.
static HOME_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The last sign of the home, and the one after which it has not taken an order: that one says nothing any more.
static SIGNS: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));

/// `sign` = which one it is and how long ago; None = its file is not there: it is off.
pub fn heard(sign: Option<(&str, i64)>) {
    let mut s = lock(&SIGNS);
    s.0 = sign.map(|x| x.0.to_string()).unwrap_or_default();
    let good = sign.filter(|x| s.1.is_empty() || x.0 != s.1);
    HOME_AT.store(good.map_or(0, |x| chrono::Utc::now().timestamp_millis() - x.1), std::sync::atomic::Ordering::SeqCst);
    LOOKED.store(true, std::sync::atomic::Ordering::SeqCst);
}
/// Has anybody looked if it is on? Until then nothing is said of it.
static LOOKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn looked() -> bool {
    LOOKED.load(std::sync::atomic::Ordering::SeqCst)
}
/// It has not taken an order: it is off, whatever its last sign says, until there is a new one.
pub fn silent() {
    let mut s = lock(&SIGNS);
    s.1 = s.0.clone();
    HOME_AT.store(0, std::sync::atomic::Ordering::SeqCst);
}
/// Another home: what is known of the one before is of no use.
pub fn forget_home() {
    *lock(&SIGNS) = Default::default();
    HOME_AT.store(0, std::sync::atomic::Ordering::SeqCst);
    LOOKED.store(false, std::sync::atomic::Ordering::SeqCst);
}
pub fn home_at() -> i64 {
    HOME_AT.load(std::sync::atomic::Ordering::SeqCst)
}
/// The place where the bot lives has been heard a moment ago, as far as is known here.
pub fn home_on() -> bool {
    chrono::Utc::now().timestamp_millis() - home_at() < SILENT_MS
}

// ---------------------------------------------------------------- orders
/// Leaves an order for another device and waits until it takes it. False = it did not, and the order is taken back.
pub async fn hand(access: &Access, device: &str, order: &Value) -> Result<bool, String> {
    let (token, qp) = access;
    let id = sync::upload(token, Some(qp), None, &format!("{}{device}", crate::live::ASK), order).await?;
    let since = std::time::Instant::now();
    while since.elapsed() < TAKE_IT {
        tokio::time::sleep(Duration::from_millis(1300)).await;
        if !sync::is_there(token, Some(qp), &id).await { return Ok(true); }
    }
    // taken in this very moment: it is no longer there to be taken back
    Ok(!sync::remove(token, Some(qp), &id).await)
}

/// What the home is doing, as it says: { device, os, name, chats: [{ chat, state, waiting }] }, and how old it is.
pub async fn live(access: &Access, home: &str) -> Option<(Value, i64)> {
    let (token, qp) = access;
    let f = sync::find(token, Some(qp), &format!("name='{}{home}'", crate::live::NOW)).await.ok()?.into_iter().next()?;
    Some((sync::download(token, Some(qp), &f.id).await.ok()?, f.age_ms))
}

/// The small files of before, one for each phone (until 1.0.103).
pub async fn sweep((token, qp): &Access) {
    for f in sync::find(token, Some(qp), "name contains 'daemon-bot-'").await.unwrap_or_default().iter().filter(|f| f.name.starts_with("daemon-bot-")) {
        sync::remove(token, Some(qp), &f.id).await;
    }
}

#[cfg(test)]
pub(super) mod check {
    use super::*;
    /// The same meeting without a network: `a` and `b` through the same file.
    pub fn through(dir: &Path, file: &mut Value) -> Vec<Value> {
        let news = if file.is_null() { vec![] } else { take(dir, serde_json::from_value(file.clone()).unwrap()) };
        *file = json!(mine(dir));
        news
    }
}
