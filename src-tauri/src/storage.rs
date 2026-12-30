//! Crash-safe atomic file persistence (temp + rename + `.bak` fallback) and a lightweight
//! rotating diagnostic logger (`<data_dir>/logs/app.log`, Linux & Android, zero extra deps).

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB before rotating app.log -> app.log.1

static LOG_DIR: OnceLock<PathBuf> = OnceLock::new();
static LOG_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn log_lock() -> &'static Mutex<()> {
    LOG_LOCK.get_or_init(|| Mutex::new(()))
}

fn backup_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

/// Only this user of the computer may read a file (or enter a folder) of the app: keys, sign-ins and chats are in
/// there. On Windows and Android their folder is already private.
pub fn make_private(path: &Path) {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if path.is_dir() { 0o700 } else { 0o600 };
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = path;
}

/// A new file that is private from the first moment.
pub fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(target_os = "linux")]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let f = o.open(path)?;
    make_private(path); // it may have been there already
    Ok(f)
}

/// The app's folder and what older versions left readable in it.
pub fn make_folder_private(dir: &Path) {
    make_private(dir);
    for f in fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())) {
        make_private(&f.path());
    }
}

/// Atomically writes `bytes` to `path` (temp file in same directory + `sync_all` + `rename`),
/// optionally keeping a `.bak` copy of the previous valid file. Both are private.
pub fn atomic_write(path: &Path, bytes: &[u8], keep_backup: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if keep_backup && path.is_file() {
        let bak = backup_path(path);
        let _ = fs::copy(path, &bak);
        make_private(&bak);
    }
    let tmp_name = format!(
        ".{}.tmp.{}.{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    );
    let tmp_path = path.parent().unwrap_or_else(|| Path::new(".")).join(tmp_name);
    {
        let mut f = create_private(&tmp_path)?;
        f.write_all(bytes)?;
        let _ = f.sync_all();
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(())
}

pub fn atomic_write_str(path: &Path, content: &str, keep_backup: bool) -> std::io::Result<()> {
    atomic_write(path, content.as_bytes(), keep_backup)
}

/// Reads a JSON/text file; if missing or invalid JSON, falls back automatically to `<path>.bak`.
pub fn read_json_with_backup<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    if let Ok(s) = fs::read_to_string(path) {
        if let Ok(v) = serde_json::from_str::<T>(&s) {
            return Some(v);
        }
    }
    let bak = backup_path(path);
    if let Ok(s) = fs::read_to_string(&bak) {
        if let Ok(v) = serde_json::from_str::<T>(&s) {
            log_event("WARN", "storage", &format!("Ripristinato {} dal backup .bak", path.display()));
            return Some(v);
        }
    }
    None
}

/// Changes a saved list (preferences, LoRAs, model settings, memory). Every writer goes through here: reading,
/// changing and writing are one step under one lock, so two writers at the same time can't undo each other.
/// `change` must not call this function again. Nothing is written when it fails or leaves the list as it was.
pub fn update_list<R>(path: &Path, change: impl FnOnce(&mut Vec<serde_json::Value>) -> Result<R, String>) -> Result<R, String> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _one_at_a_time = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let before = read_list(path);
    let mut list = before.clone();
    let r = change(&mut list)?;
    if list != before {
        let text = serde_json::to_string(&list).map_err(|e| e.to_string())?;
        atomic_write_str(path, &text, true).map_err(|e| e.to_string())?;
    }
    Ok(r)
}

/// A saved list as it is now (empty when there is none).
pub fn read_list(path: &Path) -> Vec<serde_json::Value> {
    read_json_with_backup(path).unwrap_or_default()
}

/// Initializes `<data_dir>/logs/app.log` and installs a non-intrusive panic logger.
static TELL: OnceLock<std::sync::mpsc::Sender<()>> = OnceLock::new();

/// `tell` runs after every internal error, so the user knows why something stopped.
pub fn on_internal_error(tell: impl Fn() + Send + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    if TELL.set(tx).is_ok() {
        std::thread::spawn(move || while rx.recv().is_ok() { tell(); });
    }
}

pub fn init_logging(data_dir: &Path) {
    let dir = data_dir.join("logs");
    let _ = fs::create_dir_all(&dir);
    if LOG_DIR.set(dir).is_ok() {
        let prev_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            log_event("PANIC", "rust", &format!("{info}"));
            if let Some(tx) = TELL.get() {
                let _ = tx.send(()); // the page is told from another thread: this one may hold any lock
            }
            prev_hook(info);
        }));
        log_event("INFO", "app", &format!("Avvio Prometio v{}", env!("CARGO_PKG_VERSION")));
    }
}

/// A log of its own for a program the app starts, next to app.log.
pub fn log_beside(name: &str) -> PathBuf {
    LOG_DIR.get().cloned().unwrap_or_else(std::env::temp_dir).join(name)
}

pub fn log_file_path() -> Option<PathBuf> {
    LOG_DIR.get().map(|d| d.join("app.log"))
}

/// Appends one timestamped diagnostic line to `<data_dir>/logs/app.log` with automatic rotation.
pub fn log_event(level: &str, tag: &str, msg: &str) {
    let Some(path) = log_file_path() else {
        return;
    };
    let _guard = match log_lock().lock() {
        Ok(g) => g,
        Err(e) => e.into_inner(),
    };
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = path.with_file_name("app.log.1");
            let _ = fs::rename(&path, &rotated);
        }
    }
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let clean = msg.replace('\r', "").replace('\n', " ⏎ ");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{ts}] [{level}] [{tag}] {clean}");
    }
}

/// Reads the tail of `app.log` (up to `max_bytes`, default ~48 KB) for one-click diagnostics.
pub fn read_recent_logs(max_bytes: usize) -> String {
    let Some(path) = log_file_path() else {
        return String::new();
    };
    let Ok(bytes) = fs::read(&path) else {
        return String::new();
    };
    let start = bytes.len().saturating_sub(max_bytes);
    let slice = &bytes[start..];
    let text = String::from_utf8_lossy(slice);
    if start > 0 {
        if let Some(nl) = text.find('\n') {
            return text[nl + 1..].to_string();
        }
    }
    text.into_owned()
}

/// Sends a best-effort native desktop notification on Linux (`notify-send`, non-blocking).
pub fn notify_desktop(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    {
        let t = title.to_string();
        let b = body.replace('&', "&amp;").replace('<', "&lt;"); // the desktop reads marks in it
        // the app icon: the one installed by hand on this PC, else the .deb's theme icon
        let icon = std::env::var("HOME")
            .ok()
            .map(|h| format!("{h}/.local/share/icons/hicolor/256x256/apps/colab-ai-server-rust.png"))
            .filter(|p| std::path::Path::new(p).is_file())
            .unwrap_or_else(|| "colab-ai-server".into());
        std::thread::spawn(move || {
            let _ = std::process::Command::new("notify-send")
                .args(["-a", "Prometio", "-i", &icon, &t, &b])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        });
    }
    #[cfg(windows)]
    {
        // the installer registers the app under its identifier: name and icon come from the Start menu entry
        use tauri_winrt_notification::Toast;
        let _ = Toast::new("com.colabaiserver.rust").title(title).text1(body).show();
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[cfg(target_os = "linux")]
    fn keys_and_chats_are_readable_only_by_their_user() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let set = |p: &Path, m: u32| fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap();
        let d = std::env::temp_dir().join(format!("daemon-privato-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(d.join("logs")).unwrap();
        let p = d.join("prefs.json");
        // as an older version left them
        fs::write(&p, "[1]").unwrap();
        for x in [&d, &d.join("logs")] { set(x, 0o755); }
        set(&p, 0o644);
        make_folder_private(&d);
        assert_eq!((mode(&d), mode(&p)), (0o700, 0o600));
        set(&p, 0o644);
        atomic_write_str(&p, "[2]", true).unwrap();
        assert_eq!((mode(&p), mode(&backup_path(&p))), (0o600, 0o600));
        assert_eq!(read_json_with_backup::<Vec<u8>>(&backup_path(&p)), Some(vec![1]));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn atomic_write_and_backup_recovery_work() {
        let dir = std::env::temp_dir().join(format!("colab_ai_storage_{}", uuid::Uuid::new_v4().simple()));
        let p = dir.join("state.json");
        atomic_write_str(&p, r#"{"ok":1}"#, true).unwrap();
        assert_eq!(read_json_with_backup::<serde_json::Value>(&p), Some(json!({"ok": 1})));
        // Second write creates .bak with {"ok":1}, then simulate corruption of primary file
        atomic_write_str(&p, r#"{"ok":2}"#, true).unwrap();
        fs::write(&p, "{corrupted").unwrap();
        assert_eq!(read_json_with_backup::<serde_json::Value>(&p), Some(json!({"ok": 1})));
        let _ = fs::remove_dir_all(&dir);
    }
}
