//! Optional Tailscale link to the Colab VM, alternative to the Cloudflare quick tunnel.
//! The switch and the auth key live in the synced preferences (`prefs.json`, id "tailscale"),
//! so they follow the user on every PC and Android. Cloudflare always stays as the fallback:
//! a device without Tailscale running simply keeps using the Cloudflare address.
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

static DIR: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn set_dir(data_dir: &std::path::Path) {
    let _ = DIR.set(data_dir.to_path_buf());
}

/// (switched on, auth key)
pub fn settings() -> (bool, String) {
    let Some(dir) = DIR.get() else { return (false, String::new()) };
    let prefs: Vec<Value> = std::fs::read_to_string(dir.join("prefs.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let Some(p) = prefs.iter().find(|p| p.get("id").and_then(|v| v.as_str()) == Some("tailscale")) else {
        return (false, String::new());
    };
    let key = p.get("key").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let on = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    (on, key) // the key is optional: without it the user approves each GPU with one click
}

pub fn enabled() -> bool {
    settings().0
}

/// Adds TS_AUTHKEY / TS_HOSTNAME for the VM scripts when Tailscale is switched on.
pub fn add_env(env: &mut HashMap<String, String>, accelerator: &str) {
    let (on, key) = settings();
    if !on {
        return;
    }
    env.insert("TS_ENABLED".into(), "1".into());
    if !key.is_empty() {
        env.insert("TS_AUTHKEY".into(), key);
    }
    let acc: String = accelerator
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    env.insert("TS_HOSTNAME".into(), if acc.is_empty() { "colab-gpu".into() } else { format!("colab-{acc}") });
}

/// Tailscale addresses are in 100.64.0.0/10 (CGNAT range).
pub fn is_ts(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let host = rest.split([':', '/']).next().unwrap_or("");
    let oct: Vec<u8> = host.split('.').filter_map(|o| o.parse().ok()).collect();
    oct.len() == 4 && oct[0] == 100 && (64..128).contains(&oct[1])
}

/// Can THIS device reach the address? (false when Tailscale is off/not installed here)
pub async fn reachable(url: &str, is_llm: bool) -> bool {
    static PROBE_HTTP: std::sync::OnceLock<Option<reqwest::Client>> = std::sync::OnceLock::new();
    let probe = format!("{}{}", url.trim_end_matches('/'), if is_llm { "/health" } else { "/" });
    let Some(client) = PROBE_HTTP.get_or_init(|| {
        crate::http_client_builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(5))
            .build()
            .ok()
    }) else {
        return false;
    };
    matches!(client.get(&probe).send().await, Ok(r) if r.status().as_u16() < 500)
}

/// This device is not in the private network now: its way to a Tailscale address does not start from one. Nothing is sent, the
/// system only says which of its addresses it would use. (On some mobile networks every address looks like one of Tailscale:
/// there nothing can be said.)
pub fn surely_off() -> bool {
    let from = |to: &str| std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| { s.connect(to)?; s.local_addr() }).ok().map(|a| a.ip());
    match from("100.100.100.100:53") {
        Some(std::net::IpAddr::V4(a)) => !(a.octets()[0] == 100 && (64..128).contains(&a.octets()[1])),
        _ => true,
    }
}

/// Right after the start: the first contact between two devices takes seconds (it begins through a relay, on the
/// other side of the world for some GPUs), so one missed answer is not a "no".
pub async fn reachable_at_start(url: &str, is_llm: bool) -> bool {
    if !enabled() || url.is_empty() {
        return false;
    }
    answers_within(url, is_llm, Duration::from_secs(15)).await
}

async fn answers_within(url: &str, is_llm: bool, limit: Duration) -> bool {
    let t0 = std::time::Instant::now();
    loop {
        if reachable(url, is_llm).await {
            return true;
        }
        if t0.elapsed() >= limit {
            return false;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Picks the address this device should use: Tailscale when switched on and reachable from
/// here, otherwise the Cloudflare one (which may be empty).
pub async fn pick(cf_url: &str, ts_url: &str, is_llm: bool) -> String {
    if enabled() && !ts_url.is_empty() && reachable(ts_url, is_llm).await {
        return ts_url.to_string();
    }
    cf_url.to_string()
}

/// The VM (without an auth key) asks the user to approve it: the app shows a window with the link, once per URL.
/// Returns true the first time a URL is seen.
pub fn ask_login(app: &tauri::AppHandle, url: &str) -> bool {
    use tauri::Emitter;
    first_time(url) && app.emit("access-request", serde_json::json!({ "kind": "tailscale", "url": url.trim() })).is_ok()
}

fn first_time(url: &str) -> bool {
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let url = url.trim();
    if !url.starts_with("https://login.tailscale.com/") {
        return false;
    }
    {
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        if seen.iter().any(|u| u == url) {
            return false;
        }
        seen.push(url.to_string());
    }
    true
}

/// The user is connecting this very device: the page opens right away.
fn open_login(app: &tauri::AppHandle, url: &str) -> bool {
    use tauri_plugin_opener::OpenerExt;
    let new = first_time(url);
    if new {
        let _ = app.opener().open_url(url.trim(), None::<&str>);
    }
    new
}

pub fn label(url: &str) -> &'static str {
    if is_ts(url) {
        " · Tailscale"
    } else {
        ""
    }
}

fn tailscale_bin() -> Option<std::path::PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for d in ["/usr/bin", "/usr/local/bin", "/usr/sbin", "/bin", "/snap/bin", "/opt/tailscale"] {
        dirs.push(d.into());
    }
    dirs.push(std::path::Path::new(&home).join(".local/bin"));
    for k in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(d) = std::env::var_os(k) {
            dirs.push(std::path::Path::new(&d).join("Tailscale"));
        }
    }
    dirs.into_iter().map(|d| d.join(if cfg!(windows) { "tailscale.exe" } else { "tailscale" })).find(|p| p.is_file())
}

/// Tailscale on THIS device (Linux and Windows: `tailscale status --json`; Android: the official app is a VPN
/// the app cannot inspect, the UI just explains what to do).
#[tauri::command]
pub async fn tailscale_local_status() -> Value {
    if cfg!(target_os = "android") {
        return serde_json::json!({ "platform": "android" });
    }
    const PLATFORM: &str = if cfg!(windows) { "windows" } else { "linux" };
    let Some(bin) = tailscale_bin() else {
        return serde_json::json!({ "platform": PLATFORM, "installed": false });
    };
    let mut cmd = tokio::process::Command::new(&bin);
    #[cfg(windows)]
    cmd.creation_flags(crate::CREATE_NO_WINDOW);
    let out = tokio::time::timeout(
        Duration::from_secs(6),
        cmd.args(["status", "--json"]).output(),
    )
    .await;
    let j: Value = match out {
        Ok(Ok(o)) => serde_json::from_slice(&o.stdout).unwrap_or(Value::Null),
        _ => Value::Null,
    };
    let state = j.get("BackendState").and_then(|v| v.as_str()).unwrap_or("Stopped");
    let me = j.get("Self").cloned().unwrap_or(Value::Null);
    let ip = me
        .get("TailscaleIPs")
        .and_then(|v| v.as_array())
        .and_then(|a| a.iter().filter_map(|x| x.as_str()).find(|x| x.contains('.')))
        .unwrap_or("")
        .to_string();
    let online = state == "Running" && !ip.is_empty();
    let peers = j.get("Peer").and_then(|p| p.as_object()).map(|p| p.len()).unwrap_or(0);
    serde_json::json!({ "platform": PLATFORM, "installed": true, "state": state, "online": online, "ip": ip, "peers": peers })
}

/// The Server-tab button on Linux: installs Tailscale if missing (system password asked by the
/// desktop's own pkexec window), starts it and connects this PC (the login page opens in the browser).
#[tauri::command]
pub async fn tailscale_local_setup(app: tauri::AppHandle) -> Result<Value, String> {
    use tauri::Emitter;
    use tokio::io::AsyncBufReadExt;
    if cfg!(target_os = "android") {
        return Err("Su Android installa l'app Tailscale dal Play Store e accedi.".into());
    }
    let say = |m: &str| {
        let _ = app.emit("ts-setup", m.to_string());
    };
    let st = tailscale_local_status().await;
    if st.get("online").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(st);
    }
    let user = std::env::var("USER").unwrap_or_default();
    let user = if user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') { user } else { String::new() };
    let installed = st.get("installed").and_then(|v| v.as_bool()) == Some(true);
    let install = if installed {
        String::new()
    } else if std::path::Path::new("/usr/bin/pacman").exists() {
        "pacman -S --noconfirm --needed tailscale && ".into()
    } else {
        // official installer: picks the right package for apt/dnf/zypper/...
        "curl -fsSL https://tailscale.com/install.sh | sh && ".into()
    };
    let operator = if user.is_empty() { String::new() } else { format!("tailscale set --operator={user} >/dev/null 2>&1; ") };
    let script = format!("{install}systemctl enable --now tailscaled && sleep 2 && {operator}tailscale up 2>&1");
    say(if cfg!(windows) {
        "Collego questo PC a Tailscale: accedi nella pagina che si apre."
    } else if installed {
        "Collego questo PC a Tailscale: inserisci la password nella finestra di sistema, poi accedi nella pagina che si apre."
    } else {
        "Installo Tailscale: inserisci la password nella finestra di sistema (1-2 minuti), poi accedi nella pagina che si apre."
    });
    #[cfg(windows)]
    let mut cmd = {
        // the official Windows app does the work: here only the sign-in (its page opens in the browser)
        let _ = &script;
        let Some(bin) = tailscale_bin() else {
            use tauri_plugin_opener::OpenerExt;
            let _ = app.opener().open_url("https://tailscale.com/download/windows", None::<&str>);
            return Err("Installa Tailscale dalla pagina appena aperta, poi torna qui e premi di nuovo.".into());
        };
        let mut c = tokio::process::Command::new(bin);
        c.arg("up").creation_flags(crate::CREATE_NO_WINDOW);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = tokio::process::Command::new("pkexec");
        c.args(["sh", "-c", &script]);
        c
    };
    let mut child = cmd
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| if cfg!(windows) { format!("Non riesco ad avviare Tailscale ({e}).") } else { format!("Non riesco ad avviare pkexec ({e}). Installa Tailscale a mano: sudo pacman -S tailscale") })?;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
    let mut err_lines = tokio::io::BufReader::new(child.stderr.take().unwrap()).lines();
    let mut tail: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
    let mut out_open = true;
    let mut err_open = true;
    while out_open || err_open {
        let line = tokio::select! {
            l = lines.next_line(), if out_open => match l { Ok(Some(l)) => l, _ => { out_open = false; continue; } },
            l = err_lines.next_line(), if err_open => match l { Ok(Some(l)) => l, _ => { err_open = false; continue; } },
            _ = tokio::time::sleep_until(deadline) => { let _ = child.kill().await; return Err("Tempo scaduto: l'accesso a Tailscale non è stato completato.".into()); }
        };
        if let Some(pos) = line.find("https://login.tailscale.com/") {
            let url: String = line[pos..].split_whitespace().next().unwrap_or("").to_string();
            if open_login(&app, &url) {
                say("Accedi a Tailscale nella pagina appena aperta nel browser.");
            }
        }
        tail.push(line);
        if tail.len() > 6 {
            tail.remove(0);
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let st = tailscale_local_status().await;
    if st.get("online").and_then(|v| v.as_bool()) == Some(true) {
        say("Tailscale collegato su questo PC.");
        return Ok(st);
    }
    Err(match status.code() {
        Some(126) | Some(127) => "Operazione annullata: password non inserita.".into(),
        _ => format!("Tailscale non si è collegato. {}", tail.join(" ").chars().take(300).collect::<String>()),
    })
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("tailscale::is_ts", |s| { is_ts(s); is_ts(&format!("http://100.{s}")); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_tailscale_addresses() {
        assert!(is_ts("http://100.101.102.103:11435"));
        assert!(is_ts("http://100.64.0.1:7860/"));
        assert!(!is_ts("http://100.200.0.1:7860")); // outside 100.64/10
        assert!(!is_ts("https://abc.trycloudflare.com"));
        assert!(!is_ts("http://192.168.1.2:11435"));
        assert!(!is_ts(""));
    }

    #[tokio::test]
    async fn a_slow_first_contact_is_waited_for() {
        // the port answers only after a while, like a GPU that has just joined the network
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{port}");
        assert!(!answers_within(&url, true, Duration::ZERO).await);
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let l = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
            while let Ok((mut s, _)) = l.accept().await {
                let _ = s.read(&mut [0u8; 1024]).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
            }
        });
        assert!(answers_within(&url, true, Duration::from_secs(10)).await);
    }

    #[test]
    fn hostname_is_safe() {
        let dir = std::env::temp_dir().join(format!("ts_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("prefs.json"), r#"[{"id":"tailscale","enabled":true,"key":"tskey-auth-x"}]"#).unwrap();
        set_dir(&dir);
        let mut env = HashMap::new();
        add_env(&mut env, "A100 40GB");
        assert_eq!(env.get("TS_HOSTNAME").map(|s| s.as_str()), Some("colab-a100-40gb"));
        assert!(env.contains_key("TS_AUTHKEY"));
    }
}
