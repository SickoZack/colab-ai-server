use crate::chat::Reasoning;
#[cfg(target_os = "linux")]
use crate::catalog::api_key;
#[cfg(target_os = "linux")]
use std::sync::{Arc, OnceLock};
#[cfg(target_os = "linux")]
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[cfg(target_os = "linux")]
use tokio::net::{TcpListener, TcpStream};
#[cfg(target_os = "linux")]
use tokio::sync::RwLock;

#[cfg(target_os = "linux")]
static DSH_COOKIE: OnceLock<Arc<RwLock<String>>> = OnceLock::new();
#[cfg(target_os = "linux")]
static DSH_PROXY_PORT: tokio::sync::OnceCell<u16> = tokio::sync::OnceCell::const_new();

/// Finds DeepSeek Harness however it was installed: our button (~/.local/bin), yay/AUR or a distro package
/// (/usr/bin), `npm -g`, pnpm, bun, volta… The app may be started from the menu with a short PATH, so the
/// usual folders are checked explicitly too.
pub fn find_dsh() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(p) = std::env::var("DSH_BIN") {
            let p = std::path::PathBuf::from(p);
            if p.is_file() {
                return Some(p);
            }
        }
        let home = std::env::var("HOME").unwrap_or_default();
        let mut dirs: Vec<std::path::PathBuf> = vec![std::path::PathBuf::from(&home).join(".local/bin")];
        if let Ok(path) = std::env::var("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        for d in [
            "/usr/bin", "/usr/local/bin", "/opt/dsh/bin", "/opt/deepseek-harness/bin", "/opt/deepseek-harness",
            ".npm-global/bin", ".local/share/pnpm", ".bun/bin", ".volta/bin", ".yarn/bin", ".local/share/dsh-cli/node_modules/.bin",
        ] {
            dirs.push(if d.starts_with('/') { d.into() } else { std::path::PathBuf::from(&home).join(d) });
        }
        // nvm / fnm installs: ~/.nvm/versions/node/*/bin
        for base in [".nvm/versions/node", ".local/share/fnm/node-versions"] {
            if let Ok(rd) = std::fs::read_dir(std::path::PathBuf::from(&home).join(base)) {
                for e in rd.flatten() {
                    dirs.push(e.path().join("bin"));
                    dirs.push(e.path().join("installation/bin"));
                }
            }
        }
        for d in dirs {
            for name in ["dsh", "deepseek-harness"] {
                let p = d.join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        None
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// DeepSeek Harness settings folder ($DSH_HOME, default ~/.dsh).
pub fn dsh_home() -> Option<std::path::PathBuf> {
    if let Ok(h) = std::env::var("DSH_HOME") {
        if !h.is_empty() {
            return Some(h.into());
        }
    }
    std::env::var("HOME").ok().map(|h| std::path::PathBuf::from(h).join(".dsh"))
}

pub fn has_dsh_installed() -> bool {
    find_dsh().is_some()
}

/// Makes sure a patch file that configures the model providers (row `llm-pi-ai`) has the "Google Colab"
/// provider with the current address and the app's key. Files without that row are returned unchanged.
pub fn ensure_colab_provider(content: &str, base_v1: &str, api_key: &str) -> String {
    let ind = |l: &str| l.len() - l.trim_start().len();
    let lines: Vec<&str> = content.lines().collect();
    let Some(row) = lines.iter().position(|l| l.trim() == "- id: llm-pi-ai") else {
        return content.to_string();
    };
    let row_ind = ind(lines[row]);
    let row_end = (row + 1..lines.len())
        .find(|&i| { let t = lines[i].trim(); !t.is_empty() && !t.starts_with('#') && ind(lines[i]) <= row_ind })
        .unwrap_or(lines.len());
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let block = |pi: usize| -> Vec<String> {
        let p = " ".repeat(pi);
        vec![
            format!("{p}colab-llama:"),
            format!("{p}  displayName: Google Colab (GPU)"),
            format!("{p}  api: openai-completions"),
            format!("{p}  baseURL: {base_v1}"),
            format!("{p}  headers:"),
            format!("{p}    Authorization: Bearer {api_key}"),
            format!("{p}  models:"),
            format!("{p}    - id: colab"),
            format!("{p}      name: \"Colab\""),
            format!("{p}      contextWindow: 32768"),
            format!("{p}      maxTokens: 8192"),
        ]
    };
    if let Some(ci) = (row..row_end).find(|&i| lines[i].trim() == "colab-llama:") {
        // provider present: refresh the key (or add the header when it is missing)
        let c_ind = ind(lines[ci]);
        let c_end = (ci + 1..row_end)
            .find(|&i| { let t = lines[i].trim(); !t.is_empty() && !t.starts_with('#') && ind(lines[i]) <= c_ind })
            .unwrap_or(row_end);
        if let Some(a) = (ci..c_end).find(|&i| lines[i].trim_start().starts_with("Authorization:")) {
            out[a] = format!("{}Authorization: Bearer {api_key}", " ".repeat(ind(lines[a])));
        } else if let Some(h) = (ci..c_end).find(|&i| lines[i].trim() == "headers:") {
            out.insert(h + 1, format!("{}Authorization: Bearer {api_key}", " ".repeat(ind(lines[h]) + 2)));
        } else {
            let p = " ".repeat(c_ind + 2);
            out.insert(ci + 1, format!("{p}  Authorization: Bearer {api_key}"));
            out.insert(ci + 1, format!("{p}headers:"));
        }
        if !(ci..c_end).any(|i| { let t = lines[i].trim(); t.starts_with("baseURL:") || t.starts_with("baseUrl:") }) {
            out.insert(ci + 1, format!("{}baseURL: {base_v1}", " ".repeat(c_ind + 2)));
        }
    } else if let Some(pi) = (row..row_end).find(|&i| lines[i].trim() == "providers:") {
        let first = (pi + 1..row_end).find(|&i| !lines[i].trim().is_empty() && !lines[i].trim().starts_with('#'));
        let child_ind = first.filter(|&i| ind(lines[i]) > ind(lines[pi])).map(|i| ind(lines[i])).unwrap_or(ind(lines[pi]) + 2);
        for (k, l) in block(child_ind).into_iter().enumerate() {
            out.insert(pi + 1 + k, l);
        }
    } else if let Some(ci) = (row..row_end).find(|&i| lines[i].trim() == "config:") {
        let p = ind(lines[ci]) + 2;
        let mut add = vec![format!("{}providers:", " ".repeat(p))];
        add.extend(block(p + 2));
        for (k, l) in add.into_iter().enumerate() {
            out.insert(ci + 1 + k, l);
        }
    } else {
        let p = row_ind + 2;
        let mut add = vec![format!("{}config:", " ".repeat(p)), format!("{}providers:", " ".repeat(p + 2))];
        add.extend(block(p + 4));
        let at = (row + 1..row_end).find(|&i| lines[i].trim_start().starts_with("name:")).map(|i| i + 1).unwrap_or(row + 1);
        for (k, l) in add.into_iter().enumerate() {
            out.insert(at + k, l);
        }
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') || content.is_empty() {
        joined.push('\n');
    }
    joined
}

/// The `llm-pi-ai` row as DeepSeek Harness composes it now (its own default providers included), so a new
/// patch row does not throw away the providers it already had (a row replaces the whole config).
#[cfg(target_os = "linux")]
fn composed_llm_row(dsh: &std::path::Path) -> Option<String> {
    let out = std::process::Command::new(dsh)
        .args(["web", "--dump-config"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut row = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if l.starts_with("- id: ") {
            if inside {
                break;
            }
            inside = l.trim() == "- id: llm-pi-ai";
        }
        if inside && !l.starts_with('#') {
            row.push(l.to_string());
        }
    }
    (!row.is_empty() && !row.iter().any(|l| l.contains("!!js"))).then(|| row.join("\n") + "\n")
}

/// Last model the app put on Colab: re-applied when DeepSeek Harness is opened or installed later.
#[cfg(target_os = "linux")]
static LAST_SYNC: std::sync::Mutex<Option<(String, crate::catalog::AiModelOption, i64, Reasoning)>> = std::sync::Mutex::new(None);

pub fn resync_harness() {
    #[cfg(target_os = "linux")]
    {
        let last = LAST_SYNC.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((url, model, ctx, reasoning)) = last {
            sync_local_desktop_harness(&url, &model, ctx, &reasoning, &mut |_| {});
        }
    }
}

pub fn extract_dsh_token_url(log_text: &str) -> Option<String> {
    for line in log_text.lines() {
        if let Some(pos) = line.find("http://127.0.0.1:") {
            let candidate = line[pos..].split_whitespace().next().unwrap_or("").trim();
            if candidate.contains("?token=") {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// May this request go through the door to DeepSeek Harness? The door signs in by itself, and who enters can run
/// commands: a page of any site open in a browser of this computer can knock too. The browser says where a request comes
/// from, and a page cannot lie about it: only the pages served from here pass. The first one, opened by the app (or by
/// its "Apri nel browser"), has the key of this run in the address.
pub fn dsh_request_allowed(head: &str, port: u16, key: &str) -> bool {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let headers: Vec<(String, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim())).collect();
    let all = |name: &str| headers.iter().filter(|(k, _)| k == name).map(|(_, v)| *v).collect::<Vec<_>>();
    let here = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let ours = |v: &str| v.strip_prefix("http://").is_some_and(|r| here.iter().any(|h| r == h || r.starts_with(&format!("{h}/"))));
    // a site whose name leads to this computer (DNS rebinding) passes for the same site: its name gives it away
    if !matches!(all("host")[..], [h] if here.iter().any(|x| x == h)) || !all("origin").iter().all(|o| ours(o)) {
        return false;
    }
    let query = target.split_once('?').map(|x| x.1).unwrap_or("");
    let has_key = !key.is_empty() && method == "GET" && query.split('&').any(|p| p.strip_prefix("daemon=") == Some(key));
    match all("sec-fetch-site")[..] {
        ["same-origin"] => true,
        // typed by the user in the address bar
        ["none"] => method == "GET" && all("sec-fetch-mode") == ["navigate"],
        [] => has_key || !all("origin").is_empty() || all("referer").iter().any(|r| ours(r)), // an older browser
        _ => has_key,
    }
}

/// Which user of the computer owns the local connection from port `from` to port `to`, in the tables of /proc/net.
pub fn owner_of_connection(tables: &str, from: u16, to: u16) -> Option<u32> {
    let port = |a: &str| a.rsplit(':').next().and_then(|p| u16::from_str_radix(p, 16).ok());
    tables.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 7 && port(f[1]) == Some(from) && port(f[2]) == Some(to)).then(|| f[7].parse().ok()).flatten()
    })
}

/// Other users of the computer reach the door too, and can write any header.
#[cfg(target_os = "linux")]
pub fn comes_from_this_user(from: u16, to: u16) -> bool {
    let tables: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|p| std::fs::read_to_string(p).ok()).collect();
    tables.is_empty() || owner_of_connection(&tables.concat(), from, to) == Some(unsafe { libc::getuid() })
}

pub fn rewrite_dsh_proxy_headers(
    raw_head: &str,
    proxy_port: u16,
    target_port: u16,
    cookie: &str,
) -> (String, bool) {
    let mut lines = raw_head.split("\r\n");
    let request_line = lines.next().unwrap_or("GET / HTTP/1.1");
    let proxy_authority = format!("127.0.0.1:{proxy_port}");
    let target_authority = format!("127.0.0.1:{target_port}");

    let mut is_ws = false;
    let mut raw_headers: Vec<&str> = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("upgrade:") && lower.contains("websocket") {
            is_ws = true;
        }
        raw_headers.push(line);
    }

    let mut out = String::with_capacity(raw_head.len() + cookie.len() + 128);
    out.push_str(request_line);
    out.push_str("\r\n");

    let mut saw_host = false;
    let mut saw_cookie = false;
    let mut saw_sec_fetch_site = false;

    for line in raw_headers {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("host:") {
            out.push_str(&format!("Host: {target_authority}\r\n"));
            saw_host = true;
        } else if lower.starts_with("origin:") || lower.starts_with("referer:") {
            let rewritten = line.replace(&proxy_authority, &target_authority);
            out.push_str(&rewritten);
            out.push_str("\r\n");
        } else if lower.starts_with("sec-fetch-site:") {
            out.push_str("Sec-Fetch-Site: same-origin\r\n");
            saw_sec_fetch_site = true;
        } else if lower.starts_with("cookie:") {
            saw_cookie = true;
            if cookie.is_empty() {
                out.push_str(line);
                out.push_str("\r\n");
            } else {
                let existing = line[7..].trim();
                if existing.is_empty() {
                    out.push_str(&format!("Cookie: {cookie}\r\n"));
                } else {
                    // Fresh auth cookie first: dsh reads the first matching dsh-auth-* pair.
                    out.push_str(&format!("Cookie: {cookie}; {existing}\r\n"));
                }
            }
        } else if !is_ws && lower.starts_with("connection:") {
            // Strip keep-alive on non-WS HTTP requests so every response finishes cleanly
        } else {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }

    if !saw_host {
        out.push_str(&format!("Host: {target_authority}\r\n"));
    }
    if !saw_sec_fetch_site {
        out.push_str("Sec-Fetch-Site: same-origin\r\n");
    }
    if !saw_cookie && !cookie.is_empty() {
        out.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if !is_ws {
        out.push_str("Connection: close\r\n");
    }
    out.push_str("\r\n");
    (out, is_ws)
}

/// The key of this run (see `dsh_request_allowed`).
#[cfg(target_os = "linux")]
fn dsh_key() -> &'static str {
    static KEY: OnceLock<String> = OnceLock::new();
    KEY.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
}

#[cfg(target_os = "linux")]
async fn ensure_dsh_proxy(target_port: u16) -> Result<u16, String> {
    DSH_PROXY_PORT
        .get_or_try_init(|| async move {
            let listener = match TcpListener::bind("127.0.0.1:3081").await {
                Ok(l) => l,
                Err(_) => TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| format!("Impossibile avviare proxy locale DSH: {e}"))?,
            };
            let proxy_port = listener
                .local_addr()
                .map_err(|e| format!("Errore local_addr proxy DSH: {e}"))?
                .port();
            let cookie_store = DSH_COOKIE
                .get_or_init(|| Arc::new(RwLock::new(String::new())))
                .clone();

            tokio::spawn(dsh_door(listener, proxy_port, target_port, dsh_key().to_string(), cookie_store));
            Ok(proxy_port)
        })
        .await
        .copied()
}

/// Passes to DeepSeek Harness, signed in, the requests that may enter.
#[cfg(target_os = "linux")]
async fn dsh_door(listener: TcpListener, port: u16, target_port: u16, key: String, cookie: Arc<RwLock<String>>) {
    loop {
        let Ok((mut client, peer)) = listener.accept().await else {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            continue;
        };
        let (cookie, key) = (cookie.clone(), key.clone());
        tokio::spawn(async move {
            let mut buf = Vec::with_capacity(4096);
            let mut tmp = [0u8; 4096];
            let header_end = loop {
                if buf.len() > 65_536 {
                    return;
                }
                match tokio::time::timeout(std::time::Duration::from_secs(20), client.read(&mut tmp)).await {
                    Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
                    Ok(Ok(n)) => {
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    }
                }
            };
            let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
            if !dsh_request_allowed(&head, port, &key) || !comes_from_this_user(peer.port(), port) {
                const NO: &str = "<!doctype html><meta charset=utf-8><p>DeepSeek Harness si apre da Prometio: usa la sua scheda, o il pulsante per aprirlo nel browser.</p>";
                let _ = client.write_all(format!("HTTP/1.1 403 Forbidden\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{NO}", NO.len()).as_bytes()).await;
                return;
            }
            let trailing = &buf[header_end + 4..];
            let cookie = cookie.read().await.clone();
            // the key was for the door
            let (rewritten, _is_ws) = rewrite_dsh_proxy_headers(&head.replace(&format!("daemon={key}"), "daemon=1"), port, target_port, &cookie);
            let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", target_port)).await else {
                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\n\r\nDSH offline").await;
                return;
            };
            if upstream.write_all(rewritten.as_bytes()).await.is_err() {
                return;
            }
            if !trailing.is_empty() && upstream.write_all(trailing).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });
    }
}

pub async fn launch_dsh_web() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let Some(dsh_bin) = find_dsh() else {
            return Err("DeepSeek Harness non trovato su questo PC: installalo dal pulsante nelle impostazioni o con il gestore pacchetti.".into());
        };
        resync_harness();
        let patch_path = dsh_home().unwrap_or_default().join("colab-default.patch.yml");

        let _ = std::process::Command::new("pkill")
            .args(["-f", "[n]ode.*/dsh web"])
            .status();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;

        // it holds the address with the sign-in: only for this user (older versions wrote it in /tmp, for everybody)
        let _ = std::fs::remove_file("/tmp/dsh-web-colab.log");
        let log_path = crate::storage::log_beside("dsh-web.log");
        let log_file = crate::storage::create_private(&log_path)
            .map_err(|e| format!("Impossibile creare {}: {e}", log_path.display()))?;
        let log_err = log_file
            .try_clone()
            .map_err(|e| format!("Errore clone log file: {e}"))?;

        let mut cmd = std::process::Command::new(&dsh_bin);
        cmd.arg("web");
        if patch_path.is_file() {
            cmd.arg("--patch").arg(&patch_path);
        }
        // Launcher flags (--patch) MUST precede web app flags (--no-open, --host, --port)
        cmd.args(["--no-open", "--host", "127.0.0.1", "--port", "3080"]);
        // Never route local loopback or Tailscale 100.64.0.0/10 traffic through system HTTP proxies
        for k in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"] {
            cmd.env_remove(k);
        }
        cmd.env("NO_PROXY", "127.0.0.1,localhost,100.64.0.0/10");
        let mut child = cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(log_file))
            .stderr(std::process::Stdio::from(log_err))
            .spawn()
            .map_err(|e| format!("Errore avvio dsh web: {e}"))?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });

        let mut token_url = None;
        // up to ~20 s: a cold Node start on a busy PC can take longer than a few seconds
        for _ in 0..100 {
            if let Ok(text) = std::fs::read_to_string(&log_path) {
                if let Some(u) = extract_dsh_token_url(&text) {
                    if TcpStream::connect("127.0.0.1:3080").await.is_ok() {
                        token_url = Some(u);
                        break;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }

        let token_url = token_url.ok_or_else(|| {
            let log_tail = std::fs::read_to_string(&log_path).unwrap_or_default();
            format!(
                "DeepSeek Harness non ha risposto su 127.0.0.1:3080. Log: {}",
                log_tail.chars().take(240).collect::<String>()
            )
        })?;

        // Exchange one-time token for session cookie (no_proxy so loopback never hits system proxies)
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|e| format!("Errore client HTTP DSH: {e}"))?;
        let resp = http
            .get(&token_url)
            .send()
            .await
            .map_err(|e| format!("Errore autenticazione DSH: {e}"))?;
        let mut auth_cookie = String::new();
        for val in resp.headers().get_all(reqwest::header::SET_COOKIE) {
            if let Ok(s) = val.to_str() {
                if let Some(pair) = s.split(';').next() {
                    if pair.trim().starts_with("dsh-auth-") {
                        auth_cookie = pair.trim().to_string();
                        break;
                    }
                }
            }
        }
        if auth_cookie.is_empty() {
            return Err("DeepSeek Harness non ha restituito il cookie di sessione.".into());
        }

        let cookie_store = DSH_COOKIE
            .get_or_init(|| Arc::new(RwLock::new(String::new())))
            .clone();
        *cookie_store.write().await = auth_cookie;

        let proxy_port = ensure_dsh_proxy(3080).await?;
        Ok(format!("http://127.0.0.1:{proxy_port}/?daemon={}", dsh_key()))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("DeepSeek Harness è disponibile solo su Linux desktop.".into())
    }
}

/// Optional desktop integration for Linux PCs that have DeepSeek Harness (~/.dsh) installed.
/// Safely no-ops on Android or on Linux PCs without ~/.dsh.
pub fn sync_local_desktop_harness(
    url: &str,
    model: &crate::catalog::AiModelOption,
    ctx_window: i64,
    reasoning: &Reasoning,
    log: &mut dyn FnMut(String),
) {
    let model_alias = model.alias.as_str();
    #[cfg(target_os = "linux")]
    {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        *LAST_SYNC.lock().unwrap_or_else(|e| e.into_inner()) = Some((url.to_string(), model.clone(), ctx_window, reasoning.clone()));
        let Some(dsh_bin) = find_dsh() else {
            return;
        };
        let Some(dsh_dir) = dsh_home() else {
            return;
        };
        let _ = std::fs::create_dir_all(&dsh_dir);
        // Chrome's Modern Web Guidance as a DeepSeek Harness skill (copy shipped with the app, refreshed weekly)
        tauri::async_runtime::spawn(crate::web_guidance::install_skills(dsh_dir.clone()));

        let base_v1 = format!("{}/v1", url.trim_end_matches('/'));
        // the "Google Colab" provider with the app's key, wherever the providers are configured
        let layer_files = [
            dsh_dir.join("cordis.patch.yml"),
            dsh_dir.join("profiles/web/cordis.patch.yml"),
            dsh_dir.join("profiles/headless/cordis.patch.yml"),
        ];
        let has_row = |p: &std::path::PathBuf| std::fs::read_to_string(p).map(|t| t.lines().any(|l| l.trim() == "- id: llm-pi-ai")).unwrap_or(false);
        if !layer_files.iter().any(has_row) {
            let home_patch = &layer_files[0];
            let mut text = std::fs::read_to_string(home_patch).unwrap_or_default();
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&composed_llm_row(&dsh_bin).unwrap_or_else(|| "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n".into()));
            let _ = std::fs::write(home_patch, text);
            crate::storage::make_private(home_patch);
            log("DeepSeek Harness trovato: aggiunto il provider Google Colab con la chiave.".into());
        }
        for pf in &layer_files {
            if let Ok(content) = std::fs::read_to_string(pf) {
                let fixed = ensure_colab_provider(&content, &base_v1, &api_key());
                if fixed != content {
                    let _ = std::fs::write(pf, fixed);
                }
                crate::storage::make_private(pf); // the key of the server is in there
            }
        }
        let _ = std::fs::write(dsh_dir.join("colab-url.txt"), format!("{base_v1}\n"));

        let default_patch = format!(
            "- id: agent-default-model\n  name: \"@deepseek-ai/dsh-agent-default-model\"\n  config:\n    provider: colab-llama\n    model: {model_alias}\n"
        );
        let _ = std::fs::write(dsh_dir.join("colab-default.patch.yml"), default_patch);

        let patch_files = &layer_files;

        // Remember the settings of every Colab model ever listed, so switching models never loses them
        let mem_path = dsh_dir.join("colab-models-memory.json");
        let mut remembered: std::collections::HashMap<String, Vec<String>> = std::fs::read_to_string(&mem_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        for pf in patch_files {
            if let Ok(content) = std::fs::read_to_string(pf) {
                for (id, body) in colab_model_blocks(&content) {
                    remembered.insert(id, body);
                }
            }
        }
        if let Ok(j) = serde_json::to_string_pretty(&remembered) {
            let _ = std::fs::write(&mem_path, j);
        }

        let mut updated = 0usize;
        for pf in patch_files {
            if let Ok(content) = std::fs::read_to_string(pf) {
                let name = model.label.rsplit('·').next().unwrap_or(&model.label).trim().to_string();
                let vision = model.supports_vision;
                let entry = DshColabModel { id: model_alias, name: &name, ctx_window, vision, remembered: remembered.get(model_alias), reasoning };
                let new_content = update_dsh_patch_text(&content, &base_v1, &entry);
                if new_content != content && std::fs::write(pf, new_content).is_ok() {
                    updated += 1;
                }
            }
        }
        if updated > 0 {
            log(format!(
                "DeepSeek Harness sincronizzato ({updated} file patch → colab/{model_alias})."
            ));
        }

        let sync_bin = std::path::PathBuf::from(&home).join(".local/bin/sandbox-ai-sync-colab");
        if sync_bin.is_file() {
            if let Ok(mut child) = std::process::Command::new(&sync_bin)
                .env("COLAB_API_URL", &base_v1)
                .env("COLAB_API_KEY", api_key())
                .env("COLAB_MODEL", model_alias)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            {
                // Reap the helper so it never lingers as a zombie process
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (url, model_alias, ctx_window, reasoning, log);
    }
}

/// The model DeepSeek Harness should show for Colab: whatever is loaded on the GPU right now.
pub struct DshColabModel<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub ctx_window: i64,
    pub vision: bool,
    /// Settings remembered from an earlier time this model was listed (reasoning, inputs, ...)
    pub remembered: Option<&'a Vec<String>>,
    /// How its thinking is controlled, asked to the server
    pub reasoning: &'a Reasoning,
}

const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// The lines of a model with the thinking levels its server declares: the harness shows only the levels written
/// here, and a level the model does not know makes the server refuse the request. `f` = indentation of its fields.
fn with_efforts(body: Vec<String>, f: usize, reasoning: &Reasoning) -> Vec<String> {
    let known: Vec<&str> = match reasoning {
        Reasoning::Unknown => return body,
        Reasoning::Levels(l) => EFFORTS.into_iter().filter(|e| l.iter().any(|x| x == e)).collect(),
        _ => vec![],
    };
    let ind = |l: &str| l.len() - l.trim_start().len();
    let (mut out, mut compat) = (Vec::new(), Vec::new());
    let mut section = String::new();
    for l in body {
        if ind(&l) <= f && !l.trim().is_empty() {
            section = l.trim().split(':').next().unwrap_or("").to_string();
            if section == "compat" || section == "reasoningEfforts" {
                continue;
            }
        }
        match section.as_str() {
            "reasoningEfforts" => {}
            "compat" => {
                let t = l.trim();
                if !t.is_empty() && !t.starts_with("thinkingFormat:") && !t.starts_with("supportsReasoningEffort:") {
                    compat.push(l);
                }
            }
            _ => out.push(l),
        }
    }
    let p = " ".repeat(f);
    let on_off = *reasoning == Reasoning::OnOff;
    if !known.is_empty() {
        compat.push(format!("{p}  thinkingFormat: openai"));
        compat.push(format!("{p}  supportsReasoningEffort: true"));
    } else if on_off {
        compat.push(format!("{p}  thinkingFormat: qwen-chat-template"));
    }
    if !compat.is_empty() {
        out.push(format!("{p}compat:"));
        out.append(&mut compat);
    }
    if !known.is_empty() || on_off {
        out.push(format!("{p}reasoningEfforts:"));
        out.push(format!("{p}  off: none"));
        out.extend(if on_off { vec!["high"] } else { known }.into_iter().map(|e| format!("{p}  {e}: {e}")));
    }
    out
}

/// Keeps `reasoning:` of the Colab provider (the level used when none is chosen) valid for the listed model.
/// Without it the harness asks for no thinking at all; with a level the model lacks it refuses to start the answer.
fn with_default_effort(text: &str) -> String {
    let ind = |l: &str| l.len() - l.trim_start().len();
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut at = 0;
    while let Some(c) = (at..lines.len()).find(|&i| matches!(lines[i].trim(), "colab-llama:" | "colab:")) {
        let base = ind(&lines[c]);
        let end = |lines: &[String]| (c + 1..lines.len()).find(|&i| { let t = lines[i].trim(); !t.is_empty() && !t.starts_with('#') && ind(&lines[i]) <= base }).unwrap_or(lines.len());
        let stop = end(&lines);
        let mut offered: Vec<String> = vec![];
        if let Some(e) = (c..stop).find(|&i| lines[i].trim() == "reasoningEfforts:") {
            let d = ind(&lines[e]);
            offered = lines[e + 1..stop].iter().take_while(|l| ind(l) > d).filter_map(|l| l.trim().split(':').next().map(String::from)).filter(|l| EFFORTS.contains(&l.as_str())).collect();
        }
        let field = (c + 1..stop).find(|&i| !lines[i].trim().is_empty() && !lines[i].trim().starts_with('#')).map(|i| ind(&lines[i])).unwrap_or(base + 2);
        let old = (c + 1..stop).find(|&i| ind(&lines[i]) == field && lines[i].trim().starts_with("reasoning:"));
        let was = old.map(|i| lines[i].trim()["reasoning:".len()..].trim().trim_matches(['"', '\'']).to_string());
        let want = match was {
            _ if offered.is_empty() => None,
            Some(w) if w == "off" || offered.contains(&w) => Some(w),
            _ => Some(crate::chat::resolve_reasoning_effort("high", &offered)),
        };
        if let Some(i) = old {
            lines.remove(i);
        }
        if let Some(w) = want {
            lines.insert(old.unwrap_or(c + 1), format!("{}reasoning: {w}", " ".repeat(field)));
        }
        at = end(&lines).max(c + 1);
    }
    let mut out = lines.join("\n");
    if text.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// Body lines of every model listed under `colab-llama: models:` (id -> lines after `- id:`).
pub fn colab_model_blocks(content: &str) -> std::collections::HashMap<String, Vec<String>> {
    let ind = |l: &str| l.len() - l.trim_start().len();
    let lines: Vec<&str> = content.lines().collect();
    let mut out = std::collections::HashMap::new();
    let (mut in_colab, mut colab_indent, mut in_models, mut m_ind) = (false, 0usize, false, 0usize);
    let mut cur: Option<(String, Vec<String>, usize)> = None;
    for line in lines {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == "colab-llama:" || t == "colab:" {
            in_colab = true;
            colab_indent = ind(line);
            continue;
        }
        if in_colab && ind(line) <= colab_indent {
            in_colab = false;
            in_models = false;
        }
        if in_colab && t == "models:" {
            in_models = true;
            m_ind = ind(line);
            continue;
        }
        if in_models && ind(line) <= m_ind {
            in_models = false;
        }
        if !in_models {
            if let Some((id, body, _)) = cur.take() {
                out.insert(id, body);
            }
            continue;
        }
        if t.starts_with("- id:") {
            if let Some((id, body, _)) = cur.take() {
                out.insert(id, body);
            }
            let id = t.trim_start_matches("- id:").trim().trim_matches('"').trim_matches('\'').to_string();
            cur = Some((id, vec![], ind(line)));
        } else if let Some((_, body, _)) = cur.as_mut() {
            body.push(line.to_string());
        }
    }
    if let Some((id, body, _)) = cur.take() {
        out.insert(id, body);
    }
    out
}

/// Rewrites the `colab-llama:` provider of a DSH patch file: new tunnel `baseURL` and a `models:` list with
/// ONE entry, the model running on Colab (so the harness never lists models that are not loaded).
/// Hand-written settings of that model (reasoning, input types) are kept when it was already listed;
/// every other provider and line of the file stays untouched.
pub fn update_dsh_patch_text(content: &str, base_v1: &str, m: &DshColabModel) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let ind = |l: &str| l.len() - l.trim_start().len();
    let max_tokens = if m.ctx_window > 0 { (m.ctx_window / 2).clamp(2048, 16_384) } else { 16_384 };
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    let mut in_colab = false;
    let mut colab_indent = 0usize;
    let mut in_default_model = false;
    let mut def_indent = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let t = line.trim();
        if t == "- id: agent-default-model" {
            in_default_model = true;
            def_indent = ind(line);
            out.push(line.to_string());
            i += 1;
            continue;
        }
        if in_default_model && !t.is_empty() && !t.starts_with('#') && ind(line) <= def_indent && t.starts_with("- ") {
            in_default_model = false;
        }
        if in_default_model && t.starts_with("provider:") {
            out.push(format!("{}provider: colab-llama", &line[..ind(line)]));
            i += 1;
            continue;
        }
        if in_default_model && t.starts_with("model:") {
            out.push(format!("{}model: {}", &line[..ind(line)], m.id));
            i += 1;
            continue;
        }
        if t == "colab-llama:" || t == "colab:" {
            in_colab = true;
            colab_indent = ind(line);
            out.push(line.to_string());
            i += 1;
            continue;
        }
        if in_colab && !t.is_empty() && !t.starts_with('#') && ind(line) <= colab_indent {
            in_colab = false;
        }
        if in_colab && (t.starts_with("baseURL:") || t.starts_with("baseUrl:")) {
            let key = if t.starts_with("baseURL:") { "baseURL" } else { "baseUrl" };
            out.push(format!("{}{key}: {base_v1}", &line[..ind(line)]));
            i += 1;
            continue;
        }
        if in_colab && t == "models:" {
            let m_ind = ind(line);
            out.push(line.to_string());
            i += 1;
            // collect the existing list
            let start = i;
            while i < lines.len() && (lines[i].trim().is_empty() || ind(lines[i]) > m_ind) {
                i += 1;
            }
            let list = &lines[start..i];
            let item_ind = list.iter().find(|l| l.trim().starts_with("- ")).map(|l| ind(l)).unwrap_or(m_ind + 2);
            // the block of the running model, if it was already described
            let mut existing: Vec<String> = Vec::new();
            let mut k = 0;
            while k < list.len() {
                let lt = list[k].trim();
                if ind(list[k]) == item_ind && lt.starts_with("- id:") {
                    let id = lt.trim_start_matches("- id:").trim().trim_matches('"').trim_matches('\'');
                    let mut j = k + 1;
                    while j < list.len() && !(ind(list[j]) == item_ind && list[j].trim().starts_with("- ")) {
                        j += 1;
                    }
                    if id == m.id {
                        existing = list[k + 1..j].iter().map(|x| x.to_string()).collect();
                    }
                    k = j;
                } else {
                    k += 1;
                }
            }
            let pad = " ".repeat(item_ind);
            let fpad = " ".repeat(item_ind + 2);
            out.push(format!("{pad}- id: {}", m.id));
            out.push(format!("{fpad}name: \"{} (Colab)\"", m.name.replace('"', "'")));
            out.push(format!("{fpad}contextWindow: {}", if m.ctx_window > 0 { m.ctx_window } else { 32_768 }));
            out.push(format!("{fpad}maxTokens: {max_tokens}"));
            let mut has_input = false;
            if existing.is_empty() {
                if let Some(r) = m.remembered {
                    existing = r.clone();
                }
            }
            let mut body: Vec<String> = Vec::new();
            for l in &existing {
                let lt = l.trim();
                if ind(l) == item_ind + 2 && (lt.starts_with("name:") || lt.starts_with("contextWindow:") || lt.starts_with("maxTokens:")) {
                    continue;
                }
                if ind(l) == item_ind + 2 && lt.starts_with("input:") {
                    has_input = true;
                }
                body.push(l.to_string());
            }
            if m.vision && !has_input {
                body.push(format!("{fpad}input:"));
                body.push(format!("{fpad}  - text"));
                body.push(format!("{fpad}  - image"));
            }
            out.extend(with_efforts(body, item_ind + 2, m.reasoning));
            continue;
        }
        out.push(line.to_string());
        i += 1;
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') {
        joined.push('\n');
    }
    with_default_effort(&joined)
}


/// One-click install of DeepSeek Harness on Linux (asked by the user from the app): npm package
/// in ~/.local/share/dsh-cli, `dsh` link in ~/.local/bin and a first config that points at Colab.
#[tauri::command]
pub async fn install_deepseek_harness(current_url: Option<String>) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME non impostata".to_string())?;
        let home = std::path::PathBuf::from(home);
        if find_dsh().is_some() {
            resync_harness();
            return Ok("DeepSeek Harness è già installato su questo PC: l'ho collegato al modello su Colab.".into());
        }
        let npm_ok = tokio::process::Command::new("npm").arg("--version").output().await.map(|o| o.status.success()).unwrap_or(false);
        if !npm_ok {
            return Err("Serve Node.js (npm) per installare DeepSeek Harness: installalo dal gestore pacchetti (es. `sudo pacman -S nodejs npm`, `sudo apt install nodejs npm`) e riprova.".into());
        }
        let prefix = home.join(".local/share/dsh-cli");
        std::fs::create_dir_all(&prefix).map_err(|e| e.to_string())?;
        let pkg = prefix.join("package.json");
        if !pkg.exists() {
            let _ = std::fs::write(&pkg, "{\n  \"dependencies\": {}\n}\n");
        }
        let out = tokio::process::Command::new("npm")
            .args(["install", "--no-fund", "--no-audit", "--prefix"])
            .arg(&prefix)
            .arg("@deepseek-ai/dsh@0.2.2-rc.5")
            .output()
            .await
            .map_err(|e| format!("npm non avviato: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("Installazione non riuscita:\n{}", err.chars().rev().take(1200).collect::<String>().chars().rev().collect::<String>()));
        }
        let bin_dir = home.join(".local/bin");
        let _ = std::fs::create_dir_all(&bin_dir);
        let link = bin_dir.join("dsh");
        let target = prefix.join("node_modules/.bin/dsh");
        if !target.exists() {
            return Err("npm ha finito ma il comando dsh non c'è: riprova.".into());
        }
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&target, &link).map_err(|e| format!("Collegamento non creato: {e}"))?;
        let _ = &current_url; // the provider is written by resync / the next launch, keeping DeepSeek's own providers
        resync_harness();
        Ok("DeepSeek Harness installato. Si collega da solo al modello su Colab.".into())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = current_url;
        Err("DeepSeek Harness si installa solo sul PC Linux.".into())
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("desktop_hooks::dsh", |s| { extract_dsh_token_url(s); extract_dsh_token_url(&format!("http://127.0.0.1:3080/?token={s}")); dsh_request_allowed(s, 3081, "k"); dsh_request_allowed(&format!("GET /?daemon=k HTTP/1.1\r\nHost: 127.0.0.1:3081\r\n{s}"), 3081, "k"); owner_of_connection(s, 1, 2); rewrite_dsh_proxy_headers(s, 1, 2, ""); rewrite_dsh_proxy_headers(s, 1, 2, "a=b"); }),
        ("desktop_hooks::harness file", |s| {
            let r = Reasoning::Levels(vec!["low".into(), s.to_string()]);
            for text in [s.to_string(), format!("- id: llm-pi-ai\n  config:\n    providers:\n      colab-llama:\n        models:\n          - id: a\n{s}")] {
                let t = ensure_colab_provider(&text, "http://x/v1", "k");
                update_dsh_patch_text(&t, "http://x/v1", &DshColabModel { id: "a", name: s, ctx_window: 1, vision: true, remembered: None, reasoning: &r });
            }
        }),
    ]
}

#[cfg(test)]
mod colab_provider_tests {
    use super::ensure_colab_provider;
    const URL: &str = "https://x.trycloudflare.com/v1";

    #[test]
    fn adds_provider_next_to_existing_ones() {
        let src = "- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n      deepseek:\n        api: openai-completions\n- id: other\n  config: {}\n";
        let out = ensure_colab_provider(src, URL, "K1");
        assert!(out.contains("      colab-llama:\n        displayName: Google Colab (GPU)"));
        assert!(out.contains("          Authorization: Bearer K1"));
        assert!(out.contains("      deepseek:"));
        assert!(out.contains("- id: other"));
        assert_eq!(ensure_colab_provider(&out, URL, "K1"), out, "second pass changes nothing");
    }

    #[test]
    fn refreshes_key_and_adds_missing_header() {
        let src = "- id: llm-pi-ai\n  config:\n    providers:\n      colab-llama:\n        baseURL: http://old/v1\n        headers:\n          Authorization: Bearer OLD\n";
        assert!(ensure_colab_provider(src, URL, "NEW").contains("Authorization: Bearer NEW"));
        let src = "- id: llm-pi-ai\n  config:\n    providers:\n      colab-llama:\n        baseURL: http://old/v1\n        models: []\n";
        let out = ensure_colab_provider(src, URL, "NEW");
        assert!(out.contains("        headers:\n          Authorization: Bearer NEW"), "{out}");
    }

    #[test]
    fn row_without_providers_and_other_files() {
        let out = ensure_colab_provider("- id: llm-pi-ai\n  name: x\n", URL, "K");
        assert!(out.contains("  config:\n    providers:\n      colab-llama:"), "{out}");
        let other = "- id: agent-default-model\n  config:\n    model: a\n";
        assert_eq!(ensure_colab_provider(other, URL, "K"), other);
    }
}

/// The real DeepSeek Harness of this PC, with its own folder and a small server here: which level does it send?
#[cfg(test)]
mod door_tests {
    use super::*;
    const KEY: &str = "chiave";

    #[test]
    fn only_its_own_pages_pass_the_door_of_the_harness() {
        let ask = |first: &str, headers: &str| dsh_request_allowed(&format!("{first} HTTP/1.1\r\nHost: 127.0.0.1:3081\r\n{}", headers.replace('|', "\r\n")), 3081, KEY);
        let frame = "Sec-Fetch-Site: cross-site|Sec-Fetch-Mode: navigate|Sec-Fetch-Dest: iframe";
        // what the app's own view sends (seen with WebKitGTK 2.54), a browser opened by the user, an older engine
        for (first, headers) in [
            ("GET /?daemon=chiave&t=1", frame),
            ("GET /a.js", "Referer: http://127.0.0.1:3081/?daemon=chiave&t=1|Sec-Fetch-Site: same-origin|Sec-Fetch-Mode: no-cors"),
            ("POST /api", "Origin: http://127.0.0.1:3081|Referer: http://127.0.0.1:3081/chat/1|Sec-Fetch-Site: same-origin|Sec-Fetch-Mode: cors"),
            ("GET /ws", "Upgrade: websocket|Origin: http://127.0.0.1:3081|Sec-Fetch-Site: same-origin|Sec-Fetch-Mode: websocket"),
            ("GET /", "Sec-Fetch-Site: none|Sec-Fetch-Mode: navigate|Sec-Fetch-User: ?1"),
            ("GET /?daemon=chiave", ""),
            ("GET /a.js", "Referer: http://127.0.0.1:3081/chat/1"),
            ("GET /ws", "Upgrade: websocket|Origin: http://127.0.0.1:3081"),
        ] {
            assert!(ask(first, headers), "{first} {headers}");
        }
        // pages of other sites, or of another program on this computer
        for (first, headers) in [
            ("GET /", frame),
            ("GET /?daemon=", frame),
            ("GET /?daemon=chiave2", frame),
            ("GET /?x=daemon=chiave", frame),
            ("POST /?daemon=chiave", "Origin: https://sito.it|Sec-Fetch-Site: cross-site|Sec-Fetch-Mode: cors"),
            ("GET /ws", "Upgrade: websocket|Origin: https://sito.it|Sec-Fetch-Site: cross-site|Sec-Fetch-Mode: websocket"),
            ("GET /ws", "Upgrade: websocket|Origin: https://sito.it"),
            ("GET /ws", "Upgrade: websocket|Origin: http://127.0.0.1:3081.sito.it"),
            ("GET /api", "Origin: null|Sec-Fetch-Site: cross-site"),
            ("GET /api", "Origin: http://127.0.0.1:3081|Origin: https://sito.it|Sec-Fetch-Site: same-origin"),
            ("GET /api", "Sec-Fetch-Site: same-site|Sec-Fetch-Mode: no-cors"),
            ("GET /api", "Origin: http://127.0.0.1:8000|Sec-Fetch-Site: same-site"),
            ("GET /api", "Sec-Fetch-Site: cross-site|Sec-Fetch-Site: same-origin"),
            ("GET /api", "Sec-Fetch-Site: none|Sec-Fetch-Mode: cors"),
            ("GET /api", "Referer: http://127.0.0.1:30810/"),
            ("GET /api", "Referer: https://sito.it/?http://127.0.0.1:3081/"),
            ("GET /api", ""),
        ] {
            assert!(!ask(first, headers), "{first} {headers}");
        }
        // a site whose name leads to this computer
        let named = |host: &str| dsh_request_allowed(&format!("GET /?daemon=chiave HTTP/1.1\r\n{host}Sec-Fetch-Site: same-origin"), 3081, KEY);
        assert!(named("Host: localhost:3081\r\n"));
        for host in ["Host: sito.it:3081\r\n", "Host: 127.0.0.1:3080\r\n", "Host: 127.0.0.1\r\n", "Host: 127.0.0.1:3081\r\nHost: sito.it\r\n", ""] {
            assert!(!named(host), "{host}");
        }
        assert!(!dsh_request_allowed("GET /?daemon= HTTP/1.1\r\nHost: 127.0.0.1:3081", 3081, ""), "without a key there is no key to guess");
    }

    #[test]
    fn the_owner_of_a_connection_is_read_from_the_system() {
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n   0: 0100007F:0C09 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1\n   1: 0100007F:C350 0100007F:0C09 01 00000000:00000000 00:00000000 00000000  1001        0 2 1\n   2: 0000000000000000FFFF00000100007F:C351 0000000000000000FFFF00000100007F:0C09 01 00000000:00000000 00:00000000 00000000  1002        0 3 1\n";
        assert_eq!(owner_of_connection(t, 50000, 3081), Some(1001));
        assert_eq!(owner_of_connection(t, 50001, 3081), Some(1002));
        assert_eq!(owner_of_connection(t, 50002, 3081), None);
        assert_eq!(owner_of_connection(t, 3081, 50000), None, "the other way round is not that one");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_door_signs_in_only_who_may_enter() {
        let up = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_port = up.local_addr().unwrap().port();
        let seen = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let s2 = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut c, _)) = up.accept().await {
                let mut b = vec![0u8; 8192];
                let n = c.read(&mut b).await.unwrap_or(0);
                s2.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).to_string());
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nsegno").await;
            }
        });
        let door = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = door.local_addr().unwrap().port();
        tokio::spawn(dsh_door(door, port, up_port, KEY.into(), Arc::new(RwLock::new("dsh-auth-x=tok".into()))));
        let ask = |request: String| async move {
            let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            c.write_all(request.as_bytes()).await.unwrap();
            let mut t = String::new();
            c.read_to_string(&mut t).await.unwrap();
            t
        };
        let r = ask(format!("GET /?daemon={KEY}&t=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nSec-Fetch-Site: cross-site\r\nSec-Fetch-Mode: navigate\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 200") && r.ends_with("segno"), "{r}");
        {
            let l = seen.lock().unwrap();
            assert!(l[0].contains("Cookie: dsh-auth-x=tok\r\n") && !l[0].contains(KEY), "signed in, and the key stays at the door: {}", l[0]);
        }
        let r = ask(format!("GET /ws HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nOrigin: https://sito.it\r\nSec-Fetch-Site: cross-site\r\n\r\n")).await;
        assert!(r.starts_with("HTTP/1.1 403") && !r.contains("segno"), "{r}");
        assert_eq!(seen.lock().unwrap().len(), 1, "the harness never hears of it");
    }
}

#[cfg(all(test, target_os = "linux"))]
mod live_harness {
    use super::*;

    #[tokio::test]
    #[ignore]
    async fn sends_the_level_of_the_model() {
        let dsh = find_dsh().expect("DeepSeek Harness is installed");
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        let bodies = Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let seen = bodies.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let seen = seen.clone();
                tokio::spawn(async move {
                    let (mut buf, mut tmp) = (Vec::new(), [0u8; 16384]);
                    loop {
                        let n = s.read(&mut tmp).await.unwrap_or(0);
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(h) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            if let Ok(v) = serde_json::from_slice(&buf[h + 4..]) {
                                seen.lock().unwrap().push(v);
                                break;
                            }
                        }
                        if n == 0 {
                            return;
                        }
                    }
                    let c = |d: serde_json::Value, f: serde_json::Value| format!("data: {}\n\n", serde_json::json!({ "id": "1", "object": "chat.completion.chunk", "model": "m", "choices": [{ "index": 0, "delta": d, "finish_reason": f }] }));
                    let body = c(serde_json::json!({ "role": "assistant", "content": "ok" }), serde_json::Value::Null) + &c(serde_json::json!({}), "stop".into()) + "data: [DONE]\n\n";
                    let _ = s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}").as_bytes()).await;
                });
            }
        });
        let levels = Reasoning::Levels(vec!["low".into(), "high".into(), "xhigh".into()]);
        let run = |n: usize, r: Reasoning, chosen: &'static str| {
            let (dsh, base, bodies) = (dsh.clone(), base.clone(), bodies.clone());
            async move {
                let home = std::env::temp_dir().join(format!("daemon-dsh-test-{}-{n}", std::process::id()));
                std::fs::create_dir_all(&home).unwrap();
                let id = format!("model-{n}");
                let t = ensure_colab_provider("- id: llm-pi-ai\n  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n  config:\n    providers:\n", &base, "test");
                let mut t = update_dsh_patch_text(&t, &base, &DshColabModel { id: &id, name: "M", ctx_window: 65536, vision: false, remembered: None, reasoning: &r });
                t.push_str(&format!("- id: agent-default-model\n  name: \"@deepseek-ai/dsh-agent-default-model\"\n  config:\n    provider: colab-llama\n    model: {id}\n{chosen}"));
                std::fs::write(home.join("cordis.patch.yml"), &t).unwrap();
                let cmd = tokio::process::Command::new(dsh).args(["headless", "say ok"]).env("DSH_HOME", &home).current_dir(&home).kill_on_drop(true).stdin(std::process::Stdio::null()).output();
                let out = tokio::time::timeout(std::time::Duration::from_secs(50), cmd).await.expect("it ends").unwrap();
                let _ = std::fs::remove_dir_all(&home);
                let b = bodies.lock().unwrap().iter().find(|b| b["model"] == id.as_str()).cloned();
                b.unwrap_or_else(|| panic!("no request {n}: {}\n{t}", String::from_utf8_lossy(&out.stderr)))
            }
        };
        let (a, b, c, d, e, f) = tokio::join!(
            run(1, levels.clone(), ""),
            run(2, levels.clone(), "    reasoningEffort: low\n"),
            run(3, levels.clone(), "    reasoningEffort: \"off\"\n"),
            run(4, Reasoning::OnOff, ""),
            run(5, Reasoning::OnOff, "    reasoningEffort: \"off\"\n"),
            run(6, Reasoning::Fixed, ""),
        );
        assert_eq!((&a["reasoning_effort"], &b["reasoning_effort"], &c["reasoning_effort"]), (&"high".into(), &"low".into(), &"none".into()));
        assert_eq!((&d["chat_template_kwargs"]["enable_thinking"], &e["chat_template_kwargs"]["enable_thinking"]), (&true.into(), &false.into()));
        assert!(f.get("reasoning_effort").is_none() && f.get("chat_template_kwargs").is_none());
    }
}
