//! Modern Web Guidance (GoogleChrome/modern-web-guidance, Apache-2.0 / CC BY 4.0): Chrome's up-to-date web
//! best practices for coding agents. Downloaded once (refreshed weekly) and offered to the in-app agent as the
//! `web_guidance` tool, and installed as a skill for DeepSeek Harness.
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ZIP_URL: &str = "https://codeload.github.com/GoogleChrome/modern-web-guidance/zip/refs/heads/main";
const MAX_AGE_SECS: u64 = 7 * 24 * 3600;
static DIR: OnceLock<PathBuf> = OnceLock::new();
/// A copy shipped inside the app (refreshed by build-all.sh): works offline on every PC and on Android.
const EMBEDDED: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/modern-web-guidance.zip"));
static LAST_TRY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn set_dir(data_dir: &Path) {
    let _ = DIR.set(data_dir.join("modern-web-guidance"));
}

fn dir() -> Option<&'static PathBuf> {
    DIR.get()
}

fn fresh(d: &Path) -> bool {
    std::fs::metadata(d.join(".stamp"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age.as_secs() < MAX_AGE_SECS)
        .unwrap_or(false)
}

/// Downloads (or refreshes) the guides; an older copy keeps working when offline.
pub async fn ensure() -> Result<PathBuf, String> {
    static BUSY: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let d = dir().ok_or("Cartella dati non pronta.")?.clone();
    let _g = BUSY.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if !d.join("skills/modern-web-guidance/guides").is_dir() {
        unpack(EMBEDDED, &d, false)?;
    }
    // weekly refresh from GitHub, at most one try per hour (offline: keep the copy we have)
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|x| x.as_secs()).unwrap_or(0);
    if !fresh(&d) && now.saturating_sub(LAST_TRY.load(std::sync::atomic::Ordering::Relaxed)) > 3600 {
        LAST_TRY.store(now, std::sync::atomic::Ordering::Relaxed);
        let _ = download(&d).await;
    }
    Ok(d)
}

async fn download(d: &Path) -> Result<(), String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    let c = CLIENT
        .get_or_init(|| {
            crate::http_client_builder()
                .user_agent("colab-ai-server")
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .map_err(|e| e.to_string())
        })
        .clone()?;
    let resp = c.get(ZIP_URL).send().await.map_err(|_| "GitHub non raggiungibile.".to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Download guide non riuscito (HTTP {}).", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    unpack(&bytes, d, true)
}

fn unpack(bytes: &[u8], d: &Path, stamp: bool) -> Result<(), String> {
    use std::io::Read;
    const MAX_FILE: u64 = 2 * 1024 * 1024;
    const MAX_TOTAL: u64 = 32 * 1024 * 1024;
    let tmp = d.with_extension("new");
    let _ = std::fs::remove_dir_all(&tmp);
    {
        let mut total: u64 = 0;
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
            if f.is_dir() || f.is_symlink() {
                continue;
            }
            let Some(name) = f.enclosed_name() else { continue };
            // strip the "modern-web-guidance-main/" root; keep skills/ and the licence
            let rel: PathBuf = name.components().skip(1).collect();
            let keep = rel.starts_with("skills") || rel == Path::new("LICENSE") || rel == Path::new("README.md");
            if !keep {
                continue;
            }
            let out = tmp.join(&rel);
            if let Some(p) = out.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            let mut limited = (&mut f).take(MAX_FILE + 1);
            let copied = std::io::copy(&mut limited, &mut w).map_err(|e| e.to_string())?;
            total = total.saturating_add(copied);
            if copied > MAX_FILE || total > MAX_TOTAL {
                let _ = std::fs::remove_dir_all(&tmp);
                return Err("Archivio delle guide fuori limite.".into());
            }
        }
    }
    if !tmp.join("skills/modern-web-guidance/guides").is_dir() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err("Archivio delle guide inatteso.".into());
    }
    if stamp {
        std::fs::write(tmp.join(".stamp"), "").map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(d);
    std::fs::rename(&tmp, d).map_err(|e| e.to_string())
}

struct Guide {
    id: String,
    title: String,
    summary: String,
    path: PathBuf,
}

fn guides(d: &Path) -> Vec<Guide> {
    let root = d.join("skills/modern-web-guidance/guides");
    let mut out = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(p) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&p) else { continue };
        for e in rd.flatten() {
            let path = e.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().map(|x| x == "md").unwrap_or(false) {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let id = path.strip_prefix(&root).unwrap_or(&path).with_extension("").to_string_lossy().replace('\\', "/");
                let title = text.lines().find(|l| l.starts_with("# ")).map(|l| l[2..].trim().to_string()).unwrap_or_else(|| id.clone());
                let summary = text
                    .lines()
                    .skip_while(|l| !l.starts_with("# "))
                    .skip(1)
                    .map(str::trim)
                    .find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('-') && !l.starts_with('`'))
                    .unwrap_or("")
                    .chars()
                    .take(220)
                    .collect();
                out.push(Guide { id, title, summary, path });
            }
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2 && !matches!(*w, "the" | "and" | "for" | "with" | "how" | "use" | "using"))
        .map(|w| w.trim_end_matches('s').to_string())
        .collect()
}

/// Best matching guides for a short English query: `[{id, title, description}]`.
pub fn search_in(d: &Path, query: &str) -> Value {
    let q = words(query);
    let mut scored: Vec<(f64, &Guide)> = Vec::new();
    let all = guides(d);
    for g in &all {
        let id_w = words(&g.id);
        let t_w = words(&g.title);
        let s_w = words(&g.summary);
        let mut score = 0.0;
        for w in &q {
            if id_w.iter().any(|x| x == w) { score += 3.0; }
            if t_w.iter().any(|x| x == w) { score += 3.0; }
            if s_w.iter().any(|x| x == w) { score += 1.0; }
            if id_w.iter().chain(t_w.iter()).any(|x| x.starts_with(w.as_str()) && x != w) { score += 0.5; }
        }
        if score > 0.0 {
            scored.push((score, g));
        }
    }
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    json!(scored.iter().take(8).map(|(_, g)| json!({"id": g.id, "title": g.title, "description": g.summary})).collect::<Vec<_>>())
}

/// Full text of one or more guides (comma separated ids).
pub fn retrieve_in(d: &Path, ids: &str) -> String {
    let all = guides(d);
    let mut out = String::new();
    for id in ids.split(',').map(|s| s.trim().trim_end_matches(".md")).filter(|s| !s.is_empty()).take(3) {
        match all.iter().find(|g| g.id == id || g.id.ends_with(&format!("/{id}"))) {
            Some(g) => {
                let t = std::fs::read_to_string(&g.path).unwrap_or_default();
                out.push_str(&format!("=== {} ===\n{}\n\n", g.id, t.chars().take(14_000).collect::<String>()));
            }
            None => out.push_str(&format!("Guida `{id}` non trovata: usa prima la ricerca.\n")),
        }
    }
    out
}

/// The `web_guidance` tool: `query` searches, `id` reads.
pub async fn tool(args: &Value) -> String {
    let d = match ensure().await {
        Ok(d) => d,
        Err(e) => return format!("Modern Web Guidance non disponibile: {e}"),
    };
    if let Some(id) = args.get("id").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
        return retrieve_in(&d, id);
    }
    let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
    let r = search_in(&d, q);
    if r.as_array().map(|a| a.is_empty()).unwrap_or(true) {
        let cats: Vec<String> = std::fs::read_dir(d.join("skills/modern-web-guidance/guides"))
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().to_string()).collect())
            .unwrap_or_default();
        return format!("Nessuna guida per \"{q}\". Riprova con il nome del componente (es. dialog, table, form). Categorie: {}", cats.join(", "));
    }
    format!("{}\nLeggi la guida giusta con web_guidance(id=\"...\").", serde_json::to_string_pretty(&r).unwrap_or_default())
}

/// Installs the skills for DeepSeek Harness (`<dsh home>/skills`), refreshed with the weekly download.
pub async fn install_skills(dsh_home: PathBuf) {
    let Ok(d) = ensure().await else { return };
    let src = d.join("skills");
    let dst = dsh_home.join("skills");
    let stamp = dst.join(".modern-web-guidance-stamp");
    let newer = match (std::fs::metadata(d.join("skills")).and_then(|m| m.modified()), std::fs::metadata(&stamp).and_then(|m| m.modified())) {
        (Ok(a), Ok(b)) => a > b,
        _ => true,
    };
    if !newer {
        return;
    }
    let Ok(rd) = std::fs::read_dir(&src) else { return };
    for e in rd.flatten() {
        let target = dst.join(e.file_name());
        let _ = std::fs::remove_dir_all(&target);
        let _ = copy_dir(&e.path(), &target);
    }
    let _ = std::fs::write(&stamp, "");
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)?.flatten() {
        let p = e.path();
        if p.is_dir() {
            copy_dir(&p, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("web_guidance::words", |s| { words(s); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_copy_unpacks_offline() {
        let d = std::env::temp_dir().join("mwg-embedded-test");
        unpack(EMBEDDED, &d, false).unwrap();
        assert!(guides(&d).len() > 100);
        assert!(!search_in(&d, "light dismiss dialog").as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[tokio::test]
    #[ignore = "network"]
    async fn downloads_and_searches() {
        let base = std::env::temp_dir().join("mwg-test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        set_dir(&base);
        let d = ensure().await.unwrap();
        assert!(d.join("skills/modern-web-guidance/SKILL.md").is_file());
        let n = guides(&d).len();
        println!("guides: {n}");
        assert!(n > 100);
        for q in ["light dismiss dialog", "responsive data table", "dark mode", "sanitize html", "date picker input"] {
            let r = search_in(&d, q);
            println!("{q}: {:?}", r.as_array().unwrap().iter().take(3).map(|x| x["id"].as_str().unwrap().to_string()).collect::<Vec<_>>());
        }
        let first = search_in(&d, "light dismiss dialog")[0]["id"].as_str().unwrap().to_string();
        assert!(retrieve_in(&d, &first).len() > 500);
    }
}
