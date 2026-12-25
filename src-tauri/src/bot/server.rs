//! Daemon without a window: the home of the bot on a computer that has no screen and is always on (a small server). The same
//! program started with `--server`: nothing of the interface is loaded, and no port is opened. The user signs in once, with a
//! link and a code; then the bot does its jobs here, and answers what is written on the other devices.
use super::*;
use crate::AppController;
use std::io::{BufRead, IsTerminal, Write};

/// The two languages of the terminal: the app speaks all of them, here there are ten lines.
fn t<'a>(it: &'a str, en: &'a str) -> &'a str {
    let l = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_default();
    if l.starts_with("it") { it } else { en }
}

/// Where the app keeps its things, as Tauri finds it.
fn data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("DAEMON_DATA") { return Some(d.into()); }
    let base = if cfg!(windows) { std::env::var_os("APPDATA").map(PathBuf::from) } else { std::env::var_os("XDG_DATA_HOME").filter(|d| !d.is_empty()).map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share"))) };
    Some(base?.join("com.colabaiserver.rust"))
}

fn ask(what: &str) -> String {
    print!("{what} ");
    let _ = std::io::stdout().flush();
    let mut l = String::new();
    let _ = std::io::stdin().lock().read_line(&mut l);
    l.trim().to_string()
}

/// `--server [--install]`. Returns how the program ends.
pub fn run(args: &[String]) -> i32 {
    let Some(dir) = data_dir() else { eprintln!("HOME?"); return 1 };
    let _ = std::fs::create_dir_all(&dir);
    if args.iter().any(|a| a == "--install") { return install(); }
    // two programs on the same files would write over each other
    let Ok(lock) = std::fs::File::create(dir.join("server.lock")) else { eprintln!("{}: {}", t("Non riesco a scrivere in", "Cannot write in"), dir.display()); return 1 };
    if lock.try_lock().is_err() { eprintln!("{}", t("Daemon è già attivo qui.", "Daemon is already running here.")); return 1; }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a runtime");
    rt.block_on(serve(dir))
}

async fn serve(dir: PathBuf) -> i32 {
    crate::journal::global().set_dir(dir.join("undo"));
    let ctrl = Arc::new(AppController::new(dir.clone()));
    println!("Daemon {} · {}", env!("CARGO_PKG_VERSION"), t("senza finestra", "without a window"));
    // the first time this device is a home for the bot
    let new = !places(&dir).iter().any(|p| p.server && p.id.ends_with(&device(&dir)));
    if !ctrl.auth.is_signed_in().await && !sign_in(&ctrl).await { return 1; }
    println!("{}", t("Prendo le chat e le impostazioni dai tuoi dispositivi…", "Getting chats and settings from your devices…"));
    if let Err(e) = crate::sync::sync_core(&ctrl).await { eprintln!("{e}"); }
    talk::absorb(&dir);
    present(&dir, true);
    phone::ready(&dir);
    // what the others say of the bot (its model, its tasks), before it comes to live here
    if let Some(access) = crate::sync::ready_access(&ctrl).await { let _ = link::meet(&dir, &access).await; }
    on_change(hands::look_there);
    move_in(&dir, new);
    crate::live::start(Arc::clone(&ctrl), None);
    let (c, d) = (Arc::clone(&ctrl), dir.clone());
    tokio::spawn(async move { hands::together(&c, |_| {}).await });
    let c = Arc::clone(&ctrl);
    tokio::spawn(async move { follow_settings(&c).await });
    println!("{}", t("Pronto. Scrivi al bot dal telefono o dal PC.", "Ready. Write to the bot from the phone or the computer."));
    let me = phone::Alone::with(ctrl);
    loop {
        if next_at(&d).is_some_and(|t| t <= chrono::Utc::now().timestamp_millis()) {
            for s in work(&d, &me).await { println!("{} · {}: {}", Local::now().format("%d/%m %H:%M"), s.title, s.line); }
        }
        tokio::time::sleep(Duration::from_secs(if cfg!(debug_assertions) { 2 } else { 15 })).await;
    }
}

async fn sign_in(ctrl: &AppController) -> bool {
    if !std::io::stdin().is_terminal() { eprintln!("{}", t("Non c'è ancora un accesso: avvia «--server» a mano una volta, da un terminale.", "Not signed in yet: start «--server» once by hand, from a terminal.")); return false; }
    println!("\n{}\n\n{}\n", t("Apri questo indirizzo in un browser, su qualunque dispositivo, ed entra con lo stesso account Google delle altre app:", "Open this address in a browser, on any device, and sign in with the Google account of your other apps:"), ctrl.auth.build_auth_url().await);
    for _ in 0..3 {
        let code = tokio::task::spawn_blocking(|| ask(t("Incolla qui il codice che ti mostra:", "Paste here the code it shows:"))).await.unwrap_or_default();
        match ctrl.auth.exchange_auth_code(&code).await { Ok(()) => return true, Err(e) => eprintln!("{e}") }
    }
    false
}

/// The first time the bot comes to live here: that is what this program is for. Later the user decides from the app.
fn move_in(dir: &Path, new: bool) {
    let (s, me) = (settings(dir), device(dir));
    if s.home == me { return; }
    if !new && !s.home.is_empty() {
        println!("{}", t("Il bot vive su un altro dispositivo: per portarlo qui scegli questo server nelle impostazioni del bot.", "The bot lives on another device: to bring it here choose this server in the settings of the bot."));
        return;
    }
    if save_settings(dir, &Settings { home: me, on: true, ..s }).is_ok() { println!("{}", t("Il bot adesso vive qui.", "The bot lives here now.")); }
}

/// Models, keys, memories and permissions come with the big file of the app, like on the other devices.
async fn follow_settings(ctrl: &Arc<AppController>) {
    let mut seen = String::new();
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let Some((token, qp)) = crate::sync::ready_access(ctrl).await else { continue };
        let Ok(l) = crate::sync::find(&token, Some(&qp), &format!("name='{}'", crate::sync::FILE_NAME)).await else { continue };
        let Some(stamp) = l.first().map(|f| f.changed.clone()).filter(|s| *s != seen) else { continue };
        if crate::sync::sync_core(ctrl).await.is_ok() {
            seen = stamp;
            talk::absorb(&ctrl.data_dir);
            phone::ready(&ctrl.data_dir);
        }
    }
}

/// `--server --install`: it starts by itself with the computer, also when nobody has logged in.
fn install() -> i32 {
    if !cfg!(target_os = "linux") { eprintln!("Linux only"); return 1; }
    let (Ok(exe), Some(home)) = (std::env::current_exe(), std::env::var_os("HOME")) else { return 1 };
    let unit = PathBuf::from(home).join(".config/systemd/user/daemon-bot.service");
    let text = format!("[Unit]\nDescription=Daemon, the bot without a window\nAfter=network-online.target\n\n[Service]\nExecStart=\"{}\" --server\nRestart=always\nRestartSec=20\n\n[Install]\nWantedBy=default.target\n", exe.display());
    if unit.parent().map(std::fs::create_dir_all).is_none_or(|r| r.is_err()) || std::fs::write(&unit, text).is_err() { eprintln!("{}: {}", t("Non riesco a scrivere", "Cannot write"), unit.display()); return 1; }
    let run = |c: &str, a: &[&str]| std::process::Command::new(c).args(a).status().is_ok_and(|s| s.success());
    let ok = run("systemctl", &["--user", "daemon-reload"]) && run("systemctl", &["--user", "enable", "--now", "daemon-bot.service"]);
    // it goes on also after the user has logged out
    let stays = run("loginctl", &["enable-linger"]);
    if ok { println!("{}", t("Fatto: Daemon parte da solo con questo computer.", "Done: Daemon starts by itself with this computer.")); } else { eprintln!("{}: {}", t("systemd non lo ha avviato. Il file è", "systemd did not start it. The file is"), unit.display()); }
    if !stays { println!("{}", t("Per tenerlo attivo anche dopo l'uscita: sudo loginctl enable-linger $USER", "To keep it on after you log out: sudo loginctl enable-linger $USER")); }
    i32::from(!ok)
}
