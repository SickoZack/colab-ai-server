//! The computer of the bot on a phone. Android runs no programs inside an app, so they run on a small Linux machine of Colab
//! without a GPU and without a model: there is nothing to load, and it costs a few hundredths of a unit. It is switched on at
//! the first command, sees only the folder of the bot (it goes there and comes back) and is switched off when the work is over.
use super::*;
use crate::catalog::ColabAssignment;
use crate::colab_api::ColabApiClient;
use crate::jupyter::ColabJupyterClient;
use std::collections::HashMap;
use std::time::Instant;

const RUN_PY: &str = include_str!("../../scripts/bot_run.py");
/// The machine this device has switched on: found again (and switched off) also after the app was killed.
const MINE: &str = "bot_machine.json";
const ALL: u64 = 40 << 20;
const ONE: u64 = 20 << 20;
const SKIP: [&str; 6] = ["node_modules", ".git", "__pycache__", ".venv", "venv", ".cache"];
/// With nothing to do for so long it is switched off.
const IDLE: Duration = Duration::from_secs(240);

struct On {
    asg: ColabAssignment,
    jupyter: ColabJupyterClient,
    http: reqwest::Client,
    /// The files as they were when they last went or came: size and time
    there: HashMap<String, (u64, i64)>,
    used: Instant,
}
static ON: tokio::sync::Mutex<Option<On>> = tokio::sync::Mutex::const_new(None);

/// What a command has done.
#[derive(Debug, Default, PartialEq)]
struct Done {
    code: i64,
    late: bool,
    out: String,
    new: Vec<String>,
    gone: Vec<String>,
    big: Vec<String>,
}

impl Done {
    /// One line of the machine. The text of the command, or None.
    fn read(&mut self, line: &str) -> Option<String> {
        if let Some(t) = line.strip_prefix("OUT=").and_then(|j| serde_json::from_str::<String>(j).ok()) {
            self.out.push_str(&t);
            self.out.push('\n');
            return Some(t);
        }
        if let Some(v) = line.strip_prefix("END=").and_then(|j| serde_json::from_str::<Value>(j).ok()) {
            let l = |k: &str| v[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).filter(|r| inside(r)).map(String::from).collect();
            (self.code, self.late) = (v["code"].as_i64().unwrap_or(-1), v["late"] == true);
            (self.new, self.gone, self.big) = (l("new"), l("gone"), l("big"));
        }
        None
    }

    fn told(&self, secs: u64, left_here: &[String]) -> String {
        let mut t = if self.out.trim().is_empty() { "(no output)".to_string() } else { self.out.trim_end().to_string() };
        if self.late { t.push_str(&format!("\n\n[stopped after {secs} seconds: give more with `seconds`, or do less at a time]")); } else if self.code != 0 { t.push_str(&format!("\n\n[exit code {}]", self.code)); }
        if !self.new.is_empty() { t.push_str(&format!("\n\n[files made or changed, now in your folder: {}]", self.new.iter().take(30).cloned().collect::<Vec<_>>().join(", "))); }
        if !self.big.is_empty() { t.push_str(&format!("\n[too big for the phone, they stay on the computer and are lost when it is switched off: {}]", self.big.join(", "))); }
        if !left_here.is_empty() { t.push_str(&format!("\n[too big to send, the computer does not have them: {}]", left_here.join(", "))); }
        t
    }
}

/// A path that stays in the folder.
fn inside(rel: &str) -> bool {
    !rel.is_empty() && !rel.starts_with('/') && !rel.contains(['\\', '\0']) && rel.split('/').all(|p| !p.is_empty() && p != ".." && p != ".")
}

/// The files of the folder: path → size and time.
fn files(ws: &Path) -> HashMap<String, (u64, i64)> {
    let (mut out, mut todo) = (HashMap::new(), vec![ws.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (p, Ok(m)) = (e.path(), e.path().symlink_metadata()) else { continue };
            if m.is_dir() {
                if !SKIP.iter().any(|s| e.file_name() == *s) { todo.push(p); }
            } else if m.is_file() && out.len() < 5000 {
                let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
                if let Some(rel) = p.strip_prefix(ws).ok().and_then(|r| r.to_str()) { out.insert(rel.replace('\\', "/"), (m.len(), at)); }
            }
        }
    }
    out
}

/// What the machine does not have yet, in a zip, and what is too big for it.
fn pack(ws: &Path, here: &HashMap<String, (u64, i64)>, there: &HashMap<String, (u64, i64)>) -> Result<(Option<Vec<u8>>, Vec<String>), String> {
    use std::io::Write;
    let mut new: Vec<(&String, u64)> = here.iter().filter(|(r, v)| there.get(*r) != Some(v)).map(|(r, v)| (r, v.0)).collect();
    new.sort_by(|a, b| (a.1, a.0).cmp(&(b.1, b.0)));
    let (mut total, mut big, mut n) = (0, vec![], 0);
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (rel, size) in new {
        if size > ONE || total + size > ALL { big.push(rel.clone()); continue; }
        let Ok(data) = std::fs::read(ws.join(rel)) else { continue };
        let how = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).unix_permissions(0o755);
        z.start_file(rel.as_str(), how).and_then(|()| z.write_all(&data).map_err(Into::into)).map_err(|e| e.to_string())?;
        total += size;
        n += 1;
    }
    let bytes = z.finish().map_err(|e| e.to_string())?.into_inner();
    Ok(((n > 0).then_some(bytes), big))
}

/// What comes back goes in the folder, and "Riavvolgi" can undo it.
fn unpack(ws: &Path, zip: &[u8], done: &Done) -> Result<(), String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut f = z.by_index(i).map_err(|e| e.to_string())?;
        if f.is_dir() || f.is_symlink() { continue; }
        let rel = f.name().map_err(|e| e.to_string())?.into_owned();
        if !inside(&rel) || !done.new.contains(&rel) || f.size() > ONE { continue; }
        let mut data = Vec::new();
        f.by_ref().take(ONE + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
        if data.len() > ONE as usize { continue; }
        let to = ws.join(&rel);
        let j = crate::journal::global();
        let seqs = j.record(std::slice::from_ref(&to), "computer_run");
        let r = crate::fence::put(ws, &to, &data);
        j.settle(&seqs, r.is_ok());
        r?;
    }
    Ok(())
}

fn forget(ws: &Path, gone: &[String]) {
    for rel in gone.iter().filter(|r| inside(r)) {
        let f = ws.join(rel);
        // a folder that is a link could lead out of here
        if !f.is_file() || !crate::permissions::real(&f).starts_with(crate::permissions::real(ws)) { continue; }
        let j = crate::journal::global();
        let seqs = j.record(std::slice::from_ref(&f), "computer_run");
        j.settle(&seqs, std::fs::remove_file(&f).is_ok());
    }
}

impl On {
    fn contents(&self, file: &str) -> String {
        format!("{}/api/contents/content/{file}", self.asg.proxy_url.trim_end_matches('/'))
    }
    fn signed(&self, r: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        r.header("X-Colab-Client-Agent", "colab-cli").header("X-Colab-Runtime-Proxy-Token", &self.asg.proxy_token).header("Authorization", format!("token {}", self.asg.proxy_token))
    }

    async fn put(&self, file: &str, data: &[u8]) -> Result<(), String> {
        use base64::Engine;
        let body = json!({ "type": "file", "format": "base64", "content": base64::engine::general_purpose::STANDARD.encode(data) });
        let r = self.signed(self.http.put(self.contents(file))).json(&body).send().await.map_err(|e| format!("rete: {e}"))?;
        if r.status().is_success() { Ok(()) } else { Err(format!("i file non sono arrivati al computer (HTTP {})", r.status().as_u16())) }
    }

    async fn get(&self, file: &str) -> Result<Vec<u8>, String> {
        use base64::Engine;
        let r = self.signed(self.http.get(self.contents(file)).query(&[("type", "file"), ("format", "base64"), ("content", "1")])).send().await.map_err(|e| format!("rete: {e}"))?;
        if !r.status().is_success() { return Err(format!("i file non sono tornati dal computer (HTTP {})", r.status().as_u16())); }
        let v: Value = r.json().await.map_err(|e| e.to_string())?;
        let text: String = v["content"].as_str().unwrap_or("").split_whitespace().collect();
        base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| e.to_string())
    }

    async fn run(&mut self, ws: &Path, command: &str, secs: u64, tell: &mut (dyn FnMut(&str) + Send)) -> Result<String, String> {
        use base64::Engine;
        let b64 = |s: &str| base64::engine::general_purpose::STANDARD.encode(s);
        let here = files(ws);
        let gone: Vec<&String> = self.there.keys().filter(|r| !here.contains_key(*r)).collect();
        let (zip, big) = pack(ws, &here, &self.there)?;
        if let Some(z) = zip { self.put("bot_in.zip", &z).await?; }
        let env = HashMap::from([("BOT_CMD".to_string(), b64(command)), ("BOT_GONE".to_string(), b64(&json!(gone).to_string())), ("BOT_SECS".to_string(), secs.to_string())]);
        let mut done = Done { code: i64::MIN, ..Default::default() };
        let ok = self.jupyter.execute_python(&self.asg.proxy_url, &self.asg.proxy_token, RUN_PY, &env, secs + 60, |line| for l in line.lines() { if let Some(t) = done.read(l) { tell(&t); } }).await?;
        if done.code == i64::MIN {
            return Err(if ok { "il computer non ha risposto".into() } else { "il computer si è interrotto a metà".into() });
        }
        if !done.new.is_empty() { unpack(ws, &self.get("bot_out.zip").await?, &done)?; }
        forget(ws, &done.gone);
        self.there = files(ws).into_iter().filter(|(r, _)| !big.contains(r)).collect();
        self.used = Instant::now();
        Ok(done.told(secs, &big))
    }
}

async fn switch_on(dir: &Path, api: &ColabApiClient) -> Result<On, String> {
    let asg = api.assign_cpu().await.map_err(|e| e.message)?;
    let _ = crate::storage::atomic_write_str(&dir.join(MINE), &json!({ "endpoint": asg.endpoint }).to_string(), false);
    let http = crate::http_client_builder().connect_timeout(Duration::from_secs(20)).timeout(Duration::from_secs(180)).build().map_err(|e| e.to_string())?;
    let on = On { asg, jupyter: ColabJupyterClient::new(), http, there: HashMap::new(), used: Instant::now() };
    // it is given before its notebook server answers
    for _ in 0..40 {
        let up = on.signed(on.http.get(format!("{}/api/status", on.asg.proxy_url.trim_end_matches('/')))).timeout(Duration::from_secs(10)).send().await;
        if up.is_ok_and(|r| r.status().is_success()) { return Ok(on); }
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    release(dir, api).await;
    Err("si è acceso ma non risponde".into())
}

/// A command on the computer of the bot. `tell`: what it writes meanwhile, and what is going on before.
pub async fn run(dir: &Path, api: &Arc<ColabApiClient>, ws: &Path, command: &str, secs: u64, tell: &mut (dyn FnMut(&str) + Send)) -> Result<String, String> {
    let mut on = ON.lock().await;
    if on.is_none() {
        leftover(dir, api).await;
        tell("Accendo il computer Linux…");
        *on = Some(switch_on(dir, api).await?);
    }
    let m = on.as_mut().ok_or("il computer non si è acceso")?;
    let r = m.run(ws, command, secs, tell).await;
    if r.is_err() {
        // it may be gone (Colab takes them back): the next command switches another one on
        *on = None;
        release(dir, api).await;
    } else {
        sleep_later(dir, api);
    }
    r
}

/// Nobody uses it for some minutes: off.
fn sleep_later(dir: &Path, api: &Arc<ColabApiClient>) {
    static WATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    use std::sync::atomic::Ordering::SeqCst;
    if WATCH.swap(true, SeqCst) { return; }
    let (dir, api) = (dir.to_path_buf(), Arc::clone(api));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(20)).await;
            let mut on = ON.lock().await;
            if on.as_ref().is_none_or(|m| m.used.elapsed() > IDLE) {
                if on.take().is_some() { release(&dir, &api).await; }
                WATCH.store(false, SeqCst);
                break;
            }
        }
    });
}

/// The work is over: off at once.
pub async fn off(dir: &Path, api: &ColabApiClient) {
    if ON.lock().await.take().is_some() { release(dir, api).await; }
}

/// One left on by an app that was closed all at once.
pub async fn leftover(dir: &Path, api: &ColabApiClient) {
    if dir.join(MINE).exists() { release(dir, api).await; }
}

/// Switches off the machine this device has switched on, and only that one.
async fn release(dir: &Path, api: &ColabApiClient) {
    let v: Value = crate::storage::read_json_with_backup(&dir.join(MINE)).unwrap_or_default();
    let Some(e) = v["endpoint"].as_str().filter(|e| !e.is_empty()) else { let _ = std::fs::remove_file(dir.join(MINE)); return };
    for _ in 0..3 {
        // gone by itself, or switched off now
        let there = api.list_machines().await.map(|l| l.iter().any(|a| a.endpoint == e));
        if matches!(there, Ok(false)) || there.is_ok() && api.unassign(e).await.is_ok() {
            let _ = std::fs::remove_file(dir.join(MINE));
            return;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let d = std::env::temp_dir().join(format!("daemon-macchina-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("dati")).unwrap();
        std::fs::create_dir_all(d.join("node_modules/x")).unwrap();
        std::fs::write(d.join("a.txt"), "uno").unwrap();
        std::fs::write(d.join("dati/b.csv"), "1,2").unwrap();
        std::fs::write(d.join("node_modules/x/i.js"), "").unwrap();
        d
    }

    #[test]
    fn only_what_has_changed_goes_there() {
        let ws = folder();
        let here = files(&ws);
        let mut names: Vec<&String> = here.keys().collect();
        names.sort();
        assert_eq!(names, ["a.txt", "dati/b.csv"]);
        let (zip, big) = pack(&ws, &here, &HashMap::new()).unwrap();
        let z = zip::ZipArchive::new(std::io::Cursor::new(zip.unwrap())).unwrap();
        assert!(z.len() == 2 && big.is_empty());
        assert!(pack(&ws, &here, &here).unwrap().0.is_none(), "nothing new, nothing sent");
        std::fs::remove_dir_all(ws).unwrap();
    }

    #[test]
    fn what_comes_back_stays_in_the_folder() {
        use std::io::Write;
        let ws = folder();
        let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, t) in [("grafico.svg", "<svg/>"), ("../fuori.txt", "x"), ("non-detto.txt", "x")] {
            z.start_file(n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(t.as_bytes()).unwrap();
        }
        let bytes = z.finish().unwrap().into_inner();
        let mut d = Done::default();
        assert_eq!(d.read(r#"OUT="ciao\tmondo""#).as_deref(), Some("ciao\tmondo"));
        assert_eq!(d.read(r#"END={"code":1,"late":false,"new":["grafico.svg","../fuori.txt","/etc/x"],"gone":["a.txt","../../b"],"big":["video.mp4"]}"#), None);
        assert_eq!((d.new.len(), d.gone.len(), d.code), (1, 1, 1));
        unpack(&ws, &bytes, &d).unwrap();
        forget(&ws, &d.gone);
        assert!(ws.join("grafico.svg").exists() && !ws.join("a.txt").exists() && !ws.join("non-detto.txt").exists() && !ws.parent().unwrap().join("fuori.txt").exists());
        let t = d.told(60, &["film.mkv".into()]);
        assert!(t.starts_with("ciao\tmondo\n\n[exit code 1]") && t.contains("grafico.svg") && t.contains("video.mp4") && t.contains("film.mkv"), "{t}");
        std::fs::remove_dir_all(ws).unwrap();
    }

    /// The program that runs there, with the paths of the test in place of the ones of Colab.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_program_of_the_machine() {
        use base64::Engine;
        let ws = folder();
        let far = std::env::temp_dir().join(format!("daemon-colab-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&far).unwrap();
        let (zip, _) = pack(&ws, &files(&ws), &HashMap::new()).unwrap();
        std::fs::write(far.join("bot_in.zip"), zip.unwrap()).unwrap();
        let py = RUN_PY.replace("/content", far.to_str().unwrap());
        let go = |cmd: &str, secs: &str| {
            let o = std::process::Command::new("python3").args(["-c", &py]).env("BOT_CMD", base64::engine::general_purpose::STANDARD.encode(cmd)).env("BOT_SECS", secs).env("COLAB_API_KEY", "SEGRETO").output().unwrap();
            let mut d = Done::default();
            for l in String::from_utf8_lossy(&o.stdout).lines() { d.read(l); }
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            d
        };
        let d = go("cat dati/b.csv; echo; echo due > c.txt; rm a.txt; echo \"[$COLAB_API_KEY]\"", "20");
        assert_eq!((d.code, d.out.as_str(), d.new.clone(), d.gone.clone()), (0, "1,2\n[]\n", vec!["c.txt".to_string()], vec!["a.txt".to_string()]));
        unpack(&ws, &std::fs::read(far.join("bot_out.zip")).unwrap(), &d).unwrap();
        assert_eq!(std::fs::read_to_string(ws.join("c.txt")).unwrap(), "due\n");
        let d = go("echo prima; sleep 30", "1");
        assert!(d.late && d.out == "prima\n" && d.told(1, &[]).contains("stopped after 1 seconds"));
        for d in [ws, far] { std::fs::remove_dir_all(d).unwrap(); }
    }
}
