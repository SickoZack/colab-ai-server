//! Paths of Windows written by a model, or by the page it has read.
//!
//! `\\name\folder` is a folder of another computer. Only to see whether it is there, Windows signs in at that computer with
//! the name and the password of the user, and who listens there can use them: so what is here works on the text, and who
//! has a path of the agent in hand asks `far` before looking at it.
//!
//! There is no fence for commands on Windows either: `named` finds in a command the files outside of the work folder, that
//! get the same question as when the agent opens them itself.
use std::path::{Path, PathBuf};

fn slash(c: char) -> bool {
    matches!(c, '/' | '\\')
}

/// Does this text lead to another computer, or to a device (`\\.\pipe\x`)? `\\?\C:\x` is only the long form of `C:\x`.
pub fn leads_away(text: &str) -> bool {
    let t = text.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
    let name = t.trim_start_matches(slash);
    let disk = name.strip_prefix(['?', '.']).and_then(|r| r.strip_prefix(slash)).is_some_and(on_a_disk);
    t.len() - name.len() > 1 && !disk && name.starts_with(|c: char| c.is_alphanumeric() || "?.[_-$%".contains(c))
}

/// "C:", "C:\x", "C:x"
fn on_a_disk(t: &str) -> bool {
    t.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && t.as_bytes().get(1) == Some(&b':')
}

/// The same for a path in hand. On the other systems `//a/b` is `/a/b`, and nothing leads away.
pub fn far(p: &Path) -> bool {
    cfg!(windows) && leads_away(&p.to_string_lossy())
}

/// Where a link of the folder leads, when that is another computer: reading the link touches nothing.
#[cfg(windows)]
pub fn linked_away(p: &Path) -> Option<PathBuf> {
    let mut up: Vec<&Path> = p.ancestors().collect();
    up.reverse(); // from the disk down: nothing is looked at beyond the first one that leads away
    up.into_iter().find_map(|a| std::fs::read_link(a).ok().filter(|to| far(to)).map(|to| to.join(p.strip_prefix(a).unwrap_or(Path::new("")))))
}

/// `\\?\C:\x`, as Windows gives it back, in the form everybody writes: `C:\x`. (`std` opens long ones all the same.)
pub fn usual(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|t| t.strip_prefix(r"\\?\")) {
        Some(r) if on_a_disk(r) => PathBuf::from(r),
        Some(r) if r.starts_with(r"UNC\") => PathBuf::from(format!(r"\\{}", &r[4..])),
        _ => p,
    }
}

/// `\\nas\photos` of `\\nas\photos\2026\a.jpg`: what a yes is good for.
pub fn share(text: &str) -> String {
    let l: Vec<&str> = text.split(slash).map(|w| w.trim_matches(['"', '\''])).filter(|w| !w.is_empty()).take(2).collect();
    format!(r"\\{}", l.join("\\"))
}

/// The places outside of the work folder that a command of PowerShell names, whole and without what follows a `*`. The ones
/// of other computers too. `var` = the variables of the system.
pub fn named(cmd: &str, ws: &str, var: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let ws = ws.strip_prefix(r"\\?\").filter(|r| on_a_disk(r)).unwrap_or(ws).replace('/', "\\");
    let ws = ws.trim_end_matches('\\');
    let inside = |p: &str| p.to_lowercase().strip_prefix(&ws.to_lowercase()).is_some_and(|r| r.is_empty() || r.starts_with('\\'));
    let mut out: Vec<String> = Vec::new();
    for w in words(cmd) {
        // -Path:C:\x
        let w = if w.starts_with('-') { w.split_once(':').map_or("", |x| x.1) } else { w.as_str() };
        // dir /s, findstr /c:text
        let switch = w.strip_prefix('/').is_some_and(|r| !r.contains(slash) && (r.len() < 3 || r.as_bytes()[1] == b':'));
        if w.is_empty() || switch { continue; }
        let p = whole(w, ws, var);
        if !inside(&p) && !out.contains(&p) { out.push(p); }
    }
    out
}

/// A word of a command as a whole path. What is not a path ends up in the work folder, where nothing is asked.
fn whole(w: &str, ws: &str, var: &dyn Fn(&str) -> Option<String>) -> String {
    let t = w.replace('/', "\\");
    let head = t.split('\\').next().unwrap_or("");
    let low = head.to_lowercase();
    let name = low.strip_prefix("$env:").or_else(|| low.strip_prefix("${env:").and_then(|r| r.strip_suffix('}'))).or_else(|| low.strip_prefix('%').and_then(|r| r.strip_suffix('%')));
    let base = match (low.as_str(), name) {
        ("~" | "$home" | "${home}", _) => var("USERPROFILE").or_else(|| var("HOME")),
        ("$pwd" | "${pwd}", _) => Some(ws.to_string()),
        (_, Some(n)) => var(&n.to_uppercase()),
        _ => None,
    };
    let full = match base {
        Some(b) => format!("{}{}", b.replace('/', "\\").trim_end_matches('\\'), &t[head.len()..]),
        None if leads_away(&t) => t,
        None if on_a_disk(&t) => format!("{}\\{}", &t[..2], t[2..].trim_start_matches('\\')),
        None if t.starts_with('\\') => format!("{}{t}", if on_a_disk(ws) { ws[..2].to_string() } else { share(ws) }),
        None => format!("{ws}\\{t}"),
    };
    clean(&full)
}

/// Without `.`, `..` and what comes from the first name with a `*` on.
fn clean(p: &str) -> String {
    let away = if leads_away(p) { "\\\\" } else { "" };
    let mut l: Vec<&str> = Vec::new();
    for part in p.split('\\').filter(|x| !x.is_empty()) {
        match part {
            "." => {}
            ".." if l.len() > 1 => { l.pop(); }
            ".." => {}
            x if x.contains(['*', '?', '[']) && !(away.len() > 1 && l.is_empty()) => break,
            x => l.push(x),
        }
    }
    // a disk alone is its beginning, not the folder one is in there
    format!("{away}{}{}", l.join("\\"), if l.len() == 1 && away.is_empty() { "\\" } else { "" })
}

/// The words of a command, without the quotes around them. In PowerShell `\` is a letter like the others.
fn words(cmd: &str) -> Vec<String> {
    let (mut out, mut now, mut quote) = (Vec::new(), String::new(), None);
    for x in cmd.chars() {
        match (x, quote) {
            ('"' | '\'', None) => quote = Some(x),
            (q, Some(open)) if q == open => quote = None,
            (x, None) if x.is_whitespace() || ";|&(),<>=".contains(x) => out.push(std::mem::take(&mut now)),
            (x, _) => now.push(x),
        }
    }
    out.push(now);
    out.retain(|w| !w.is_empty());
    out
}

#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![("places", |s| { leads_away(s); usual(s.into()); share(s); named(s, r"C:\lavoro", &|_| Some(s.to_string())); named(s, s, &|_| None); })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_leads_to_another_computer() {
        for t in [r"\\nas\photos", "//nas/photos/a.jpg", r"\/nas\x", r#""\\nas\x""#, r"\\\\nas\x", r"\\?\UNC\nas\x", r"\\.\pipe\x", r"\\?\GLOBALROOT\Device\Mup\nas\x", r"\\nas@8080\x", r"\\[fe80::1]\x", r"\\nas"] {
            assert!(leads_away(t), "{t}");
        }
        for t in [r"C:\x", "/x", r"\x", "a//b", "https://a.b/c", "//", "// a note", r"\\?\C:\x", "//./c:/x", "", "a", r".\\x"] {
            assert!(!leads_away(t), "{t}");
        }
        assert_eq!([r"\\nas\photos\2026\a.jpg", "//nas/photos", r"\\nas"].map(share), [r"\\nas\photos", r"\\nas\photos", r"\\nas"]);
        assert_eq!([r"\\?\C:\x\y", r"C:\x", r"\\?\UNC\nas\x", "/home/x"].map(|t| usual(t.into())), [r"C:\x\y", r"C:\x", r"\\nas\x", "/home/x"].map(PathBuf::from));
    }

    #[test]
    fn the_places_a_powershell_command_names() {
        let ws = r"C:\Users\Anna\work";
        let var = |k: &str| match k { "USERPROFILE" => Some(r"C:\Users\Anna".to_string()), "APPDATA" => Some(r"C:\Users\Anna\AppData\Roaming".to_string()), "PATH" => Some(r"C:\Windows;C:\x".to_string()), _ => None };
        for (c, l) in [
            (r"type C:\Users\Anna\Documents\tax.txt", vec![r"C:\Users\Anna\Documents\tax.txt"]),
            (r#"gc "C:/Users/Anna/My Files/a.txt",D:\b.txt | sls x"#, vec![r"C:\Users\Anna\My Files\a.txt", r"D:\b.txt"]),
            (r"Get-Content -Path:~\Documents\a.txt; dir $HOME", vec![r"C:\Users\Anna\Documents\a.txt", r"C:\Users\Anna"]),
            (r"cat ..\notes\*.md; cat src\..\..\other.txt", vec![r"C:\Users\Anna\notes", r"C:\Users\Anna\other.txt"]),
            (r"cat $env:APPDATA\x\y.json; cat %appdata%\z; cat ${env:AppData}\w", vec![r"C:\Users\Anna\AppData\Roaming\x\y.json", r"C:\Users\Anna\AppData\Roaming\z", r"C:\Users\Anna\AppData\Roaming\w"]),
            (r"dir \Users\Bob; dir D:; dir C:\; ls $pwd\..", vec![r"C:\Users\Bob", r"D:\", r"C:\", r"C:\Users\Anna"]),
            (r"cat \\nas\photos\a.txt; dir //nas/x", vec![r"\\nas\photos\a.txt", r"\\nas\x"]),
            (r"python a.py --out=E:\y", vec![r"E:\y"]),
        ] {
            assert_eq!(named(c, ws, &var), l, "{c}");
        }
        for c in ["ls", r"cat src\a.txt", "cat ./b/../c.txt", r"type c:/users/anna/WORK/x", "dir /s /b", "findstr /c:hello /i a.txt", "npm run build -- --base=/", "git diff HEAD~2 src/a.js", "echo https://a.b/c",
                  r#"git commit -m "about C:\Users""#, r"sls 'a|b' a.txt", "echo a > out.txt"] {
            assert_eq!(named(c, ws, &var), Vec::<String>::new(), "{c}");
        }
        // the same folder, as Windows gives it back
        assert!(named(r"cat C:\Users\Anna\work\a", r"\\?\C:\Users\Anna\work", &var).is_empty());
        assert_eq!(named(r"cat a.txt; cat \\nas\x\work2\a; cat \\NAS\x\work\b", r"\\nas\x\work", &var), [r"\\nas\x\work2\a"]);
    }

    /// Nothing here goes on the network: the names do not exist, and an answer would take many seconds.
    #[cfg(windows)]
    #[test]
    fn nobody_looks_at_another_computer_before_a_yes() {
        use crate::permissions::{needs_question, outside_workspace, real, target, Mode};
        use serde_json::json;
        let ws = std::env::temp_dir().join(format!("daemon-away-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&ws).unwrap();
        let t0 = std::time::Instant::now();
        let away = r"\\no-such-computer.example\photos\a.jpg";
        assert_eq!(real(Path::new(away)), Path::new(away));
        assert!(outside_workspace(away, &ws));
        for (name, args) in [("read_file", json!({ "path": away })), ("list_files", json!({ "path": "//no-such-computer.example/photos" })), ("write_file", json!({ "path": away, "content": "x" })),
            ("extract_zip", json!({ "zip_path": away })), ("generate_image", json!({ "prompt": "x", "images": [away] })), ("preview_app", json!({ "path": away })), ("browser_open", json!({ "url": "file://no-such-computer.example/photos/a.html" })),
            ("run_shell", json!({ "command": format!("type {away}") })), ("run_shell", json!({ "command": format!("git clone -q {away}") })), ("run_shell", json!({ "command": format!("dir -Path:{away}") }))] {
            target(name, &args, &ws);
            assert!(needs_question(Mode::Auto, name, &args, &ws).is_some(), "{name} {args}");
        }
        assert!(crate::harness::named_and_missing(&ws, &format!("guarda {away} e //no-such-computer.example/x/b.txt")).is_empty());
        assert!(t0.elapsed().as_secs() < 3, "{:?}", t0.elapsed());
        std::fs::remove_dir_all(ws).unwrap();
    }

    /// A command reads outside of the folder: the same question as when the agent opens the file itself.
    #[cfg(windows)]
    #[test]
    fn a_command_that_reads_the_files_of_the_user_asks() {
        use crate::permissions::{needs_question, real, target, Mode};
        use serde_json::json;
        let home = PathBuf::from(std::env::var("USERPROFILE").unwrap());
        let root = home.join(format!("daemon-reads-{}", uuid::Uuid::new_v4().simple()));
        let ws = root.join("work");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(root.join("private.txt"), "x").unwrap();
        std::fs::write(ws.join("mine.txt"), "x").unwrap();
        let asks = |c: String| needs_question(Mode::Auto, "run_shell", &json!({ "command": c }), &ws).map(|q| q.label);
        for c in [format!("type {}", root.join("private.txt").display()), r"cat ..\private.txt".into(), format!(r"gc ~\{}\private.txt", root.file_name().unwrap().to_string_lossy()), format!("dir \"{}\"", root.display())] {
            assert!(asks(c.clone()).is_some_and(|l| l.contains("legge fuori")), "{c}: {:?}", asks(c.clone()));
        }
        for c in ["type mine.txt".into(), format!("type {}", ws.join("mine.txt").display()), r"sls '\d+' mine.txt".into(), r"cat ..\not-there.txt".into(), r"dir C:\Windows".into(), "dir /b".into()] {
            assert_eq!(asks(c.clone()), None, "{c}");
        }
        // «~\» leads to the home for the question too, not only for who opens the file
        let up = format!(r"~\{}\private.txt", root.file_name().unwrap().to_string_lossy());
        assert_eq!(target("read_file", &json!({ "path": up }), &ws), Some(real(&root.join("private.txt"))));
        assert!(!real(&root).to_string_lossy().starts_with(r"\\?\"));
        assert!(needs_question(Mode::Auto, "read_file", &json!({ "path": up }), &ws).is_some_and(|q| !q.label.contains(r"\\?\")));
        std::fs::remove_dir_all(root).unwrap();
    }
}
