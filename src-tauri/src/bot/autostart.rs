//! A computer where the bot lives can start it by itself when the user logs in: the app opens without its window. It is a
//! choice of the user, off at the beginning, and it is taken away from the same switch.
use super::*;

/// The app is started by the system, and not by the user: no window.
pub const HIDDEN: &str = "--hidden";

pub fn hidden(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|a| a == HIDDEN)
}

/// Where desktops look for what to start (freedesktop.org). A test has a place of its own.
#[cfg(target_os = "linux")]
fn entry(dir: &Path) -> Option<PathBuf> {
    if dir.starts_with(std::env::temp_dir()) { return Some(dir.join("autostart/daemon-bot.desktop")); }
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(config.join("autostart/daemon-bot.desktop"))
}

#[cfg(target_os = "linux")]
pub fn is_on(dir: &Path) -> bool {
    entry(dir).is_some_and(|p| p.is_file())
}

#[cfg(target_os = "linux")]
pub fn set(dir: &Path, on: bool) -> Result<(), String> {
    let p = entry(dir).ok_or("Non trovo la cartella delle impostazioni.")?;
    if !on { return match std::fs::remove_file(&p) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()), _ => Ok(()) }; }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // the characters that have a meaning inside the quotes
    let exe = exe.to_string_lossy().chars().flat_map(|c| if matches!(c, '"' | '`' | '$' | '\\') { vec!['\\', c] } else { vec![c] }).collect::<String>();
    std::fs::create_dir_all(p.parent().ok_or("cartella")?).map_err(|e| e.to_string())?;
    std::fs::write(&p, format!("[Desktop Entry]\nType=Application\nName=Prometio\nComment=The bot, without a window\nExec=\"{exe}\" {HIDDEN}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n")).map_err(|e| e.to_string())
}

/// On Windows it is a line of the registry of the user.
#[cfg(windows)]
fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("reg.exe").args(args).creation_flags(NO_WINDOW).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}
#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
pub fn is_on(dir: &Path) -> bool {
    !dir.starts_with(std::env::temp_dir()) && reg(&["query", RUN_KEY, "/v", "DaemonBot"])
}

#[cfg(windows)]
pub fn set(dir: &Path, on: bool) -> Result<(), String> {
    if dir.starts_with(std::env::temp_dir()) { return Ok(()); }
    if !on { let _ = reg(&["delete", RUN_KEY, "/v", "DaemonBot", "/f"]); return Ok(()); }
    let line = format!("\"{}\" {HIDDEN}", std::env::current_exe().map_err(|e| e.to_string())?.display());
    if reg(&["add", RUN_KEY, "/v", "DaemonBot", "/t", "REG_SZ", "/d", &line, "/f"]) { Ok(()) } else { Err("Windows non lo ha permesso.".into()) }
}

#[cfg(target_os = "android")]
pub fn is_on(_: &Path) -> bool { false }
#[cfg(target_os = "android")]
pub fn set(_: &Path, _: bool) -> Result<(), String> { Ok(()) }

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn it_starts_with_the_computer_and_stops() {
        let dir = std::env::temp_dir().join(format!("daemon-auto-{}", uuid::Uuid::new_v4().simple()));
        assert!(!is_on(&dir));
        set(&dir, true).unwrap();
        let t = std::fs::read_to_string(entry(&dir).unwrap()).unwrap();
        assert!(is_on(&dir) && t.contains("\" --hidden\n") && t.starts_with("[Desktop Entry]\n"), "{t}");
        set(&dir, false).unwrap();
        set(&dir, false).unwrap();
        assert!(!is_on(&dir) && hidden(["x".into(), "--hidden".into()]) && !hidden(["--server".into()]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
