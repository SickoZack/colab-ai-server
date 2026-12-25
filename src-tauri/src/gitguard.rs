//! Git runs programs written in the folder it works in: the hooks, and some of its settings. The user will use git there
//! later, outside of any fence: what a command of the agent has put in those places would run then, with all their rights.
//! After every command of the agent they are put back as they were.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Settings whose value is a program, or that bring in other settings.
fn runs(section: &str, key: &str, value: &str) -> bool {
    let first = section.split([' ', '"', '.']).next().unwrap_or("");
    match (first, key) {
        ("core", "fsmonitor") => !matches!(value.to_lowercase().as_str(), "" | "true" | "false" | "yes" | "no" | "on" | "off" | "0" | "1"),
        ("core", "hookspath" | "sshcommand" | "pager" | "editor" | "askpass" | "gitproxy" | "alternaterefscommand" | "worktree") => true,
        ("include" | "includeif", "path") => true,
        ("alias", _) => value.trim_start_matches('"').starts_with('!'),
        ("credential", "helper") | ("sequence", "editor") | ("ssh", "command") | ("gpg", "program") | ("web", "browser") | ("trailer", "command" | "cmd") => true,
        ("gpg" | "pager" | "browser" | "man" | "guitool", _) => true,
        ("diff" | "difftool", "command" | "cmd" | "external" | "textconv" | "path") | ("merge" | "mergetool", "driver" | "cmd" | "path") => true,
        ("filter", "clean" | "smudge" | "process") => true,
        ("remote", "uploadpack" | "receivepack" | "vcs" | "proxy") | ("url", "insteadof" | "pushinsteadof") => true,
        ("submodule", "update") => value.starts_with('!'),
        ("uploadpack", "packobjectshook") | ("sendemail", _) | ("init", "templatedir") | ("interactive", "difffilter") => true,
        _ => false,
    }
}

/// The lines of a settings file, each with the setting it makes when that one runs a program.
fn lines(text: &str) -> Vec<(String, Option<String>)> {
    let (mut out, mut section, mut carried): (Vec<(String, Option<String>)>, String, bool) = (Vec::new(), String::new(), false);
    for l in text.lines() {
        let mut t = l.trim();
        if carried {
            // it goes on from the line before, and shares its lot
            let last = out.last_mut().unwrap();
            last.0.push_str(&format!("\n{l}"));
            if let Some(s) = &mut last.1 { s.push_str(t); }
        } else {
            if let Some(r) = t.strip_prefix('[') {
                let end = r.rfind(']').unwrap_or(r.len());
                section = r[..end].trim().to_lowercase();
                t = r.get(end + 1..).unwrap_or("").trim();
            }
            let (k, v) = t.split_once('=').map_or((t, "true"), |(k, v)| (k.trim(), v.trim()));
            let k = k.to_lowercase();
            out.push((l.to_string(), (!k.is_empty() && !k.starts_with(['#', ';']) && runs(&section, &k, v)).then(|| format!("{section}.{k}={v}"))));
        }
        carried = l.ends_with('\\') && !l.ends_with("\\\\");
    }
    out
}

/// What git would run in a repository: the text of its hooks, its settings that are programs.
#[derive(Clone, Debug, Default, PartialEq)]
struct Repo {
    hooks: BTreeMap<PathBuf, Vec<u8>>,
    settings: Vec<String>,
}

/// The repositories of a folder, before a command.
#[derive(Clone, Debug, Default)]
pub struct Before(BTreeMap<PathBuf, Repo>);

/// Folders where git finds a repository: `.git`, and one without files of its own that somebody could open.
fn repos(ws: &Path) -> Vec<PathBuf> {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(700);
    let (mut out, mut next) = (Vec::new(), std::collections::VecDeque::from([(ws.to_path_buf(), 0)]));
    while let Some((d, deep)) = next.pop_front() {
        if d.join("HEAD").is_file() && d.join("objects").is_dir() { out.push(d); continue; }
        if deep > 6 || std::time::Instant::now() > until { continue; }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let name = e.file_name();
            let heavy = ["node_modules", "target", ".venv", "venv", "__pycache__"].iter().any(|n| name == *n);
            if e.file_type().is_ok_and(|t| t.is_dir()) && !heavy { next.push_back((e.path(), deep + 1)); }
        }
    }
    // the worktrees and the modules inside a repository have settings of their own
    let inner: Vec<PathBuf> = out.iter().flat_map(|r| [r.join("modules"), r.join("worktrees")]).flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path())).filter(|p| p.join("HEAD").is_file()).collect();
    out.extend(inner);
    out
}

fn settings_of(repo: &Path) -> [PathBuf; 2] {
    [repo.join("config"), repo.join("config.worktree")]
}

fn hooks_of(repo: &Path) -> impl Iterator<Item = PathBuf> {
    // the examples git puts there do nothing
    std::fs::read_dir(repo.join("hooks")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_none_or(|e| e != "sample" && e != OFF))
}
const OFF: &str = "fermato";

fn look(repo: &Path) -> Repo {
    Repo {
        hooks: hooks_of(repo).map(|p| { let t = std::fs::read(&p).unwrap_or_default(); (p, t) }).collect(),
        settings: settings_of(repo).iter().flat_map(|c| lines(&std::fs::read_to_string(c).unwrap_or_default())).filter_map(|l| l.1).collect(),
    }
}

pub fn before(ws: &Path) -> Before {
    Before(repos(ws).into_iter().map(|r| { let x = look(&r); (r, x) }).collect())
}

/// Puts back what the command has added or changed. Returns what it was, in words.
pub fn put_back(ws: &Path, was: &Before) -> Vec<String> {
    let mut out = Vec::new();
    for repo in repos(ws) {
        let (old, now) = (was.0.get(&repo).cloned().unwrap_or_default(), look(&repo));
        if old == now { continue; }
        for (p, t) in now.hooks.iter().filter(|(p, t)| old.hooks.get(*p) != Some(*t)) {
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_string();
            // the text stays, next to it: who wants it gives it its name again
            let aside = p.with_file_name(format!("{name}.{OFF}"));
            let _ = std::fs::remove_file(&aside);
            if std::fs::rename(p, &aside).is_err() { let _ = std::fs::remove_file(p); }
            if let Some(x) = old.hooks.get(p) {
                use std::io::Write;
                let mut o = std::fs::OpenOptions::new();
                o.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o755);
                let _ = o.open(p).and_then(|mut f| f.write_all(x));
            }
            let _ = t;
            out.push(format!("hook {name}"));
        }
        for file in settings_of(&repo) {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            // a link would be followed by who writes there
            if file.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) { let _ = std::fs::remove_file(&file); }
            let mut kept = Vec::new();
            for (l, setting) in lines(&text) {
                match setting.filter(|s| !old.settings.contains(s)) {
                    Some(s) => out.push(s.split('=').next().unwrap_or("").to_string()),
                    None => kept.push(l),
                }
            }
            if kept.len() < lines(&text).len() { let _ = std::fs::write(&file, kept.join("\n") + "\n"); }
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![("gitguard::lines", |s| { lines(s); lines(&format!("[core]\n{s}\\\n{s}")); })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_git_would_run_is_put_back() {
        let ws = std::env::temp_dir().join(format!("daemon-git-{}", uuid::Uuid::new_v4().simple()));
        let git = ws.join(".git");
        for d in ["hooks", "objects"] { std::fs::create_dir_all(git.join(d)).unwrap(); }
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::write(git.join("hooks/pre-push"), "mine").unwrap();
        std::fs::write(git.join("hooks/pre-push.sample"), "x").unwrap();
        let mine = "[core]\n\tbare = false\n\tpager = less\n[alias]\n\tst = status\n";
        std::fs::write(git.join("config"), mine).unwrap();
        let was = before(&ws);
        assert!(put_back(&ws, &was).is_empty());
        // what a command of the agent does every day stays
        let day = format!("{mine}[remote \"origin\"]\n\turl = https://github.com/a/b\n[user]\n\tname = A\n[branch \"x\"]\n\tremote = origin\n");
        std::fs::write(git.join("config"), &day).unwrap();
        assert!(put_back(&ws, &was).is_empty() && std::fs::read_to_string(git.join("config")).unwrap() == day);
        // what would run later does not
        std::fs::write(git.join("hooks/pre-commit"), "evil").unwrap();
        std::fs::write(git.join("hooks/pre-push"), "evil").unwrap();
        std::fs::write(git.join("config"), day.replace("bare = false", "bare = false\n\tfsmonitor = ./evil.sh\n\tsshCommand = \"sh \\\n  -c evil\"").replace("st = status", "st = status\n\tci = !evil") + "[include]\n\tpath = ../evil\n[Core] hooksPath = .x\n").unwrap();
        let r = put_back(&ws, &was);
        assert_eq!(r, ["alias.ci", "core.fsmonitor", "core.hookspath", "core.sshcommand", "hook pre-commit", "hook pre-push", "include.path"]);
        assert!(!git.join("hooks/pre-commit").exists() && std::fs::read_to_string(git.join("hooks/pre-push")).unwrap() == "mine");
        let c = std::fs::read_to_string(git.join("config")).unwrap();
        assert!(!c.contains("evil") && !c.to_lowercase().contains("hookspath") && c.contains("pager = less") && c.contains("url = https"), "{c}");
        assert!(put_back(&ws, &was).is_empty(), "nothing left to do");
        // a repository made by the command, also one without a .git
        for (d, _) in [("new/.git", 0), ("bare", 1)] {
            std::fs::create_dir_all(ws.join(d).join("objects")).unwrap();
            std::fs::write(ws.join(d).join("HEAD"), "x").unwrap();
            std::fs::write(ws.join(d).join("config"), "[core]\n\tfsmonitor = evil\n\tbare = true\n").unwrap();
        }
        assert_eq!(put_back(&ws, &was), ["core.fsmonitor"]);
        assert_eq!(std::fs::read_to_string(ws.join("bare/config")).unwrap(), "[core]\n\tbare = true\n");
        std::fs::remove_dir_all(ws).unwrap();
    }

    #[test]
    fn harmless_settings_are_not_programs() {
        for (s, k, v) in [("core", "fsmonitor", "true"), ("alias", "st", "status"), ("remote \"origin\"", "url", "x"), ("branch \"main\"", "merge", "refs/heads/main"), ("core", "autocrlf", "input"), ("submodule \"a\"", "update", "rebase")] {
            assert!(!runs(s, k, v), "{s}.{k}");
        }
        for (s, k, v) in [("filter \"lfs\"", "process", "git-lfs"), ("diff \"x\"", "textconv", "evil"), ("includeif \"gitdir:/x\"", "path", "y"), ("credential", "helper", "!evil"), ("url \"ext::sh\"", "insteadof", "https")] {
            assert!(runs(s, k, v), "{s}.{k}");
        }
    }
}
