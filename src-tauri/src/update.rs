//! New versions of the app. They are looked for on its page of downloads on GitHub and said to the user, who decides: then the
//! app downloads the one for this device and puts it in its own place. Nothing is installed by itself.
//!
//! What is downloaded will run with all the rights of the user, so where it comes from is not enough. The notes of a version
//! carry, out of sight, the list of its files with their prints (sha256), signed with the key of the app: the one of the APK,
//! that is on no server. Who took the place of GitHub, or of the account, could not write a list that this app believes. A
//! version without a good list is only announced, with the way to its page.
use crate::AppController;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, State};

const LATEST: &str = "https://api.github.com/repos/SickoZack/prometio/releases/latest";
/// Where the files are: the rest of the address is made with what is signed, not with what the answer says.
const FILES: &str = "https://github.com/SickoZack/prometio/releases/download";
const PAGE: &str = "https://github.com/SickoZack/prometio/releases/latest";
/// The public half of the key (github-release.sh signs with the other one).
const KEY: &[u8] = include_bytes!("../assets/update-key.der");
const OPENS: &str = "<!-- daemon-update";
const EVERY: i64 = 6 * 3_600_000;
const BIGGEST: u64 = 400 << 20;

/// Only in the self-test: a pretend page of downloads, and the key of who made it.
pub(crate) fn pretend(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|_| std::env::var_os("COLAB_AB_SELFTEST").is_some())
}

/// What there is, newer than this app.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Found {
    version: String,
    /// The file for this device, when the app can install it by itself; "" = only the page.
    file: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Seen { checked: i64, found: Option<Found> }

#[derive(Default)]
struct Work { stage: &'static str, got: u64, error: String }

static WORK: Mutex<Work> = Mutex::new(Work { stage: "", got: 0, error: String::new() });
static STOP: AtomicBool = AtomicBool::new(false);

/// How a new version takes the place of this one.
#[derive(Debug, PartialEq)]
enum Way {
    /// Android: it goes among the downloads, where the user opens it. The system wants the same signature.
    Apk,
    /// Windows: its installer, that closes the app and opens it again.
    Setup,
    /// Debian and Ubuntu: the program of the system for the packages.
    Deb,
    /// Linux, a program in a folder of the user: the new one takes its name.
    Swap(PathBuf),
    /// Installed by something else.
    None,
}

fn way() -> Way {
    if cfg!(target_os = "android") { return Way::Apk; }
    if cfg!(windows) { return Way::Setup; }
    if let Some(p) = pretend("COLAB_AB_UPDATE_EXE") { return Way::Swap(p.into()); }
    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else { return Way::None };
    way_of(&exe, Path::new("/var/lib/dpkg/status").is_file())
}

fn way_of(exe: &Path, debian: bool) -> Way {
    if !cfg!(target_arch = "x86_64") || std::env::var_os("APPIMAGE").is_some() || std::env::var_os("FLATPAK_ID").is_some() { return Way::None; }
    if ["/usr", "/opt", "/nix"].iter().any(|d| exe.starts_with(d)) { return if debian { Way::Deb } else { Way::None }; }
    // can something be written beside it?
    let probe = exe.with_file_name(format!(".daemon-{}", std::process::id()));
    let ok = std::fs::File::create(&probe).is_ok();
    let _ = std::fs::remove_file(&probe);
    if ok { Way::Swap(exe.to_path_buf()) } else { Way::None }
}

fn ending(w: &Way) -> &'static str {
    match w { Way::Apk => "-android.apk", Way::Setup => "-windows-setup.exe", Way::Deb => "-linux.deb", Way::Swap(_) => "-linux", Way::None => "" }
}

fn numbers(v: &str) -> Option<Vec<u64>> {
    let l: Option<Vec<u64>> = v.trim().trim_start_matches('v').split('.').map(|n| n.parse().ok()).collect();
    l.filter(|l| (2..=4).contains(&l.len()))
}
fn newer(a: &str, b: &str) -> bool { matches!((numbers(a), numbers(b)), (Some(a), Some(b)) if a > b) }

/// The list of the files hidden in the notes, if it is the app's own: `<!-- daemon-update`, a line of JSON, its signature, `-->`.
fn list_in(notes: &str, key: &[u8]) -> Option<Value> {
    let mut l = notes.split(OPENS).nth(1)?.split("-->").next()?.lines().map(str::trim).filter(|l| !l.is_empty());
    let (list, sign) = (l.next()?, STANDARD.decode(l.next()?).ok()?);
    ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PKCS1_2048_8192_SHA256, key).verify(list.as_bytes(), &sign).ok()?;
    serde_json::from_str(list).ok()
}

/// What the page of the downloads says, for a device like this one. None = nothing newer.
fn read(release: &Value, key: &[u8], mine: &str, end: &str) -> Option<Found> {
    let version = release["tag_name"].as_str()?.trim_start_matches('v').to_string();
    if !newer(&version, mine) || release["draft"] == true || release["prerelease"] == true { return None; }
    let bare = Found { version: version.clone(), ..Default::default() };
    let whole = || {
        let list = list_in(release["body"].as_str()?, key)?;
        // an old list, good in its time, would bring back an old version
        if list["version"] != version.as_str() || end.is_empty() { return None; }
        let (file, about) = list["files"].as_object()?.iter().find(|(n, _)| n.ends_with(end) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)))?;
        release["assets"].as_array()?.iter().find(|a| a["name"] == file.as_str())?; // it has been put there
        let (sha256, size) = (about["sha256"].as_str().filter(|s| s.len() == 64)?, about["size"].as_u64().filter(|n| (1..=BIGGEST).contains(n))?);
        Some(Found { file: file.clone(), size, sha256: sha256.to_lowercase(), ..bare.clone() })
    };
    Some(whole().unwrap_or(bare.clone()))
}

fn mine() -> String { pretend("COLAB_AB_VERSION").unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()) }
fn key() -> Vec<u8> { pretend("COLAB_AB_UPDATE_KEY").and_then(|p| std::fs::read(p).ok()).unwrap_or_else(|| KEY.to_vec()) }
fn seen_path(dir: &Path) -> PathBuf { dir.join("update.json") }
fn seen(dir: &Path) -> Seen {
    let mut s: Seen = crate::storage::read_json_with_backup(&seen_path(dir)).unwrap_or_default();
    s.found = s.found.filter(|f| newer(&f.version, &mine())); // it was installed in the meantime
    s
}
/// Does the user want to be told? One choice for all the devices.
fn wanted() -> bool { !crate::providers::read_prefs().iter().any(|p| p["id"] == "updates" && p["on"] == false) }

fn view(dir: &Path) -> Value {
    let (s, w, way) = (seen(dir), WORK.lock().unwrap_or_else(|e| e.into_inner()), way());
    json!({ "current": mine(), "on": wanted(), "checked": s.checked, "page": PAGE,
        "found": s.found.as_ref().map(|f| json!({ "version": f.version, "size": f.size, "here": !f.file.is_empty() })),
        "stage": w.stage, "got": w.got, "error": w.error,
        "way": match way { Way::Apk => "apk", Way::Setup => "setup", Way::Deb => "deb", Way::Swap(_) => "swap", Way::None => "" } })
}

fn now(stage: &'static str, got: u64, error: &str) {
    *WORK.lock().unwrap_or_else(|e| e.into_inner()) = Work { stage, got, error: error.into() };
}

fn client() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    CLIENT
        .get_or_init(|| crate::http_client_builder().user_agent("Daemon").connect_timeout(Duration::from_secs(15)).read_timeout(Duration::from_secs(40)).build().map_err(|e| e.to_string()))
        .clone()
}

/// At the start of the app. What was downloaded for a version that is this one now is not needed any more.
#[tauri::command]
pub async fn update_state(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let dir = &ctrl.data_dir;
    if seen(dir).found.is_none() && WORK.lock().unwrap_or_else(|e| e.into_inner()).stage.is_empty() { let _ = std::fs::remove_dir_all(waits_in(&app, dir)); }
    Ok(view(dir))
}

/// Looks for a newer version: by itself every few hours, or now if the user asks.
#[tauri::command]
pub async fn update_check(force: bool, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let dir = &ctrl.data_dir;
    let old = seen(dir);
    let t = chrono::Utc::now().timestamp_millis();
    let busy = !matches!(WORK.lock().unwrap_or_else(|e| e.into_inner()).stage, "" | "error");
    if busy || (!force && (!wanted() || (0..EVERY).contains(&(t - old.checked)))) { return Ok(view(dir)); }
    let r = client()?.get(pretend("COLAB_AB_RELEASES").as_deref().unwrap_or(LATEST)).header("Accept", "application/vnd.github+json").timeout(Duration::from_secs(25)).send().await;
    let release: Value = match r {
        Ok(r) if r.status().is_success() => r.json().await.map_err(|_| "GitHub ha risposto in un modo che non capisco: riprova più tardi.")?,
        Ok(r) if r.status().as_u16() == 404 => json!({}), // no version published
        Ok(r) => return Err(format!("GitHub non risponde ora ({}): riprova più tardi.", r.status().as_u16())),
        Err(_) => return Err("Non riesco a collegarmi a GitHub: controlla la connessione.".into()),
    };
    let found = read(&release, &key(), &mine(), ending(&way()));
    now("", 0, "");
    let _ = crate::storage::atomic_write(&seen_path(dir), &serde_json::to_vec(&Seen { checked: t, found }).unwrap_or_default(), true);
    Ok(view(dir))
}

/// Where the file waits: on Android where MainActivity.kt takes it from.
fn waits_in(app: &AppHandle, dir: &Path) -> PathBuf {
    use tauri::Manager;
    let base = if cfg!(target_os = "android") { app.path().app_cache_dir().ok() } else { None };
    base.unwrap_or_else(|| dir.to_path_buf()).join("update")
}

fn print_of(data: &[u8]) -> String { Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect() }

/// The bytes of a file, only if they are the ones that were signed.
fn whole(file: &Path, f: &Found) -> Result<Vec<u8>, String> {
    let data = std::fs::read(file).map_err(|_| "Il file scaricato non c'è più: scaricalo di nuovo.".to_string())?;
    if data.len() as u64 != f.size || print_of(&data) != f.sha256 {
        let _ = std::fs::remove_file(file);
        return Err("Il file scaricato non è quello originale: non lo installo. Riprova, o scaricalo dalla pagina di GitHub.".into());
    }
    Ok(data)
}

/// Downloads it, going on from where it was if the connection falls.
async fn fetch(f: &Found, to: &Path, mut told: impl FnMut(u64)) -> Result<(), String> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    const LOST: &str = "La connessione è caduta: riprova.";
    let lost = |_| LOST.to_string();
    let part = to.with_extension("part");
    let mut out = tokio::fs::File::create(&part).await.map_err(|e| format!("Non posso salvare il file: {e}"))?;
    let from = format!("{}/v{}/{}", pretend("COLAB_AB_RELEASES").map(|r| format!("{r}/download")).unwrap_or_else(|| FILES.into()), f.version, f.file);
    let (web, mut got, mut tries) = (client()?, 0u64, 0);
    loop {
        let mut r = web.get(&from);
        if got > 0 { r = r.header("Range", format!("bytes={got}-")); }
        let more = async {
            let r = r.send().await.map_err(lost)?;
            if !r.status().is_success() { return Err(format!("GitHub non mi dà il file ({}): riprova più tardi.", r.status().as_u16())); }
            if got > 0 && r.status().as_u16() != 206 { // it starts again from the beginning
                out.set_len(0).await.map_err(|e| e.to_string())?;
                use tokio::io::AsyncSeekExt;
                out.seek(std::io::SeekFrom::Start(0)).await.map_err(|e| e.to_string())?;
                got = 0;
            }
            let mut s = r.bytes_stream();
            while let Some(b) = s.next().await {
                if STOP.load(Ordering::SeqCst) { return Err(String::new()); }
                let b = b.map_err(lost)?;
                got += b.len() as u64;
                if got > f.size { return Err("Il file su GitHub non è quello che mi aspettavo: non lo scarico.".into()); }
                out.write_all(&b).await.map_err(|e| format!("Non posso salvare il file: {e}"))?;
                told(got);
            }
            Ok(())
        }.await;
        if STOP.load(Ordering::SeqCst) { let _ = tokio::fs::remove_file(&part).await; return Err(String::new()); }
        match more {
            Ok(()) if got == f.size => break,
            Err(e) if tries >= 4 || e != LOST => { let _ = tokio::fs::remove_file(&part).await; return Err(e); }
            _ if tries >= 4 => { let _ = tokio::fs::remove_file(&part).await; return Err(LOST.into()); }
            _ => { tries += 1; tokio::time::sleep(Duration::from_secs(tries)).await; }
        }
    }
    out.sync_all().await.map_err(|e| e.to_string())?;
    drop(out);
    tokio::fs::rename(&part, to).await.map_err(|e| format!("Non posso salvare il file: {e}"))
}

/// "Aggiorna": downloads the file for this device and checks it. Linux in a folder of the user: puts it in place too.
#[tauri::command]
pub async fn update_download(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let dir = ctrl.data_dir.clone();
    let f = seen(&dir).found.filter(|f| !f.file.is_empty()).ok_or("Non c'è un aggiornamento da scaricare.")?;
    {
        let mut w = WORK.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(w.stage, "downloading" | "ready" | "installed") { drop(w); return Ok(view(&dir)); }
        *w = Work { stage: "downloading", got: 0, error: String::new() };
    }
    STOP.store(false, Ordering::SeqCst);
    let _ = app.emit("update", view(&dir));
    let place = waits_in(&app, &dir);
    let r = async {
        let to = place.join(&f.file);
        // downloaded before, and not installed then
        let (g, p) = (f.clone(), to.clone());
        if !matches!(way(), Way::Swap(_)) && to.is_file() && tokio::task::spawn_blocking(move || whole(&p, &g).is_ok()).await.unwrap_or(false) { return Ok("ready"); }
        let _ = std::fs::remove_dir_all(&place); // one of another version
        std::fs::create_dir_all(&place).map_err(|e| format!("Non posso salvare il file: {e}"))?;
        let mut last = std::time::Instant::now();
        fetch(&f, &to, |got| {
            WORK.lock().unwrap_or_else(|e| e.into_inner()).got = got;
            if last.elapsed() > Duration::from_millis(120) { last = std::time::Instant::now(); let _ = app.emit("update", view(&dir)); }
        }).await?;
        let (g, data) = (f.clone(), to.clone());
        let data = tokio::task::spawn_blocking(move || whole(&data, &g)).await.map_err(|e| e.to_string())??;
        if let Way::Swap(exe) = way() {
            swap(&data, &exe)?;
            let _ = std::fs::remove_dir_all(&place);
            return Ok("installed");
        }
        Ok::<_, String>("ready")
    }.await;
    match r {
        Ok(stage) => now(stage, f.size, ""),
        Err(e) if e.is_empty() => now("", 0, ""), // stopped by the user
        Err(e) => now("error", 0, &e),
    }
    let v = view(&dir);
    let _ = app.emit("update", v.clone());
    Ok(v)
}

#[tauri::command]
pub fn update_stop() { STOP.store(true, Ordering::SeqCst); }

/// The new program takes the name of the old one, that goes on working until it is closed. Never half of it.
fn swap(data: &[u8], exe: &Path) -> Result<(), String> {
    use std::io::Write;
    let no = |e: std::io::Error| format!("Non posso sostituire il programma: {e}. Scaricalo dalla pagina di GitHub.");
    let new = exe.with_file_name(format!("{}.new", exe.file_name().unwrap_or_default().to_string_lossy()));
    let _ = std::fs::remove_file(&new);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true); // not through a link that was left there
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o755);
    let r = o.open(&new).and_then(|mut f| { f.write_all(data)?; f.sync_all() }).and_then(|_| std::fs::rename(&new, exe));
    if r.is_err() { let _ = std::fs::remove_file(&new); }
    r.map_err(no)
}

/// "Installa" or "Riavvia". Android: the path of the file, checked once more, for the page that puts it among the downloads.
#[tauri::command]
pub async fn update_install(app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    let dir = ctrl.data_dir.clone();
    let stage = WORK.lock().unwrap_or_else(|e| e.into_inner()).stage;
    if let (Way::Swap(exe), "installed") = (way(), stage) {
        if pretend("COLAB_AB_UPDATE_EXE").is_some() { return Ok(format!("riavvio {}", exe.display())); }
        start(std::process::Command::new(&exe).env("DAEMON_AFTER", std::process::id().to_string()))?;
        app.exit(0);
        return Ok(String::new());
    }
    let f = seen(&dir).found.filter(|_| stage == "ready").ok_or("Scarica prima l'aggiornamento.")?;
    let file = waits_in(&app, &dir).join(&f.file);
    // Windows: nobody can change it between the check and the start
    #[cfg(windows)]
    let _held = { use std::os::windows::fs::OpenOptionsExt; std::fs::OpenOptions::new().read(true).share_mode(1).open(&file).map_err(|e| e.to_string())? };
    let (g, p) = (f.clone(), file.clone());
    let verified = match tokio::task::spawn_blocking(move || whole(&p, &g)).await.map_err(|e| e.to_string())? {
        Ok(bytes) => bytes,
        Err(e) => {
            now("error", 0, &e);
            let _ = app.emit("update", view(&dir));
            return Err(e);
        }
    };
    match way() {
        Way::Apk => return Ok(file.to_string_lossy().into_owned()),
        Way::Setup => {
            if pretend("COLAB_AB_RELEASES").is_some() { return Ok(format!("installo {}", file.display())); }
            start(std::process::Command::new(&file).args(["/P", "/R", "/UPDATE"]))?; // it shows how it goes, and opens the app again
            tokio::time::sleep(Duration::from_millis(400)).await;
            app.exit(0);
        }
        _ => {
            // the shop of Ubuntu lives in a box: it sees the folders of the user, not the hidden ones nor /tmp
            #[cfg(target_os = "linux")]
            let file = {
                let to = crate::agent_tools::downloads_dir().join(&f.file);
                let to_write = to.clone();
                tokio::task::spawn_blocking(move || hand_over(&verified, &to_write)).await.map_err(|e| e.to_string())??;
                to
            };
            #[cfg(not(target_os = "linux"))]
            let _ = verified;
            tauri_plugin_opener::open_path(&file, None::<&str>).map_err(|e| format!("Nessun programma apre i pacchetti: {e}"))?;
        }
    }
    Ok(String::new())
}

/// Puts the package in a folder where the user sees it, and the installer of the system too. Not through a link left there.
#[cfg(target_os = "linux")]
fn hand_over(data: &[u8], to: &Path) -> Result<(), String> {
    use std::io::Write;
    let no = |e: std::io::Error| format!("Non posso salvare il file: {e}");
    if let Some(d) = to.parent() { std::fs::create_dir_all(d).map_err(no)?; }
    let part = to.with_extension("part");
    let _ = std::fs::remove_file(&part);
    let mut o = std::fs::OpenOptions::new();
    std::os::unix::fs::OpenOptionsExt::mode(o.write(true).create_new(true), 0o644);
    let r = o.open(&part).and_then(|mut f| { f.write_all(data)?; f.sync_all() }).and_then(|_| std::fs::rename(&part, to));
    if r.is_err() { let _ = std::fs::remove_file(&part); }
    r.map_err(no)
}

fn start(c: &mut std::process::Command) -> Result<(), String> {
    use std::process::Stdio;
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(|_| ()).map_err(|e| format!("Non riesco ad avviare la versione nuova: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A key made for the test, with openssl (the one of the app is not here).
    fn signer(dir: &Path) -> Option<(PathBuf, Vec<u8>)> {
        let (pem, der) = (dir.join("k.pem"), dir.join("k.der"));
        let run = |a: &[&str]| std::process::Command::new("openssl").args(a).output().is_ok_and(|o| o.status.success());
        (run(&["genrsa", "-out", pem.to_str()?, "2048"]) && run(&["rsa", "-in", pem.to_str()?, "-RSAPublicKey_out", "-outform", "DER", "-out", der.to_str()?])).then(|| (pem.clone(), std::fs::read(&der).unwrap()))
    }
    fn signed(dir: &Path, pem: &Path, list: &str) -> String {
        let (m, s) = (dir.join("m"), dir.join("s"));
        std::fs::write(&m, list).unwrap();
        assert!(std::process::Command::new("openssl").args(["dgst", "-sha256", "-sign", pem.to_str().unwrap(), "-out", s.to_str().unwrap(), m.to_str().unwrap()]).status().unwrap().success());
        format!("- something new\n\n{OPENS}\n{list}\n{}\n-->\n", STANDARD.encode(std::fs::read(&s).unwrap()))
    }
    fn folder(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("daemon-update-{tag}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_version_is_newer_only_when_it_is() {
        for (a, b) in [("1.1.6", "1.1.5"), ("v1.2.0", "1.1.99"), ("1.1.10", "1.1.9"), ("2.0", "1.9.9")] { assert!(newer(a, b) && !newer(b, a), "{a} {b}"); }
        for (a, b) in [("1.1.5", "1.1.5"), ("", "1.1.5"), ("nuova", "1.1.5"), ("1.1.x", "1.0.0"), ("9", "1.0.0"), ("1.1.6-rc1", "1.1.5")] { assert!(!newer(a, b), "{a} {b}"); }
    }

    #[test]
    fn only_a_list_signed_by_the_app_installs_something() {
        let d = folder("firma");
        let Some((pem, key)) = signer(&d) else { eprintln!("senza openssl"); return };
        let sum = "ab".repeat(32);
        let list = json!({ "version": "1.2.0", "files": { "daemon-beta-1.2.0-linux": { "sha256": sum, "size": 9 }, "daemon-beta-1.2.0-linux.deb": { "sha256": sum, "size": 8 }, "daemon-beta-1.2.0-android.apk": { "sha256": sum, "size": 7 } } }).to_string();
        let asset = |n: &str| json!({ "name": n, "browser_download_url": "http://192.168.1.1/x" });
        let page = |tag: &str, body: &str| json!({ "tag_name": tag, "body": body, "assets": [asset("daemon-beta-1.2.0-linux.deb"), asset("daemon-beta-1.2.0-linux"), asset("daemon-beta-1.2.0-android.apk")] });
        let good = signed(&d, &pem, &list);
        let f = read(&page("v1.2.0", &good), &key, "1.1.5", "-linux").unwrap();
        assert_eq!((f.version.as_str(), f.file.as_str(), f.size), ("1.2.0", "daemon-beta-1.2.0-linux", 9));
        assert!(!json!(f).to_string().contains("192.168"), "the address in the answer is not signed: it is not used");
        assert_eq!(read(&page("v1.2.0", &good), &key, "1.1.5", "-linux.deb").unwrap().size, 8);
        assert_eq!(read(&page("v1.2.0", &good.replace('\n', "\r\n")), &key, "1.1.5", "-android.apk").unwrap().size, 7, "GitHub gives back the notes with its own line ends");
        assert_eq!(read(&page("v1.2.0", &good), &key, "1.2.0", "-linux"), None, "it is this one");
        // announced, but not installed from here
        let bare = |body: &str, key: &[u8], tag: &str, end: &str| { let f = read(&page(tag, body), key, "1.1.5", end).unwrap(); assert_eq!(f.file, "", "{body}"); };
        bare("notes and nothing else", &key, "v1.2.0", "-linux");
        bare(&good, KEY, "v1.2.0", "-linux"); // signed by somebody else
        bare(&good.replace("\"size\":9", "\"size\":10"), &key, "v1.2.0", "-linux");
        bare(&good, &key, "v1.3.0", "-linux"); // an old list on a new page
        bare(&good, &key, "v1.2.0", "-windows-setup.exe");
        bare(&good, &key, "v1.2.0", "");
        bare(&format!("{OPENS}\n{list}\n-->"), &key, "v1.2.0", "-linux");
        bare(&format!("{OPENS}\n{list}\nnon-base64!\n-->"), &key, "v1.2.0", "-linux");
        bare(&signed(&d, &pem, &json!({ "version": "1.2.0", "files": { "../../x-linux": { "sha256": sum, "size": 9 } } }).to_string()), &key, "v1.2.0", "-linux");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The list of a version already published, signed for real by sign-files.sh: this app would believe the next one.
    #[test]
    fn the_key_in_the_app_reads_what_the_release_script_signs() {
        let notes = include_str!("update/signed-1.1.5.txt");
        let l = list_in(notes, KEY).unwrap();
        assert_eq!((l["version"].as_str(), l["files"].as_object().map(|f| f.len())), (Some("1.1.5"), Some(4)));
        assert!(list_in(&notes.replace("addc4d38", "addc4d39"), KEY).is_none());
        let page = json!({ "tag_name": "v1.1.5", "body": notes, "assets": [{ "name": "daemon-beta-1.1.5-linux" }] });
        assert_eq!(read(&page, KEY, "1.1.4", "-linux").unwrap().size, 23_012_912);
        assert_eq!(read(&page, KEY, env!("CARGO_PKG_VERSION"), "-linux"), None);
    }

    #[test]
    fn a_changed_file_is_thrown_away() {
        let d = folder("file");
        let (p, data) = (d.join("daemon-linux"), b"il programma nuovo".to_vec());
        let f = Found { size: data.len() as u64, sha256: print_of(&data), ..Default::default() };
        std::fs::write(&p, &data).unwrap();
        assert_eq!(whole(&p, &f).unwrap(), data);
        std::fs::write(&p, b"il programma falso").unwrap();
        assert!(whole(&p, &f).unwrap_err().contains("non è quello originale") && !p.exists());
        assert!(whole(&p, &f).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_new_program_takes_the_place_of_the_old_one() {
        use std::os::unix::fs::PermissionsExt;
        let d = folder("scambio");
        let (exe, other) = (d.join("daemon"), d.join("altro"));
        std::fs::write(&exe, b"vecchio").unwrap();
        std::fs::write(&other, b"di un altro").unwrap();
        std::os::unix::fs::symlink(&other, d.join("daemon.new")).unwrap(); // a trap: writing through it would change another file
        let open = std::fs::File::open(&exe).unwrap();
        swap(b"nuovo", &exe).unwrap();
        assert_eq!((std::fs::read(&exe).unwrap(), std::fs::read(&other).unwrap()), (b"nuovo".to_vec(), b"di un altro".to_vec()));
        assert_eq!(std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777, 0o755);
        let mut was = String::new();
        std::io::Read::read_to_string(&mut &open, &mut was).unwrap();
        assert_eq!(was, "vecchio", "the one at work goes on");
        assert!(!d.join("daemon.new").exists());
        assert_eq!(way_of(&exe, false), if cfg!(target_arch = "x86_64") { Way::Swap(exe.clone()) } else { Way::None });
        assert_eq!((way_of(Path::new("/usr/bin/colab-ai-server"), true), way_of(Path::new("/usr/bin/colab-ai-server"), false)), if cfg!(target_arch = "x86_64") { (Way::Deb, Way::None) } else { (Way::None, Way::None) });
        assert!(swap(b"x", Path::new("/proc/1/daemon")).unwrap_err().contains("GitHub"));
        // the package for the shop of the system: seen by everybody, and not through a link
        #[cfg(target_os = "linux")]
        {
            let deb = d.join("Scaricati/daemon.deb");
            std::fs::create_dir_all(d.join("Scaricati")).unwrap();
            for l in ["daemon.deb", "daemon.part"] { std::os::unix::fs::symlink(&other, d.join("Scaricati").join(l)).unwrap(); }
            hand_over(b"pacchetto", &deb).unwrap();
            assert_eq!((std::fs::read(&deb).unwrap(), std::fs::read(&other).unwrap()), (b"pacchetto".to_vec(), b"di un altro".to_vec()));
            assert_eq!((std::fs::metadata(&deb).unwrap().permissions().mode() & 0o777, deb.is_symlink()), (0o644, false));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
