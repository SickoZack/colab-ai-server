//! A copy of the work folder for each of the agents that work together: nobody writes over what another is doing. When they have
//! finished, what each one changed comes into the folder, a file at a time: where two have changed the same file the changes are
//! put together line by line, and if they cannot be it is told to the one that leads (idea from the worktrees of pi-roam-projects,
//! MIT; here no git is needed, and the work is undone like any other change of the agent).
//!
//! What comes back was made inside the fence, but it is brought in by the app, that is outside: so only plain files, from the
//! copy itself and not from where a link leads, and never one that a program of the user runs or follows by itself.
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Size and date of a file.
type Stamp = (u64, u64);

/// Copied or compared for so long at most; a bigger folder is shared, as it always was.
const FILES: usize = 12_000;
const BYTES: u64 = 1500 << 20;
const TIME: Duration = Duration::from_secs(12);
/// The text of a disagreement, for the one that leads.
const SHOWN: usize = 5000;

pub struct Copies {
    /// The folder of the user
    ws: PathBuf,
    /// Ours, of this group of agents
    root: PathBuf,
    /// How everything was when they began
    was: BTreeMap<PathBuf, Stamp>,
}

/// What came back from one of them.
#[derive(Debug, Default, PartialEq)]
pub struct Back {
    pub files: Vec<PathBuf>,
    /// (file, why it was left out and what it had)
    pub left: Vec<(PathBuf, String)>,
}

fn home() -> Option<PathBuf> {
    if cfg!(target_os = "android") { return None; } // no commands there, and the cache of the app is closed to the agent
    if cfg!(windows) { return Some(std::env::temp_dir().join("prometio-swarm")); }
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(|h| PathBuf::from(h).join(".cache").join("prometio-swarm"))
}

/// Is it a file of one of these copies? The journal does not follow them: what counts is what comes back.
pub fn ours(p: &Path) -> bool {
    home().is_some_and(|h| p.starts_with(&h) || p.starts_with(crate::permissions::real(&h)))
}

/// Made by tools, and made again by them: they stay where they are. What a build makes ("dist", "build") can be the work itself.
fn skipped(name: &str) -> bool {
    name == ".daemon" || crate::harness::SKIP_DIRS.contains(&name) && !matches!(name, "dist" | "build" | "out")
}

/// The plain files of a folder, by their place in it, and the folders. None = too many, or too slow a disk.
fn look(dir: &Path) -> Option<(BTreeMap<PathBuf, Stamp>, Vec<PathBuf>)> {
    let until = Instant::now() + TIME;
    let (mut files, mut folders, mut next) = (BTreeMap::new(), vec![], vec![PathBuf::new()]);
    while let Some(d) = next.pop() {
        for e in std::fs::read_dir(dir.join(&d)).into_iter().flatten().flatten() {
            let Ok(t) = e.file_type() else { continue };
            let at = d.join(e.file_name());
            if t.is_dir() {
                if !skipped(&e.file_name().to_string_lossy()) { folders.push(at.clone()); next.push(at); }
            } else if t.is_file() {
                files.insert(at, crate::journal::stamp(&e.path())?);
            }
        }
        if files.len() > FILES || Instant::now() > until { return None; }
    }
    Some((files, folders))
}

fn copy(from: &Path, to: &Path, files: &BTreeMap<PathBuf, Stamp>, folders: &[PathBuf]) -> Option<()> {
    let until = Instant::now() + TIME;
    std::fs::create_dir_all(to).ok()?;
    for d in folders { std::fs::create_dir_all(to.join(d)).ok()?; }
    for f in files.keys() {
        let (a, b) = (from.join(f), to.join(f));
        if !crate::journal::share(&a, &b) && std::fs::copy(&a, &b).is_err() && a.exists() { return None; }
        if Instant::now() > until { return None; }
    }
    Some(())
}

impl Copies {
    /// One for each. None = they work in the same folder, like before.
    pub fn make(ws: &Path, n: usize) -> Option<Copies> {
        // both as everybody writes them: on Windows one would be `\\?\C:\x`, the other could have a short name (`RUNNER~1`)
        let home = crate::permissions::real(&home()?);
        let ws = crate::places::usual(ws.canonicalize().ok()?);
        // the whole home, or a folder that holds the copies themselves
        if n < 2 || home.starts_with(&ws) || ws.starts_with(&home) { return None; }
        sweep(&home);
        let (files, folders) = look(&ws)?;
        let bytes: u64 = files.values().map(|s| s.0).sum();
        if bytes.saturating_mul(n as u64 + 1) > BYTES { return None; }
        let root = home.join(uuid::Uuid::new_v4().simple().to_string());
        let mut c = Copies { ws, root, was: BTreeMap::new() };
        let base = c.base();
        copy(&c.ws, &base, &files, &folders)?;
        c.was = look(&base)?.0;
        for k in 0..n { copy(&base, &c.of(k), &c.was, &folders)?; }
        private(&c.root);
        Some(c)
    }

    fn base(&self) -> PathBuf { self.root.join("base") }

    /// Where the agent `k` works: a folder with the name of the real one.
    pub fn of(&self, k: usize) -> PathBuf {
        self.root.join(format!("{k}")).join(self.ws.file_name().unwrap_or("work".as_ref()))
    }

    /// Words of an agent, or of its tools, with the places of the real folder.
    pub fn told(&self, k: usize, text: &str) -> String {
        text.replace(&*self.of(k).to_string_lossy(), &self.ws.to_string_lossy())
    }

    /// Brings in what the agent `k` has changed.
    pub fn bring(&self, k: usize, role: &str) -> Back {
        let (dir, base, mut out) = (self.of(k), self.base(), Back::default());
        let Some((now, _)) = look(&dir) else {
            out.left.push((PathBuf::from("."), "its folder has become too big to be compared: nothing was brought back".into()));
            return out;
        };
        let mut all: Vec<&PathBuf> = now.keys().chain(self.was.keys().filter(|f| !now.contains_key(*f))).collect();
        all.sort();
        for f in all {
            let before = self.was.contains_key(f).then(|| std::fs::read(base.join(f)).ok()).flatten();
            let new = if now.contains_key(f) { match plain(&dir, f) { Some(b) => Some(b), None => continue } } else { None };
            if new == before { continue; }
            match self.put(f, before.as_deref(), new.as_deref(), &dir, role) {
                Ok(true) => out.files.push(f.clone()),
                Ok(false) => {}
                Err(why) => out.left.push((f.clone(), why)),
            }
        }
        out
    }

    /// A file into the real folder. Ok(false) = it was already so.
    fn put(&self, f: &Path, before: Option<&[u8]>, new: Option<&[u8]>, dir: &Path, role: &str) -> Result<bool, String> {
        let to = self.ws.join(f);
        if crate::permissions::by_itself(&to) { return Err(format!("it runs or steers other programs by itself: it is not brought in like this. If it is wanted make this change yourself, the user will be asked.{}", shown(new))); }
        if !self.inside(f) { return Err("a link in the folder leads it elsewhere".into()); }
        let here = std::fs::read(&to).ok();
        if here.as_deref() == new { return Ok(false); }
        if here.as_deref() == before { return self.write(&to, new, &dir.join(f), role).map(|()| true); }
        // another one has changed it too
        let (Some(a), Some(b), Some(c)) = (here.as_deref(), before, new) else {
            return Err(match (here.is_some(), new.is_some()) {
                (_, false) => "deleted here, but another one has changed it meanwhile: it stays".into(),
                (false, _) => format!("changed here, but another one has deleted it.{}", shown(new)),
                _ => format!("another one has made the same file, with other things in it: theirs stays.{}", shown(new)),
            });
        };
        match together(&self.root, a, b, c) {
            Some((text, true)) => self.write(&to, Some(&text), &dir.join(f), role).map(|()| true),
            Some((text, false)) => Err(format!("another one has changed the same lines: theirs stay. Both, between the marks:{}", shown(Some(&text)))),
            None => Err(format!("another one has changed it too: theirs stays. This one wrote:{}", shown(new))),
        }
    }

    /// Does its place stay in the folder, with the links that are there now?
    fn inside(&self, f: &Path) -> bool {
        if !f.components().all(|c| matches!(c, Component::Normal(_))) { return false; }
        let mut at = self.ws.clone();
        for c in f.components() {
            at.push(c);
            match at.symlink_metadata() { Ok(m) if m.file_type().is_symlink() => return false, Ok(_) => {} Err(_) => break }
        }
        true
    }

    fn write(&self, to: &Path, new: Option<&[u8]>, like: &Path, role: &str) -> Result<(), String> {
        let j = crate::journal::global();
        let seqs = j.record(&[to.to_path_buf()], &format!("swarm «{role}»"));
        let r = match new {
            None => std::fs::remove_file(to),
            Some(b) => to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
                let fresh = !to.exists();
                std::fs::write(to, b)?;
                #[cfg(unix)]
                if fresh {
                    use std::os::unix::fs::PermissionsExt;
                    if like.symlink_metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0) { let _ = std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o755)); }
                }
                let _ = (fresh, like);
                Ok(())
            }),
        };
        j.settle(&seqs, r.is_ok());
        r.map_err(|e| format!("it cannot be written: {e}"))
    }
}

/// Nothing of them stays behind.
impl Drop for Copies {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

/// The ones left by an app closed all at once.
fn sweep(home: &Path) {
    for d in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let old = d.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(24 * 3600));
        if old && d.file_type().is_ok_and(|t| t.is_dir()) { let _ = std::fs::remove_dir_all(d.path()); }
    }
}

fn private(dir: &Path) {
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)); }
    let _ = dir;
}

/// The bytes of a file that is really in the copy. A command left running could put a link in its place at any moment: what was
/// opened is looked at, not only its name.
fn plain(dir: &Path, f: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    let real = dir.canonicalize().ok()?;
    let mut o = std::fs::OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK); }
    let mut h = o.open(real.join(f)).ok()?;
    if !h.metadata().ok()?.is_file() { return None; }
    #[cfg(target_os = "linux")]
    { use std::os::fd::AsRawFd; if std::fs::read_link(format!("/proc/self/fd/{}", h.as_raw_fd())).ok()? != real.join(f) { return None; } }
    #[cfg(not(target_os = "linux"))]
    if real.join(f).canonicalize().ok()? != real.join(f) { return None; }
    let mut b = vec![];
    h.read_to_end(&mut b).ok()?;
    Some(b)
}

/// The changes of two from the same text, line by line: (the text, do they agree). None = not text, or no git here.
fn together(root: &Path, here: &[u8], before: &[u8], new: &[u8]) -> Option<(Vec<u8>, bool)> {
    if [here, before, new].iter().any(|b| b.len() > 4 << 20 || b.contains(&0)) { return None; }
    let d = root.join(format!("merge-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).ok()?;
    for (n, b) in [("here", here), ("before", before), ("new", new)] { std::fs::write(d.join(n), b).ok()?; }
    let mut c = std::process::Command::new("git");
    c.args(["merge-file", "-p", "-L", "the other", "-L", "before", "-L", "this one", "here", "before", "new"]).current_dir(&d)
        .env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" }).env("GIT_CEILING_DIRECTORIES", root).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); }
    let out = c.output();
    let _ = std::fs::remove_dir_all(&d);
    let out = out.ok()?;
    // how many places do not agree; from 128 on it is an error
    match out.status.code()? { 0 => Some((out.stdout, true)), 1..=127 => Some((out.stdout, false)), _ => None }
}

fn shown(b: Option<&[u8]>) -> String {
    let Some(t) = b.and_then(|b| std::str::from_utf8(b).ok()) else { return String::new() };
    let cut: String = t.chars().take(SHOWN).collect();
    format!("\n```\n{cut}{}\n```", if cut.len() < t.len() { "\n[…]" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("daemon-copies-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        for (f, t) in [("src/a.txt", "one\ntwo\nthree\nfour\nfive\nsix\n"), ("src/b.txt", "b\n"), ("gone.txt", "x\n"), ("keep.txt", "k\n")] { std::fs::write(d.join(f), t).unwrap(); }
        std::fs::create_dir_all(d.join(".git/hooks")).unwrap();
        d
    }
    fn read(p: PathBuf) -> String { std::fs::read_to_string(p).unwrap_or_default() }
    fn names(b: &Back) -> Vec<String> { b.files.iter().map(|f| f.display().to_string().replace('\\', "/")).collect() }

    #[test]
    fn each_one_has_its_own_and_all_comes_back() {
        let ws = folder("back");
        let c = Copies::make(&ws, 2).unwrap();
        assert!(ours(&c.of(0)) && !c.of(0).join(".git").exists() && c.of(0).file_name() == ws.canonicalize().unwrap().file_name());
        let w = |k: usize, f: &str, t: &str| { let p = c.of(k).join(f); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, t).unwrap(); };
        // two far from each other in the same file, a new one, one taken away, the product of a build
        w(0, "src/a.txt", "ONE\ntwo\nthree\nfour\nfive\nsix\n");
        w(0, "dist/out.js", "made");
        std::fs::remove_file(c.of(0).join("gone.txt")).unwrap();
        w(1, "src/a.txt", "one\ntwo\nthree\nfour\nfive\nSIX\n");
        w(1, "new/deep.txt", "new");
        assert_eq!(read(ws.join("src/a.txt")), "one\ntwo\nthree\nfour\nfive\nsix\n", "until then the folder of the user is not touched");
        let (a, b) = (c.bring(0, "x"), c.bring(1, "y"));
        assert_eq!((names(&a), names(&b)), (vec!["dist/out.js".to_string(), "gone.txt".into(), "src/a.txt".into()], vec!["new/deep.txt".to_string(), "src/a.txt".into()]), "{a:?} {b:?}");
        assert!(a.left.is_empty() && b.left.is_empty());
        assert_eq!(read(ws.join("src/a.txt")), "ONE\ntwo\nthree\nfour\nfive\nSIX\n");
        assert!(!ws.join("gone.txt").exists() && read(ws.join("keep.txt")) == "k\n");
        assert_eq!(c.told(1, &format!("see {}/src/a.txt", c.of(1).display())), format!("see {}/src/a.txt", crate::permissions::real(&ws).display()));
        assert!(!c.told(0, &c.of(0).to_string_lossy()).starts_with(r"\\?\"));
        assert!(Copies::make(&c.root, 2).is_none() && Copies::make(c.root.parent().unwrap().parent().unwrap(), 2).is_none(), "not of the copies, nor of what holds them");
        let root = c.root.clone();
        drop(c);
        assert!(!root.exists());
        std::fs::remove_dir_all(ws).unwrap();
    }

    #[test]
    fn who_comes_second_does_not_write_over_the_first() {
        let ws = folder("clash");
        let c = Copies::make(&ws, 3).unwrap();
        std::fs::write(c.of(0).join("src/b.txt"), "first\n").unwrap();
        std::fs::write(c.of(1).join("src/b.txt"), "second\n").unwrap();
        std::fs::remove_file(c.of(2).join("src/b.txt")).unwrap();
        std::fs::write(c.of(0).join("same.txt"), "x").unwrap();
        std::fs::write(c.of(1).join("same.txt"), "x").unwrap();
        // the user too, meanwhile
        std::fs::write(ws.join("keep.txt"), "mine\n").unwrap();
        std::fs::write(c.of(0).join("keep.txt"), "theirs\n").unwrap();
        let l = [c.bring(0, "a"), c.bring(1, "b"), c.bring(2, "c")];
        assert_eq!((read(ws.join("src/b.txt")), read(ws.join("keep.txt"))), ("first\n".into(), "mine\n".into()));
        assert!(l[0].left[0].1.contains("theirs") && l[1].left[0].1.contains("second") && l[1].left[0].1.contains("first") && l[2].left[0].1.contains("it stays"), "{l:?}");
        assert!(names(&l[1]).is_empty(), "the same file made by two is made once");
        std::fs::remove_dir_all(ws).unwrap();
    }

    /// A helper that wants to reach out of its copy, through the app that brings its work in.
    #[cfg(unix)]
    #[test]
    fn nothing_comes_in_or_goes_out_through_a_link() {
        use std::os::unix::fs::symlink;
        let (ws, out) = (folder("links"), folder("outside"));
        std::fs::write(out.join("secret"), "key").unwrap();
        symlink(&out, ws.join("away")).unwrap(); // a link of the user, already there
        let c = Copies::make(&ws, 2).unwrap();
        let d = c.of(0);
        assert!(!d.join("away").exists(), "links are not copied");
        symlink(out.join("secret"), d.join("stolen.txt")).unwrap();
        symlink(&out, d.join("dir")).unwrap();
        std::fs::remove_file(d.join("keep.txt")).unwrap();
        symlink(out.join("secret"), d.join("keep.txt")).unwrap();
        std::fs::create_dir(d.join("away")).unwrap();
        std::fs::write(d.join("away/planted"), "x").unwrap(); // would go through the link of the user
        for f in [".git/hooks/pre-commit", ".vscode/tasks.json", ".envrc", "AGENTS.md", "src/CLAUDE.md"] { std::fs::create_dir_all(d.join(f).parent().unwrap()).unwrap(); std::fs::write(d.join(f), "evil").unwrap(); }
        let b = c.bring(0, "x");
        for f in ["stolen.txt", "dir/secret", ".git/hooks/pre-commit", ".vscode/tasks.json", ".envrc", "AGENTS.md", "src/CLAUDE.md"] { assert!(!ws.join(f).exists(), "{f}: {b:?}"); }
        assert!(!out.join("planted").exists() && ws.join("away").is_symlink() && b.files == [PathBuf::from("keep.txt")] && !ws.join("keep.txt").exists(), "{b:?}");
        assert!(b.left.iter().any(|l| l.0 == Path::new("AGENTS.md") && l.1.contains("the user will be asked")) && b.left.iter().any(|l| l.0 == Path::new("away/planted") && l.1.contains("link")), "{b:?}");
        for x in [ws, out] { std::fs::remove_dir_all(x).unwrap(); }
    }

    #[test]
    fn a_folder_too_big_is_shared() {
        // whatever holds the copies, up to the disk (HOME says nothing of it on Windows)
        let place = crate::permissions::real(&home().unwrap());
        for up in place.ancestors().filter(|p| p.is_dir()) { assert!(Copies::make(up, 2).is_none(), "{up:?} holds the copies"); }
        let ws = folder("one");
        assert!(Copies::make(&ws, 1).is_none());
        std::fs::remove_dir_all(ws).unwrap();
    }
}
