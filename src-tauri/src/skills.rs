//! Skills: instructions the agent loads only when they are needed, in the open Agent Skills format (a SKILL.md
//! with name and description, plus optional text files). The user writes, imports or changes them; the agent can
//! write one with `skill_save`, always after asking. Each one is a preference ("skill:<name>"), so it reaches
//! the user's other devices with the normal sync.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

const MAX_BODY: usize = 60_000;
const MAX_FILES: usize = 200_000;
/// Skills listed in the prompt (one line each).
const MAX_LISTED: usize = 60;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SkillFile {
    pub path: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
    pub files: Vec<SkillFile>,
    pub enabled: bool,
}

/// "Report Vendite 2026" → "report-vendite-2026" (the name rules of the Agent Skills format).
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = match c {
            'à' | 'á' | 'â' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.chars().take(48).collect::<String>().trim_matches('-').to_string()
}

/// A path inside the skill's own folder ("scripts/run.py"), or None.
fn inner_path(p: &str) -> Option<PathBuf> {
    let p = p.replace('\\', "/");
    let ok = !p.contains(':') && Path::new(&p).components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    let clean: PathBuf = Path::new(&p).components().filter(|c| matches!(c, Component::Normal(_))).collect();
    (ok && clean.components().next().is_some()).then_some(clean)
}

fn all_in(prefs: &[Value]) -> Vec<Skill> {
    let mut l: Vec<Skill> = prefs
        .iter()
        .filter(|p| p["id"].as_str().is_some_and(|i| i.starts_with("skill:")) && p["deleted"] != true)
        .filter_map(|p| serde_json::from_value(p.clone()).ok())
        .collect();
    l.sort_by(|a, b| a.name.cmp(&b.name));
    l
}

pub fn all() -> Vec<Skill> {
    all_in(&crate::providers::read_prefs())
}

fn active() -> Vec<Skill> {
    all().into_iter().filter(|s| s.enabled).collect()
}

/// Checks and stores a skill; an existing one with the same name is replaced.
pub fn save(mut s: Skill) -> Result<Skill, String> {
    s.name = slug(&s.name);
    s.description = s.description.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(500).collect();
    s.body = s.body.trim().to_string();
    if s.name.is_empty() {
        return Err("La skill deve avere un nome.".into());
    }
    if s.description.is_empty() {
        return Err("Scrivi quando va usata la skill: il modello la sceglie da lì.".into());
    }
    if s.body.is_empty() {
        return Err("Le istruzioni della skill sono vuote.".into());
    }
    if s.body.len() > MAX_BODY || s.files.iter().map(|f| f.text.len()).sum::<usize>() > MAX_FILES {
        return Err("La skill è troppo grande (massimo 60 KB di istruzioni e 200 KB di file).".into());
    }
    s.files.retain(|f| inner_path(&f.path).is_some());
    let mut e = serde_json::to_value(&s).map_err(|e| e.to_string())?;
    e["id"] = json!(format!("skill:{}", s.name));
    crate::providers::put_pref(e)?;
    Ok(s)
}

/// SKILL.md → skill: the header between `---` gives name and description (YAML, also on several lines).
pub fn parse(md: &str, fallback: &str) -> Skill {
    let text = md.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut s = Skill { name: slug(fallback), enabled: true, ..Default::default() };
    let Some((head, body)) = text.strip_prefix("---\n").and_then(|r| r.split_once("\n---")) else {
        s.body = text.trim().to_string();
        return s;
    };
    s.body = body.split_once('\n').map(|(_, b)| b).unwrap_or("").trim().to_string();
    let mut key = String::new();
    for line in head.lines() {
        let (k, v) = match line.split_once(':') {
            Some((k, v)) if !line.starts_with([' ', '\t', '#']) => (k.trim().to_string(), v.trim()),
            _ => (key.clone(), line.trim()),
        };
        let first = k != key || !line.starts_with([' ', '\t']);
        key = k;
        let v = if first && ["|", ">", "|-", ">-", "|+", ">+"].contains(&v) { "" } else { v };
        let q = |t: &str| {
            let b = t.as_bytes();
            if b.len() > 1 && (b[0] == b'"' || b[0] == b'\'') && b[0] == b[b.len() - 1] { t[1..t.len() - 1].replace("\\\"", "\"") } else { t.to_string() }
        };
        match key.as_str() {
            "name" if first => s.name = slug(&q(v)),
            "description" if first => s.description = q(v),
            "description" => s.description = format!("{} {v}", s.description).trim().to_string(),
            _ => {}
        }
    }
    s
}

/// A zip with a SKILL.md (at any depth): the text files next to it come along.
fn parse_zip(bytes: Vec<u8>) -> Result<Skill, String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|_| "Non è un file ZIP valido.".to_string())?;
    let names: Vec<String> = z.file_names().collect::<Result<Vec<_>, _>>().map_err(|_| "Non è un file ZIP valido.".to_string())?.into_iter().map(|n| n.into_owned()).collect();
    let main = names
        .iter()
        .filter(|n| n.rsplit('/').next().is_some_and(|f| f.eq_ignore_ascii_case("skill.md")))
        .min_by_key(|n| n.matches('/').count())
        .cloned()
        .ok_or("Nel file ZIP manca SKILL.md.")?;
    let root = main.rsplit_once('/').map(|(d, _)| format!("{d}/")).unwrap_or_default();
    let mut read = |n: &str, max: u64| -> Option<String> {
        let mut out = String::new();
        z.by_name(n).ok()?.take(max + 1).read_to_string(&mut out).ok()?;
        (out.len() as u64 <= max).then_some(out)
    };
    let md = read(&main, MAX_BODY as u64 * 2).ok_or("SKILL.md non si legge o è troppo grande.")?;
    let mut s = parse(&md, root.trim_end_matches('/').rsplit('/').next().unwrap_or("skill"));
    let mut left = MAX_FILES;
    for n in names.iter().filter(|n| **n != main && n.starts_with(&root) && !n.ends_with('/')) {
        let rel = n[root.len()..].to_string();
        if inner_path(&rel).is_none() {
            continue;
        }
        if let Some(text) = read(n, left as u64) {
            left -= text.len();
            s.files.push(SkillFile { path: rel, text });
        }
    }
    Ok(s)
}

/// owner, repo, branch, folder of a GitHub link to a skill (its folder or its SKILL.md).
fn github_parts(url: &str) -> Option<(String, String, String, String)> {
    let u = url::Url::parse(url.trim()).ok()?;
    let seg: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let join = |s: &[&str]| s.join("/");
    let folder = |p: String| p.strip_suffix("SKILL.md").unwrap_or(&p).trim_end_matches('/').to_string();
    match (u.host_str()?, seg.as_slice()) {
        ("github.com", [o, r]) => Some((o.to_string(), r.trim_end_matches(".git").to_string(), "HEAD".into(), String::new())),
        ("github.com", [o, r, "tree" | "blob", b, rest @ ..]) => Some((o.to_string(), r.to_string(), b.to_string(), folder(join(rest)))),
        ("raw.githubusercontent.com", [o, r, b, rest @ ..]) if !rest.is_empty() => Some((o.to_string(), r.to_string(), b.to_string(), folder(join(rest)))),
        _ => None,
    }
}

async fn from_github(url: &str) -> Result<Skill, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    let (o, r, b, dir) = github_parts(url).ok_or("Serve un link GitHub alla cartella della skill o al suo SKILL.md.")?;
    let http = CLIENT
        .get_or_init(|| crate::http_client_builder().timeout(Duration::from_secs(20)).user_agent("daemon-app").build().map_err(|e| e.to_string()))
        .clone()?;
    let raw = |p: &str| format!("https://raw.githubusercontent.com/{o}/{r}/{b}/{p}");
    let at = |f: &str| if dir.is_empty() { f.to_string() } else { format!("{dir}/{f}") };
    let get = |u: String| {
        let http = http.clone();
        async move {
            let r = http.get(u).send().await.ok()?;
            if !r.status().is_success() || r.content_length().unwrap_or(0) > MAX_FILES as u64 {
                return None;
            }
            r.text().await.ok()
        }
    };
    let md = get(raw(&at("SKILL.md"))).await.ok_or("Non trovo SKILL.md a questo link (il progetto deve essere pubblico).")?;
    let mut s = parse(&md, dir.rsplit('/').next().filter(|d| !d.is_empty()).unwrap_or(&r));
    // the other text files of the folder, when GitHub lists them (not for a whole repository)
    if !dir.is_empty() {
        let tree = get(format!("https://api.github.com/repos/{o}/{r}/git/trees/{b}?recursive=1")).await;
        let list: Value = tree.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let mut left = MAX_FILES;
        for f in list["tree"].as_array().into_iter().flatten().filter(|f| f["type"] == "blob") {
            let Some(rel) = f["path"].as_str().and_then(|p| p.strip_prefix(&format!("{dir}/"))).filter(|p| *p != "SKILL.md") else { continue };
            let size = f["size"].as_u64().unwrap_or(u64::MAX) as usize;
            if size > left || s.files.len() >= 40 || inner_path(rel).is_none() {
                continue;
            }
            if let Some(text) = get(raw(&at(rel))).await.filter(|t| !t.contains('\0') && !t.contains('\u{fffd}')) {
                left = left.saturating_sub(text.len());
                s.files.push(SkillFile { path: rel.to_string(), text });
            }
        }
    }
    Ok(s)
}

// ---------------------------------------------------------------- the agent's side

pub fn tool_defs() -> Vec<Value> {
    let mut v = vec![json!({ "type": "function", "function": {
        "name": "skill_save",
        "description": "Create a skill (instructions to use again for a kind of task), or change the one with that name. Only when the user asks for it.",
        "parameters": { "type": "object", "properties": {
            "name": { "type": "string", "description": "Short, small letters and hyphens" },
            "description": { "type": "string", "description": "What it does and WHEN to use it, one or two sentences" },
            "instructions": { "type": "string", "description": "Complete, in Markdown: steps, rules, form of the result, examples, mistakes to avoid. No personal data that is not needed" }
        }, "required": ["name", "description", "instructions"] }
    }})];
    if !active().is_empty() {
        v.push(json!({ "type": "function", "function": {
            "name": "skill_read",
            "description": "Read a skill of the list, or one of its files.",
            "parameters": { "type": "object", "properties": { "name": { "type": "string" }, "file": { "type": "string" } }, "required": ["name"] }
        }}));
    }
    v
}

/// The list in the system prompt: only names and descriptions, the instructions come with `skill_read`.
pub fn prompt_line() -> String {
    let l = active();
    if l.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = l.iter().take(MAX_LISTED).map(|s| format!("  - `{}`: {}", s.name, s.description.chars().take(250).collect::<String>())).collect();
    format!("- Skills of the user. When a task fits one of these read it with `skill_read` before starting, and follow it:\n{}", lines.join("\n"))
}

pub fn tool_read(name: &str, file: &str) -> Result<String, String> {
    let l = active();
    let want = slug(name);
    let s = l.iter().find(|s| s.name == want).ok_or_else(|| format!("Errore: nessuna skill `{name}`. Disponibili: {}", l.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")))?;
    if !file.trim().is_empty() {
        let want = inner_path(file);
        return s.files.iter().find(|f| inner_path(&f.path) == want).map(|f| f.text.clone()).ok_or_else(|| format!("Errore: la skill `{}` non ha il file {file}.", s.name));
    }
    let mut out = format!("# Skill {}\n\n{}", s.name, s.body);
    if !s.files.is_empty() {
        out.push_str(&format!("\n\n[File della skill: {}. Leggili con `skill_read` e `file`.", s.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ")));
        // the scripts can only run from a real folder
        if let Some(dir) = unpack(s) {
            out.push_str(&format!(" Una copia da eseguire è in {}", dir.display()));
        }
        out.push(']');
    }
    Ok(out)
}

fn unpack(s: &Skill) -> Option<PathBuf> {
    if cfg!(target_os = "android") {
        return None;
    }
    // where commands read and do not write: one of them could change it for the next chat
    let dir = crate::fence::for_agent("skill").join(slug(&s.name));
    let _ = std::fs::remove_dir_all(&dir);
    for f in &s.files {
        let p = dir.join(inner_path(&f.path)?);
        std::fs::create_dir_all(p.parent()?).ok()?;
        std::fs::write(&p, &f.text).ok()?;
    }
    Some(dir)
}

pub fn tool_save(args: &Value) -> Result<String, String> {
    let g = |k: &str| args[k].as_str().unwrap_or("").to_string();
    let name = slug(&g("name"));
    let old = all().into_iter().find(|s| s.name == name);
    let changed = old.is_some();
    let s = save(Skill { name, description: g("description"), body: g("instructions"), files: old.map(|o| o.files).unwrap_or_default(), enabled: true })?;
    Ok(format!("Skill `{}` {}. L'utente la trova in + → Skill, dove può modificarla o spegnerla, e la richiama scrivendo /{}.", s.name, if changed { "aggiornata" } else { "creata" }, s.name))
}

// ---------------------------------------------------------------- commands of the UI

#[tauri::command]
pub async fn skills_list() -> Vec<Skill> {
    all()
}

/// `old` = the name before the change: a renamed skill must not stay twice.
#[tauri::command]
pub async fn skill_put(skill: Skill, old: Option<String>) -> Result<Skill, String> {
    let s = save(skill)?;
    if let Some(o) = old.map(|o| slug(&o)).filter(|o| !o.is_empty() && *o != s.name) {
        remove(&o)?;
    }
    Ok(s)
}

fn remove(name: &str) -> Result<(), String> {
    crate::providers::put_pref(json!({ "id": format!("skill:{}", slug(name)), "name": slug(name), "deleted": true }))
}

#[tauri::command]
pub async fn skill_delete(name: String) -> Result<(), String> {
    remove(&name)
}

/// Reads a skill to show it in the editor (nothing is saved): from a link, a SKILL.md or a zip (base64).
#[tauri::command]
pub async fn skill_import(url: Option<String>, text: Option<String>, zip: Option<String>, name: Option<String>) -> Result<Skill, String> {
    if let Some(u) = url {
        return from_github(&u).await;
    }
    if let Some(z) = zip {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode(z).map_err(|_| "File non leggibile.".to_string())?;
        return parse_zip(bytes);
    }
    let n = name.unwrap_or_default();
    Ok(parse(&text.unwrap_or_default(), n.trim_end_matches(".md")))
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("skills::parse", |s| { parse(s, "x"); inner_path(s); github_parts(s); github_parts(&format!("https://github.com/{s}")); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_paths() {
        assert_eq!(slug("Report Vendite — Più 2026!"), "report-vendite-piu-2026");
        assert_eq!(slug("  ../../etc "), "etc");
        assert!(inner_path("scripts/run.py").is_some());
        for bad in ["../x", "/etc/passwd", "C:\\x", "a/../../b", "", "."] {
            assert!(inner_path(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn header_in_every_usual_form() {
        let s = parse("---\nname: PDF Tools\ndescription: \"Usa: per i PDF\"\nlicense: MIT\n---\n\n# Titolo\ntesto --- qui", "x");
        assert_eq!((s.name.as_str(), s.description.as_str(), s.body.as_str()), ("pdf-tools", "Usa: per i PDF", "# Titolo\ntesto --- qui"));
        let s = parse("---\r\nname: a\r\ndescription: >-\r\n  prima riga\r\n  seconda: riga\r\nmetadata:\r\n  name: altro\r\n---\r\ncorpo", "x");
        assert_eq!((s.name.as_str(), s.description.as_str(), s.body.as_str()), ("a", "prima riga seconda: riga", "corpo"));
        let s = parse("Solo testo", "Mia Skill");
        assert_eq!((s.name.as_str(), s.body.as_str()), ("mia-skill", "Solo testo"));
    }

    #[test]
    fn zip_keeps_only_safe_text_files() {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        let o = zip::write::SimpleFileOptions::default();
        for (n, t) in [("s/SKILL.md", &b"---\nname: s\ndescription: d\n---\nx"[..]), ("s/scripts/a.py", b"print(1)"), ("s/logo.png", b"\xff\xd8\x00"), ("altro.txt", b"no")] {
            w.start_file(n, o).unwrap();
            w.write_all(t).unwrap();
        }
        let s = parse_zip(w.finish().unwrap().into_inner()).unwrap();
        assert_eq!(s.files, vec![SkillFile { path: "scripts/a.py".into(), text: "print(1)".into() }]);
        assert!(parse_zip(vec![1, 2, 3]).is_err());
    }

    #[test]
    fn github_links() {
        let p = |u| github_parts(u).map(|(o, r, b, d)| format!("{o}|{r}|{b}|{d}"));
        assert_eq!(p("https://github.com/a/b/tree/main/skills/pdf").unwrap(), "a|b|main|skills/pdf");
        assert_eq!(p("https://github.com/a/b/blob/main/skills/pdf/SKILL.md").unwrap(), "a|b|main|skills/pdf");
        assert_eq!(p("https://github.com/a/b").unwrap(), "a|b|HEAD|");
        assert!(p("https://example.com/a/b").is_none());
    }

    #[test]
    fn deleted_ones_are_not_listed() {
        let l = all_in(&[json!({"id": "skill:b", "name": "b", "enabled": true}), json!({"id": "skill:a", "name": "a"}), json!({"id": "skill:c", "deleted": true}), json!({"id": "hidden:x"})]);
        assert_eq!(l.iter().map(|s| (s.name.as_str(), s.enabled)).collect::<Vec<_>>(), [("a", false), ("b", true)]);
    }
}
