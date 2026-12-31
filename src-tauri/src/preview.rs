//! The sites and apps the agent makes, tried inside the app. A small web server shows one folder, only to the browser
//! of the app: on `file://` half of a modern page does not work (modules, fetch, routes), and a browser that opened
//! `file://` could be led by any site to the private files of the user, so ours never does.
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A folder being shown.
struct Site {
    root: PathBuf,
    /// Folder of the page it was opened with: a built site (`dist/`) asks for `/assets/…` from there
    entry: Mutex<PathBuf>,
    port: u16,
    /// Only who has it gets in: the browser of the app receives it with the first address
    key: String,
}

static SITES: Mutex<Vec<Arc<Site>>> = Mutex::new(Vec::new());

/// Is it one of these servers that listens on this port?
pub fn serves(port: u16) -> bool {
    SITES.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|s| s.port == port)
}

/// What a page may ask for. A page of the user's Documents folder has no business with the letters next to it.
fn kind(path: &Path) -> Option<&'static str> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" => "text/javascript; charset=utf-8",
        "json" | "map" | "geojson" | "gltf" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json",
        "txt" | "md" | "csv" | "tsv" | "glsl" | "vert" | "frag" | "wgsl" | "obj" | "mtl" => "text/plain; charset=utf-8",
        "xml" => "text/xml; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "glb" | "bin" | "data" => "application/octet-stream",
        _ => return None,
    })
}

/// The folder a page belongs to: the first one inside the work folder, or where the page is.
fn site_of(file: &Path, workspace: &Path) -> PathBuf {
    let dir = file.parent().unwrap_or(workspace);
    match file.strip_prefix(workspace).ok().map(|r| r.components().collect::<Vec<_>>()) {
        Some(c) if c.len() > 1 => workspace.join(c[0]),
        Some(_) => workspace.to_path_buf(),
        None => dir.to_path_buf(),
    }
}

/// Address where the browser of the app finds `file`. The server of its folder starts the first time.
pub async fn address(file: &Path, workspace: &Path) -> Result<String, String> {
    let real = |p: &Path| p.canonicalize().map_err(|e| format!("{}: {e}", p.display()));
    let (file, workspace) = (real(file)?, real(workspace)?);
    let file = if file.is_dir() { real(&file.join("index.html")).map_err(|_| format!("In {} non c'è un index.html", file.display()))? } else { file };
    if !kind(&file).is_some_and(|k| k.starts_with("text/html") || k == "image/svg+xml") {
        return Err(format!("{} non è una pagina: serve un file .html (o l'indirizzo del server che la mostra, in `url`).", file.display()));
    }
    let root = site_of(&file, &workspace);
    let known = SITES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|s| s.root == root).cloned();
    let site = match known {
        Some(s) => s,
        None => {
            let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| format!("Il server di prova non parte: {e}"))?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let site = Arc::new(Site { root: root.clone(), entry: Mutex::default(), port, key: uuid::Uuid::new_v4().simple().to_string() });
            SITES.lock().unwrap_or_else(|e| e.into_inner()).push(site.clone());
            tokio::spawn(door(listener, site.clone()));
            site
        }
    };
    *site.entry.lock().unwrap_or_else(|e| e.into_inner()) = file.parent().unwrap_or(&root).to_path_buf();
    let mut url = url::Url::parse(&format!("http://127.0.0.1:{}/", site.port)).map_err(|e| e.to_string())?;
    let rel = file.strip_prefix(&root).unwrap_or(&file);
    if let Ok(mut seg) = url.path_segments_mut() {
        seg.clear().extend(rel.components().filter_map(|c| c.as_os_str().to_str()));
    }
    url.set_query(Some(&format!("daemon={}", site.key)));
    Ok(url.to_string())
}

/// Saves a standalone HTML/SVG/JSX/TSX snippet into an isolated `<data_dir>/preview_snippets/` folder and returns
/// its local preview URL so any code block in chat can be played in the integrated browser with console & viewport tools.
pub async fn address_html(html: &str, kind: Option<&str>, data_dir: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    const MAX_SNIPPET: usize = 5 * 1024 * 1024;
    if html.len() > MAX_SNIPPET {
        return Err("Snippet troppo grande (massimo 5 MB).".into());
    }
    let dir = data_dir.join("preview_snippets");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Impossibile creare cartella anteprima: {e}"))?;
    let is_jsx = matches!(kind.map(|k| k.to_ascii_lowercase()).as_deref(), Some("jsx" | "tsx" | "react"));
    let full = if is_jsx {
        wrap_jsx(html)
    } else {
        let low = html.chars().take(512).collect::<String>().to_ascii_lowercase();
        if low.contains("<!doctype") || low.contains("<html") {
            html.to_string()
        } else {
            format!(
                "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><style>html,body{{margin:0;padding:12px;background:#fff;color:#111;font:14px/1.5 system-ui,sans-serif}}svg{{max-width:100%;height:auto}}</style></head><body>{html}</body></html>"
            )
        }
    };
    let hash: String = Sha256::digest(full.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let file = dir.join(format!("page_{hash}.html"));
    std::fs::write(&file, full.as_bytes()).map_err(|e| format!("Impossibile salvare lo snippet: {e}"))?;
    // Keep only the 10 most recent snippets so disk stays clean
    if let Ok(rd) = std::fs::read_dir(&dir) {
        let mut entries: Vec<(std::time::SystemTime, PathBuf)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) != Some("html") { return None; }
                let m = e.metadata().ok()?.modified().ok()?;
                Some((m, p))
            })
            .collect();
        if entries.len() > 10 {
            entries.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (_, old) in entries.into_iter().skip(10) {
                let _ = std::fs::remove_file(old);
            }
        }
    }
    address(&file, &dir).await
}

/// Wraps a React/JSX/TSX code block into a self-contained preview page using React 18 + Babel Standalone (MIT).
fn wrap_jsx(code: &str) -> String {
    let encoded = serde_json::to_string(code).unwrap_or_else(|_| "\"\"".into()).replace("</", "<\\/");
    format!(
        r#"<!doctype html>
<html>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Anteprima React</title>
<style>
  html,body{{margin:0;padding:0;min-height:100%;font:14px/1.5 system-ui,-apple-system,sans-serif;background:#fff;color:#111}}
  #root{{min-height:100vh}}
  #__jsx_err{{margin:16px;padding:14px 16px;border-radius:10px;background:#fef2f2;color:#991b1b;border:1px solid #fecaca;font:13px/1.5 ui-monospace,monospace;white-space:pre-wrap;display:none}}
</style>
<script crossorigin src="https://unpkg.com/react@18/umd/react.development.js"></script>
<script crossorigin src="https://unpkg.com/react-dom@18/umd/react-dom.development.js"></script>
<script crossorigin src="https://unpkg.com/@babel/standalone/babel.min.js"></script>
</head>
<body>
<div id="root"></div>
<pre id="__jsx_err"></pre>
<script>
(function(){{
  var showErr = function(e) {{
    var msg = (e && (e.stack || e.message)) ? String(e.stack || e.message) : String(e);
    console.error(msg);
    var box = document.getElementById("__jsx_err");
    if (box) {{ box.textContent = msg; box.style.display = "block"; }}
  }};
  try {{
    if (!window.React || !window.ReactDOM || !window.Babel) {{
      throw new Error("Impossibile caricare React/Babel (serve connessione internet per eseguire snippet JSX al volo).");
    }}
    var src = {encoded};
    // Strip standard ESM react imports and turn `export default` into a variable we can mount
    var cleaned = src
      .replace(/^\s*import\s+[\s\S]*?from\s+['"]react(?:-dom(?:\/client)?)?['"];?\s*$/gm, "")
      .replace(/^\s*import\s+['"][^'"]+\.css['"];?\s*$/gm, "")
      .replace(/export\s+default\s+function\s+([A-Za-z_$][\w$]*)/, "function $1")
      .replace(/export\s+default\s+class\s+([A-Za-z_$][\w$]*)/, "class $1")
      .replace(/export\s+default\s+/, "var __DefaultExport = ")
      .replace(/^\s*export\s+(?=(?:const|let|var|function|class)\b)/gm, "");
    var defName = (src.match(/export\s+default\s+(?:function|class)\s+([A-Za-z_$][\w$]*)/) || [])[1]
      || (src.match(/(?:function|const|class)\s+(App|Main|Page|Demo|Component)\b/) || [])[1] || "";
    var prelude = "const {{useState,useEffect,useRef,useMemo,useCallback,useReducer,useContext,createContext,Fragment}} = React;\n";
    var epilogue = "\n;return (typeof __DefaultExport !== 'undefined' ? __DefaultExport : "
      + (defName ? "(typeof " + defName + " !== 'undefined' ? " + defName + " : null)" : "null") + ");";
    var compiled = Babel.transform(prelude + cleaned + epilogue, {{ presets: ["react", "typescript"], filename: "snippet.tsx" }}).code;
    var factory = new Function("React", "ReactDOM", compiled);
    var Comp = factory(window.React, window.ReactDOM);
    var rootEl = document.getElementById("root");
    if (typeof Comp === "function") {{
      ReactDOM.createRoot(rootEl).render(React.createElement(Comp));
    }} else if (React.isValidElement(Comp)) {{
      ReactDOM.createRoot(rootEl).render(Comp);
    }} else if (!rootEl.childNodes.length) {{
      throw new Error("Nessun componente React trovato: esporta un componente (es. `export default function App() {{ ... }}`).");
    }}
  }} catch (e) {{ showErr(e); }}
}})();
</script>
</body>
</html>"#
    )
}

/// Fast modification stamp of web assets inside `root` (max depth 3) for automatic live-reload in the in-app browser.
fn dir_stamp(root: &Path) -> String {
    fn walk(dir: &Path, depth: u8, max_ns: &mut u128, count: &mut u64) {
        if depth > 3 { return; }
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let name = e.file_name();
            let s = name.to_string_lossy();
            if s.starts_with('.') || matches!(s.as_ref(), "node_modules" | "target" | ".git") { continue; }
            let p = e.path();
            if let Ok(md) = e.metadata() {
                if md.is_dir() {
                    walk(&p, depth + 1, max_ns, count);
                } else if kind(&p).is_some() {
                    *count += 1;
                    if let Ok(t) = md.modified().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).map_err(|_| std::io::Error::other(""))) {
                        let ns = t.as_nanos();
                        if ns > *max_ns { *max_ns = ns; }
                    }
                }
            }
        }
    }
    let (mut max_ns, mut count) = (0u128, 0u64);
    walk(root, 0, &mut max_ns, &mut count);
    format!("{max_ns}:{count}")
}

/// The file behind an address of ours, to say its name instead of a number of port.
pub fn file_of(url: &str) -> Option<PathBuf> {
    let u = url::Url::parse(url).ok()?;
    let site = SITES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|s| Some(s.port) == u.port() && u.host_str() == Some("127.0.0.1")).cloned()?;
    find(&site, u.path())
}

async fn door(listener: TcpListener, site: Arc<Site>) {
    loop {
        match listener.accept().await {
            Ok((client, peer)) => {
                let site = site.clone();
                tokio::spawn(async move {
                    #[cfg(target_os = "linux")]
                    if !crate::desktop_hooks::comes_from_this_user(peer.port(), site.port) { return; }
                    let _ = peer;
                    let _ = answer(client, &site).await;
                });
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
}

struct Asked {
    path: String,
    query: String,
    head: bool,
    headers: HashMap<String, String>,
}

fn read_request(head: &str) -> Option<Asked> {
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?;
    let target = first.next()?;
    if !matches!(method, "GET" | "HEAD") || !target.starts_with('/') {
        return None;
    }
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    Some(Asked { path: path.to_string(), query: query.to_string(), head: method == "HEAD", headers })
}

/// The file of an address: inside the folder, never a hidden one, of a kind a page uses.
fn find(site: &Site, path: &str) -> Option<PathBuf> {
    let decoded: Vec<u8> = {
        let b = path.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            let hex = |c: Option<&u8>| c.and_then(|c| (*c as char).to_digit(16));
            match (b[i], hex(b.get(i + 1)), hex(b.get(i + 2))) {
                (b'%', Some(a), Some(c)) => { out.push((a * 16 + c) as u8); i += 3; }
                (c, _, _) => { out.push(c); i += 1; }
            }
        }
        out
    };
    let rel = PathBuf::from(String::from_utf8(decoded).ok()?.trim_start_matches('/'));
    let clean = rel.components().all(|c| matches!(c, Component::Normal(n) if !n.to_string_lossy().starts_with('.')));
    if !clean {
        return None;
    }
    let entry = site.entry.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let tries = [site.root.join(&rel), entry.join(&rel)];
    for t in tries.iter().filter(|t| t.starts_with(&site.root)) {
        for p in [t.clone(), t.join("index.html"), t.with_extension("html")] {
            // a link that leads out of the folder is not followed
            if let Ok(real) = p.canonicalize().map_err(|_| ()).and_then(|r| if r.is_file() && r.starts_with(&site.root) { Ok(r) } else { Err(()) }) {
                if kind(&real).is_some() {
                    return Some(real);
                }
            }
        }
    }
    None
}

async fn answer(mut client: TcpStream, site: &Site) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break p; }
        if buf.len() > 65_536 { return Ok(()); }
        match tokio::time::timeout(std::time::Duration::from_secs(20), client.read(&mut tmp)).await {
            Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&tmp[..n]),
            _ => return Ok(()),
        }
    };
    let Some(r) = read_request(&String::from_utf8_lossy(&buf[..end])) else {
        return say(&mut client, "405 Method Not Allowed", "", "").await;
    };
    let host = r.headers.get("host").map(String::as_str).unwrap_or("");
    let own = [format!("127.0.0.1:{}", site.port), format!("localhost:{}", site.port)].iter().any(|h| h == host);
    let cookie = format!("daemon{}={}", site.port, site.key);
    if own && r.query.split('&').any(|q| q.strip_prefix("daemon=") == Some(&site.key)) {
        // in: from now on the cookie says it, and the page sees its address clean
        let rest: Vec<&str> = r.query.split('&').filter(|q| !q.starts_with("daemon=")).collect();
        let to = if rest.is_empty() { r.path.clone() } else { format!("{}?{}", r.path, rest.join("&")) };
        return say(&mut client, "302 Found", &format!("Location: {to}\r\nSet-Cookie: {cookie}; Path=/; HttpOnly; SameSite=Strict\r\n"), "").await;
    }
    let known = r.headers.get("cookie").is_some_and(|c| c.split(';').any(|x| x.trim() == cookie));
    if !own || !known {
        return say(&mut client, "403 Forbidden", "", "Questa pagina si apre da Prometio.").await;
    }
    if r.path == "/__daemon_stamp" {
        let root = site.root.clone();
        let stamp = tokio::task::spawn_blocking(move || dir_stamp(&root)).await.unwrap_or_default();
        return say(&mut client, "200 OK", "", &stamp).await;
    }
    let mut file = find(site, &r.path);
    let route = !r.path.rsplit('/').next().unwrap_or("").contains('.') && r.headers.get("accept").is_some_and(|a| a.contains("text/html"));
    if file.is_none() && route {
        // the address of a page that only the JavaScript of the app knows (React Router…)
        let entry = site.entry.lock().unwrap_or_else(|e| e.into_inner()).join("index.html");
        file = std::fs::canonicalize(&entry).ok().filter(|p| p.starts_with(&site.root) && p.is_file());
    }
    let Some(file) = file else {
        return say(&mut client, "404 Not Found", "", &format!("Non c'è: {}", r.path)).await;
    };
    let mut f = tokio::fs::File::open(&file).await?;
    let size = f.metadata().await?.len();
    let (from, to, part) = match r.headers.get("range").and_then(|v| range(v, size)) {
        Some((a, b)) => (a, b, true),
        None => (0, size, false),
    };
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Accept-Ranges: bytes\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        if part { "206 Partial Content" } else { "200 OK" },
        kind(&file).unwrap_or("application/octet-stream"),
        to - from,
        if part { format!("Content-Range: bytes {from}-{}/{size}\r\n", to.saturating_sub(1)) } else { String::new() },
    );
    client.write_all(head.as_bytes()).await?;
    if !r.head {
        f.seek(std::io::SeekFrom::Start(from)).await?;
        tokio::io::copy(&mut f.take(to - from), &mut client).await?;
    }
    client.shutdown().await
}

/// "bytes=10-", "bytes=0-99", "bytes=-5" → from (included), to (excluded).
fn range(v: &str, size: u64) -> Option<(u64, u64)> {
    let (a, b) = v.strip_prefix("bytes=")?.split(',').next()?.trim().split_once('-')?;
    let (from, to) = match (a.parse::<u64>().ok(), b.parse::<u64>().ok()) {
        (Some(a), Some(b)) => (a, b.checked_add(1)?.min(size)),
        (Some(a), None) if b.is_empty() => (a, size),
        (None, Some(b)) if a.is_empty() => (size.saturating_sub(b), size),
        _ => return None,
    };
    (from < to).then_some((from, to))
}

async fn say(client: &mut TcpStream, status: &str, headers: &str, text: &str) -> std::io::Result<()> {
    let t = format!("HTTP/1.1 {status}\r\n{headers}Content-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}", text.len());
    client.write_all(t.as_bytes()).await?;
    client.shutdown().await
}

/// A server on this same device ("localhost:5173"): the app being made, not a site.
pub fn is_local(url: &str) -> bool {
    url::Url::parse(url).ok().is_some_and(|u| matches!(u.scheme(), "http" | "https") && match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback() || a.is_unspecified(),
        Some(url::Host::Ipv6(a)) => a.is_loopback() || a.is_unspecified(),
        None => false,
    })
}

/// Waits until a server that is starting answers (a dev server takes some seconds). false = nobody is there.
pub async fn wait_for(url: &str, seconds: u64) -> bool {
    let Some((host, port)) = url::Url::parse(url).ok().and_then(|u| Some((u.host_str()?.trim_matches(['[', ']']).to_string(), u.port_or_known_default()?))) else { return false };
    let host = if host == "0.0.0.0" { "127.0.0.1".to_string() } else { host };
    let end = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    loop {
        if TcpStream::connect((host.as_str(), port)).await.is_ok() { return true; }
        if std::time::Instant::now() >= end { return false; }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![("preview::request", |s| {
        let site = Site { root: std::env::temp_dir(), entry: Mutex::new(std::env::temp_dir()), port: 1, key: "k".into() };
        if let Some(r) = read_request(s) { find(&site, &r.path); }
        find(&site, s);
        range(s, 10);
        range(&format!("bytes={s}"), u64::MAX);
        is_local(s);
        file_of(s);
    })]
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Got { status: u16, headers: String, body: String }
    async fn ask(port: u16, path: &str, more: &str) -> Got {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let host = if more.contains("Host:") { String::new() } else { format!("Host: 127.0.0.1:{port}\r\n") };
        s.write_all(format!("GET {path} HTTP/1.1\r\n{host}{more}\r\n").as_bytes()).await.unwrap();
        let mut b = Vec::new();
        s.read_to_end(&mut b).await.unwrap();
        let t = String::from_utf8_lossy(&b).to_string();
        let (h, body) = t.split_once("\r\n\r\n").unwrap();
        Got { status: h[9..12].parse().unwrap(), headers: h.to_string(), body: body.to_string() }
    }

    #[tokio::test]
    async fn a_page_is_shown_only_to_who_has_the_key_and_nothing_around_it() {
        let ws = std::env::temp_dir().join(format!("daemon-prova-{}", uuid::Uuid::new_v4().simple()));
        for d in ["sito/pagine", "sito/dist/assets", "altro"] { std::fs::create_dir_all(ws.join(d)).unwrap(); }
        for (f, t) in [("sito/index.html", "<h1>Ciao</h1>"), ("sito/pagine/due però.html", "due"), ("sito/.env", "CHIAVE=1"), ("sito/lettera.docx", "privata"), ("sito/app.js", "let a;"), ("sito/dist/index.html", "costruito"), ("sito/dist/assets/x.css", "a{}"), ("altro/segreto.html", "no"), ("sito/video.mp4", "0123456789")] {
            std::fs::write(ws.join(f), t).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(ws.join("altro/segreto.html"), ws.join("sito/link.html")).unwrap();

        let url = address(&ws.join("sito"), &ws).await.unwrap();
        let u = url::Url::parse(&url).unwrap();
        let port = u.port().unwrap();
        assert_eq!(u.path(), "/index.html");
        assert_eq!(ask(port, "/index.html", "").await.status, 403, "without the key");
        assert_eq!(ask(port, "/index.html?daemon=altra", "").await.status, 403);
        assert_eq!(ask(port, &format!("/index.html?{}", u.query().unwrap()), "Host: sito.it\r\n").await.status, 403, "from a site that points here");
        let first = ask(port, &format!("/index.html?{}&v=2", u.query().unwrap()), "").await;
        assert!(first.status == 302 && first.headers.contains("Location: /index.html?v=2\r\n") && first.headers.contains("HttpOnly; SameSite=Strict"), "{}", first.headers);
        let cookie = first.headers.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap().to_string();
        let c = format!("Cookie: x=1; {cookie}\r\n");
        let page = ask(port, "/", &c).await;
        assert!(page.status == 200 && page.body == "<h1>Ciao</h1>" && page.headers.contains("text/html"));
        assert_eq!(ask(port, "/pagine/due%20per%C3%B2.html", &c).await.body, "due");
        assert_eq!(ask(port, "/pagine/due%20per%C3%B2", &c).await.body, "due", "the name without .html");
        for hidden in ["/.env", "/lettera.docx", "/../altro/segreto.html", "/%2e%2e/altro/segreto.html", "/..%2faltro%2fsegreto.html", "/link.html", "/manca.js", "//etc/hostname"] {
            assert_eq!(ask(port, hidden, &c).await.status, 404, "{hidden}");
        }
        // a route that only the JavaScript of the app knows, not a file that is missing
        assert_eq!(ask(port, "/ordini/12", &format!("{c}Accept: text/html\r\n")).await.body, "<h1>Ciao</h1>");
        assert_eq!(ask(port, "/ordini/12", &c).await.status, 404);
        let part = ask(port, "/video.mp4", &format!("{c}Range: bytes=2-4\r\n")).await;
        assert!(part.status == 206 && part.body == "234" && part.headers.contains("Content-Range: bytes 2-4/10"), "{}", part.headers);
        // a site already built asks for its files from the root
        let built = address(&ws.join("sito/dist/index.html"), &ws).await.unwrap();
        assert!(built.starts_with(&format!("http://127.0.0.1:{port}/dist/index.html?")), "the same server: {built}");
        assert_eq!(ask(port, "/assets/x.css", &c).await.body, "a{}");
        assert_eq!(file_of(&format!("http://127.0.0.1:{port}/app.js")), Some(ws.canonicalize().unwrap().join("sito/app.js")));
        assert!(address(&ws.join("sito/app.js"), &ws).await.unwrap_err().contains("non è una pagina"));
        assert!(address(&ws.join("altro"), &ws).await.unwrap_err().contains("index.html"));
        std::fs::remove_dir_all(&ws).unwrap();
    }

    #[test]
    fn what_is_on_this_device() {
        for u in ["http://localhost:5173/a", "http://127.0.0.1:80", "https://app.localhost:3000/", "http://[::1]:8080/", "http://0.0.0.0:8000"] { assert!(is_local(u), "{u}"); }
        for u in ["https://localhost.evil.com/", "http://127.0.0.1.nip.io/", "https://example.org", "file:///etc/passwd", "localhost:3000", "http://192.168.1.1/"] { assert!(!is_local(u), "{u}"); }
        assert_eq!([range("bytes=0-3", 10), range("bytes=8-99", 10), range("bytes=-3", 10), range("bytes=5-", 10), range("bytes=9-2", 10), range("bytes=x", 10)], [Some((0, 4)), Some((8, 10)), Some((7, 10)), Some((5, 10)), None, None]);
    }

    #[tokio::test]
    async fn a_server_that_is_starting_is_waited_for() {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let url = format!("http://localhost:{port}/");
        assert!(!wait_for(&url, 0).await);
        tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_millis(500)).await; let l = TcpListener::bind(("127.0.0.1", port)).await.unwrap(); let _ = l.accept().await; });
        assert!(wait_for(&url, 5).await);
    }

    #[tokio::test]
    async fn snippet_html_is_wrapped_and_served_in_isolated_dir() {
        let dir = std::env::temp_dir().join(format!("daemon-snip-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("secret.txt"), "PRIVATE").unwrap();
        let url = address_html("<h1>Play!</h1><script>console.log('ok')</script>", None, &dir).await.unwrap();
        let u = url::Url::parse(&url).unwrap();
        let port = u.port().unwrap();
        let first = ask(port, &format!("{}?{}", u.path(), u.query().unwrap()), "").await;
        assert_eq!(first.status, 302);
        let cookie = first.headers.lines().find_map(|l| l.strip_prefix("Set-Cookie: ")).unwrap().split(';').next().unwrap().to_string();
        let c = format!("Cookie: {cookie}\r\n");
        let page = ask(port, u.path(), &c).await;
        assert_eq!(page.status, 200);
        assert!(page.body.contains("<!doctype html>") && page.body.contains("<h1>Play!</h1>"));
        let stamp1 = ask(port, "/__daemon_stamp", &c).await;
        assert_eq!(stamp1.status, 200);
        assert!(stamp1.body.contains(':'));
        assert_eq!(ask(port, "/../secret.txt", &c).await.status, 404);
        // JSX/React snippet wraps with React + Babel and updates stamp
        let jsx_url = address_html("export default function App(){ return <h1>Ciao React</h1>; }", Some("jsx"), &dir).await.unwrap();
        let ju = url::Url::parse(&jsx_url).unwrap();
        let jpage = ask(port, ju.path(), &c).await;
        assert_eq!(jpage.status, 200);
        assert!(jpage.body.contains("Babel.transform") && jpage.body.contains("Ciao React"));
        let stamp2 = ask(port, "/__daemon_stamp", &c).await;
        assert_ne!(stamp1.body, stamp2.body, "stamp updates when a new file is written");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
