//! A look at the syntax of a file the agent has just written, so a mistake comes back at once and not many steps later
//! (idea from SWE-agent, MIT). Only with what is already on the computer, only reading, never more than a few seconds:
//! no answer means there is nothing to say.
use std::path::Path;

/// What is wrong, in a few lines. None = nothing found, or nobody here knows this kind of file.
pub async fn check(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if std::fs::metadata(path).ok()?.len() > 2 << 20 {
        return None;
    }
    match ext.as_str() {
        "json" => json(path),
        #[cfg(any(target_os = "linux", windows))]
        _ => programs::check(path, &ext).await,
        #[cfg(not(any(target_os = "linux", windows)))]
        _ => None,
    }
}

fn json(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let t = std::fs::read_to_string(path).ok()?;
    // files where comments are allowed
    if name.starts_with("tsconfig") || name.starts_with("jsconfig") || name.starts_with('.') || path.parent().is_some_and(|d| d.ends_with(".vscode")) || t.trim().is_empty() {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(t.trim_start_matches('\u{feff}')).err().map(|e| format!("{name}: {e}"))
}

/// The scripts written inside a page, with everything else blank: the line numbers stay the ones of the page.
pub fn page_scripts(html: &str) -> Option<String> {
    let low = html.to_ascii_lowercase();
    let blank = |t: &str| t.chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect::<String>();
    let (mut out, mut at, mut any) = (String::with_capacity(html.len()), 0, false);
    while let Some(a) = low[at..].find("<script").map(|i| at + i) {
        let Some(open) = low[a..].find('>').map(|i| a + i + 1) else { break };
        let end = low[open..].find("</script").map(|i| open + i).unwrap_or(html.len());
        let tag = &low[a..open];
        // modules, templates, data and files of their own are something else
        let ours = !tag.contains("src=") && (!tag.contains("type=") || tag.contains("javascript"));
        out.push_str(&blank(&html[at..open]));
        if ours && !html[open..end].trim().is_empty() {
            any = true;
            // each script by itself: the same name in two of them is not a mistake
            out.push('{');
            out.push_str(&html[open..end]);
            out.push_str("\n}");
            // the line break just added
            let next = html[end..].find('\n').map(|i| end + i).unwrap_or(html.len());
            at = (next + 1).min(html.len());
            continue;
        }
        out.push_str(&blank(&html[open..end]));
        at = end;
    }
    any.then_some(out)
}

#[cfg(any(target_os = "linux", windows))]
mod programs {
    use std::path::Path;
    use std::time::Duration;

    const PYTHON: &str = "import ast,sys\ntry: ast.parse(open(sys.argv[1],'rb').read(), sys.argv[1])\nexcept SyntaxError as e: print(f'line {e.lineno}: {e.msg}: {(e.text or \"\").strip()[:160]}'); sys.exit(1)";

    async fn run(program: &str, args: &[&str]) -> Option<(bool, String)> {
        let seen = args.last().map(|p| Path::new(*p)).filter(|p| p.is_absolute());
        let mut c = tokio::process::Command::new(program);
        // it reads the project around the file (node wants its package.json), and that is all
        let around = seen.and_then(|f| f.ancestors().skip(1).take(6).find(|d| d.join("package.json").exists()).or(f.parent()));
        let _held = crate::fence::around_a_look(c.as_std_mut(), &around.map(Path::to_path_buf).into_iter().collect::<Vec<_>>());
        c.current_dir(std::env::temp_dir());
        c.args(args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        #[cfg(windows)]
        c.creation_flags(crate::CREATE_NO_WINDOW);
        // a computer of the tests can take long to start a program the first time
        let o = tokio::time::timeout(Duration::from_secs(if cfg!(test) { 60 } else { 6 }), c.output()).await.ok()?.ok()?;
        Some((o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))))
    }

    pub async fn check(path: &Path, ext: &str) -> Option<String> {
        let p = path.to_str()?;
        let name = path.file_name()?.to_str()?;
        let (ok, said) = match ext {
            "py" | "pyw" => match run(if cfg!(windows) { "python" } else { "python3" }, &["-I", "-c", PYTHON, p]).await {
                // the shop that opens instead of Python on Windows
                Some((false, t)) if !t.contains("line ") => return None,
                r => r?,
            },
            "js" | "mjs" | "cjs" => run("node", &["--check", p]).await?,
            "html" | "htm" => {
                let scripts = super::page_scripts(&std::fs::read_to_string(path).ok()?)?;
                let f = crate::fence::for_agent("controllo").join(format!("pagina-{}.cjs", uuid::Uuid::new_v4().simple()));
                std::fs::create_dir_all(f.parent()?).ok()?;
                std::fs::write(&f, scripts).ok()?;
                let r = run("node", &["--check", f.to_str()?]).await;
                let _ = std::fs::remove_file(&f);
                let (ok, t) = r?;
                (ok, t.replace(f.to_str()?, name))
            }
            #[cfg(target_os = "linux")]
            "sh" | "bash" => run("bash", &["-n", p]).await?,
            "php" => run("php", &["-l", p]).await?,
            "rb" => run("ruby", &["-c", p]).await?,
            "go" => run("gofmt", &["-e", "-l", p]).await?,
            _ => return None,
        };
        // an `import` in a file node takes for an old one, or a language it does not know
        if ok || ["outside a module", "ERR_UNKNOWN_FILE_EXTENSION", "Cannot find module"].iter().any(|x| said.contains(x)) {
            return None;
        }
        let lines: Vec<&str> = said.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("at ") && !l.starts_with("Node.js")).take(6).collect();
        let t = lines.join("\n").replace(p, name);
        (!t.trim().is_empty()).then(|| if t.contains(name) { t } else { format!("{name}: {t}") })
    }
}

#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![("lint::page", |s| { page_scripts(s); page_scripts(&format!("<SCRIPT>{s}</script><script src=x>{s}")); })]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mistakes_come_back_with_their_line() {
        let d = std::env::temp_dir().join(format!("daemon-lint-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        let see = |n: &str, t: &str| { let p = d.join(n); std::fs::write(&p, t).unwrap(); async move { check(&p).await } };
        assert!(see("a.json", "{\"a\": 1,}").await.unwrap().contains("line 1 column 9"));
        assert_eq!(see("b.json", "{\"a\": 1}").await, None);
        assert_eq!(see("tsconfig.json", "{ // x\n}").await, None);
        assert_eq!(see("a.txt", "{{{").await, None);
        if std::process::Command::new("node").arg("--version").output().is_ok() {
            assert!(see("a.js", "let a = 1;\nlet b = ;\n").await.unwrap().contains("a.js:2"));
            assert_eq!(see("m.js", "import x from './x.js';\nexport const a = 1;\n").await, None);
            let page = "<html>\n<script type=\"application/json\">{,</script>\n<script>let a = 1;</script>\n<script>\nlet a = 2;\nlet b = (;\n</script>\n</html>";
            let e = see("p.html", page).await.unwrap();
            assert!(e.contains("p.html:6"), "{e}");
            assert_eq!(see("q.html", &page.replace("(;", "2;")).await, None);
        }
        if cfg!(target_os = "linux") {
            assert!(see("a.sh", "if true; then\necho x\n").await.unwrap().contains("a.sh"));
        }
        if std::process::Command::new("python3").arg("--version").output().is_ok() && cfg!(target_os = "linux") {
            assert!(see("a.py", "def f():\n  return (1\n").await.unwrap().contains("line 2"));
            assert_eq!(see("b.py", "def f():\n  return 1\n").await, None);
        }
        std::fs::remove_dir_all(d).unwrap();
    }
}
