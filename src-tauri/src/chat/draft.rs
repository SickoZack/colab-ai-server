//! What the model is writing for a tool, while it writes it: the file, how long it is, its last lines. The call arrives in pieces
//! of JSON that is not closed yet, and only when it is whole the tool begins: until then there was nothing to look at.

use super::ToolStep;

pub const KIND: &str = "draft";
/// Letters of its end that are shown.
const TAIL: usize = 900;

/// The text of `key` in a call that may still be open. `last` = of more with this name (the changes of a file) the last one.
fn part(args: &str, key: &str, last: bool) -> Option<String> {
    let name = format!("\"{key}\"");
    // a name inside a text has its quotes escaped: `\"path\"`
    let starts = args.match_indices(&name).filter(|(i, _)| !args[..*i].ends_with('\\')).filter_map(|(i, _)| {
        let rest = args[i + name.len()..].trim_start().strip_prefix(':')?.trim_start();
        rest.strip_prefix('"')
    });
    let text = if last { starts.last() } else { starts.into_iter().next() }?;
    let mut end = text.len();
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        match c { _ if escaped => escaped = false, '\\' => escaped = true, '"' => { end = i; break; } _ => {} }
    }
    // the last sign can be half of itself: `\`, `\u00e`, the first of two that make one
    let raw = &text[..end];
    (0..=12).filter_map(|n| raw.len().checked_sub(n).filter(|k| raw.is_char_boundary(*k))).find_map(|k| serde_json::from_str::<String>(&format!("\"{}\"", &raw[..k])).ok())
        .or_else(|| Some(raw.replace("\\n", "\n")))
}

/// How many lines there are, and the last ones, from the beginning of a line.
fn shown(text: &str) -> String {
    let t = text.trim_end();
    let mut from = t.len().saturating_sub(TAIL);
    while !t.is_char_boundary(from) { from += 1; }
    if from > 0 { from = t[from..].find('\n').map_or(from, |i| from + i + 1); }
    format!("{}\u{1}{}", t.lines().count(), &t[from..])
}

/// As a step that lives until the tool begins. None = a call so short that it is over before one can read it.
pub fn of(name: &str, args: &str) -> Option<ToolStep> {
    let any = |keys: &[&str], last: bool| keys.iter().find_map(|k| part(args, k, last));
    // only its name, when it is a whole address
    let file = any(&["path", "file_path", "filename", "filePath"], false).map(|p| if p.starts_with(['/', '~']) || p.contains(":\\") { p.rsplit(['/', '\\']).next().unwrap_or("").to_string() } else { p }).filter(|p| !p.is_empty());
    let step = |label: String, text: Option<String>| Some(ToolStep { id: KIND.into(), kind: KIND.into(), label, detail: text.filter(|t| !t.trim().is_empty()).map(|t| shown(&t)), done: false });
    let low = name.to_lowercase();
    if let Some(new) = any(&["new_string", "new_str", "newText", "replace"], true).filter(|_| !low.contains("write")) {
        return step(file.map_or("Modifico un file…".into(), |f| format!("Modifico documento: {f}")), Some(new));
    }
    if let Some(text) = any(&["content", "file_text", "contents"], false).filter(|_| file.is_some() || low.contains("write") || low.contains("create")) {
        return step(file.map_or("Scrivo un file…".into(), |f| format!("Scrivo file: {f}")), Some(text));
    }
    if low.contains("write_file") || low.contains("edit_file") { return step(file.map_or("Scrivo un file…".into(), |f| format!("{}: {f}", if low.contains("edit") { "Modifico documento" } else { "Scrivo file" })), None); }
    if let Some(c) = any(&["command", "cmd"], false).filter(|c| c.len() > 160 || c.lines().count() > 2) { return step("Scrivo un comando…".into(), Some(c)); }
    (args.len() > 500).then(|| step("Preparo il prossimo passo…".into(), None)).flatten()
}

/// What stands in the call in place of a file that was being written again as it is (see `again`).
pub const STOPPED: &str = "[stopped by the app: these lines are already in the file]";

/// A file that is there is being written from the top with the lines it has already: who asked for a change would wait for all of it, and
/// pay for it. → its path as written, its lines. Known after thirty lines, from the beginning only: a file made again in another way is
/// another thing, and goes on. This comes before the permissions: only a plain file of the work folder is looked at, never a pipe (it
/// would wait for ever) nor another computer (Windows would introduce itself there).
pub fn again(name: &str, args: &str, ws: &std::path::Path) -> Option<(String, std::path::PathBuf, usize)> {
    const ENOUGH: usize = 30;
    if name != "write_file" || args.len() > 20_000 { return None; }
    let (path, new) = (part(args, "path", false)?, part(args, "content", false)?);
    let whole = new.rfind('\n')?;
    let clean = |t: &str| t.lines().map(|l| l.trim().to_string()).filter(|l| l.len() > 2).collect::<Vec<_>>();
    let new = clean(&new[..whole]);
    if new.len() < ENOUGH { return None; }
    let file = crate::harness::resolve_path(ws, &path);
    if crate::places::far(&file) || crate::permissions::outside_workspace(&file.to_string_lossy(), ws) { return None; }
    #[cfg(windows)]
    if crate::places::linked_away(&file).is_some() { return None; }
    if !std::fs::metadata(&file).ok().is_some_and(|m| m.is_file() && m.len() <= 2_000_000) { return None; }
    let text = std::fs::read_to_string(&file).ok()?;
    let old = clean(&text);
    // short ones are written again before one can say it
    if old.len() < ENOUGH * 2 { return None; }
    let mut at = 0;
    let same = new.iter().filter(|l| old.iter().skip(at).take(ENOUGH).position(|o| o == *l).map(|k| at += k + 1).is_some()).count();
    (same * 10 >= new.len() * 9).then(|| (path, file, text.lines().count()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same file from the top is stopped; one made in another way, a new one, a short one are not.
    #[test]
    fn a_file_written_again_as_it_is() {
        let ws = std::env::temp_dir().join(format!("daemon-again-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        let page = |from: usize, to: usize, word: &str| (from..to).map(|i| format!("  <p class=\"{word}\">line {i}</p>\n")).collect::<String>();
        std::fs::write(ws.join("a.html"), page(0, 200, "x")).unwrap();
        std::fs::write(ws.join("short.html"), page(0, 20, "x")).unwrap();
        let call = |path: &str, text: &str| { let a = serde_json::json!({ "path": path, "content": text }).to_string(); a[..a.len() - 2].to_string() }; // still open
        let (p, _, n) = again("write_file", &call("a.html", &page(0, 40, "x")), &ws).unwrap();
        assert_eq!((p.as_str(), n), ("a.html", 200));
        // one line changed among the first ones: the same, all the same
        assert!(again("write_file", &call("a.html", &page(0, 40, "x").replace("line 7<", "line seven<")), &ws).is_some());
        for (path, text) in [("a.html", page(0, 12, "x")), ("a.html", page(0, 60, "y")), ("new.html", page(0, 60, "x")), ("short.html", page(0, 60, "x")), ("a.html", page(0, 15, "x") + &page(0, 40, "z"))] {
            assert!(again("write_file", &call(path, &text), &ws).is_none(), "{path}");
        }
        assert!(again("edit_file", &call("a.html", &page(0, 40, "x")), &ws).is_none());
        // nothing is opened outside of the folder, by its name or through a link, nor what is not a file
        #[cfg(unix)]
        {
            let inner = ws.join("inner");
            std::fs::create_dir_all(&inner).unwrap();
            std::os::unix::fs::symlink("/etc", inner.join("out")).unwrap();
            assert!(std::process::Command::new("mkfifo").arg(inner.join("pipe")).status().unwrap().success());
            let t = page(0, 60, "x");
            for p in ["/proc/self/status", "/etc/services", "out/services", "pipe", "/dev/zero", "."] { assert!(again("write_file", &call(p, &t), &inner).is_none(), "{p}"); }
        }
        std::fs::remove_dir_all(ws).unwrap();
    }

    fn look(name: &str, args: &str) -> Option<(String, String)> { of(name, args).map(|s| (s.label, s.detail.unwrap_or_default())) }

    /// Cut anywhere, it never shows what is not there, and never falls.
    #[test]
    fn a_call_cut_anywhere() {
        let text = "<h1>Perché \"no\"?</h1>\n\t<p>C:\\new 😀</p>\n{\"path\": \"not this\"}";
        let args = serde_json::json!({ "path": "sito/pagina.html", "content": text }).to_string();
        let mut long = 0;
        for i in (0..=args.len()).filter(|i| args.is_char_boundary(*i)) {
            let Some((label, d)) = look("write_file", &args[..i]) else { panic!("{i}") };
            assert!(label == "Scrivo un file…" || "Scrivo file: sito/pagina.html".starts_with(&label) || label == "Scrivo file: sito/pagina.html", "{label}");
            let t = d.split_once('\u{1}').map_or("", |x| x.1);
            assert!(text.starts_with(t), "{i}: {t:?}");
            assert!(t.len() + 12 >= long, "it does not go back"); long = t.len();
        }
        assert_eq!(look("write_file", &args).unwrap().1, format!("3\u{1}{text}"));
        // the same with the signs written as numbers
        let coded = r#"{"path":"a.txt","content":"caff\u00e8 \ud83d\ude00 ok"#;
        for i in 0..=coded.len() { look("write_file", &coded[..i]); }
        assert_eq!(look("write_file", coded).unwrap().1, "1\u{1}caffè 😀 ok");
    }

    #[test]
    fn what_is_written_for_each_tool() {
        let l = |n: &str, a: serde_json::Value| look(n, &a.to_string()).map(|x| x.0);
        assert_eq!(l("edit_file", serde_json::json!({ "path": "/home/x/src/a.rs", "old_string": "a", "new_string": "b" })).unwrap(), "Modifico documento: a.rs");
        assert_eq!(look("edit_file", r#"{"path":"a","edits":[{"old_string":"x","new_string":"one"},{"old_string":"y","new_string":"two"#).unwrap().1, "1\u{1}two", "the change it is writing now");
        assert_eq!(l("run_shell", serde_json::json!({ "command": "ls" })), None);
        assert_eq!(l("run_shell", serde_json::json!({ "command": "cat > x <<E\na\nb\nE" })).unwrap(), "Scrivo un comando…");
        assert_eq!(l("web_search", serde_json::json!({ "query": "x" })), None);
        assert_eq!(l("agents", serde_json::json!({ "tasks": ["x".repeat(600)] })).unwrap(), "Preparo il prossimo passo…");
        // the call of a model that writes it in its answer
        assert_eq!(look("", r#"<tool_call>{"name": "write_file", "arguments": {"path": "b.md", "content": "uno\ndue"#).unwrap(), ("Scrivo file: b.md".into(), "2\u{1}uno\ndue".into()));
        // only the end of a long one, from the beginning of a line
        let d = look("write_file", &serde_json::json!({ "path": "a", "content": "riga di prova\n".repeat(500) }).to_string()).unwrap().1;
        assert!(d.starts_with("500\u{1}riga di prova\n") && d.len() < TAIL + 20, "{}", d.len());
    }
}
