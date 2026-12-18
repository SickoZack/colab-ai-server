//! Tools the chat agent gets from the app itself: an in-app browser it can drive (Linux: its own
//! window, Android: a native WebView over the app), a preview of web apps it builds, and image/video
//! generation on the GPU session that runs a media model.

use crate::catalog::{model_by_id, ModelCategory};
use crate::chat::{HostFuture, ToolHost};
use crate::AppController;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

// ---------------------------------------------------------------- browser scripts (shared)

/// Marks visible interactive elements with data-ai-id and returns a compact text snapshot.
const SNAPSHOT_JS: &str = r#"(function(){
  try {
    var els = [], n = 0;
    document.querySelectorAll('[data-ai-id]').forEach(function(e){ e.removeAttribute('data-ai-id'); });
    var q = 'a[href],button,input,select,textarea,[role=button],[role=link],[role=tab],[role=menuitem],[role=checkbox],[contenteditable=true],summary';
    document.querySelectorAll(q).forEach(function(e){
      if (n >= 150) return;
      var r = e.getBoundingClientRect();
      var st = getComputedStyle(e);
      if (r.width < 2 || r.height < 2 || st.visibility === 'hidden' || st.display === 'none') return;
      var lab = e.labels && e.labels[0] ? e.labels[0].innerText : '';
      var isChoice = e.type === 'checkbox' || e.type === 'radio';
      var label = ((isChoice ? lab || e.getAttribute('aria-label') : '') || e.innerText || (e.tagName === 'INPUT' && !isChoice ? e.value : '') || lab || e.getAttribute('aria-label') || e.getAttribute('placeholder') || e.getAttribute('title') || e.getAttribute('name') || '').trim().replace(/\s+/g,' ').slice(0, 80);
      var tag = e.tagName.toLowerCase();
      if (tag === 'input') tag = 'input[' + (e.type || 'text') + ']';
      if (isChoice) tag += e.checked ? ' (selezionato)' : '';
      if (!label && tag === 'a') return;
      n++;
      e.setAttribute('data-ai-id', String(n));
      var extra = e.tagName === 'A' && e.href ? ' -> ' + e.href.slice(0, 120) : '';
      els.push('[' + n + '] ' + tag + ' "' + label + '"' + extra);
    });
    var main = document.querySelector('main, article, [role=main]') || document.body;
    var text = (main ? main.innerText : '').replace(/\n{3,}/g, '\n\n').slice(0, 9000);
    return JSON.stringify({ url: location.href, title: document.title, text: text, els: els, scroll: Math.round(scrollY), height: document.body ? document.body.scrollHeight : 0 });
  } catch (err) { return JSON.stringify({ error: String(err) }); }
})()"#;

fn click_js(id: u64) -> String {
    format!(
        r#"(function(){{var e=document.querySelector('[data-ai-id="{id}"]');if(!e)return 'Elemento {id} non trovato: rileggi la pagina';e.scrollIntoView({{block:'center'}});e.focus&&e.focus();e.click();return 'ok';}})()"#
    )
}

fn type_js(id: u64, text: &str, submit: bool) -> String {
    let t = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(function(){{var e=document.querySelector('[data-ai-id="{id}"]');if(!e)return 'Elemento {id} non trovato: rileggi la pagina';
e.scrollIntoView({{block:'center'}});e.focus();
if(e.isContentEditable){{e.textContent={t};}}else{{var p=e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;var s=Object.getOwnPropertyDescriptor(p,'value');s&&s.set?s.set.call(e,{t}):(e.value={t});}}
e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));
if({submit}){{var k={{key:'Enter',code:'Enter',keyCode:13,which:13,bubbles:true}};e.dispatchEvent(new KeyboardEvent('keydown',k));e.dispatchEvent(new KeyboardEvent('keyup',k));if(e.form){{e.form.requestSubmit?e.form.requestSubmit():e.form.submit();}}}}
return 'ok';}})()"#
    )
}

fn scroll_js(down: bool) -> String {
    format!("(function(){{window.scrollBy(0,{}*innerHeight*0.85);return 'ok';}})()", if down { 1 } else { -1 })
}

// ---------------------------------------------------------------- platform layer

static NEXT_REQ: AtomicU64 = AtomicU64::new(1);
fn pending() -> &'static Mutex<HashMap<u64, oneshot::Sender<Result<String, String>>>> {
    static P: OnceLock<Mutex<HashMap<u64, oneshot::Sender<Result<String, String>>>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Reply from the UI for a browser request (Android WebView path)
#[tauri::command]
pub fn agent_browser_reply(req: u64, ok: bool, data: String) {
    if let Some(tx) = pending().lock().ok().and_then(|mut m| m.remove(&req)) {
        let _ = tx.send(if ok { Ok(data) } else { Err(data) });
    }
}

/// Round trip through the UI: used on Android, where the WebView lives in Kotlin.
#[allow(dead_code)]
async fn via_ui(app: &AppHandle, op: &str, arg: &str) -> Result<String, String> {
    let req = NEXT_REQ.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = oneshot::channel();
    if let Ok(mut m) = pending().lock() {
        m.insert(req, tx);
    }
    let _ = app.emit("agent-browser", json!({ "req": req, "op": op, "arg": arg }));
    match tokio::time::timeout(Duration::from_secs(45), rx).await {
        Ok(Ok(r)) => r,
        _ => {
            if let Ok(mut m) = pending().lock() {
                m.remove(&req);
            }
            Err("Il browser non ha risposto in tempo.".into())
        }
    }
}

#[cfg(target_os = "linux")]
mod desktop {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use tauri::{LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl, WebviewWindowBuilder};

    pub const LABEL: &str = "agent-browser";
    /// true: the browser sits in a panel beside the chat (like Claude); false: its own window
    pub static DOCKED: AtomicBool = AtomicBool::new(true);
    /// panel area reported by the UI, logical px inside the main window
    pub static RECT: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);

    fn is_window(app: &AppHandle) -> bool {
        app.get_webview_window(LABEL).is_some()
    }

    fn default_rect(app: &AppHandle) -> (f64, f64, f64, f64) {
        let (w, h) = app
            .get_window("main")
            .and_then(|w| Some((w.inner_size().ok()?, w.scale_factor().ok()?)))
            .map(|(s, f)| (s.width as f64 / f, s.height as f64 / f))
            .unwrap_or((1200.0, 800.0));
        let bw = (w * 0.45).max(360.0);
        (w - bw, 56.0, bw, (h - 56.0).max(200.0))
    }

    async fn build_window(app: &AppHandle, url: tauri::Url) -> Result<(), String> {
        let app2 = app.clone();
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            let r = WebviewWindowBuilder::new(&app2, LABEL, WebviewUrl::External(url))
                .title("Browser dell'agente · Colab AI")
                .inner_size(1180.0, 860.0)
                .build()
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(r);
        })
        .map_err(|e| e.to_string())?;
        rx.await.map_err(|_| "Finestra del browser non creata".to_string())?
    }

    async fn build_docked(app: &AppHandle, url: tauri::Url) -> Result<(), String> {
        let _ = app.emit("agent-browser-dock", json!({ "open": true, "url": url.as_str() }));
        // the UI answers with the panel area; fall back to the right side of the window
        for _ in 0..15 {
            if RECT.lock().unwrap().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (x, y, w, h) = RECT.lock().unwrap().unwrap_or_else(|| default_rect(app));
        let win = app.get_window("main").ok_or("Finestra principale non trovata")?;
        tokio::task::spawn_blocking(move || {
            win.add_child(WebviewBuilder::new(LABEL, WebviewUrl::External(url)), LogicalPosition::new(x, y), LogicalSize::new(w, h))
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    pub async fn open(app: &AppHandle, url: &str) -> Result<(), String> {
        let parsed: tauri::Url = url.parse().map_err(|_| format!("Indirizzo non valido: {url}"))?;
        if let Some(wv) = app.get_webview(LABEL) {
            wv.navigate(parsed.clone()).map_err(|e| e.to_string())?;
            if let Some(w) = app.get_webview_window(LABEL) {
                let _ = w.show();
            } else {
                let _ = app.emit("agent-browser-dock", json!({ "open": true, "url": parsed.as_str() }));
            }
            return Ok(());
        }
        if DOCKED.load(Ordering::SeqCst) {
            build_docked(app, parsed).await
        } else {
            build_window(app, parsed).await
        }
    }

    pub async fn eval(app: &AppHandle, js: &str) -> Result<String, String> {
        let w = app.get_webview(LABEL).ok_or("Il browser non è aperto: usa prima browser_open.")?;
        let (tx, rx) = oneshot::channel::<Result<String, String>>();
        let js = js.to_string();
        w.with_webview(move |pv| {
            use webkit2gtk::WebViewExt;
            use javascriptcore::ValueExt;
            let view = pv.inner();
            view.evaluate_javascript(&js, None, None, None::<&webkit2gtk::gio::Cancellable>, move |res| {
                let out = match res {
                    Ok(v) => Ok(v.to_str().to_string()),
                    Err(e) => Err(e.to_string()),
                };
                let _ = tx.send(out);
            });
        })
        .map_err(|e| e.to_string())?;
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(r)) => r,
            _ => Err("La pagina non ha risposto.".into()),
        }
    }

    pub fn bounds(app: &AppHandle, x: f64, y: f64, w: f64, h: f64, visible: bool) {
        if visible && w > 20.0 && h > 20.0 {
            *RECT.lock().unwrap() = Some((x, y, w, h));
        }
        if is_window(app) {
            return;
        }
        if let Some(wv) = app.get_webview(LABEL) {
            if visible && w > 20.0 && h > 20.0 {
                let _ = wv.set_position(LogicalPosition::new(x, y));
                let _ = wv.set_size(LogicalSize::new(w, h));
                let _ = wv.show();
            } else {
                let _ = wv.hide();
            }
        }
    }

    fn current_url(app: &AppHandle) -> Option<tauri::Url> {
        app.get_webview(LABEL).and_then(|w| w.url().ok())
    }

    pub async fn detach(app: &AppHandle) -> Result<(), String> {
        DOCKED.store(false, Ordering::SeqCst);
        let url = current_url(app);
        if !is_window(app) {
            if let Some(wv) = app.get_webview(LABEL) {
                let _ = wv.close();
            }
        }
        let _ = app.emit("agent-browser-dock", json!({ "open": false, "detached": true }));
        if let Some(u) = url {
            tokio::time::sleep(Duration::from_millis(150)).await;
            if !is_window(app) {
                build_window(app, u).await?;
            }
        }
        Ok(())
    }

    pub async fn attach(app: &AppHandle) -> Result<(), String> {
        DOCKED.store(true, Ordering::SeqCst);
        let url = current_url(app);
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.close();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let u = url.map(|u| u.to_string()).unwrap_or_else(|| "https://duckduckgo.com/".into());
        open(app, &u).await
    }

    pub fn close(app: &AppHandle) {
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.close();
        } else if let Some(wv) = app.get_webview(LABEL) {
            let _ = wv.close();
        }
        let _ = app.emit("agent-browser-dock", json!({ "open": false }));
    }
}

async fn b_open(app: &AppHandle, url: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        desktop::open(app, url).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        via_ui(app, "open", url).await.map(|_| ())
    }
}

async fn b_eval(app: &AppHandle, js: &str) -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        desktop::eval(app, js).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        via_ui(app, "eval", js).await
    }
}

/// Waits for the page to finish loading (or 15 s), then a short settle for scripts.
async fn wait_loaded(app: &AppHandle) {
    tokio::time::sleep(Duration::from_millis(600)).await;
    // a freshly created view sits on about:blank until the real page starts loading
    for _ in 0..30 {
        if let Ok(s) = b_eval(app, "document.readyState + '|' + location.href").await {
            if s.starts_with("complete") && !s.contains("about:blank") {
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
}

async fn snapshot(app: &AppHandle) -> Result<String, String> {
    let raw = b_eval(app, SNAPSHOT_JS).await?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Pagina non leggibile".to_string())?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(format!("Errore nella pagina: {e}"));
    }
    let _ = app.emit("agent-browser-url", v["url"].as_str().unwrap_or(""));
    let els: Vec<String> = v.get("els").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(format!(
        "URL: {}\nTitolo: {}\nScorrimento: {} / {} px\n\n--- Testo visibile ---\n{}\n\n--- Elementi interattivi (usa il numero con browser_click / browser_type) ---\n{}",
        v["url"].as_str().unwrap_or(""),
        v["title"].as_str().unwrap_or(""),
        v["scroll"], v["height"],
        v["text"].as_str().unwrap_or(""),
        els.join("\n")
    ))
}

/// Opens the in-app browser for the user (button in the chat), no agent involved.
#[tauri::command]
pub async fn open_agent_browser(url: Option<String>, app: AppHandle) -> Result<(), String> {
    let u = url.filter(|u| !u.trim().is_empty()).unwrap_or_else(|| "https://duckduckgo.com/".into());
    b_open(&app, &normalize_url(&u)).await
}

fn normalize_url(u: &str) -> String {
    let u = u.trim();
    if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("file://") {
        u.to_string()
    } else if u.starts_with('/') {
        format!("file://{u}")
    } else {
        format!("https://{u}")
    }
}

// ---------------------------------------------------------------- the host

pub struct AppToolHost {
    app: AppHandle,
    ctrl: Arc<AppController>,
    workspace: std::path::PathBuf,
    browser: bool,
    media: Option<(ModelCategory, String)>,
}

/// Which media model can the chat use right now (second session first, then the main one)
async fn media_available(ctrl: &AppController) -> Option<(ModelCategory, String)> {
    let mut slots: Vec<&AppController> = vec![];
    let ms = ctrl.media_slot();
    if let Some(m) = ms.as_deref() {
        slots.push(m);
    }
    slots.push(ctrl);
    for c in slots {
        let st = c.inner.lock().await;
        if st.snapshot.is_running && !st.snapshot.active_url.is_empty() {
            let m = model_by_id(&st.snapshot.active_model_id);
            if !m.is_llm() {
                return Some((m.category, m.label.clone()));
            }
        }
    }
    None
}

pub async fn build_host(app: &AppHandle, ctrl: &Arc<AppController>, workspace: std::path::PathBuf, agent_mode: bool, web: bool) -> Option<Arc<dyn ToolHost>> {
    if !agent_mode && !web {
        return None;
    }
    let media = if agent_mode { media_available(ctrl).await } else { None };
    Some(Arc::new(AppToolHost { app: app.clone(), ctrl: Arc::clone(ctrl), workspace, browser: true, media }))
}

fn tool(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": desc,
        "parameters": { "type": "object", "properties": props, "required": required } } })
}

impl ToolHost for AppToolHost {
    fn tools(&self) -> Vec<Value> {
        let mut v = vec![];
        if self.browser {
            v.push(tool("browser_open", "Apre un URL nel browser integrato (pagine dinamiche, siti che il semplice fetch non legge, moduli, login fatti dall'utente). Restituisce testo e elementi numerati.", json!({ "url": { "type": "string" } }), &["url"]));
            v.push(tool("browser_read", "Rilegge la pagina attuale del browser (dopo un clic o un caricamento).", json!({}), &[]));
            v.push(tool("browser_click", "Clicca l'elemento numerato della pagina.", json!({ "element": { "type": "integer" } }), &["element"]));
            v.push(tool("browser_type", "Scrive testo in un campo numerato; submit=true preme Invio.", json!({ "element": { "type": "integer" }, "text": { "type": "string" }, "submit": { "type": "boolean" } }), &["element", "text"]));
            v.push(tool("browser_scroll", "Scorre la pagina su o giù.", json!({ "direction": { "type": "string", "enum": ["down", "up"] } }), &["direction"]));
            v.push(tool("browser_back", "Torna alla pagina precedente.", json!({}), &[]));
            v.push(tool("preview_app", "Apre nel browser integrato un file HTML locale (es. il sito che hai creato) per provarlo; restituisce la pagina e gli errori JavaScript.", json!({ "path": { "type": "string", "description": "Percorso del file .html" } }), &["path"]));
        }
        match &self.media {
            Some((ModelCategory::Image, _)) => v.push(tool("generate_image", "Genera un'immagine con il modello immagini attivo sulla GPU. La salva nella galleria e nella cartella di lavoro (generati/).", json!({
                "prompt": { "type": "string", "description": "Descrizione dettagliata in inglese" },
                "width": { "type": "integer" }, "height": { "type": "integer" } }), &["prompt"])),
            Some((ModelCategory::Video, _)) => v.push(tool("generate_video", "Genera un video con il modello video attivo sulla GPU (alcuni minuti). Lo salva nella galleria e in generati/.", json!({
                "prompt": { "type": "string", "description": "Descrizione dettagliata in inglese" },
                "seconds": { "type": "integer" } }), &["prompt"])),
            _ => {}
        }
        v
    }

    fn prompt_lines(&self) -> Vec<String> {
        let mut l = vec![];
        if self.browser {
            l.push("- Browser integrato: `browser_open` per pagine dinamiche o che `fetch_url` non legge, poi `browser_click`/`browser_type` con i numeri degli elementi. Se serve un login, chiedi all'utente di farlo nella finestra del browser. Per provare un sito che hai creato usa `preview_app`.".to_string());
        }
        if let Some((cat, name)) = &self.media {
            l.push(format!(
                "- Sulla GPU è attivo anche {name}: puoi creare {} con `{}` quando l'utente lo chiede o quando servono (es. immagini per un sito). Mostra il percorso del file creato.",
                if *cat == ModelCategory::Video { "video" } else { "immagini" },
                if *cat == ModelCategory::Video { "generate_video" } else { "generate_image" }
            ));
        }
        l
    }

    fn step_label(&self, name: &str, args: &Value) -> (String, String) {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").chars().take(70).collect::<String>();
        match name {
            "browser_open" => ("browser".into(), format!("Apro nel browser: {}", s("url"))),
            "browser_read" => ("browser".into(), "Leggo la pagina del browser".into()),
            "browser_click" => ("browser".into(), format!("Clicco l'elemento {}", args.get("element").cloned().unwrap_or_default())),
            "browser_type" => ("browser".into(), format!("Scrivo \"{}\"", s("text"))),
            "browser_scroll" => ("browser".into(), format!("Scorro la pagina {}", if s("direction") == "up" { "su" } else { "giù" })),
            "browser_back" => ("browser".into(), "Torno indietro".into()),
            "preview_app" => ("browser".into(), format!("Provo l'app: {}", s("path"))),
            "generate_image" => ("image".into(), format!("Genero immagine: {}", s("prompt"))),
            "generate_video" => ("video".into(), format!("Genero video: {}", s("prompt"))),
            other => ("shell".into(), other.to_string()),
        }
    }

    fn call(&self, name: &str, args: Value) -> HostFuture {
        let app = self.app.clone();
        let ctrl = Arc::clone(&self.ctrl);
        let ws = self.workspace.clone();
        let name = name.to_string();
        Box::pin(async move {
            match name.as_str() {
                "browser_open" => {
                    let url = normalize_url(args.get("url").and_then(|v| v.as_str()).unwrap_or(""));
                    b_open(&app, &url).await?;
                    wait_loaded(&app).await;
                    snapshot(&app).await
                }
                "browser_read" => snapshot(&app).await,
                "browser_click" => {
                    let id = args.get("element").and_then(|v| v.as_u64()).ok_or("Manca element")?;
                    let r = b_eval(&app, &click_js(id)).await?;
                    if !r.contains("ok") {
                        return Ok(r);
                    }
                    wait_loaded(&app).await;
                    snapshot(&app).await
                }
                "browser_type" => {
                    let id = args.get("element").and_then(|v| v.as_u64()).ok_or("Manca element")?;
                    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    let submit = args.get("submit").and_then(|v| v.as_bool()).unwrap_or(false);
                    let r = b_eval(&app, &type_js(id, text, submit)).await?;
                    if !r.contains("ok") {
                        return Ok(r);
                    }
                    if submit {
                        wait_loaded(&app).await;
                    }
                    snapshot(&app).await
                }
                "browser_scroll" => {
                    let down = args.get("direction").and_then(|v| v.as_str()) != Some("up");
                    b_eval(&app, &scroll_js(down)).await?;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    snapshot(&app).await
                }
                "browser_back" => {
                    b_eval(&app, "(function(){history.back();return 'ok'})()").await?;
                    wait_loaded(&app).await;
                    snapshot(&app).await
                }
                "preview_app" => {
                    let p = args.get("path").and_then(|v| v.as_str()).unwrap_or("");
                    let path = if std::path::Path::new(p).is_absolute() { std::path::PathBuf::from(p) } else { ws.join(p) };
                    if !path.is_file() {
                        return Err(format!("File non trovato: {}", path.display()));
                    }
                    b_open(&app, &format!("file://{}", path.display())).await?;
                    // collect JS errors from now on
                    let _ = b_eval(&app, "(function(){window.__aiErr=window.__aiErr||[];window.addEventListener('error',function(e){window.__aiErr.push(e.message+' @'+(e.filename||'')+':'+(e.lineno||''))});return 'ok'})()").await;
                    wait_loaded(&app).await;
                    let errs = b_eval(&app, "JSON.stringify(window.__aiErr||[])").await.unwrap_or_default();
                    let snap = snapshot(&app).await?;
                    Ok(format!("{snap}\n\n--- Errori JavaScript ---\n{}", if errs.trim() == "[]" || errs.is_empty() { "nessuno".to_string() } else { errs }))
                }
                "generate_image" | "generate_video" => generate_media(&ctrl, &ws, &name, &args).await,
                other => Err(format!("Strumento sconosciuto: {other}")),
            }
        })
    }
}

async fn generate_media(ctrl: &AppController, ws: &std::path::Path, name: &str, args: &Value) -> Result<String, String> {
    let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if prompt.is_empty() {
        return Err("Prompt vuoto".into());
    }
    let body = if name == "generate_video" {
        json!({ "mode": "t2v", "prompt": prompt, "seconds": args.get("seconds").and_then(|v| v.as_u64()).unwrap_or(5).clamp(2, 20), "seed": -1 })
    } else {
        json!({ "mode": "t2i", "prompt": prompt, "batch": 1, "seed": -1,
            "width": args.get("width").and_then(|v| v.as_u64()).unwrap_or(1024).clamp(256, 2048),
            "height": args.get("height").and_then(|v| v.as_u64()).unwrap_or(1024).clamp(256, 2048) })
    };
    // wait if the studio is already generating something
    for _ in 0..300 {
        match crate::media::api_call(ctrl, "progress", None).await {
            Ok(p) if p.get("running").and_then(|v| v.as_bool()) == Some(true) => tokio::time::sleep(Duration::from_secs(3)).await,
            _ => break,
        }
    }
    let r = crate::media::api_call(ctrl, "generate", Some(body)).await?;
    let job = r.get("job_id").cloned().unwrap_or(Value::Null);
    let started = std::time::Instant::now();
    let p = loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if started.elapsed() > Duration::from_secs(1500) {
            return Err("Generazione troppo lunga: controlla la tab Immagini e video.".into());
        }
        let p = match crate::media::api_call(ctrl, "progress", None).await {
            Ok(p) => p,
            Err(_) => continue,
        };
        if p.get("running").and_then(|v| v.as_bool()) != Some(true) {
            break p;
        }
    };
    if p.get("job_id") != Some(&job) && !job.is_null() {
        // finished job is not ours (rare race): still report what is there
    }
    let items = p.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if items.is_empty() {
        let why = p.pointer("/info/title").and_then(|v| v.as_str()).unwrap_or("nessun risultato");
        return Err(format!("Generazione non riuscita: {why}"));
    }
    let out_dir = ws.join("generati");
    let _ = std::fs::create_dir_all(&out_dir);
    let mut lines = vec![];
    for it in items {
        let Some(n) = it.get("name").and_then(|v| v.as_str()).map(String::from) else { continue };
        let mut meta = it.clone();
        meta["prompt"] = json!(prompt);
        crate::media::save_result(ctrl, n.clone(), meta).await?;
        let dst = out_dir.join(&n);
        let _ = std::fs::copy(crate::media::gallery_file(ctrl, &n), &dst);
        lines.push(format!("{} · [gallery:{n}]", dst.display()));
    }
    Ok(format!("Creato e salvato (galleria + cartella di lavoro):\n{}", lines.join("\n")))
}

/// Developer self-test of the in-app browser tools (no GPU, no login): run the app with
/// COLAB_AB_SELFTEST=/path/report.txt [COLAB_AB_PREVIEW=/path/index.html]; it drives the
/// real tools, writes what they returned and quits.
/// Self-test pause so a screenshot can be taken (COLAB_AB_HOLD=seconds); writes a marker file
async fn hold(tag: &str) {
    if let Some(secs) = std::env::var("COLAB_AB_HOLD").ok().and_then(|s| s.parse::<u64>().ok()) {
        let _ = std::fs::write(std::env::temp_dir().join("colab-ab-hold"), tag);
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }
}

pub fn spawn_selftest(app: AppHandle, ctrl: Arc<AppController>, out: std::path::PathBuf) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let mut media = None;
        if let (Ok(u), Ok(m)) = (std::env::var("COLAB_AB_MEDIA_URL"), std::env::var("COLAB_AB_MEDIA_MODEL")) {
            // pretend the second session runs this media model (isolated data dir, nothing is started)
            let slot = ctrl.media_slot().unwrap_or_else(|| Arc::clone(&ctrl));
            let mut st = slot.inner.lock().await;
            st.snapshot.is_running = true;
            st.snapshot.active_url = u;
            st.snapshot.active_model_id = m.clone();
            let mm = model_by_id(&m);
            media = Some((mm.category, mm.label.clone()));
        }
        let ws = std::env::temp_dir().join("colab-ai-selftest-ws");
        let _ = std::fs::create_dir_all(&ws);
        let host = AppToolHost { app: app.clone(), ctrl, workspace: ws, browser: true, media };
        if host.media.is_some() {
            let r = host.call("generate_image", json!({ "prompt": "a wood-fired neapolitan pizza on a rustic table, warm light, photo", "width": 768, "height": 768 })).await;
            let mut rep = format!("===== generate_image =====\n{}\n", match &r { Ok(s) => s.clone(), Err(e) => format!("ERRORE: {e}") });
            rep.push_str(&format!("tools: {:?}\n", host.tools().iter().filter_map(|t| t.pointer("/function/name").and_then(|n| n.as_str()).map(String::from)).collect::<Vec<_>>()));
            let _ = std::fs::write(&out, rep);
            app.exit(0);
            return;
        }
        let mut rep = String::new();
        let step = |name: &str, r: &Result<String, String>, rep: &mut String| {
            let body = match r { Ok(s) => s.chars().take(1500).collect::<String>(), Err(e) => format!("ERRORE: {e}") };
            rep.push_str(&format!("===== {name} =====\n{body}\n\n"));
        };
        let r = host.call("browser_open", json!({ "url": "https://en.wikipedia.org/wiki/Special:Search" })).await;
        step("browser_open", &r, &mut rep);
        let id = r.as_ref().ok().and_then(|s| s.lines().find(|l| l.contains("input[search]")).and_then(|l| l.trim_start_matches('[').split(']').next()).and_then(|n| n.parse::<u64>().ok()));
        if let Some(id) = id {
            let r = host.call("browser_type", json!({ "element": id, "text": "llama.cpp", "submit": true })).await;
            step("browser_type", &r, &mut rep);
            tokio::time::sleep(Duration::from_secs(2)).await;
            let r = host.call("browser_read", json!({})).await;
            step("browser_read", &r, &mut rep);
        } else {
            rep.push_str("campo di ricerca non trovato\n");
        }
        #[cfg(target_os = "linux")]
        if std::env::var("COLAB_AB_DOCK").is_ok() {
            rep.push_str(&format!("docked: {}\n", tauri::Manager::get_webview_window(&app, desktop::LABEL).is_none() && tauri::Manager::get_webview(&app, desktop::LABEL).is_some()));
            if let (Some(wv), Some(mw)) = (tauri::Manager::get_webview(&app, desktop::LABEL), tauri::Manager::get_window(&app, "main")) {
                let f = mw.scale_factor().unwrap_or(1.0);
                rep.push_str(&format!("main webview {:?} · ", tauri::Manager::get_webview(&app, "main").and_then(|m| m.size().ok()).map(|s| (s.width, s.height))));
                rep.push_str(&format!("finestra {:?} · browser pos {:?} size {:?} · scala {f} · rect UI {:?}\n", mw.inner_size().ok().map(|s| (s.width, s.height)), wv.position().ok().map(|p| (p.x, p.y)), wv.size().ok().map(|s| (s.width, s.height)), *desktop::RECT.lock().unwrap()));
            }
            hold("agganciato").await;
            let r = desktop::detach(&app).await.map(|_| "ok".to_string());
            step("detach", &r, &mut rep);
            tokio::time::sleep(Duration::from_secs(2)).await;
            let r = host.call("browser_read", json!({})).await.map(|s| s.lines().take(2).collect::<Vec<_>>().join(" | "));
            step("read dopo detach", &r, &mut rep);
            rep.push_str(&format!("finestra separata: {}\n", tauri::Manager::get_webview_window(&app, desktop::LABEL).is_some()));
            hold("scollegato").await;
            let r = desktop::attach(&app).await.map(|_| "ok".to_string());
            step("attach", &r, &mut rep);
            tokio::time::sleep(Duration::from_secs(3)).await;
            let r = host.call("browser_read", json!({})).await.map(|s| s.lines().take(2).collect::<Vec<_>>().join(" | "));
            step("read dopo attach", &r, &mut rep);
            hold("riagganciato").await;
        }
        if let Ok(p) = std::env::var("COLAB_AB_PREVIEW") {
            let r = host.call("preview_app", json!({ "path": p })).await;
            step("preview_app", &r, &mut rep);
        }
        let _ = std::fs::write(&out, rep);
        app.exit(0);
    });
}


/// Panel area for the docked browser (UI keeps it in sync with the layout).
#[tauri::command]
pub fn agent_browser_bounds(x: f64, y: f64, w: f64, h: f64, visible: bool, app: AppHandle) {
    #[cfg(target_os = "linux")]
    desktop::bounds(&app, x, y, w, h, visible);
    #[cfg(not(target_os = "linux"))]
    let _ = (x, y, w, h, visible, app);
}

/// "Scollega" / "Riaggancia" / close for the in-app browser.
#[tauri::command]
pub async fn agent_browser_dock(action: String, app: AppHandle) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        match action.as_str() {
            "detach" => desktop::detach(&app).await,
            "attach" => desktop::attach(&app).await,
            _ => {
                desktop::close(&app);
                Ok(())
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (action, app);
        Ok(())
    }
}
