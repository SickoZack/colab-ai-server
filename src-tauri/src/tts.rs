//! The voice of the agent, for who talks with it. On a phone and on Windows it is the one of the system, spoken by the page; on
//! Linux, that has none, Piper (MIT) with a voice of its own: both are downloaded only when the user wants them (~90 MB), from
//! fixed versions checked by their fingerprint, and then nothing leaves the computer.
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};

use crate::update::pretend;
use crate::{asr, AppController};

/// A file to download: address, bytes, fingerprint ("" = a small one without, read as JSON).
type Piece = (&'static str, u64, &'static str);

const PROGRAM: Piece = ("https://github.com/rhasspy/piper/releases/download/2023.11.14-2/piper_linux_x86_64.tar.gz", 26_460_462, "a50cb45f355b7af1f6d758c1b360717877ba0a398cc8cbe6d2a7a3a26e225992");
/// The voices made for that version of the program: this state of the collection does not change any more.
const VOICES_AT: &str = "https://huggingface.co/rhasspy/piper-voices/resolve/375a0fe641dea077c2a47b4e9a056d6da521eed3";

struct Voice { lang: &'static str, path: &'static str, size: u64, sha: &'static str }
const VOICES: [Voice; 9] = [
    Voice { lang: "it", path: "it/it_IT/paola/medium/it_IT-paola-medium", size: 63_511_038, sha: "6fc918b5a0ea6137382833dddfa567bffbe6a5060c02043c87192ee59c04210c" },
    Voice { lang: "en", path: "en/en_US/ljspeech/medium/en_US-ljspeech-medium", size: 63_531_379, sha: "6f52a751e2349abe7a76735eb09dc1875298c77ea2342ffd2fef79ff81b87f22" },
    Voice { lang: "es", path: "es/es_ES/davefx/medium/es_ES-davefx-medium", size: 63_201_294, sha: "6658b03b1a6c316ee4c265a9896abc1393353c2d9e1bca7d66c2c442e222a917" },
    Voice { lang: "ru", path: "ru/ru_RU/irina/medium/ru_RU-irina-medium", size: 63_201_294, sha: "8ff38212d23da300bbe3705c645e6e5b9475f0bfde01558eb17813e22acaaaaa" },
    Voice { lang: "zh", path: "zh/zh_CN/huayan/medium/zh_CN-huayan-medium", size: 63_201_294, sha: "9929917bf8cabb26fd528ea44d3a6699c11e87317a14765312420be230be0f3d" },
    Voice { lang: "fr", path: "fr/fr_FR/siwis/medium/fr_FR-siwis-medium", size: 63_201_294, sha: "641d1ab097da2b81128c076810edb052b385decc8be3381814802a64a73baf99" },
    Voice { lang: "de", path: "de/de_DE/thorsten/medium/de_DE-thorsten-medium", size: 63_201_294, sha: "7e64762d8e5118bb578f2eea6207e1a35a8e0c30595010b666f983fc87bb7819" },
    Voice { lang: "pt", path: "pt/pt_BR/faber/medium/pt_BR-faber-medium", size: 63_201_294, sha: "858555e3a064209c57088fe6bd70c4c3dc54d03eaa00c45d5ecaf43a33f95aa7" },
    Voice { lang: "uk", path: "uk/uk_UA/ukrainian_tts/medium/uk_UA-ukrainian_tts-medium", size: 76_735_663, sha: "7920419ac5f6fd8b6450520f24b52ed5a319cb53dd018fbcd71c9e079cbac84f" },
];

/// The voice of a language; None = there is none for it here.
fn voice_for(lang: &str) -> Option<&'static Voice> {
    let base = lang.trim().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    VOICES.iter().find(|v| v.lang == base)
}

fn home(dir: &Path) -> PathBuf { dir.join("tts") }
fn program(dir: &Path) -> PathBuf { home(dir).join("piper").join("piper") }
fn model(dir: &Path, v: &Voice) -> PathBuf { home(dir).join(format!("{}.onnx", v.path.rsplit('/').next().unwrap_or(v.lang))) }
fn manual(m: &Path) -> PathBuf { m.with_extension("onnx.json") }
fn has_voice(dir: &Path, v: &Voice) -> bool {
    let m = model(dir, v);
    std::fs::metadata(&m).is_ok_and(|x| x.len() == v.size) && manual(&m).is_file()
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "system": the page speaks · "piper": `tts_speak` · "none": no voice for this language here
    pub engine: &'static str,
    pub ready: bool,
    /// Still to be downloaded
    pub size_mb: u64,
}

fn status(dir: &Path, lang: &str) -> Status {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) { return Status { engine: if cfg!(target_os = "linux") { "none" } else { "system" }, ready: true, size_mb: 0 }; }
    let Some(v) = voice_for(lang) else { return Status { engine: "none", ready: false, size_mb: 0 } };
    let left = if program(dir).is_file() { 0 } else { PROGRAM.1 } + if has_voice(dir, v) { 0 } else { v.size };
    Status { engine: "piper", ready: left == 0, size_mb: left.div_ceil(1_000_000) }
}

#[tauri::command]
pub fn tts_status(lang: String, ctrl: State<'_, Arc<AppController>>) -> Status { status(&ctrl.data_dir, &lang) }

/// Downloads a file next to where it goes, and puts it there only if it is the right one. `so_far`/`all`: for the percentage.
async fn fetch(url: &str, size: u64, sha: &str, to: &Path, so_far: u64, all: u64, tell: &(dyn Fn(u8) + Send + Sync)) -> Result<(), String> {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;
    let part = to.with_extension("part");
    let http = crate::http_client_builder().connect_timeout(std::time::Duration::from_secs(20)).read_timeout(std::time::Duration::from_secs(40)).build().map_err(|e| e.to_string())?;
    let r = http.get(url).send().await.and_then(|r| r.error_for_status()).map_err(|e| format!("Download della voce fallito: {e}"))?;
    let mut f = tokio::fs::File::create(&part).await.map_err(|e| format!("Impossibile salvare la voce: {e}"))?;
    let (mut n, mut sum, mut s) = (0u64, Sha256::new(), r.bytes_stream());
    let most = if size > 0 { size } else { 200_000 };
    let done: Result<(), String> = async {
        while let Some(c) = s.next().await {
            let c = c.map_err(|e| format!("Connessione interrotta durante il download della voce: {e}"))?;
            n += c.len() as u64;
            if n > most { return Err("Il file della voce è più grande del previsto: non lo uso.".into()); }
            sum.update(&c);
            f.write_all(&c).await.map_err(|e| format!("Impossibile salvare la voce: {e}"))?;
            tell(((so_far + n) * 100 / all.max(1)).min(99) as u8);
        }
        f.flush().await.map_err(|e| e.to_string())
    }.await;
    drop(f);
    let good = done.and_then(|()| {
        let right = if sha.is_empty() { std::fs::read(&part).ok().is_some_and(|b| serde_json::from_slice::<serde_json::Value>(&b).is_ok_and(|v| v.is_object())) } else { format!("{:x}", sum.finalize()) == sha };
        if right { std::fs::rename(&part, to).map_err(|e| e.to_string()) } else { Err("Il file della voce non è quello giusto: non lo uso. Riprova più tardi.".into()) }
    });
    if good.is_err() { let _ = std::fs::remove_file(&part); }
    good
}

/// One at a time: what is downloaded, and what is taken away.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Gets what is missing to speak this language.
#[tauri::command]
pub async fn tts_prepare(lang: String, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<Status, String> {
    let _one = ONE.lock().await;
    prepare(&ctrl.data_dir, &lang, &move |p| { let _ = app.emit("tts-progress", p); }).await
}

async fn prepare(dir: &Path, lang: &str, tell: &(dyn Fn(u8) + Send + Sync)) -> Result<Status, String> {
    let now = status(dir, lang);
    if now.ready || now.engine != "piper" { return Ok(now); }
    let v = voice_for(lang).ok_or("Non ho una voce per questa lingua.")?;
    let (base, all) = (home(dir), now.size_mb * 1_000_000);
    std::fs::create_dir_all(&base).map_err(|e| format!("Impossibile salvare la voce: {e}"))?;
    let mut so_far = 0;
    if !program(dir).is_file() {
        let pack = base.join("piper.tar.gz");
        let from = pretend("COLAB_AB_VOICES").map(|p| format!("{p}/piper.tar.gz")).unwrap_or_else(|| PROGRAM.0.into());
        fetch(&from, PROGRAM.1, PROGRAM.2, &pack, 0, all, tell).await?;
        // its content is the one of the fingerprint; opened aside, it appears all at once
        let aside = base.join("new");
        let _ = std::fs::remove_dir_all(&aside);
        std::fs::create_dir_all(&aside).map_err(|e| e.to_string())?;
        let out = tokio::process::Command::new("tar").arg("-xzf").arg(&pack).arg("--no-same-owner").arg("-C").arg(&aside).output().await;
        let _ = std::fs::remove_file(&pack);
        if !out.is_ok_and(|o| o.status.success()) { let _ = std::fs::remove_dir_all(&aside); return Err("Non riesco ad aprire il programma della voce.".into()); }
        let _ = std::fs::remove_dir_all(base.join("piper"));
        std::fs::rename(aside.join("piper"), base.join("piper")).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_dir_all(&aside);
        so_far = PROGRAM.1;
    }
    if !has_voice(dir, v) {
        let m = model(dir, v);
        let from = pretend("COLAB_AB_VOICES").unwrap_or_else(|| VOICES_AT.into());
        fetch(&format!("{from}/{}.onnx.json", v.path), 0, "", &manual(&m), so_far, all, tell).await?;
        fetch(&format!("{from}/{}.onnx", v.path), v.size, v.sha, &m, so_far, all, tell).await?;
    }
    Ok(status(dir, lang))
}

// ---------------------------------------------------------------- the languages to talk in
/// A language one can talk in: what is here of it.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Lang {
    pub lang: &'static str,
    /// It is understood
    pub ears: bool,
    /// As in `Status`
    pub engine: &'static str,
    /// It is spoken
    pub voice: bool,
    /// Still to be downloaded, for the two together
    pub size_mb: u64,
    /// How much of it is to understand it: that part comes first
    pub ears_mb: u64,
    /// There is something of its own to take away
    pub removable: bool,
    /// Taken away, these are not understood any more either: they have the same file
    pub with: Vec<&'static str>,
}

/// The other languages with the same ears, and the ones of them that speak here: for those the ears stay.
fn together(dir: &Path, lang: &str) -> (Vec<&'static str>, bool) {
    let others: Vec<_> = asr::LANGS.into_iter().filter(|l| *l != lang && asr::pack_for_lang(l).pack == asr::pack_for_lang(lang).pack).collect();
    let kept = others.iter().any(|l| voice_for(l).is_some_and(|v| has_voice(dir, v)));
    (others, kept)
}

fn langs(dir: &Path) -> Vec<Lang> {
    asr::LANGS.into_iter().map(|lang| {
        let (ears, s, (others, kept)) = (asr::has(dir, lang), status(dir, lang), together(dir, lang));
        let ears_mb = if ears { 0 } else { u64::from(asr::pack_for_lang(lang).size_mb) };
        let own = s.engine == "piper" && voice_for(lang).is_some_and(|v| has_voice(dir, v));
        Lang {
            lang, ears, engine: s.engine, voice: s.engine != "none" && s.ready,
            size_mb: s.size_mb + ears_mb, ears_mb,
            removable: own || (ears && !kept), with: if ears && !kept { others } else { vec![] },
        }
    }).collect()
}

#[tauri::command]
pub fn voice_langs(ctrl: State<'_, Arc<AppController>>) -> Vec<Lang> { langs(&ctrl.data_dir) }

#[tauri::command]
pub async fn voice_lang_remove(lang: String, ctrl: State<'_, Arc<AppController>>) -> Result<Vec<Lang>, String> {
    let _one = ONE.lock().await;
    *SPEAKER.lock().await = None; // it may be reading one of these files
    remove(&ctrl.data_dir, &lang)?;
    Ok(langs(&ctrl.data_dir))
}

/// Only the files of the app, by the names it knows: an unknown language takes nothing away.
fn remove(dir: &Path, lang: &str) -> Result<(), String> {
    let Some(lang) = asr::LANGS.into_iter().find(|l| *l == lang) else { return Err("Non conosco questa lingua.".into()) };
    let gone = |r: std::io::Result<()>| match r { Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Non riesco a togliere la voce: {e}")), _ => Ok(()) };
    if let Some(v) = voice_for(lang) {
        let m = model(dir, v);
        gone(std::fs::remove_file(&m))?;
        gone(std::fs::remove_file(manual(&m)))?;
    }
    if !together(dir, lang).1 { gone(asr::forget(dir, lang))?; }
    // without voices the program has nothing to say
    if !VOICES.iter().any(|v| has_voice(dir, v)) { gone(std::fs::remove_dir_all(home(dir).join("piper")))?; }
    Ok(())
}

// ---------------------------------------------------------------- speaking
struct Speaker {
    voice: &'static str,
    /// Dropped, it ends
    _child: tokio::process::Child,
    to: tokio::process::ChildStdin,
    from: tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    used: std::time::Instant,
}
/// The program stays open between a sentence and the next: to read the voice again would take longer than to speak.
static SPEAKER: tokio::sync::Mutex<Option<Speaker>> = tokio::sync::Mutex::const_new(None);
const REST: std::time::Duration = std::time::Duration::from_secs(120);
/// A sentence, not a page.
const LONGEST: usize = 1500;

/// One sentence → the sound of it (a WAV, in base64).
#[tauri::command]
pub async fn tts_speak(text: String, lang: String, ctrl: State<'_, Arc<AppController>>) -> Result<String, String> {
    use base64::Engine;
    speak(&ctrl.data_dir, &text, &lang).await.map(|b| base64::engine::general_purpose::STANDARD.encode(b))
}

async fn speak(dir: &Path, text: &str, lang: &str) -> Result<Vec<u8>, String> {
    let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(LONGEST).collect();
    if !text.chars().any(char::is_alphanumeric) { return Err("Niente da dire.".into()); }
    let v = voice_for(lang).filter(|v| status(dir, v.lang).ready).ok_or("La voce non è ancora scaricata.")?;
    let mut open = SPEAKER.lock().await;
    for again in [false, true] {
        if open.as_ref().is_none_or(|s| s.voice != v.lang) { *open = Some(start(dir, v)?); }
        let Some(s) = open.as_mut() else { break };
        match tokio::time::timeout(std::time::Duration::from_secs(30), say(dir, s, &text)).await {
            Ok(Ok(sound)) => {
                s.used = std::time::Instant::now();
                tauri::async_runtime::spawn(async {
                    tokio::time::sleep(REST + std::time::Duration::from_secs(1)).await;
                    let mut o = SPEAKER.lock().await;
                    if o.as_ref().is_some_and(|s| s.used.elapsed() >= REST) { *o = None; }
                });
                return Ok(sound);
            }
            bad => {
                *open = None; // it ended, or it is stuck: a new one
                if again { return Err(match bad { Ok(Err(e)) => e, _ => "La voce non risponde.".into() }); }
            }
        }
    }
    Err("La voce non risponde.".into())
}

fn start(dir: &Path, v: &'static Voice) -> Result<Speaker, String> {
    use std::process::Stdio;
    use tokio::io::AsyncBufReadExt;
    let mut c = tokio::process::Command::new(program(dir));
    c.arg("--model").arg(model(dir, v)).args(["--json-input", "--quiet", "--sentence_silence", "0.12"]).current_dir(home(dir))
        .env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| format!("La voce non parte: {e}"))?;
    let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else { return Err("La voce non parte.".into()) };
    Ok(Speaker { voice: v.lang, _child: child, to, from: tokio::io::BufReader::new(from).lines(), used: std::time::Instant::now() })
}

/// The words go in as data, never in a command; the sound comes out in a file of ours, that is read and taken away.
async fn say(dir: &Path, s: &mut Speaker, text: &str) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncWriteExt;
    let file = home(dir).join(format!("say-{}.wav", uuid::Uuid::new_v4().simple()));
    let line = format!("{}\n", serde_json::json!({ "text": text, "output_file": file }));
    let out = async {
        s.to.write_all(line.as_bytes()).await.map_err(|e| e.to_string())?;
        s.to.flush().await.map_err(|e| e.to_string())?;
        s.from.next_line().await.map_err(|e| e.to_string())?.ok_or("La voce si è chiusa.")?;
        std::fs::read(&file).map_err(|e| e.to_string())
    }.await;
    let _ = std::fs::remove_file(&file);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_has_its_voice_or_none() {
        assert_eq!(voice_for("it-IT").map(|v| v.lang), Some("it"));
        assert_eq!(voice_for("EN_us").map(|v| v.lang), Some("en"));
        assert!(voice_for("ja").is_none() && voice_for("").is_none());
        let d = std::env::temp_dir().join(format!("daemon-tts-{}", std::process::id()));
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            assert_eq!(status(&d, "it"), Status { engine: "piper", ready: false, size_mb: 90 });
            assert_eq!(status(&d, "ja").engine, "none");
        }
    }

    /// Taken away, a language leaves the others as they were.
    #[test]
    fn a_language_goes_away_alone() {
        let d = std::env::temp_dir().join(format!("daemon-tts-langs-{}", std::process::id()));
        let file = |p: PathBuf, n: u64| { std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::File::create(p).unwrap().set_len(n).unwrap(); };
        let get = |l: &str| langs(&d).into_iter().find(|x| x.lang == l).unwrap();
        let voice = |l: &str| { let v = voice_for(l).unwrap(); let m = model(&d, v); file(manual(&m), 2); file(m, v.size); };
        assert!(langs(&d).len() == 10 && langs(&d).iter().all(|l| !l.ears && !l.removable && l.with.is_empty()));
        for p in ["en-es-it-pt.tzf", "fr-de.tzf", "silero_vad.onnx"] { file(d.join("asr").join(p), 2_000_000); }
        assert_eq!(get("it").with, ["en", "es", "pt"]);
        assert_eq!((get("it").ears_mb, get("ru").ears_mb), (0, 32));
        assert!(langs(&d).iter().all(|l| l.ears_mb <= l.size_mb), "the part is never more than the whole");
        assert!(remove(&d, "../asr").is_err() && remove(&d, "").is_err());
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            file(program(&d), 9);
            voice("it"); voice("en"); voice("fr");
            assert!(get("it").voice && get("it").size_mb == 0 && get("it").with.is_empty() && !get("es").removable);
            assert_eq!((get("es").size_mb, get("ja").engine), (64, "none"));
            remove(&d, "it").unwrap();
            assert!(!get("it").voice && get("it").ears && get("en").voice && get("en").with == ["it", "es", "pt"]);
            remove(&d, "en").unwrap();
            assert!(!get("en").ears && get("fr").voice && get("fr").ears && program(&d).is_file());
        }
        remove(&d, "fr").unwrap();
        assert!(!get("de").ears && !program(&d).exists());
        remove(&d, "fr").unwrap(); // twice is the same
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file that is not the one expected is never put in its place.
    #[tokio::test]
    async fn another_file_is_not_taken() {
        use crate::pretend::{service, Reply};
        let d = std::env::temp_dir().join(format!("daemon-tts-get-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let s = service(|_, _| Reply(200, "application/octet-stream", b"hello".to_vec())).await;
        let right = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        for (size, sha, ok) in [(5, right, true), (5, &right.replace('2', "3")[..], false), (4, right, false), (0, "", false)] {
            let to = d.join("x.bin");
            let _ = std::fs::remove_file(&to);
            assert_eq!(fetch(&s.url, size, sha, &to, 0, 5, &|_| {}).await.is_ok(), ok, "{size} {sha}");
            assert_eq!((to.exists(), to.with_extension("part").exists()), (ok, false));
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// With the real program and voice, already downloaded: `VOCE=<folder like tts/> cargo test --lib live_voice -- --ignored --nocapture`
    #[ignore]
    #[tokio::test]
    async fn live_voice() {
        let d = PathBuf::from(std::env::var("VOCE").unwrap());
        assert!(status(&d, "it").ready, "{:?}", status(&d, "it"));
        for t in ["Ciao! Come va?", "Una riga\ncon \"virgolette\", $(date) e `comandi` che restano parole.", "Fine."] {
            let at = std::time::Instant::now();
            let b = speak(&d, t, "it").await.unwrap();
            println!("{} ms · {} byte · {t:?}", at.elapsed().as_millis(), b.len());
            assert!(b.starts_with(b"RIFF") && b.len() > 15_000);
        }
        assert!(speak(&d, "… — !", "it").await.is_err());
        assert!(std::fs::read_dir(home(&d)).unwrap().flatten().all(|f| !f.file_name().to_string_lossy().starts_with("say-")));
    }
}
