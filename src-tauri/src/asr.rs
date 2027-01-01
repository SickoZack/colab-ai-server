//! Local on-device speech-to-text powered by Telegram's TinyASR (`dkaraush/tinyasr`, Apache-2.0)
//! and quantized INT4 Zipformer models (`TelegramMessenger/TinyASR`, Apache-2.0) + Silero VAD (MIT).
//!
//! Models are downloaded on demand (~30-38 MiB per language pack) into `<data_dir>/asr/` and kept
//! completely offline afterwards. Live sessions run on a dedicated worker thread so `Session<'_>`
//! borrows `Arc<Models>` cleanly with zero `unsafe` code and without blocking Tauri's async runtime.

use base64::Engine;
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde::Serialize;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::oneshot;

use crate::AppController;

const HF_BASE: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models";
const VAD_GZ: &str = "silero_vad.onnx.gz";
const VAD_FILE: &str = "silero_vad.onnx";
/// Maximum decoded audio samples per single IPC chunk (~5 seconds at 16 kHz) to bound memory.
const MAX_CHUNK_SAMPLES: usize = 16_000 * 5;
/// Hard bounds on model archive download and gzip decompression to prevent disk exhaustion / gzip bombs.
const MAX_DOWNLOAD_BYTES: u64 = 120 * 1024 * 1024;
const MAX_DECOMPRESSED_BYTES: u64 = 220 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PackSpec {
    pub pack: &'static str,
    pub lang: &'static str,
    pub size_mb: u32,
}

/// The languages it understands.
pub(crate) const LANGS: [&str; 10] = ["it", "en", "es", "fr", "de", "pt", "ru", "uk", "zh", "ja"];

/// Maps an app language code (`it`, `en`, `es`, `ru`, `zh`, `ja`, `fr`, `de`, `pt`, `uk`) to the
/// matching TinyASR INT4 model pack and recognizer language code.
pub(crate) fn pack_for_lang(raw: &str) -> PackSpec {
    let base = raw.trim().split(['-', '_']).next().unwrap_or("en").to_ascii_lowercase();
    match base.as_str() {
        "it" => PackSpec { pack: "en-es-it-pt", lang: "it", size_mb: 34 },
        "es" => PackSpec { pack: "en-es-it-pt", lang: "es", size_mb: 34 },
        "pt" => PackSpec { pack: "en-es-it-pt", lang: "pt", size_mb: 34 },
        "en" => PackSpec { pack: "en-es-it-pt", lang: "en", size_mb: 34 },
        "ru" => PackSpec { pack: "en-ru-uk", lang: "ru", size_mb: 32 },
        "uk" => PackSpec { pack: "en-ru-uk", lang: "uk", size_mb: 32 },
        "fr" => PackSpec { pack: "fr-de", lang: "fr", size_mb: 34 },
        "de" => PackSpec { pack: "fr-de", lang: "de", size_mb: 34 },
        "zh" => PackSpec { pack: "zh", lang: "zh", size_mb: 35 },
        "ja" => PackSpec { pack: "ja", lang: "ja", size_mb: 35 },
        _ => PackSpec { pack: "en-es-it-pt", lang: "en", size_mb: 34 },
    }
}

/// Is there what is needed to understand this language?
pub(crate) fn has(data_dir: &Path, lang: &str) -> bool { files_ready(data_dir, pack_for_lang(lang).pack) }

/// Takes away the file of a language, and with it the ones that are in the same file.
pub(crate) fn forget(data_dir: &Path, lang: &str) -> std::io::Result<()> {
    let pack = pack_for_lang(lang).pack;
    let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    if loaded.as_ref().is_some_and(|l| l.0 == pack) {
        stop_active_session();
        *loaded = None;
    }
    std::fs::remove_file(pack_paths(data_dir, pack).0)
}

fn asr_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("asr")
}

fn pack_paths(data_dir: &Path, pack: &str) -> (PathBuf, PathBuf) {
    let dir = asr_dir(data_dir);
    (dir.join(format!("{pack}.tzf")), dir.join(VAD_FILE))
}

fn files_ready(data_dir: &Path, pack: &str) -> bool {
    let (asr, vad) = pack_paths(data_dir, pack);
    std::fs::metadata(&asr).is_ok_and(|m| m.len() > 1_000_000)
        && std::fs::metadata(&vad).is_ok_and(|m| m.len() > 100_000)
}

/// Joins TinyASR words into natural text, respecting `Word::join` (no leading space for CJK / glued tokens).
pub(crate) fn format_words(words: &[tinyasr::Word]) -> String {
    let mut out = String::new();
    for w in words {
        if w.text.is_empty() {
            continue;
        }
        if !out.is_empty() && !w.join && !out.ends_with('\n') && !w.text.starts_with('\n') {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out.trim().to_string()
}

/// Decodes base64-encoded little-endian 16-bit signed PCM mono 16 kHz audio into `f32` in `[-1.0, 1.0]`.
pub(crate) fn decode_pcm_i16_b64(b64: &str) -> Result<Vec<f32>, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.trim())
        .map_err(|e| format!("Audio base64 non valido: {e}"))?;
    if bytes.len() % 2 != 0 {
        return Err("Chunk audio PCM incompleto.".into());
    }
    let count = bytes.len() / 2;
    if count > MAX_CHUNK_SAMPLES {
        return Err("Chunk audio troppo grande.".into());
    }
    let mut out = Vec::with_capacity(count);
    let (pairs, _) = bytes.as_chunks::<2>();
    for &pair in pairs {
        let s = i16::from_le_bytes(pair);
        out.push(f32::from(s) / 32768.0);
    }
    Ok(out)
}

// ---------------------------------------------------------------- cached models + live worker

static DOWNLOADING: AtomicBool = AtomicBool::new(false);
static MIC_ALLOWED: AtomicBool = AtomicBool::new(false);
static LOADED: Mutex<Option<(String, Arc<tinyasr::Models>)>> = Mutex::new(None);
static SESSION: Mutex<Option<mpsc::SyncSender<Cmd>>> = Mutex::new(None);

/// True only while an explicit user dictation session is active; used to gate WebView microphone requests.
pub fn mic_allowed() -> bool {
    MIC_ALLOWED.load(Ordering::SeqCst)
}

enum Cmd {
    Push(Vec<f32>, oneshot::Sender<Result<TranscriptChunk, String>>),
    Finish(oneshot::Sender<Result<String, String>>),
    Cancel,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AsrStatus {
    pub ready: bool,
    pub downloading: bool,
    pub pack: String,
    pub lang: String,
    pub size_mb: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptChunk {
    pub committed: String,
    pub partial: String,
    pub text: String,
    /// Who speaks has finished what they wanted to say
    pub ended: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProgressEvent<'a> {
    stage: &'a str,
    percent: u8,
    pack: &'a str,
}

fn load_models(data_dir: &Path, pack: &str) -> Result<Arc<tinyasr::Models>, String> {
    {
        let guard = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_pack, m)) = guard.as_ref() {
            if cached_pack == pack {
                return Ok(Arc::clone(m));
            }
        }
    }
    let (asr_path, vad_path) = pack_paths(data_dir, pack);
    let mut models = tinyasr::Models::load_file(&asr_path, &vad_path)
        .map_err(|e| format!("Impossibile caricare il modello vocale ({pack}): {e}"))?;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 4))
        .unwrap_or(2);
    models.set_threads(threads);
    let arc = Arc::new(models);
    let mut guard = LOADED.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some((pack.to_string(), Arc::clone(&arc)));
    Ok(arc)
}

async fn download_and_gunzip(
    url: &str,
    dest: &Path,
    app: &AppHandle,
    pack: &str,
    pct_base: u8,
    pct_span: u8,
) -> Result<(), String> {
    let dir = dest.parent().ok_or("Cartella ASR non valida")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("Errore creazione cartella ASR: {e}"))?;

    let tmp_gz = dest.with_extension("download.gz");
    let tmp_out = dest.with_extension("download.tmp");
    let _ = std::fs::remove_file(&tmp_gz);
    let _ = std::fs::remove_file(&tmp_out);

    let client = crate::http_client_builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("Errore client HTTP: {e}"))?;

    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Download modello vocale fallito: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download modello vocale rifiutato (HTTP {}).", resp.status()));
    }

    struct TempGuard(Option<std::path::PathBuf>);
    impl Drop for TempGuard {
        fn drop(&mut self) {
            if let Some(p) = self.0.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    let total = resp.content_length().unwrap_or(0);
    let mut gz_guard = TempGuard(Some(tmp_gz.clone()));
    let mut file = tokio::fs::File::create(&tmp_gz)
        .await
        .map_err(|e| format!("Impossibile salvare il modello vocale: {e}"))?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = pct_base;

    use tokio::io::AsyncWriteExt;
    while let Some(chunk) = stream.next().await {
        let data = chunk.map_err(|e| format!("Connessione interrotta durante il download vocale: {e}"))?;
        file.write_all(&data)
            .await
            .map_err(|e| format!("Errore scrittura modello vocale: {e}"))?;
        downloaded += data.len() as u64;
        if downloaded > MAX_DOWNLOAD_BYTES {
            drop(file);
            return Err("Archivio modello vocale troppo grande.".into());
        }
        if total > 0 {
            let frac = ((downloaded as f64 / total as f64).min(1.0) * f64::from(pct_span)) as u8;
            let pct = pct_base.saturating_add(frac).min(95);
            if pct > last_pct {
                last_pct = pct;
                let _ = app.emit("asr-progress", ProgressEvent { stage: "download", percent: pct, pack });
            }
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("Errore flush modello vocale: {e}"))?;
    drop(file);

    let _ = app.emit("asr-progress", ProgressEvent { stage: "extract", percent: 96, pack });

    // Decompress off the async runtime
    let gz_path = tmp_gz.clone();
    let out_path = tmp_out.clone();
    let final_path = dest.to_path_buf();
    gz_guard.0 = None;
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let _gz_cleanup = TempGuard(Some(gz_path.clone()));
        let mut out_cleanup = TempGuard(Some(out_path.clone()));
        let gz_file = std::fs::File::open(&gz_path)
            .map_err(|e| format!("Impossibile aprire archivio modello vocale: {e}"))?;
        let mut decoder = GzDecoder::new(gz_file);
        let mut out_file = std::fs::File::create(&out_path)
            .map_err(|e| format!("Impossibile creare file modello vocale: {e}"))?;
        let mut buf = [0u8; 64 * 1024];
        let mut written: u64 = 0;
        loop {
            let n = decoder.read(&mut buf).map_err(|e| format!("Errore decompressione modello vocale: {e}"))?;
            if n == 0 {
                break;
            }
            out_file.write_all(&buf[..n]).map_err(|e| format!("Errore scrittura decompressione: {e}"))?;
            written += n as u64;
            if written > MAX_DECOMPRESSED_BYTES {
                return Err("Modello vocale decompresso oltre il limite consentito.".into());
            }
        }
        out_file.flush().map_err(|e| format!("Errore flush decompressione: {e}"))?;
        drop(out_file);
        if written < 10_000 {
            return Err("File modello vocale vuoto o danneggiato.".into());
        }
        std::fs::rename(&out_path, &final_path).map_err(|e| format!("Errore finalizzazione modello vocale: {e}"))?;
        out_cleanup.0 = None;
        Ok(())
    })
    .await
    .map_err(|e| format!("Errore thread decompressione: {e}"))??;

    Ok(())
}

fn spawn_session_worker(models: Arc<tinyasr::Models>, lang: String) -> Result<mpsc::SyncSender<Cmd>, String> {
    let (tx, rx) = mpsc::sync_channel::<Cmd>(32);
    let (init_tx, init_rx) = mpsc::sync_channel::<Result<(), String>>(1);

    std::thread::Builder::new()
        .name("daemon-tinyasr".into())
        .spawn(move || {
            let opt = tinyasr::Options {
                low_cpu: cfg!(target_os = "android"),
                ..tinyasr::Options::default()
            };
            let mut session = match tinyasr::Session::new(&models, &lang, opt) {
                Ok(s) => {
                    let _ = init_tx.send(Ok(()));
                    s
                }
                Err(e) => {
                    let _ = init_tx.send(Err(format!("Errore avvio sessione vocale ({lang}): {e}")));
                    return;
                }
            };

            let mut committed: Vec<tinyasr::Word> = Vec::new();
            let mut partial: Vec<tinyasr::Word> = Vec::new();

            let apply = |events: Vec<tinyasr::Event>, committed: &mut Vec<tinyasr::Word>, partial: &mut Vec<tinyasr::Word>| {
                for ev in events {
                    match ev {
                        tinyasr::Event::Commit(words) => {
                            committed.extend(words);
                            partial.clear();
                        }
                        tinyasr::Event::Replace(words) => {
                            *committed = words;
                            partial.clear();
                        }
                        tinyasr::Event::Partial { open, tail } => {
                            partial.clear();
                            partial.extend(open);
                            partial.extend(tail);
                        }
                        tinyasr::Event::Eou { .. } => {}
                    }
                }
            };

            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Push(samples, reply) => {
                        let events = session.push(&samples);
                        let ended = events.iter().any(|e| matches!(e, tinyasr::Event::Eou { .. }));
                        apply(events, &mut committed, &mut partial);
                        let mut all = Vec::with_capacity(committed.len() + partial.len());
                        all.extend(committed.iter().cloned());
                        all.extend(partial.iter().cloned());
                        let _ = reply.send(Ok(TranscriptChunk {
                            committed: format_words(&committed),
                            partial: format_words(&partial),
                            text: format_words(&all),
                            ended,
                        }));
                    }
                    Cmd::Finish(reply) => {
                        let events = session.finish();
                        apply(events, &mut committed, &mut partial);
                        let mut all = Vec::with_capacity(committed.len() + partial.len());
                        all.extend(committed.iter().cloned());
                        all.extend(partial.iter().cloned());
                        let _ = reply.send(Ok(format_words(&all)));
                        break;
                    }
                    Cmd::Cancel => break,
                }
            }
        })
        .map_err(|e| format!("Impossibile avviare il thread vocale: {e}"))?;

    init_rx
        .recv()
        .map_err(|_| "Thread vocale terminato inaspettatamente.".to_string())??;
    Ok(tx)
}

fn stop_active_session() {
    MIC_ALLOWED.store(false, Ordering::SeqCst);
    if let Some(tx) = SESSION.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.try_send(Cmd::Cancel);
    }
}

// ---------------------------------------------------------------- Tauri commands

#[tauri::command]
pub async fn asr_status(lang: Option<String>, ctrl: State<'_, Arc<AppController>>) -> Result<AsrStatus, String> {
    let spec = pack_for_lang(lang.as_deref().unwrap_or("it"));
    Ok(AsrStatus {
        ready: files_ready(&ctrl.data_dir, spec.pack),
        downloading: DOWNLOADING.load(Ordering::SeqCst),
        pack: spec.pack.to_string(),
        lang: spec.lang.to_string(),
        size_mb: spec.size_mb,
    })
}

#[tauri::command]
/// `load: false` = only downloaded, for later.
pub async fn asr_prepare(lang: Option<String>, load: Option<bool>, app: AppHandle, ctrl: State<'_, Arc<AppController>>) -> Result<AsrStatus, String> {
    let spec = pack_for_lang(lang.as_deref().unwrap_or("it"));
    let data_dir = ctrl.data_dir.clone();

    if !files_ready(&data_dir, spec.pack) {
        if DOWNLOADING.swap(true, Ordering::SeqCst) {
            return Err("Download del modello vocale già in corso.".into());
        }
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) { DOWNLOADING.store(false, Ordering::SeqCst); }
        }
        let _reset = Reset;

        let base = crate::update::pretend("COLAB_AB_VOICES").unwrap_or_else(|| HF_BASE.into());
        let (asr_path, vad_path) = pack_paths(&data_dir, spec.pack);
        let _ = app.emit("asr-progress", ProgressEvent { stage: "download", percent: 2, pack: spec.pack });

        if !std::fs::metadata(&vad_path).is_ok_and(|m| m.len() > 100_000) {
            download_and_gunzip(&format!("{base}/{VAD_GZ}"), &vad_path, &app, spec.pack, 2, 6).await?;
        }
        if !std::fs::metadata(&asr_path).is_ok_and(|m| m.len() > 1_000_000) {
            let url = format!("{base}/{}.tzf.gz", spec.pack);
            download_and_gunzip(&url, &asr_path, &app, spec.pack, 8, 87).await?;
        }
    }

    if load != Some(false) {
        let _ = app.emit("asr-progress", ProgressEvent { stage: "load", percent: 98, pack: spec.pack });
        let pack = spec.pack.to_string();
        tokio::task::spawn_blocking(move || load_models(&data_dir, &pack))
            .await
            .map_err(|e| format!("Errore caricamento modello vocale: {e}"))??;
    }
    let _ = app.emit("asr-progress", ProgressEvent { stage: "ready", percent: 100, pack: spec.pack });

    Ok(AsrStatus {
        ready: true,
        downloading: false,
        pack: spec.pack.to_string(),
        lang: spec.lang.to_string(),
        size_mb: spec.size_mb,
    })
}

#[tauri::command]
pub async fn asr_start(lang: Option<String>, ctrl: State<'_, Arc<AppController>>) -> Result<AsrStatus, String> {
    let spec = pack_for_lang(lang.as_deref().unwrap_or("it"));
    let data_dir = ctrl.data_dir.clone();
    if !files_ready(&data_dir, spec.pack) {
        return Err("Modello vocale non ancora scaricato.".into());
    }
    stop_active_session();
    let pack = spec.pack.to_string();
    let models = tokio::task::spawn_blocking(move || load_models(&data_dir, &pack))
        .await
        .map_err(|e| format!("Errore caricamento modello vocale: {e}"))??;
    let tx = spawn_session_worker(models, spec.lang.to_string())?;
    *SESSION.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    MIC_ALLOWED.store(true, Ordering::SeqCst);
    Ok(AsrStatus {
        ready: true,
        downloading: false,
        pack: spec.pack.to_string(),
        lang: spec.lang.to_string(),
        size_mb: spec.size_mb,
    })
}

#[tauri::command]
pub async fn asr_push(samples_b64: String) -> Result<TranscriptChunk, String> {
    let pcm = decode_pcm_i16_b64(&samples_b64)?;
    let tx = SESSION
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .ok_or("Nessuna dettatura attiva.")?;
    let (reply_tx, reply_rx) = oneshot::channel();
    tx.send(Cmd::Push(pcm, reply_tx))
        .map_err(|_| "Sessione vocale chiusa.".to_string())?;
    reply_rx.await.map_err(|_| "Sessione vocale interrotta.".to_string())?
}

#[tauri::command]
pub async fn asr_finish() -> Result<String, String> {
    MIC_ALLOWED.store(false, Ordering::SeqCst);
    let tx = SESSION.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(tx) = tx else {
        return Ok(String::new());
    };
    let (reply_tx, reply_rx) = oneshot::channel();
    if tx.send(Cmd::Finish(reply_tx)).is_err() {
        return Ok(String::new());
    }
    reply_rx.await.unwrap_or(Ok(String::new()))
}

#[tauri::command]
pub async fn asr_cancel() -> Result<(), String> {
    stop_active_session();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_every_supported_language_to_right_pack() {
        assert_eq!(pack_for_lang("it"), PackSpec { pack: "en-es-it-pt", lang: "it", size_mb: 34 });
        assert_eq!(pack_for_lang("it-IT"), PackSpec { pack: "en-es-it-pt", lang: "it", size_mb: 34 });
        assert_eq!(pack_for_lang("en_US"), PackSpec { pack: "en-es-it-pt", lang: "en", size_mb: 34 });
        assert_eq!(pack_for_lang("es"), PackSpec { pack: "en-es-it-pt", lang: "es", size_mb: 34 });
        assert_eq!(pack_for_lang("ru"), PackSpec { pack: "en-ru-uk", lang: "ru", size_mb: 32 });
        assert_eq!(pack_for_lang("zh-CN"), PackSpec { pack: "zh", lang: "zh", size_mb: 35 });
        assert_eq!(pack_for_lang("ja"), PackSpec { pack: "ja", lang: "ja", size_mb: 35 });
        assert_eq!(pack_for_lang("xx"), PackSpec { pack: "en-es-it-pt", lang: "en", size_mb: 34 });
    }

    #[test]
    fn formats_spaced_and_joined_words() {
        let words = vec![
            tinyasr::Word { text: "Ciao,".into(), start: 0.0, end: 0.3, join: false },
            tinyasr::Word { text: "come".into(), start: 0.3, end: 0.5, join: false },
            tinyasr::Word { text: "stai?".into(), start: 0.5, end: 0.8, join: false },
        ];
        assert_eq!(format_words(&words), "Ciao, come stai?");

        let cjk = vec![
            tinyasr::Word { text: "你".into(), start: 0.0, end: 0.2, join: true },
            tinyasr::Word { text: "好".into(), start: 0.2, end: 0.4, join: true },
        ];
        assert_eq!(format_words(&cjk), "你好");
    }

    #[test]
    fn decodes_pcm_i16_base64_and_rejects_bad_chunks() {
        let raw: Vec<u8> = [0i16, 16384i16, -32768i16].iter().flat_map(|s| s.to_le_bytes()).collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
        let pcm = decode_pcm_i16_b64(&b64).unwrap();
        assert_eq!(pcm.len(), 3);
        assert!((pcm[0] - 0.0).abs() < 1e-6);
        assert!((pcm[1] - 0.5).abs() < 1e-4);
        assert!((pcm[2] + 1.0).abs() < 1e-6);
        assert!(decode_pcm_i16_b64("%%%").is_err());
        assert!(decode_pcm_i16_b64(&base64::engine::general_purpose::STANDARD.encode([1u8])).is_err());
    }
}
