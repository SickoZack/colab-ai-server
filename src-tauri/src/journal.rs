//! Journal of the file changes made by the agent: "Annulla" takes back the last one, "Riavvolgi" takes back
//! everything done since a message of the chat. Every entry keeps a copy of the file as it was *before* the
//! change, on disk (it survives a restart of the app) and tagged with the chat answer that made it.
//!
//! - A file too big to be copied is marked so: undoing it says so instead of touching the file.
//! - Undoing never loses anything either: the version being replaced is kept as an entry of its own.
//! - Commands (`run_shell`) can change any file: before one runs the working folder gets a shadow copy, and what
//!   changed afterwards goes in the journal like any other edit. On a disk that shares equal blocks (btrfs, XFS)
//!   the copy costs nothing; elsewhere the smallest files come first, up to a limit: a bigger one that a command
//!   has changed is listed as "not restorable".
//!
//! Only on this device: the files are here, not in the synced chats.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

#[cfg(not(target_os = "android"))]
const MAX_FILE: u64 = 256 << 20;
#[cfg(target_os = "android")]
const MAX_FILE: u64 = 64 << 20;
const MAX_TOTAL: u64 = MAX_FILE * 4;
const MAX_ENTRIES: usize = 3000;
const MAX_AGE_MS: i64 = 30 * 24 * 3600 * 1000;
/// How much is copied before a command where a copy is a real one.
const SHADOW_FILES: usize = 4000;
const SHADOW_BYTES: u64 = 80 << 20;
/// And how long it may take: what is missing is copied before the next command.
const SHADOW_TIME: Duration = Duration::from_millis(1500);
/// A folder with more files than this, or that takes longer to look at, is not followed.
const SCAN_FILES: usize = 150_000;
const SCAN_TIME: Duration = Duration::from_millis(2500);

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
    /// Where it really was, links included: one that appears there later does not lead the old text elsewhere
    #[serde(default)]
    real: Option<PathBuf>,
    action: String,
    before: Before,
    at: i64,
    /// (size, modified) right after the agent's change: different now = somebody else changed it later
    #[serde(default)]
    after: Option<(u64, u64)>,
    /// Folders made for it, the inner ones first: they go away with it, when nothing else is inside
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<PathBuf>,
    /// Cached byte size of the backup copy (avoids per-entry stat() on save)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
}
impl Entry {
    /// The same file, whatever way it was called ("a.txt", "sub/../a.txt").
    fn file(&self) -> PathBuf {
        self.real.clone().unwrap_or_else(|| self.path.clone())
    }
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
        let len = self.list.len();
        for (i, e) in self.list.iter_mut().enumerate().rev() {
            if let Before::Saved(f) = &e.before {
                let sz = match e.size {
                    Some(n) => n,
                    None => {
                        let n = std::fs::metadata(self.dir.join(f)).map(|m| m.len()).unwrap_or(0);
                        e.size = Some(n);
                        n
                    }
                };
                total += sz;
            }
            if total > MAX_TOTAL || e.at < old || len - i > MAX_ENTRIES {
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
        let (before, size) = match copy_from {
            _ if lost => (Before::Lost, None),
            None => (Before::Missing, None),
            Some(src) => {
                // a link to a key is not a text to keep
                let src_len = std::fs::metadata(src).ok().map(|m| m.len());
                let small = src_len.is_some_and(|n| n <= MAX_FILE) && !crate::permissions::secret_place(&crate::permissions::real(src).to_string_lossy());
                let name = format!("{seq}.bak");
                let _ = std::fs::create_dir_all(&self.dir);
                if small && std::fs::copy(src, self.dir.join(&name)).is_ok() {
                    (Before::Saved(name), src_len)
                } else {
                    (Before::Lost, None)
                }
            }
        };
        self.list.push(Entry { seq, msg: msg.to_string(), path: path.to_path_buf(), real: Some(crate::permissions::real(path)), action: action.to_string(), before, at: now(), after: None, folders: vec![], size });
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
        // a link that was not there before goes away; what it leads to stays
        if e.real.as_deref() != Some(crate::permissions::real(&e.path).as_path()) && e.path.is_symlink() { let _ = std::fs::remove_file(&e.path); }
        let at = crate::permissions::real(&e.path);
        if e.real.as_ref().is_some_and(|r| *r != at) {
            return Err(format!("{name} ora porta in un altro posto ({}): non lo tocco.", at.display()));
        }
        let there = at.is_file();
        if there || saved.is_some() {
            let seq = self.push(&e.path, action, "undo", there.then_some(at.as_path()), false);
            // no copy of the present version = do not overwrite it
            if self.list.last().map(|x| x.before == Before::Lost).unwrap_or(false) {
                self.list.retain(|x| x.seq != seq);
                return Err(format!("Non riesco a mettere da parte la versione attuale di {name}: non la tocco."));
            }
        }
        // inside its folder, whatever the programs of the agent still running do there
        let folder = at.ancestors().skip(1).find(|d| d.is_dir()).unwrap_or(Path::new("/")).to_path_buf();
        let write = crate::fence::Reach::Fence { write: vec![at.clone()] };
        match saved {
            Some(p) => {
                let (text, may) = (std::fs::read(&p).map_err(|x| format!("Impossibile ripristinare {name}: {x}"))?, std::fs::metadata(&p).map(|m| m.permissions()).ok());
                crate::fence::within(&write, &folder, &[], || {
                    if let Some(d) = at.parent() { let _ = std::fs::create_dir_all(d); }
                    std::fs::write(&at, &text).inspect(|_| { if let Some(m) = may { let _ = std::fs::set_permissions(&at, m); } })
                })?.map_err(|x| format!("Impossibile ripristinare {name}: {x}"))?;
                let _ = std::fs::remove_file(p);
            }
            None if there => crate::fence::within(&write, &folder, &[], || std::fs::remove_file(&at))?.map_err(|x| format!("Impossibile rimuovere {name}: {x}"))?,
            None => {}
        }
        if e.before == Before::Missing {
            for d in &e.folders { if std::fs::remove_dir(d).is_err() { break; } }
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
        let out = paths.iter().filter(|p| !crate::chat::copies::ours(p)).map(|p| {
            let seq = s.push(p, action, &msg, p.is_file().then_some(p.as_path()), p.exists() && !p.is_file());
            if let Some(e) = s.list.last_mut() { e.folders = p.ancestors().skip(1).take_while(|d| !d.exists()).map(Path::to_path_buf).collect(); }
            seq
        }).collect();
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

    /// Is it a change of these answers that "Annulla" takes back? A picture just made is not a file that was changed: it is
    /// deleted from the gallery, or with "Riavvolgi".
    fn undoable(e: &Entry, msgs: &[String]) -> bool {
        msgs.contains(&e.msg) && e.before != Before::Lost && !(e.before == Before::Missing && e.action.starts_with("generate_"))
    }

    /// How many changes made by these answers "Annulla" can take back.
    pub fn count(&self, msgs: &[String]) -> usize {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).list.iter().filter(|e| Self::undoable(e, msgs)).count()
    }

    /// Takes back the last change made by these answers (those of one chat: the others may be at work).
    pub fn undo_last(&self, msgs: &[String]) -> Result<String, String> {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let i = s
            .list
            .iter()
            .rposition(|e| Self::undoable(e, msgs))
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
            m.entry(e.file()).and_modify(|x| x.1 = e.clone()).or_insert_with(|| (e.clone(), e.clone()));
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
        let made: std::collections::BTreeSet<PathBuf> = s.list.iter().filter(|e| msgs.contains(&e.msg)).flat_map(|e| e.folders.clone()).collect();
        for (first, _) in Self::firsts(&s, msgs) {
            match s.restore(&first, "riavvolgi") {
                Ok(_) => { ok += 1; done.push(first.file()); }
                Err(e) => bad.push(e),
            }
        }
        // a folder that held more than one of them is empty only now (the inner ones come last in this order)
        for d in made.iter().rev() { let _ = std::fs::remove_dir(d); }
        let dir = s.dir.clone();
        s.list.retain(|e| {
            let gone = msgs.contains(&e.msg) && done.contains(&e.file());
            if let (true, Before::Saved(f)) = (gone, &e.before) {
                let _ = std::fs::remove_file(dir.join(f));
            }
            !gone
        });
        s.save();
        (ok, bad)
    }

    /// The messages were deleted, and their files stay as they are: the copies of how they were before go.
    pub fn forget(&self, msgs: &[String]) {
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let dir = s.dir.clone();
        s.list.retain(|e| {
            let gone = msgs.contains(&e.msg);
            if let (true, Before::Saved(f)) = (gone, &e.before) {
                let _ = std::fs::remove_file(dir.join(f));
            }
            !gone
        });
        s.save();
    }

    /// Before a command of the answer `msg`: a shadow copy of the working folder (only the files changed since the
    /// last one are copied again).
    pub fn watch(&self, ws: &Path, msg: String) -> Watch {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _copying = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let Some(seen) = scan(ws).filter(|_| !crate::chat::copies::ours(ws)) else { return Watch { ws: ws.to_path_buf(), seen: None, shadow: None, msg } };
        let (dir, shadow, in_use) = {
            let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
            s.in_use.retain(|w| w.strong_count() > 0);
            let in_use: Vec<Arc<PathBuf>> = s.in_use.iter().filter_map(Weak::upgrade).collect();
            let shadow = Arc::new(s.dir.join("shadow").join(hex(ws)));
            s.in_use.push(Arc::downgrade(&shadow));
            (s.dir.clone(), shadow, in_use)
        };
        let sh = shadow.as_path();
        // what the previous command left is not needed any more, unless another chat has one still running
        let idle = |d: &Path| !in_use.iter().any(|u| u.as_path() == d);
        for d in std::fs::read_dir(dir.join("shadow")).into_iter().flatten().flatten() {
            if d.path() != sh && idle(&d.path()) { let _ = std::fs::remove_dir_all(d.path()); }
        }
        let _ = std::fs::create_dir_all(sh);
        let want: HashSet<String> = seen.files.iter().map(|(p, st)| shadow_name(p, *st)).collect();
        let mut there: HashSet<String> = HashSet::new();
        for d in std::fs::read_dir(sh).into_iter().flatten().flatten() {
            let n = d.file_name().to_string_lossy().to_string();
            if want.contains(&n) { there.insert(n); } else if idle(sh) { let _ = std::fs::remove_file(d.path()); }
        }
        // the small ones first: the text the agent works on, before films and archives
        let mut l: Vec<(&PathBuf, &(u64, u64))> = seen.files.iter().filter(|(_, st)| st.0 <= MAX_FILE).collect();
        l.sort_by_key(|(_, st)| st.0);
        let (until, mut shares, mut files, mut bytes) = (Instant::now() + SHADOW_TIME, true, 0, 0);
        for (p, st) in l {
            files += 1;
            bytes += st.0;
            let full = files > SHADOW_FILES || bytes > SHADOW_BYTES;
            let n = shadow_name(p, *st);
            if there.contains(&n) { continue; }
            if Instant::now() > until { break; }
            let to = sh.join(n);
            if shares && share(p, &to) { continue; }
            shares = false;
            if full { break; }
            let _ = std::fs::copy(p, to);
        }
        Watch { ws: ws.to_path_buf(), seen: Some(seen), shadow: Some(shadow), msg }
    }

    /// After the command: every file it changed, created or deleted goes in the journal.
    pub fn changed_since(&self, w: Watch, cmd: &str) -> usize {
        if crate::chat::copies::ours(&w.ws) { return 0; }
        let action = format!("comando `{}`", cmd.chars().take(60).collect::<String>());
        let (Some(was), Some(after)) = (&w.seen, scan(&w.ws)) else {
            // too big to be followed: whoever goes back must know it
            let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
            s.push(&w.ws, &action, &w.msg, None, true);
            s.save();
            return 0;
        };
        let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 0;
        // what write_file / edit_file recorded in the meantime is already there
        let own: HashMap<PathBuf, Option<(u64, u64)>> = s.list.iter().map(|e| (e.path.clone(), e.after)).collect();
        // where the files were before the command: it may have put a link in their place
        let base = crate::permissions::real(&w.ws);
        let real = |p: &Path| p.strip_prefix(&w.ws).ok().map(|r| base.join(r));
        let made = |p: &Path| p.ancestors().skip(1).take_while(|d| d.starts_with(&w.ws) && !was.folders.contains(*d) && *d != w.ws).map(Path::to_path_buf).collect::<Vec<_>>();
        let copy_of = |p: &Path, st: (u64, u64)| w.shadow.as_ref().map(|sh| sh.join(shadow_name(p, st))).filter(|c| c.is_file());
        for (p, st) in &after.files {
            let old = was.files.get(p);
            if old == Some(st) || own.get(p) == Some(&Some(*st)) { continue; }
            let copy = old.and_then(|o| copy_of(p, *o));
            s.push(p, &action, &w.msg, copy.as_deref(), old.is_some() && copy.is_none());
            if let Some(e) = s.list.last_mut() { e.real = real(p); e.after = Some(*st); e.folders = made(p); }
            n += 1;
        }
        for (p, o) in was.files.iter().filter(|(p, _)| !after.files.contains_key(*p)) {
            let copy = copy_of(p, *o);
            s.push(p, &action, &w.msg, copy.as_deref(), copy.is_none());
            if let Some(e) = s.list.last_mut() { e.real = real(p); }
            n += 1;
        }
        // folders made with nothing inside
        for d in after.folders.iter().filter(|d| !was.folders.contains(*d) && !after.files.keys().any(|p| p.starts_with(d)) && !after.folders.iter().any(|x| x != *d && x.starts_with(d))) {
            s.push(d, &action, &w.msg, None, false);
            if let Some(e) = s.list.last_mut() { e.folders = [vec![d.clone()], made(d)].concat(); }
        }
        s.save();
        n
    }
}

/// The working folder as it was before a command (`seen`: none = too big to be followed).
pub struct Watch {
    ws: PathBuf,
    seen: Option<Seen>,
    shadow: Option<Arc<PathBuf>>,
    msg: String,
}

/// A copy that shares its blocks with the original, where the disk can: no time and no space.
pub(crate) fn share(from: &Path, to: &Path) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const FICLONE: u64 = 0x4004_9409;
        let (Ok(a), Ok(b)) = (std::fs::File::open(from), std::fs::OpenOptions::new().write(true).create_new(true).open(to)) else { return false };
        if unsafe { libc::ioctl(b.as_raw_fd(), FICLONE as _, a.as_raw_fd()) } == 0 {
            if let Ok(m) = a.metadata() { let _ = b.set_permissions(m.permissions()); }
            return true;
        }
        let _ = std::fs::remove_file(to);
    }
    let _ = (from, to);
    false
}

pub(crate) fn hex(p: &Path) -> String {
    Sha256::digest(p.to_string_lossy().as_bytes()).iter().take(10).map(|b| format!("{b:02x}")).collect()
}

fn shadow_name(p: &Path, st: (u64, u64)) -> String {
    format!("{}-{}-{}", hex(p), st.0, st.1)
}

/// What is in the folder, without what tools generate: files with size and date, folders.
#[derive(Default)]
struct Seen {
    files: BTreeMap<PathBuf, (u64, u64)>,
    folders: HashSet<PathBuf>,
}

/// None = too many files, or too slow a disk.
fn scan(ws: &Path) -> Option<Seen> {
    let until = Instant::now() + SCAN_TIME;
    let mut out = Seen::default();
    let mut dirs = vec![ws.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_string();
            if t.is_dir() {
                if !crate::harness::SKIP_DIRS.contains(&name.as_str()) && name != ".daemon" { out.folders.insert(e.path()); dirs.push(e.path()); }
            } else if t.is_file() {
                if let Some(st) = stamp(&e.path()) { out.files.insert(e.path(), st); }
            }
        }
        if out.files.len() > SCAN_FILES || Instant::now() > until { return None; }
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

    /// Messages deleted with "Solo i messaggi": the files stay, only the copies of the app go.
    #[test]
    fn forgotten_answers_leave_no_copies() {
        let (j, ws) = setup("forget");
        let (a, b) = (ws.join("a.txt"), ws.join("b.txt"));
        std::fs::write(&a, "utente").unwrap();
        std::fs::write(&b, "utente").unwrap();
        write(&j, "m1", &a, "uno");
        write(&j, "m2", &b, "due");
        let copies = || std::fs::read_dir(ws.parent().unwrap().join("undo")).unwrap().flatten().filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|t| t == "utente")).count();
        assert_eq!(copies(), 2);
        j.forget(&ids(&["m1"]));
        assert_eq!((copies(), j.count(&ids(&["m1"])), j.count(&ids(&["m2"]))), (1, 0, 1));
        assert_eq!((read(&a), read(&b)), ("uno".to_string(), "due".to_string()));
        assert_eq!(j.rewind(&ids(&["m1", "m2"])).0, 1);
        assert_eq!((read(&a), read(&b)), ("uno".to_string(), "utente".to_string()));
    }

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

    /// A picture made in the folder of the user: "Annulla" is for the files, "Riavvolgi" takes it away too.
    #[test]
    fn a_picture_just_made_is_not_a_change_to_undo() {
        let (j, ws) = setup("foto");
        let (a, p) = (ws.join("a.txt"), ws.join("foto.png"));
        std::fs::write(&a, "utente").unwrap();
        write(&j, "m1", &a, "uno");
        as_answer("m1", || { let s = j.record(std::slice::from_ref(&p), "generate_image"); std::fs::write(&p, "png").unwrap(); j.settle(&s, true); });
        assert_eq!(j.count(&ids(&["m1"])), 1);
        j.undo_last(&ids(&["m1"])).unwrap();
        assert_eq!((read(&a).as_str(), p.exists(), j.count(&ids(&["m1"]))), ("utente", true, 0));
        assert_eq!(j.rewind(&["m1".into()]).0, 1);
        assert!(!p.exists());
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
            let one = j.watch(&ws, "m1".into());
            std::fs::write(&a, "a dopo il comando").unwrap();
            let two = j.watch(&other, "m2".into()); // here the copy of "a prima" was thrown away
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
        let w = j.watch(&ws, "m1".into());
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
    fn a_link_does_not_lead_the_old_text_elsewhere() {
        #[cfg(unix)]
        {
            let (j, ws) = setup("link");
            let (a, out) = (ws.join("a.txt"), ws.with_file_name("fuori"));
            std::fs::create_dir_all(&out).unwrap();
            std::fs::write(out.join("a.txt"), "mio").unwrap();
            std::fs::write(&a, "vecchio").unwrap();
            write(&j, "m1", &a, "nuovo");
            // the file becomes a link to one of the user: the link goes, the file comes back, the other is not touched
            std::fs::remove_file(&a).unwrap();
            std::os::unix::fs::symlink(out.join("a.txt"), &a).unwrap();
            assert_eq!(j.rewind(&["m1".into()]), (1, vec![]));
            assert_eq!((read(&a).as_str(), read(&out.join("a.txt")).as_str(), a.is_symlink()), ("vecchio", "mio", false));
            // the same with its folder
            let b = ws.join("d/a.txt");
            std::fs::create_dir_all(ws.join("d")).unwrap();
            std::fs::write(&b, "vecchio").unwrap();
            write(&j, "m2", &b, "nuovo");
            std::fs::remove_dir_all(ws.join("d")).unwrap();
            std::os::unix::fs::symlink(&out, ws.join("d")).unwrap();
            let (n, why) = j.rewind(&["m2".into()]);
            // a command that leaves a link in the place of a file
            let c = ws.join("c.txt");
            std::fs::write(&c, "vecchio").unwrap();
            let w = j.watch(&ws, "m3".into());
            std::fs::remove_file(&c).unwrap();
            std::os::unix::fs::symlink(out.join("a.txt"), &c).unwrap();
            assert_eq!(j.changed_since(w, "ln"), 1);
            assert_eq!(j.rewind(&["m3".into()]), (1, vec![]));
            assert_eq!((read(&c).as_str(), read(&out.join("a.txt")).as_str(), c.is_symlink()), ("vecchio", "mio", false));
            assert!(n == 0 && why[0].contains("altro posto"), "{why:?}");
            assert_eq!(read(&out.join("a.txt")), "mio");
        }
    }

    #[test]
    fn a_folder_that_cannot_be_followed_is_said() {
        let (j, ws) = setup("grande");
        let w = Watch { ws: ws.clone(), seen: None, shadow: None, msg: "m1".into() };
        assert_eq!(j.changed_since(w, "make"), 0);
        let l = j.preview(&["m1".into()]);
        assert_eq!((l.len(), l[0].what.as_str()), (1, "lost"));
        assert_eq!(j.rewind(&["m1".into()]).1.len(), 1);
        assert!(ws.is_dir());
    }

    #[test]
    fn a_failed_change_leaves_no_entry() {
        let (j, ws) = setup("fail");
        let s = j.record(&[ws.join("x")], "write_file");
        j.settle(&s, false);
        assert_eq!(j.count(&[String::new()]), 0);
    }
}
