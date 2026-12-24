//! Journal of the file changes made by the agent: "Annulla" takes back the last one, "Riavvolgi" takes back
//! everything done since a message of the chat. Every entry keeps a copy of the file as it was *before* the
//! change, on disk (it survives a restart of the app) and tagged with the chat answer that made it.
//!
//! - A file too big to be copied is marked so: undoing it says so instead of touching the file.
//! - Undoing never loses anything either: the version being replaced is kept as an entry of its own.
//! - Commands (`run_shell`) can change any file: small working folders get a shadow copy before the command,
//!   and what changed afterwards goes in the journal like any other edit. In big folders the changed files are
//!   only listed as "not restorable".
//!
//! Only on this device: the files are here, not in the synced chats.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

#[cfg(not(target_os = "android"))]
const MAX_FILE: u64 = 256 << 20;
#[cfg(target_os = "android")]
const MAX_FILE: u64 = 64 << 20;
const MAX_TOTAL: u64 = MAX_FILE * 4;
const MAX_ENTRIES: usize = 3000;
const MAX_AGE_MS: i64 = 30 * 24 * 3600 * 1000;
/// Working folders up to this size get a shadow copy before a command runs.
const SHADOW_FILES: usize = 4000;
const SHADOW_BYTES: u64 = 80 << 20;
const SCAN_FILES: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "file", rename_all = "lowercase")]
enum Before {
    /// The file did not exist: undoing removes it
    Missing,
    /// Name of the copy in the journal folder
    Saved(String),
    /// No copy (too big, unreadable, or changed by a command in a big folder): it cannot be restored
    Lost,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Entry {
    seq: u64,
    msg: String,
    path: PathBuf,
    action: String,
    before: Before,
    at: i64,
    /// (size, modified) right after the agent's change: different now = somebody else changed it later
    #[serde(default)]
    after: Option<(u64, u64)>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub path: String,
    pub name: String,
    /// "restore" (back to the old text), "remove" (created by the agent), "lost" (cannot be restored)
    pub what: String,
    /// Changed again after the agent (by the user or another program)
    pub touched: bool,
}

struct State {
    dir: PathBuf,
    list: Vec<Entry>,
    next: u64,
    /// The shadow copies that a command still running will need (see `watch`)
    in_use: Vec<Weak<PathBuf>>,
}

tokio::task_local! {
    /// The chat answer written by this task: several chats work at the same time, each change goes under its own.
    static ANSWER: String;
}
/// Does the work of an answer: every file changed meanwhile is recorded under its id.
pub async fn for_answer<T>(id: &str, work: impl std::future::Future<Output = T>) -> T {
    ANSWER.scope(id.to_string(), work).await
}
/// The answer this task is writing ("" = none).
pub fn answer() -> String {
    ANSWER.try_with(|a| a.clone()).unwrap_or_default()
}
#[cfg(test)]
pub(crate) fn as_answer<T>(id: &str, work: impl FnOnce() -> T) -> T {
    ANSWER.sync_scope(id.to_string(), work)
}

pub struct Journal(Mutex<State>);

static GLOBAL: std::sync::LazyLock<Journal> = std::sync::LazyLock::new(|| {
    Journal::open(std::env::temp_dir().join(format!("daemon-undo-{}", std::process::id())))
});
/// The journal of the app. Until `set_dir` it lives in the temp folder (tests, examples).
pub fn global() -> &'static Journal {
    &GLOBAL
}

pub fn stamp(p: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(p).ok()?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
    Some((m.len(), t))
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn read_list(dir: &Path) -> Vec<Entry> {
    crate::storage::read_json_with_backup(&dir.join("journal.json")).unwrap_or_default()
}

impl State {
    fn save(&mut self) {
        let old = now() - MAX_AGE_MS;
        let mut total = 0u64;
        let mut keep_from = 0usize;
        for (i, e) in self.list.iter().enumerate().rev() {
            if let Before::Saved(f) = &e.before {
                total += std::fs::metadata(self.dir.join(f)).map(|m| m.len()).unwrap_or(0);
            }
            if total > MAX_TOTAL || e.at < old || self.list.len() - i > MAX_ENTRIES {
                keep_from = i + 1;
                break;
            }
        }
        for e in self.list.drain(..keep_from) {
            if let Before::Saved(f) = e.before {
                let _ = std::fs::remove_file(self.dir.join(f));
            }
        }
        if let Ok(t) = serde_json::to_string(&self.list) {
            let _ = crate::storage::atomic_write_str(&self.dir.join("journal.json"), &t, true);
        }
    }

    fn push(&mut self, path: &Path, action: &str, msg: &str, copy_from: Option<&Path>, lost: bool) -> u64 {
        let seq = self.next;
        self.next += 1;
        let before = match copy_from {
            _ if lost => Before::Lost,
            None => Before::Missing,
            Some(src) => {
                let small = std::fs::metadata(src).map(|m| m.len() <= MAX_FILE).unwrap_or(false);
                let name = format!("{seq}.bak");
                let _ = std::fs::create_dir_all(&self.dir);
                if small && std::fs::copy(src, self.dir.join(&name)).is_ok() { Before::Saved(name) } else { Before::Lost }
            }
        };
        self.list.push(Entry { seq, msg: msg.to_string(), path: path.to_path_buf(), action: action.to_string(), before, at: now(), after: None });
        seq
    }

    /// Puts one file back as it was before `e`. The version it replaces becomes an entry of its own.
    fn restore(&mut self, e: &Entry, action: &str) -> Result<String, String> {
        let name = e.path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
        let saved = match &e.before {
            Before::Lost => return Err(format!("{name} non si può ripristinare: era troppo grande o cambiato da un comando, quindi non c'è una copia. Il file resta com'è.")),
            Before::Saved(f) => {
                let p = self.dir.join(f);
                if !p.is_file() {
                    return Err(format!("La copia di {name} non c'è più: il file resta com'è."));
                }
                Some(p)
            }
            Before::Missing => None,
        };
        let there = e.path.is_file();
        if there || saved.is_some() {
            let seq = self.push(&e.path, action, "undo", there.then_some(e.path.as_path()), false);
            // no copy of the present version = do not overwrite it
            if self.list.last().map(|x| x.before == Before::Lost).unwrap_or(false) {
                self.list.retain(|x| x.seq != seq);
                return Err(format!("Non riesco a mettere da parte la versione attuale di {name}: non la tocco."));
            }
        }
        match saved {
            Some(p) => {
                if let Some(d) = e.path.parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                std::fs::copy(&p, &e.path).map_err(|x| format!("Impossibile ripristinare {name}: {x}"))?;
                let _ = std::fs::remove_file(p);
            }
            None if there => std::fs::remove_file(&e.path).map_err(|x| format!("Impossibile rimuovere {name}: {x}"))?,
            None => {}
        }
        let after = stamp(&e.path);
        if let Some(last) = self.list.last_mut().filter(|x| x.path == e.path && x.msg == "undo") {
            last.after = after;
        }
        Ok(name)
    }
}

impl Journal {
    pub fn open(dir: PathBuf) -> Self {
        let list = read_list(&dir);
        let next = list.iter().map(|e| e.seq + 1).max().unwrap_or(1);
        Journal(Mutex::new(State { dir, list, next, in_use: vec![] }))
    }

    pub fn set_dir(&self, dir: PathBuf) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        s.list = read_list(&dir);
        s.next = s.list.iter().map(|e| e.seq + 1).max().unwrap_or(1);
        s.dir = dir;
    }

    /// Call before changing `paths`; then `settle` once they are written.
    pub fn record(&self, paths: &[PathBuf], action: &str) -> Vec<u64> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let msg = answer();
        let out = paths.iter().map(|p| s.push(p, action, &msg, p.is_file().then_some(p.as_path()), p.exists() && !p.is_file())).collect();
        s.save();
        out
    }

    /// The change was made (`ok`) or failed: a failed one leaves nothing to undo.
    pub fn settle(&self, seqs: &[u64], ok: bool) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if ok {
            for e in s.list.iter_mut().filter(|e| seqs.contains(&e.seq)) {
                e.after = stamp(&e.path);
            }
        } else {
            let dir = s.dir.clone();
            s.list.retain(|e| {
                let gone = seqs.contains(&e.seq);
                if let (true, Before::Saved(f)) = (gone, &e.before) {
                    let _ = std::fs::remove_file(dir.join(f));
                }
                !gone
            });
        }
        s.save();
    }

    /// How many changes made by these answers "Annulla" can take back.
    pub fn count(&self, msgs: &[String]) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).list.iter().filter(|e| msgs.contains(&e.msg) && e.before != Before::Lost).count()
    }

    /// Takes back the last change made by these answers (those of one chat: the others may be at work).
    pub fn undo_last(&self, msgs: &[String]) -> Result<String, String> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let i = s
            .list
            .iter()
            .rposition(|e| msgs.contains(&e.msg) && e.before != Before::Lost)
            .ok_or("Nessuna modifica recente dell'agente da annullare.")?;
        let e = s.list[i].clone();
        let r = s.restore(&e, "annulla");
        if r.is_ok() {
            s.list.retain(|x| x.seq != e.seq);
        }
        s.save();
        r.map(|name| match e.before {
            Before::Missing => format!("Rimosso il file appena creato {name} (annullato: {}).", e.action),
            _ => format!("Ripristinato {name} (annullato: {}).", e.action),
        })
    }

    /// First entry of every file touched by the given answers (how it was before them), and the last one.
    fn firsts(s: &State, msgs: &[String]) -> Vec<(Entry, Entry)> {
        let mut m: BTreeMap<PathBuf, (Entry, Entry)> = BTreeMap::new();
        for e in s.list.iter().filter(|e| msgs.contains(&e.msg)) {
            m.entry(e.path.clone()).and_modify(|x| x.1 = e.clone()).or_insert_with(|| (e.clone(), e.clone()));
        }
        m.into_values().collect()
    }

    /// What "Riavvolgi" would do to the files changed by these answers.
    pub fn preview(&self, msgs: &[String]) -> Vec<Change> {
        let s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        Self::firsts(&s, msgs)
            .into_iter()
            .filter(|(a, _)| !(a.before == Before::Missing && !a.path.exists()))
            .map(|(a, b)| Change {
                name: a.path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string(),
                path: a.path.to_string_lossy().to_string(),
                what: match a.before { Before::Missing => "remove", Before::Saved(_) => "restore", Before::Lost => "lost" }.into(),
                touched: b.after.is_some() && b.after != stamp(&a.path),
            })
            .collect()
    }

    /// Puts every file changed by these answers back as it was before them. Returns (restored, problems).
    pub fn rewind(&self, msgs: &[String]) -> (usize, Vec<String>) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (mut ok, mut bad) = (0, Vec::new());
        let mut done: Vec<PathBuf> = Vec::new();
        for (first, _) in Self::firsts(&s, msgs) {
            match s.restore(&first, "riavvolgi") {
                Ok(_) => { ok += 1; done.push(first.path); }
                Err(e) => bad.push(e),
            }
        }
        let dir = s.dir.clone();
        s.list.retain(|e| {
            let gone = msgs.contains(&e.msg) && done.contains(&e.path);
            if let (true, Before::Saved(f)) = (gone, &e.before) {
                let _ = std::fs::remove_file(dir.join(f));
            }
            !gone
        });
        s.save();
        (ok, bad)
    }

    /// Before a command of the answer `msg`: a shadow copy of the working folder (only the files changed since the
    /// last one are copied again), or just the list of its files when it is too big.
    pub fn watch(&self, ws: &Path, msg: String) -> Option<Watch> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _copying = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let files = scan(ws, SCAN_FILES)?;
        let small = files.len() <= SHADOW_FILES && files.values().map(|x| x.0).sum::<u64>() <= SHADOW_BYTES;
        let (dir, shadow, in_use) = {
            let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
            s.in_use.retain(|w| w.strong_count() > 0);
            let in_use: Vec<Arc<PathBuf>> = s.in_use.iter().filter_map(Weak::upgrade).collect();
            let shadow = small.then(|| Arc::new(s.dir.join("shadow").join(hex(ws))));
            s.in_use.extend(shadow.as_ref().map(Arc::downgrade));
            (s.dir.clone(), shadow, in_use)
        };
        if let Some(sh) = &shadow {
            // what the previous command left is not needed any more, unless another chat has one still running
            let idle = |d: &Path| !in_use.iter().any(|u| u.as_path() == d);
            for d in std::fs::read_dir(dir.join("shadow")).into_iter().flatten().flatten() {
                if d.path() != sh.as_path() && idle(&d.path()) { let _ = std::fs::remove_dir_all(d.path()); }
            }
            let _ = std::fs::create_dir_all(sh.as_path());
            let want: HashMap<String, &PathBuf> = files.iter().map(|(p, st)| (shadow_name(p, *st), p)).collect();
            for d in std::fs::read_dir(sh.as_path()).into_iter().flatten().flatten().filter(|_| idle(sh)) {
                if !want.contains_key(&*d.file_name().to_string_lossy()) { let _ = std::fs::remove_file(d.path()); }
            }
            for (n, p) in &want {
                let to = sh.join(n);
                if !to.exists() { let _ = std::fs::copy(p, to); }
            }
        }
        Some(Watch { ws: ws.to_path_buf(), files, shadow, msg })
    }

    /// After the command: every file it changed, created or deleted goes in the journal.
    pub fn changed_since(&self, w: Watch, cmd: &str) -> usize {
        let Some(after) = scan(&w.ws, SCAN_FILES) else { return 0 };
        let action = format!("comando `{}`", cmd.chars().take(60).collect::<String>());
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 0;
        // what write_file / edit_file recorded in the meantime is already there
        let own: HashMap<PathBuf, Option<(u64, u64)>> = s.list.iter().map(|e| (e.path.clone(), e.after)).collect();
        for (p, st) in &after {
            let old = w.files.get(p);
            if old == Some(st) || own.get(p) == Some(&Some(*st)) { continue; }
            let copy = match (old, &w.shadow) {
                (None, _) => None,
                (Some(o), Some(sh)) => Some(sh.join(shadow_name(p, *o))),
                (Some(_), None) => None,
            };
            let lost = old.is_some() && !copy.as_ref().map(|c| c.is_file()).unwrap_or(false);
            let seq = s.push(p, &action, &w.msg, copy.as_deref(), lost);
            if let Some(e) = s.list.iter_mut().find(|e| e.seq == seq) { e.after = Some(*st); }
            n += 1;
        }
        for (p, o) in w.files.iter().filter(|(p, _)| !after.contains_key(*p)) {
            let copy = w.shadow.as_ref().map(|sh| sh.join(shadow_name(p, *o))).filter(|c| c.is_file());
            let lost = copy.is_none();
            s.push(p, &action, &w.msg, copy.as_deref(), lost);
            n += 1;
        }
        if n > 0 { s.save(); }
        n
    }
}

/// The working folder as it was before a command.
pub struct Watch {
    ws: PathBuf,
    files: BTreeMap<PathBuf, (u64, u64)>,
    shadow: Option<Arc<PathBuf>>,
    msg: String,
}

fn hex(p: &Path) -> String {
    Sha256::digest(p.to_string_lossy().as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

fn shadow_name(p: &Path, st: (u64, u64)) -> String {
    format!("{}-{}-{}", hex(p), st.0, st.1)
}

/// Files of the folder with size and date, without what tools generate. None = more than `max` files.
fn scan(ws: &Path, max: usize) -> Option<BTreeMap<PathBuf, (u64, u64)>> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![ws.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if t.is_dir() {
                if !crate::harness::SKIP_DIRS.contains(&name.as_str()) && name != ".daemon" { dirs.push(e.path()); }
            } else if t.is_file() {
                if let Some(st) = stamp(&e.path()) { out.insert(e.path(), st); }
                if out.len() > max { return None; }
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(tag: &str) -> (Journal, PathBuf) {
        let root = std::env::temp_dir().join(format!("daemon-journal-{tag}-{}", uuid::Uuid::new_v4()));
        let ws = root.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        (Journal::open(root.join("undo")), ws)
    }
    fn write(j: &Journal, msg: &str, p: &Path, t: &str) {
        as_answer(msg, || {
            let s = j.record(&[p.to_path_buf()], "write_file");
            std::fs::write(p, t).unwrap();
            j.settle(&s, true);
        })
    }
    fn ids(l: &[&str]) -> Vec<String> { l.iter().map(|x| x.to_string()).collect() }
    fn read(p: &Path) -> String { std::fs::read_to_string(p).unwrap() }

    #[test]
    fn a_file_without_a_copy_is_never_deleted() {
        let (j, ws) = setup("big");
        let p = ws.join("grande.bin");
        std::fs::File::create(&p).unwrap().set_len(MAX_FILE + 1).unwrap(); // sparse: takes no space
        let s = j.record(std::slice::from_ref(&p), "edit_file");
        j.settle(&s, true);
        assert!(j.undo_last(&[String::new()]).is_err());
        assert!(p.exists());
        let (ok, bad) = j.rewind(&[String::new()]);
        assert_eq!((ok, bad.len()), (0, 1));
        assert!(p.exists());
    }

    #[test]
    fn undo_survives_a_restart_and_rewind_goes_back_to_the_first_version() {
        let (j, ws) = setup("rewind");
        let (a, b) = (ws.join("a.txt"), ws.join("b.txt"));
        std::fs::write(&a, "utente").unwrap();
        write(&j, "m1", &a, "uno");
        write(&j, "m2", &a, "due");
        write(&j, "m2", &a, "tre");
        write(&j, "m2", &b, "nuovo");
        let dir = j.0.lock().unwrap_or_else(|e| e.into_inner()).dir.clone();
        let j = Journal::open(dir); // the app was restarted
        let pv = j.preview(&["m2".into()]);
        assert_eq!(pv.iter().map(|c| (c.name.as_str(), c.what.as_str(), c.touched)).collect::<Vec<_>>(), [("a.txt", "restore", false), ("b.txt", "remove", false)]);
        assert_eq!(j.rewind(&["m2".into()]), (2, vec![]));
        assert_eq!(read(&a), "uno");
        assert!(!b.exists());
        assert_eq!(j.rewind(&["m1".into(), "m2".into()]).0, 1);
        assert_eq!(read(&a), "utente");
        assert_eq!(j.count(&ids(&["m1", "m2"])), 0);
    }

    #[test]
    fn each_chat_takes_back_only_its_own_changes() {
        let (j, ws) = setup("due-chat");
        let (a, b) = (ws.join("a.txt"), ws.join("b.txt"));
        std::fs::write(&a, "utente").unwrap();
        write(&j, "prima-1", &a, "prima chat");
        write(&j, "seconda-1", &b, "seconda chat");
        let (one, two) = (ids(&["prima-1"]), ids(&["seconda-0", "seconda-1"]));
        assert_eq!((j.count(&one), j.count(&two), j.count(&[])), (1, 1, 0));
        j.undo_last(&one).unwrap(); // not the newest change of all
        assert_eq!((read(&a).as_str(), read(&b).as_str()), ("utente", "seconda chat"));
        assert!(j.undo_last(&one).is_err());
        j.undo_last(&two).unwrap();
        assert!(!b.exists());
    }

    /// Two chats with a command running at the same time, in the same folder and then in two: the copies that the
    /// first one needs to take its changes back are still there when it ends.
    #[test]
    fn a_command_of_another_chat_does_not_drop_the_copies_in_use() {
        for same in [true, false] {
            let (j, ws) = setup("due-comandi");
            let other = if same { ws.clone() } else { ws.with_file_name("ws2") };
            std::fs::create_dir_all(&other).unwrap();
            let (a, b) = (ws.join("a.txt"), other.join("b.txt"));
            std::fs::write(&a, "a prima").unwrap();
            std::fs::write(&b, "b prima").unwrap();
            let one = j.watch(&ws, "m1".into()).unwrap();
            std::fs::write(&a, "a dopo il comando").unwrap();
            let two = j.watch(&other, "m2".into()).unwrap(); // here the copy of "a prima" was thrown away
            assert_eq!(j.changed_since(one, "make"), 1);
            std::fs::write(&b, "b dopo il comando").unwrap();
            assert_eq!(j.changed_since(two, "make"), 1);
            assert_eq!(j.rewind(&ids(&["m1"])), (1, vec![]), "same {same}");
            assert_eq!((read(&a).as_str(), read(&b).as_str()), ("a prima", "b dopo il comando"));
            assert_eq!(j.rewind(&ids(&["m2"])), (1, vec![]), "same {same}");
            assert_eq!(read(&b), "b prima");
        }
    }

    #[tokio::test]
    async fn the_change_belongs_to_the_answer_that_makes_it() {
        let (j, ws) = setup("insieme");
        let work = |id: &'static str| { let (j, p) = (&j, ws.join(id)); async move {
            for t in ["uno", "due"] {
                let s = j.record(std::slice::from_ref(&p), "write_file");
                std::fs::write(&p, t).unwrap();
                j.settle(&s, true);
                tokio::time::sleep(std::time::Duration::from_millis(5)).await; // the other one goes on in the meantime
            }
        } };
        tokio::join!(for_answer("m1", work("m1")), for_answer("m2", work("m2")));
        assert_eq!((j.count(&ids(&["m1"])), j.count(&ids(&["m2"])), j.count(&[String::new()])), (2, 2, 0));
        assert_eq!(answer(), "", "outside of an answer there is none");
    }

    #[test]
    fn later_changes_of_the_user_are_flagged_and_kept_aside() {
        let (j, ws) = setup("touch");
        let a = ws.join("a.txt");
        write(&j, "m1", &a, "agente");
        std::fs::write(&a, "poi l'utente ha scritto qui").unwrap();
        assert!(j.preview(&["m1".into()])[0].touched);
        j.rewind(&["m1".into()]);
        assert!(!a.exists());
        let s = j.0.lock().unwrap_or_else(|e| e.into_inner());
        let Before::Saved(f) = &s.list.last().unwrap().before else { panic!() };
        assert_eq!(read(&s.dir.join(f)), "poi l'utente ha scritto qui");
    }

    #[test]
    fn changes_made_by_a_command_can_be_taken_back() {
        let (j, ws) = setup("cmd");
        let (a, b, c) = (ws.join("a.txt"), ws.join("via.txt"), ws.join("sub/nuovo.txt"));
        std::fs::write(&a, "prima").unwrap();
        std::fs::write(&b, "cancellato").unwrap();
        let w = j.watch(&ws, "m1".into()).unwrap();
        std::fs::write(&a, "dopo il comando").unwrap();
        std::fs::remove_file(&b).unwrap();
        std::fs::create_dir_all(ws.join("sub")).unwrap();
        std::fs::write(&c, "x").unwrap();
        assert_eq!(j.changed_since(w, "make"), 3);
        assert_eq!(j.rewind(&["m1".into()]), (3, vec![]));
        assert_eq!(read(&a), "prima");
        assert_eq!(read(&b), "cancellato");
        assert!(!c.exists());
    }

    #[test]
    fn a_failed_change_leaves_no_entry() {
        let (j, ws) = setup("fail");
        let s = j.record(&[ws.join("x")], "write_file");
        j.settle(&s, false);
        assert_eq!(j.count(&[String::new()]), 0);
    }
}
