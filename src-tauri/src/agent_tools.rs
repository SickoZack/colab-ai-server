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
use std::time::{Duration, Instant};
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

/// Numbers drawn on the visible elements for the screenshot (removed right after): the model reads
/// "[12]" on the picture and can say browser_click 12, or click a point of the picture.
const MARKS_JS: &str = r#"(function(){
  var old = document.getElementById('__ai_marks'); if (old) old.remove();
  var box = document.createElement('div'); box.id = '__ai_marks';
  box.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647';
  var vw = innerWidth, vh = innerHeight, n = 0;
  document.querySelectorAll('[data-ai-id]').forEach(function(e){
    var r = e.getBoundingClientRect();
    if (r.bottom < 0 || r.right < 0 || r.top > vh || r.left > vw || n > 120) return;
    n++;
    var o = document.createElement('div');
    o.style.cssText = 'position:fixed;border:1.5px solid #e8590c;border-radius:3px;left:'+r.left+'px;top:'+r.top+'px;width:'+r.width+'px;height:'+r.height+'px';
    var t = document.createElement('div'); t.textContent = e.getAttribute('data-ai-id');
    t.style.cssText = 'position:fixed;left:'+Math.max(0,r.left-1)+'px;top:'+Math.max(0,r.top-15)+'px;background:#e8590c;color:#fff;font:bold 11px/14px sans-serif;padding:0 3px;border-radius:3px';
    box.appendChild(o); box.appendChild(t);
  });
  document.documentElement.appendChild(box);
  return JSON.stringify([innerWidth, innerHeight]);
})()"#;
const UNMARK_JS: &str = "(function(){var o=document.getElementById('__ai_marks');if(o)o.remove();return 'ok'})()";

/// Scrolls element `id` into view and returns its centre in CSS px, "[x,y]".
fn center_js(id: u64) -> String {
    format!(
        r#"(function(){{var e=document.querySelector('[data-ai-id="{id}"]');if(!e)return 'Elemento {id} non trovato: rileggi la pagina';e.scrollIntoView({{block:'center',inline:'center'}});var r=e.getBoundingClientRect();return JSON.stringify([r.left+r.width/2,r.top+r.height/2]);}})()"#
    )
}

/// Types into the focused field like a keyboard would (input events the page trusts).
fn insert_text_js(text: &str) -> String {
    let t = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(function(){{var e=document.activeElement;if(!e||e===document.body)return 'Nessun campo selezionato: clicca prima il campo';
var before=e.isContentEditable?e.textContent:e.value;var ok=false;try{{ok=document.execCommand('insertText',false,{t});}}catch(x){{}}
var after=e.isContentEditable?e.textContent:e.value;
if(!ok||after===before){{if(e.isContentEditable){{e.textContent=(e.textContent||'')+{t};}}else{{var p=e.tagName==='TEXTAREA'?HTMLTextAreaElement.prototype:HTMLInputElement.prototype;var s=Object.getOwnPropertyDescriptor(p,'value');var v=(e.value||'')+{t};s&&s.set?s.set.call(e,v):(e.value=v);}}
e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}}
return 'ok';}})()"#
    )
}

/// Images of the page (or of the post around element `id`): links to full images first, then big <img>.
fn images_js(id: Option<u64>, min: u64) -> String {
    let scope = match id {
        Some(id) => format!("(function(){{var e=document.querySelector('[data-ai-id=\"{id}\"]');return e?(e.closest('article,[class*=message],[class*=post],[class*=comment],li,section')||e.parentElement):document;}})()"),
        None => "document".into(),
    };
    format!(
        r#"(function(){{var root={scope},out=[],seen={{}};var IMG=/\.(jpe?g|png|webp|gif|bmp|avif)(\?|#|$)/i;
function add(u){{if(!u||seen[u]||/^data:/.test(u)&&u.length<400)return;seen[u]=1;out.push(u);}}
root.querySelectorAll('a[href]').forEach(function(a){{if(IMG.test(a.href)||/\/attachments?\//i.test(a.href)&&a.querySelector('img'))add(a.href);}});
root.querySelectorAll('img').forEach(function(i){{var w=i.naturalWidth||i.width,h=i.naturalHeight||i.height;if(w<{min}||h<{min})return;var a=i.closest('a[href]');if(a&&seen[a.href])return;var s=i.getAttribute('data-src')||i.getAttribute('data-url')||i.currentSrc||i.src;if(s)add(new URL(s,location.href).href);}});
return JSON.stringify({{page:location.href,title:document.title,urls:out.slice(0,300)}});}})()"#
    )
}

/// Downloads `url` inside the page (with its login cookies) and returns "mime|base64".
fn fetch_b64_js(url: &str) -> String {
    let u = serde_json::to_string(url).unwrap_or_default();
    format!(
        r#"(async function(){{try{{var r=await fetch({u},{{credentials:'include'}});if(!r.ok)return 'ERR '+r.status;var b=await r.blob();
var d=await new Promise(function(ok){{var f=new FileReader();f.onload=function(){{ok(f.result)}};f.readAsDataURL(b);}});return b.type+'|'+String(d).split(',')[1];}}catch(e){{return 'ERR '+e}}}})()"#
    )
}


// ---------------------------------------------------------------- downloads (shared)

#[derive(Clone)]
pub struct Download {
    pub url: String,
    pub path: String,
    pub done: bool,
    pub ok: bool,
}
pub fn downloads() -> &'static Mutex<Vec<Download>> {
    static D: OnceLock<Mutex<Vec<Download>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(Vec::new()))
}

/// "https://x/a/foto%201.jpg?w=2" → "foto 1.jpg"; `ext` is added when the name has none.
pub fn file_name_from_url(url: &str, ext: &str) -> String {
    let last = url.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let dec = url::form_urlencoded::parse(format!("x={last}").as_bytes()).next().map(|(_, v)| v.to_string()).unwrap_or_default();
    let mut name: String = dec.chars().map(|c| if c.is_alphanumeric() || " ._-()[]".contains(c) { c } else { '_' }).collect();
    name = name.trim().trim_matches('.').to_string();
    if name.is_empty() {
        name = "file".into();
    }
    if !ext.is_empty() && !name.contains('.') {
        name = format!("{name}.{ext}");
    }
    name.chars().take(120).collect()
}

/// A path in `dir` that does not overwrite anything: "a.jpg", "a (2).jpg"…
pub fn free_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rfind('.') { Some(i) if i > 0 => (&name[..i], &name[i..]), _ => (name, "") };
    (2..10000).map(|k| dir.join(format!("{stem} ({k}){ext}"))).find(|p| !p.exists()).unwrap_or(p)
}

// ---------------------------------------------------------------- platform layer

static NEXT_REQ: AtomicU64 = AtomicU64::new(1);
type Waiting = HashMap<u64, oneshot::Sender<Result<String, String>>>;
fn pending() -> &'static Mutex<Waiting> {
    static P: OnceLock<Mutex<Waiting>> = OnceLock::new();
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

#[cfg(any(target_os = "linux", windows))]
mod desktop {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use tauri::{LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl, WebviewWindowBuilder};

    pub const LABEL: &str = "agent-browser";
    /// true: the browser sits in a panel beside the chat (like Claude); false: its own window
    pub static DOCKED: AtomicBool = AtomicBool::new(true);
    /// panel area reported by the UI, logical px inside the main window
    pub static RECT: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);

    /// The user hid the panel: the page stays alive and the agent keeps using it; new pages don't bring it back.
    static HIDDEN: AtomicBool = AtomicBool::new(false);
    /// The panel is not on screen now (hidden, or covered by a menu of the app).
    static AWAY: AtomicBool = AtomicBool::new(false);
    /// Until when the agent is taken to be at work on the page.
    static BUSY_UNTIL: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    const BUSY_FOR: Duration = Duration::from_secs(90);

    fn is_window(app: &AppHandle) -> bool {
        app.get_webview_window(LABEL).is_some()
    }

    fn agent_busy() -> bool {
        BUSY_UNTIL.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| std::time::Instant::now() < t)
    }

    /// Where the page goes when it is not on screen but must keep working: past the top left corner, at its usual
    /// size. A hidden view gets no clicks, and one that is all outside the window stops drawing (no scrolling, no
    /// animations): one transparent pixel stays inside.
    fn parked(app: &AppHandle) -> (f64, f64, f64, f64) {
        let (_, _, w, h) = RECT.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| default_rect(app));
        (1.0 - w, 1.0 - h, w, h)
    }

    /// The pixel left inside the window must not be seen (WebView2 has no such setting: there it is one plain pixel).
    fn see_through(wv: &tauri::Webview, on: bool) {
        #[cfg(target_os = "linux")]
        let _ = wv.with_webview(move |pv| {
            use gtk::prelude::WidgetExt;
            pv.inner().set_opacity(if on { 0.01 } else { 1.0 });
        });
        #[cfg(not(target_os = "linux"))]
        let _ = (wv, on);
    }

    /// Takes the page off the screen: parked while the agent uses it, really hidden (no CPU) otherwise.
    fn put_away(app: &AppHandle) {
        AWAY.store(true, Ordering::SeqCst);
        let Some(wv) = app.get_webview(LABEL).filter(|_| !is_window(app)) else { return };
        if agent_busy() {
            let (x, y, w, h) = parked(app);
            see_through(&wv, true);
            let _ = wv.set_position(LogicalPosition::new(x, y));
            let _ = wv.set_size(LogicalSize::new(w, h));
            let _ = wv.show();
        } else {
            let _ = wv.hide();
        }
    }

    /// Before every action of the agent: a page that is off the screen must be able to work.
    pub async fn wake(app: &AppHandle) {
        let was = agent_busy();
        *BUSY_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + BUSY_FOR);
        if was {
            return;
        }
        if AWAY.load(Ordering::SeqCst) && app.get_webview(LABEL).is_some() {
            put_away(app);
            tokio::time::sleep(Duration::from_millis(250)).await; // the page lays itself out again
        }
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            while agent_busy() {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            if AWAY.load(Ordering::SeqCst) {
                put_away(&app);
            }
        });
    }

    /// "Nascondi": the panel goes away, the page and the agent's work stay.
    pub fn hide(app: &AppHandle) {
        HIDDEN.store(true, Ordering::SeqCst);
        put_away(app);
        let _ = app.emit("agent-browser-dock", json!({ "open": false, "hidden": true }));
    }

    /// The user wants to see the browser again; false when there is no page to show.
    pub fn unhide(app: &AppHandle) -> bool {
        HIDDEN.store(false, Ordering::SeqCst);
        let there = app.get_webview(LABEL).is_some();
        if there && !is_window(app) {
            let url = current_url(app).map(|u| u.to_string());
            let _ = app.emit("agent-browser-dock", json!({ "open": true, "url": url }));
        }
        there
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

    /// Files the page downloads (a click on a "Download" link, a PDF…) go to the Downloads folder;
    /// the agent is told where (see `downloads_since`).
    fn on_download(_w: tauri::Webview, ev: tauri::webview::DownloadEvent<'_>) -> bool {
        match ev {
            tauri::webview::DownloadEvent::Requested { url, destination } => {
                if std::env::var("COLAB_AB_DEBUG").is_ok() { eprintln!("DL requested {url} -> {}", destination.display()); }
                let dir = super::downloads_dir();
                let _ = std::fs::create_dir_all(&dir);
                let name = destination.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.is_empty())
                    .unwrap_or_else(|| super::file_name_from_url(url.as_str(), ""));
                let path = super::free_path(&dir, &name);
                *destination = path.clone();
                super::downloads().lock().unwrap_or_else(|e| e.into_inner()).push(super::Download { url: url.to_string(), path: path.display().to_string(), done: false, ok: false });
            }
            tauri::webview::DownloadEvent::Finished { url, path, success } => {
                let mut d = super::downloads().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(x) = d.iter_mut().rev().find(|x| x.url == url.as_str() && !x.done) {
                    x.done = true;
                    x.ok = success;
                    if let Some(p) = path {
                        x.path = p.display().to_string();
                    }
                }
            }
            _ => {}
        }
        true
    }

    #[cfg(target_os = "linux")]
    /// WebKit's own download signal (Tauri's hook is not called for the docked view): every file the page
    /// downloads goes to the Downloads folder and is listed for the agent.
    fn track_downloads(view: &webkit2gtk::WebView) {
        use webkit2gtk::{DownloadExt, URIRequestExt, WebContextExt, WebViewExt};
        static DONE: AtomicBool = AtomicBool::new(false);
        let Some(ctx) = view.context() else { return };
        if std::env::var("COLAB_AB_DEBUG").is_ok() { eprintln!("track_downloads: collegato (già={})", DONE.load(Ordering::SeqCst)); }
        if DONE.swap(true, Ordering::SeqCst) {
            return;
        }
        ctx.connect_download_started(|_, dl| {
            let url = dl.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
            // listed right away (the agent waits for it), path filled in when known
            super::downloads().lock().unwrap_or_else(|e| e.into_inner()).push(super::Download { url: url.clone(), path: String::new(), done: false, ok: false });
            let url2 = url.clone();
            dl.connect_decide_destination(move |d, suggested| {
                let dir = super::downloads_dir();
                let _ = std::fs::create_dir_all(&dir);
                let name = if suggested.trim().is_empty() { super::file_name_from_url(&url2, "") } else { suggested.replace('/', "_") };
                let path = super::free_path(&dir, &name);
                d.set_destination(&path.to_string_lossy());
                if let Some(x) = super::downloads().lock().unwrap_or_else(|e| e.into_inner()).iter_mut().rev().find(|x| x.url == url2 && !x.done) {
                    x.path = path.display().to_string();
                }
                true
            });
            let (u1, u2) = (url.clone(), url);
            dl.connect_failed(move |_, _| {
                if let Some(x) = super::downloads().lock().unwrap_or_else(|e| e.into_inner()).iter_mut().rev().find(|x| x.url == u1 && !x.done) {
                    x.done = true;
                    x.ok = false;
                }
            });
            dl.connect_finished(move |d| {
                if let Some(x) = super::downloads().lock().unwrap_or_else(|e| e.into_inner()).iter_mut().rev().find(|x| x.url == u2 && !x.done) {
                    x.done = true;
                    x.ok = true;
                    if let Some(p) = d.destination() {
                        let p = p.to_string();
                        x.path = url::Url::parse(&p).ok().and_then(|u| u.to_file_path().ok()).map(|p| p.display().to_string()).unwrap_or(p);
                    }
                }
            });
        });
    }

    async fn build_window(app: &AppHandle, url: tauri::Url) -> Result<(), String> {
        let app2 = app.clone();
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            let r = WebviewWindowBuilder::new(&app2, LABEL, WebviewUrl::External(url))
                .on_download(on_download)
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
        let hidden = HIDDEN.load(Ordering::SeqCst);
        AWAY.store(hidden, Ordering::SeqCst);
        let _ = app.emit("agent-browser-dock", json!({ "open": !hidden, "hidden": hidden, "url": url.as_str() }));
        // the UI answers with the panel area; fall back to the right side of the window
        for _ in 0..15 {
            if hidden || RECT.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (x, y, w, h) = if hidden { parked(app) } else { RECT.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or_else(|| default_rect(app)) };
        let win = app.get_window("main").ok_or("Finestra principale non trovata")?;
        tokio::task::spawn_blocking(move || {
            win.add_child(WebviewBuilder::new(LABEL, WebviewUrl::External(url)).on_download(on_download), LogicalPosition::new(x, y), LogicalSize::new(w, h))
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// Every new browser view, in the panel or in its own window: ads and trackers blocked (the first time the
    /// filter compiles, ~seconds), downloads followed.
    fn set_up_view(app: &AppHandle) {
        let Some(wv) = app.get_webview(LABEL) else { return };
        let _ = wv.with_webview(|pv| {
            #[cfg(target_os = "linux")]
            {
                crate::adblock::apply_webkit(&pv.inner());
                track_downloads(&pv.inner());
            }
            #[cfg(windows)]
            {
                let _ = crate::adblock::apply_webview2(&pv);
            }
        });
    }

    pub async fn open(app: &AppHandle, url: &str) -> Result<(), String> {
        let parsed: tauri::Url = url.parse().map_err(|_| format!("Indirizzo non valido: {url}"))?;
        if let Some(wv) = app.get_webview(LABEL) {
            wv.navigate(parsed.clone()).map_err(|e| e.to_string())?;
            if let Some(w) = app.get_webview_window(LABEL) {
                let _ = w.show();
            } else {
                let hidden = HIDDEN.load(Ordering::SeqCst);
                let _ = app.emit("agent-browser-dock", json!({ "open": !hidden, "hidden": hidden, "url": parsed.as_str() }));
            }
            return Ok(());
        }
        let r = if DOCKED.load(Ordering::SeqCst) {
            build_docked(app, parsed).await
        } else {
            build_window(app, parsed).await
        };
        if r.is_ok() {
            set_up_view(app);
        }
        if r.is_ok() && AWAY.load(Ordering::SeqCst) {
            put_away(app); // born hidden
        }
        r
    }

    #[cfg(target_os = "linux")]
    pub async fn eval(app: &AppHandle, js: &str) -> Result<String, String> {
        eval_in(app, LABEL, js).await
    }

    #[cfg(target_os = "linux")]
    pub async fn eval_in(app: &AppHandle, label: &str, js: &str) -> Result<String, String> {
        let w = app.get_webview(label).ok_or("Il browser non è aperto: usa prima browser_open.")?;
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

    #[cfg(target_os = "linux")]
    /// Runs `f` on the GTK thread with the browser's WebKit view and waits for its answer.
    async fn on_view<T: Send + 'static>(
        app: &AppHandle,
        f: impl FnOnce(&webkit2gtk::WebView, oneshot::Sender<Result<T, String>>) + Send + 'static,
    ) -> Result<T, String> {
        let w = app.get_webview(LABEL).ok_or("Il browser non è aperto: usa prima browser_open.")?;
        let (tx, rx) = oneshot::channel::<Result<T, String>>();
        w.with_webview(move |pv| f(&pv.inner(), tx)).map_err(|e| e.to_string())?;
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(r)) => r,
            _ => Err("Il browser non ha risposto.".into()),
        }
    }

    #[cfg(target_os = "linux")]
    /// Screenshot of the visible page, drawn at CSS-pixel size (capped at `max_w` wide) as PNG.
    /// Returns (png bytes, width, height of the picture, css width).
    pub async fn screenshot(app: &AppHandle, css_w: f64, css_h: f64, max_w: f64) -> Result<(Vec<u8>, i32, i32), String> {
        on_view(app, move |view, tx| {
            use webkit2gtk::WebViewExt;
            view.snapshot(webkit2gtk::SnapshotRegion::Visible, webkit2gtk::SnapshotOptions::NONE, None::<&webkit2gtk::gio::Cancellable>, move |res| {
                let out = (|| -> Result<(Vec<u8>, i32, i32), String> {
                    let surf = res.map_err(|e| e.to_string())?;
                    let img = cairo::ImageSurface::try_from(surf).map_err(|_| "foto non leggibile".to_string())?;
                    let (sw, sh) = (img.width() as f64, img.height() as f64);
                    let k = (max_w / css_w).min(1.0);
                    let (tw, th) = ((css_w * k).round().max(1.0), (css_h * k).round().max(1.0));
                    let out = cairo::ImageSurface::create(cairo::Format::Rgb24, tw as i32, th as i32).map_err(|e| e.to_string())?;
                    {
                        let cr = cairo::Context::new(&out).map_err(|e| e.to_string())?;
                        cr.scale(tw / sw, th / sh);
                        cr.set_source_surface(&img, 0.0, 0.0).map_err(|e| e.to_string())?;
                        cr.source().set_filter(cairo::Filter::Good);
                        cr.paint().map_err(|e| e.to_string())?;
                    }
                    let mut png = Vec::new();
                    out.write_to_png(&mut png).map_err(|e| e.to_string())?;
                    Ok((png, tw as i32, th as i32))
                })();
                let _ = tx.send(out);
            });
        })
        .await
    }

    /// Real input events (trusted by the page, unlike clicks made with JavaScript). Coordinates in CSS px.
    pub enum Input {
        Click { x: f64, y: f64, button: u32, count: u32 },
        Scroll { x: f64, y: f64, dy: f64 },
        Drag { x1: f64, y1: f64, x2: f64, y2: f64 },
        #[cfg(target_os = "linux")]
        Key { keyval: u32, mods: u32 },
        #[cfg(windows)]
        Key { events: Vec<Value> },
    }

    /// Windows: WebView2 is driven with the Chrome DevTools Protocol (page scripts, pictures, real input).
    #[cfg(windows)]
    async fn cdp(app: &AppHandle, method: &'static str, params: Value) -> Result<Value, String> {
        use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
        use windows::core::HSTRING;
        let w = app.get_webview(LABEL).ok_or("Il browser non è aperto: usa prima browser_open.")?;
        let (tx, rx) = oneshot::channel::<Result<String, String>>();
        w.with_webview(move |pv| {
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |hr, json| {
                let _ = tx.send(hr.map(|_| json).map_err(|e| e.message()));
                Ok(())
            }));
            unsafe {
                if let Ok(core) = pv.controller().CoreWebView2() {
                    let _ = core.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params.to_string()), &handler);
                }
            }
        })
        .map_err(|e| e.to_string())?;
        // a hidden view does not paint: its picture would never come
        let wait = if method == "Page.captureScreenshot" { 8 } else { 30 };
        match tokio::time::timeout(Duration::from_secs(wait), rx).await {
            Ok(Ok(Ok(s))) => serde_json::from_str(&s).map_err(|e| e.to_string()),
            Ok(Ok(Err(e))) => Err(e),
            _ => Err("La pagina non ha risposto.".into()),
        }
    }

    #[cfg(windows)]
    pub async fn eval(app: &AppHandle, js: &str) -> Result<String, String> {
        let r = cdp(app, "Runtime.evaluate", json!({ "expression": js, "awaitPromise": true, "returnByValue": true, "userGesture": true })).await?;
        if let Some(e) = r.get("exceptionDetails") {
            return Err(e.pointer("/exception/description").or_else(|| e.get("text")).and_then(|v| v.as_str()).unwrap_or("Errore nella pagina").to_string());
        }
        Ok(match r.pointer("/result/value") {
            Some(Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
            None => "undefined".into(),
        })
    }

    /// Screenshot of the visible page, at CSS-pixel size (capped at `max_w` wide) as PNG: (bytes, width, height).
    #[cfg(windows)]
    pub async fn screenshot(app: &AppHandle, css_w: f64, css_h: f64, max_w: f64) -> Result<(Vec<u8>, i32, i32), String> {
        use base64::Engine;
        let at: Vec<f64> = serde_json::from_str(&eval(app, "JSON.stringify([scrollX,scrollY,devicePixelRatio])").await?).unwrap_or_default();
        let g = |i: usize, d: f64| at.get(i).copied().unwrap_or(d);
        let k = (max_w / css_w).min(1.0) / g(2, 1.0).max(0.25);
        let r = cdp(app, "Page.captureScreenshot", json!({ "format": "png", "clip": { "x": g(0, 0.0), "y": g(1, 0.0), "width": css_w, "height": css_h, "scale": k } })).await?;
        let png = base64::engine::general_purpose::STANDARD.decode(r["data"].as_str().unwrap_or("")).map_err(|_| "foto non leggibile".to_string())?;
        if png.len() < 24 {
            return Err("foto non leggibile".into());
        }
        let n = |i: usize| i32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
        let (w, h) = (n(16), n(20));
        Ok((png, w, h))
    }

    #[cfg(windows)]
    pub async fn input(app: &AppHandle, ev: Input) -> Result<(), String> {
        let mouse = |ty: &str, x: f64, y: f64, button: &str, buttons: u32, count: u32| json!({ "type": ty, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": count });
        const M: &str = "Input.dispatchMouseEvent";
        match ev {
            Input::Click { x, y, button, count } => {
                let (name, bit) = match button { 2 => ("middle", 4), 3 => ("right", 2), _ => ("left", 1) };
                cdp(app, M, mouse("mouseMoved", x, y, "none", 0, 0)).await?;
                for c in 1..=count.max(1) {
                    cdp(app, M, mouse("mousePressed", x, y, name, bit, c)).await?;
                    cdp(app, M, mouse("mouseReleased", x, y, name, 0, c)).await?;
                }
            }
            Input::Scroll { x, y, dy } => {
                cdp(app, M, json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": 0, "deltaY": dy })).await?;
            }
            Input::Drag { x1, y1, x2, y2 } => {
                cdp(app, M, mouse("mouseMoved", x1, y1, "none", 0, 0)).await?;
                cdp(app, M, mouse("mousePressed", x1, y1, "left", 1, 1)).await?;
                for i in 1..=12 {
                    let t = i as f64 / 12.0;
                    cdp(app, M, mouse("mouseMoved", x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, "left", 1, 0)).await?;
                    tokio::time::sleep(Duration::from_millis(16)).await;
                }
                cdp(app, M, mouse("mouseReleased", x2, y2, "left", 0, 1)).await?;
            }
            Input::Key { events } => {
                for e in events {
                    cdp(app, "Input.dispatchKeyEvent", e).await?;
                }
            }
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    pub async fn input(app: &AppHandle, ev: Input) -> Result<(), String> {
        on_view(app, move |view, tx| {
            let _ = tx.send(send_input(view, ev));
        })
        .await
    }

    #[cfg(target_os = "linux")]
    fn send_input(view: &webkit2gtk::WebView, ev: Input) -> Result<(), String> {
        use gdk::prelude::*;
        use gtk::prelude::*;
        use webkit2gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
        let w: gtk::Widget = view.clone().upcast();
        let win = w.window().ok_or("Il browser non è visibile")?;
        // without a window of its own the view draws in its parent's: shift by its place in it
        let (ox, oy) = if w.has_window() { (0.0, 0.0) } else { let a = w.allocation(); (a.x() as f64, a.y() as f64) };
        let (_, rx, ry) = win.origin();
        let seat = w.display().default_seat().ok_or("Nessun mouse")?;
        let pointer = seat.pointer().ok_or("Nessun mouse")?;
        let keyboard = seat.keyboard();
        w.grab_focus();
        let fill_btn = |ty: gdk::EventType, x: f64, y: f64, button: u32, state: u32| -> gdk::Event {
            let mut e = gdk::Event::new(ty);
            unsafe {
                let p = ToGlibPtrMut::<*mut gdk_sys::GdkEvent>::to_glib_none_mut(&mut e).0 as *mut gdk_sys::GdkEventButton;
                (*p).window = ToGlibPtr::<*mut gdk_sys::GdkWindow>::to_glib_full(&win);
                (*p).send_event = 1;
                (*p).time = gtk::current_event_time();
                (*p).x = x + ox;
                (*p).y = y + oy;
                (*p).x_root = rx as f64 + x + ox;
                (*p).y_root = ry as f64 + y + oy;
                (*p).button = button;
                (*p).state = state;
            }
            e.set_device(Some(&pointer));
            e
        };
        let motion = |x: f64, y: f64, state: u32| {
            let mut e = gdk::Event::new(gdk::EventType::MotionNotify);
            unsafe {
                let p = ToGlibPtrMut::<*mut gdk_sys::GdkEvent>::to_glib_none_mut(&mut e).0 as *mut gdk_sys::GdkEventMotion;
                (*p).window = ToGlibPtr::<*mut gdk_sys::GdkWindow>::to_glib_full(&win);
                (*p).send_event = 1;
                (*p).time = gtk::current_event_time();
                (*p).x = x + ox;
                (*p).y = y + oy;
                (*p).x_root = rx as f64 + x + ox;
                (*p).y_root = ry as f64 + y + oy;
                (*p).state = state;
            }
            e.set_device(Some(&pointer));
            w.event(&e);
        };
        const B1: u32 = 1 << 8; // GDK_BUTTON1_MASK
        match ev {
            Input::Click { x, y, button, count } => {
                motion(x, y, 0);
                for i in 0..count.max(1) {
                    w.event(&fill_btn(gdk::EventType::ButtonPress, x, y, button, 0));
                    if i == 1 {
                        w.event(&fill_btn(gdk::EventType::DoubleButtonPress, x, y, button, 0));
                    }
                    w.event(&fill_btn(gdk::EventType::ButtonRelease, x, y, button, if button == 1 { B1 } else { 0 }));
                }
            }
            Input::Drag { x1, y1, x2, y2 } => {
                motion(x1, y1, 0);
                w.event(&fill_btn(gdk::EventType::ButtonPress, x1, y1, 1, 0));
                for k in 1..=14 {
                    let t = k as f64 / 14.0;
                    motion(x1 + (x2 - x1) * t, y1 + (y2 - y1) * t, B1);
                }
                w.event(&fill_btn(gdk::EventType::ButtonRelease, x2, y2, 1, B1));
            }
            Input::Scroll { x, y, dy } => {
                motion(x, y, 0);
                let ticks = ((dy.abs() / 60.0).ceil() as i32).clamp(1, 60);
                for _ in 0..ticks {
                    let mut e = gdk::Event::new(gdk::EventType::Scroll);
                    unsafe {
                        let p = ToGlibPtrMut::<*mut gdk_sys::GdkEvent>::to_glib_none_mut(&mut e).0 as *mut gdk_sys::GdkEventScroll;
                        (*p).window = ToGlibPtr::<*mut gdk_sys::GdkWindow>::to_glib_full(&win);
                        (*p).send_event = 1;
                        (*p).time = gtk::current_event_time();
                        (*p).x = x + ox;
                        (*p).y = y + oy;
                        (*p).x_root = rx as f64 + x + ox;
                        (*p).y_root = ry as f64 + y + oy;
                        (*p).direction = if dy < 0.0 { gdk_sys::GDK_SCROLL_UP } else { gdk_sys::GDK_SCROLL_DOWN };
                    }
                    e.set_device(Some(&pointer));
                    w.event(&e);
                }
            }
            Input::Key { keyval, mods } => {
                let code = gdk::Keymap::for_display(&w.display())
                    .and_then(|km| km.entries_for_keyval(keyval).first().map(|k| k.keycode() as u16))
                    .unwrap_or(0);
                for ty in [gdk::EventType::KeyPress, gdk::EventType::KeyRelease] {
                    let mut e = gdk::Event::new(ty);
                    unsafe {
                        let p = ToGlibPtrMut::<*mut gdk_sys::GdkEvent>::to_glib_none_mut(&mut e).0 as *mut gdk_sys::GdkEventKey;
                        (*p).window = ToGlibPtr::<*mut gdk_sys::GdkWindow>::to_glib_full(&win);
                        (*p).send_event = 1;
                        (*p).time = gtk::current_event_time();
                        (*p).keyval = keyval;
                        (*p).state = mods;
                        (*p).hardware_keycode = code;
                    }
                    if let Some(k) = &keyboard {
                        e.set_device(Some(k));
                    }
                    w.event(&e);
                }
            }
        }
        Ok(())
    }

    pub fn bounds(app: &AppHandle, x: f64, y: f64, w: f64, h: f64, visible: bool) {
        if visible && w > 20.0 && h > 20.0 {
            *RECT.lock().unwrap_or_else(|e| e.into_inner()) = Some((x, y, w, h));
        }
        if is_window(app) {
            return;
        }
        if !visible || w <= 20.0 || h <= 20.0 || HIDDEN.load(Ordering::SeqCst) {
            put_away(app);
        } else if let Some(wv) = app.get_webview(LABEL) {
            if AWAY.swap(false, Ordering::SeqCst) {
                see_through(&wv, false);
            }
            let _ = wv.set_position(LogicalPosition::new(x, y));
            let _ = wv.set_size(LogicalSize::new(w, h));
            let _ = wv.show();
        }
    }

    fn current_url(app: &AppHandle) -> Option<tauri::Url> {
        app.get_webview(LABEL).and_then(|w| w.url().ok())
    }

    pub async fn detach(app: &AppHandle) -> Result<(), String> {
        DOCKED.store(false, Ordering::SeqCst);
        HIDDEN.store(false, Ordering::SeqCst);
        AWAY.store(false, Ordering::SeqCst);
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
                set_up_view(app);
            }
        }
        Ok(())
    }

    pub async fn attach(app: &AppHandle) -> Result<(), String> {
        DOCKED.store(true, Ordering::SeqCst);
        HIDDEN.store(false, Ordering::SeqCst);
        let url = current_url(app);
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.close();
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let u = url.map(|u| u.to_string()).unwrap_or_else(|| "https://duckduckgo.com/".into());
        open(app, &u).await
    }

    pub fn close(app: &AppHandle) {
        HIDDEN.store(false, Ordering::SeqCst);
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.close();
        } else if let Some(wv) = app.get_webview(LABEL) {
            let _ = wv.close();
        }
        let _ = app.emit("agent-browser-dock", json!({ "open": false }));
    }
}

async fn b_open(app: &AppHandle, url: &str) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        desktop::open(app, url).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        via_ui(app, "open", url).await.map(|_| ())
    }
}

async fn b_eval(app: &AppHandle, js: &str) -> Result<String, String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        desktop::eval(app, js).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        via_ui(app, "eval", js).await
    }
}

/// Picture pixels per CSS pixel of the last screenshot (the model clicks on picture coordinates).
static SHOT_SCALE: Mutex<f64> = Mutex::new(1.0);
const IMG_MARK: &str = "\u{1}IMG\u{1}";

/// Screenshot of what the browser shows, with the element numbers drawn on it, as a data URL.
async fn b_shot(app: &AppHandle) -> Result<String, String> {
    let vp = b_eval(app, MARKS_JS).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let r = shot_raw(app, &vp).await;
    let _ = b_eval(app, UNMARK_JS).await;
    r
}

#[cfg(any(target_os = "linux", windows))]
async fn shot_raw(app: &AppHandle, vp: &str) -> Result<String, String> {
    use base64::Engine;
    let v: Vec<f64> = serde_json::from_str(vp).unwrap_or_else(|_| vec![1000.0, 800.0]);
    let (cw, ch) = (v.first().copied().unwrap_or(1000.0).max(50.0), v.get(1).copied().unwrap_or(800.0).max(50.0));
    let (png, w, _h) = desktop::screenshot(app, cw, ch, 1280.0).await?;
    *SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner()) = w as f64 / cw;
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png)))
}

#[cfg(not(any(target_os = "linux", windows)))]
async fn shot_raw(app: &AppHandle, _vp: &str) -> Result<String, String> {
    let raw = via_ui(app, "shot", "1280").await?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Foto non riuscita".to_string())?;
    let (w, css) = (v["w"].as_f64().unwrap_or(1.0), v["cssW"].as_f64().unwrap_or(1.0).max(1.0));
    *SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner()) = w / css;
    v["img"].as_str().map(String::from).ok_or_else(|| "Foto non riuscita".to_string())
}

/// Real mouse / keyboard input. `op`: click {x,y,button,count} · scroll {x,y,dy} · drag {x1,y1,x2,y2} · key {key}
async fn b_input(app: &AppHandle, op: &str, a: Value) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        let f = |k: &str| a.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let ev = match op {
            "click" => desktop::Input::Click { x: f("x"), y: f("y"), button: a["button"].as_u64().unwrap_or(1) as u32, count: a["count"].as_u64().unwrap_or(1) as u32 },
            "scroll" => desktop::Input::Scroll { x: f("x"), y: f("y"), dy: f("dy") },
            "drag" => desktop::Input::Drag { x1: f("x1"), y1: f("y1"), x2: f("x2"), y2: f("y2") },
            "key" => {
                let spec = a["key"].as_str().unwrap_or("");
                #[cfg(target_os = "linux")]
                {
                    let (keyval, mods) = gdk_key(spec)?;
                    desktop::Input::Key { keyval, mods }
                }
                #[cfg(windows)]
                {
                    desktop::Input::Key { events: cdp_key(spec)? }
                }
            }
            _ => return Err(format!("operazione sconosciuta {op}")),
        };
        desktop::input(app, ev).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        via_ui(app, op, &a.to_string()).await.map(|_| ())
    }
}

/// "ctrl+a", "Enter", "PageDown", "é" → GDK keyval and modifier mask.
#[cfg(target_os = "linux")]
fn gdk_key(spec: &str) -> Result<(u32, u32), String> {
    let mut mods = 0u32;
    let parts: Vec<&str> = spec.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let Some((key, pre)) = parts.split_last() else { return Err("Tasto mancante".into()) };
    for m in pre {
        mods |= match m.to_ascii_lowercase().as_str() {
            "shift" => 1,
            "ctrl" | "control" | "cmd" | "meta" => 1 << 2,
            "alt" => 1 << 3,
            other => return Err(format!("Modificatore sconosciuto: {other}")),
        };
    }
    let name = match key.to_ascii_lowercase().as_str() {
        "enter" | "return" | "invio" => "Return",
        "tab" => "Tab",
        "esc" | "escape" => "Escape",
        "backspace" => "BackSpace",
        "delete" | "canc" => "Delete",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "pageup" => "Page_Up",
        "pagedown" => "Page_Down",
        "home" => "Home",
        "end" => "End",
        "space" | "spazio" => "space",
        _ => "",
    };
    let cname = |n: &str| std::ffi::CString::new(n).unwrap_or_default();
    let kv: u32 = unsafe {
        if !name.is_empty() {
            gdk_sys::gdk_keyval_from_name(cname(name).as_ptr())
        } else if key.chars().count() == 1 {
            gdk_sys::gdk_unicode_to_keyval(key.chars().next().unwrap_or(' ') as u32)
        } else {
            gdk_sys::gdk_keyval_from_name(cname(key).as_ptr())
        }
    };
    if kv == 0 || kv == 0xffffff {
        return Err(format!("Tasto sconosciuto: {key}"));
    }
    Ok((kv, mods))
}

/// "ctrl+a", "Enter", "PageDown", "é" → DevTools key events (down and up).
#[cfg(any(windows, test))]
fn cdp_key(spec: &str) -> Result<Vec<Value>, String> {
    let parts: Vec<&str> = spec.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
    let Some((key, pre)) = parts.split_last() else { return Err("Tasto mancante".into()) };
    let mut mods = 0u32;
    for m in pre {
        mods |= match m.to_ascii_lowercase().as_str() {
            "alt" => 1,
            "ctrl" | "control" | "cmd" | "meta" => 2,
            "shift" => 8,
            other => return Err(format!("Modificatore sconosciuto: {other}")),
        };
    }
    let low = key.to_ascii_lowercase();
    let (name, vk, text): (String, u32, String) = match low.as_str() {
        "enter" | "return" | "invio" => ("Enter".into(), 13, "\r".into()),
        "tab" => ("Tab".into(), 9, String::new()),
        "esc" | "escape" => ("Escape".into(), 27, String::new()),
        "backspace" => ("Backspace".into(), 8, String::new()),
        "delete" | "canc" => ("Delete".into(), 46, String::new()),
        "up" | "arrowup" => ("ArrowUp".into(), 38, String::new()),
        "down" | "arrowdown" => ("ArrowDown".into(), 40, String::new()),
        "left" | "arrowleft" => ("ArrowLeft".into(), 37, String::new()),
        "right" | "arrowright" => ("ArrowRight".into(), 39, String::new()),
        "pageup" => ("PageUp".into(), 33, String::new()),
        "pagedown" => ("PageDown".into(), 34, String::new()),
        "home" => ("Home".into(), 36, String::new()),
        "end" => ("End".into(), 35, String::new()),
        "space" | "spazio" => (" ".into(), 32, " ".into()),
        _ if low.starts_with('f') && low[1..].parse::<u32>().map(|n| (1..=12).contains(&n)).unwrap_or(false) => (key.to_ascii_uppercase(), 111 + low[1..].parse::<u32>().unwrap_or(1), String::new()),
        _ if key.chars().count() == 1 => {
            let c = key.chars().next().unwrap_or(' ');
            let vk = if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() as u32 } else { 0 };
            (key.to_string(), vk, key.to_string())
        }
        _ => return Err(format!("Tasto sconosciuto: {key}")),
    };
    // with ctrl / alt it is a shortcut, not a letter to write
    let text = if mods & 3 != 0 { String::new() } else { text };
    let mut down = json!({ "type": if text.is_empty() { "rawKeyDown" } else { "keyDown" }, "key": name, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": mods });
    if (65..=90).contains(&vk) && name.len() == 1 {
        down["code"] = json!(format!("Key{}", name.to_ascii_uppercase()));
    } else if name.len() > 1 {
        down["code"] = json!(name);
    }
    let mut up = down.clone();
    up["type"] = json!("keyUp");
    if !text.is_empty() {
        down["text"] = json!(text);
    }
    Ok(vec![down, up])
}

/// The user's Downloads folder.
#[cfg(target_os = "linux")]
fn downloads_dir() -> std::path::PathBuf {
    webkit2gtk::glib::user_special_dir(webkit2gtk::glib::UserDirectory::Downloads)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads"))
}
#[cfg(windows)]
fn downloads_dir() -> std::path::PathBuf {
    dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads"))
}

/// Files downloaded by the page so far.
async fn b_downloads(app: &AppHandle) -> Vec<Download> {
    #[cfg(any(target_os = "linux", windows))]
    {
        let _ = app;
        downloads().lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let raw = via_ui(app, "downloads", "").await.unwrap_or_default();
        serde_json::from_str::<Vec<Value>>(&raw).unwrap_or_default().iter().map(|d| Download {
            url: d["url"].as_str().unwrap_or("").into(),
            path: d["path"].as_str().unwrap_or("").into(),
            done: d["done"].as_bool().unwrap_or(false),
            ok: d["ok"].as_bool().unwrap_or(false),
        }).collect()
    }
}

/// After an action: page loaded, downloads it started (waited for, up to a minute), what is on screen now.
async fn after_action(app: &AppHandle, downloads_before: usize, navigates: bool) -> Result<String, String> {
    if navigates {
        wait_loaded(app).await;
    } else {
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    let mut note = String::new();
    let mut new: Vec<Download> = b_downloads(app).await.into_iter().skip(downloads_before).collect();
    if std::env::var("COLAB_AB_DEBUG").is_ok() { eprintln!("after_action: before={downloads_before} new={}", new.len()); }
    if !new.is_empty() {
        for _ in 0..120 {
            if new.iter().all(|d| d.done) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            new = b_downloads(app).await.into_iter().skip(downloads_before).collect();
        }
        note = new.iter().map(|d| if d.ok { format!("Scaricato: {}", d.path) } else if d.done { format!("Download non riuscito: {}", d.url) } else { format!("Download ancora in corso: {}", d.path) }).collect::<Vec<_>>().join("\n") + "\n\n";
    }
    observe(app, &note).await
}

/// The page as text + numbered elements, and (when it works) a screenshot for models that see images.
async fn observe(app: &AppHandle, note: &str) -> Result<String, String> {
    let text = snapshot(app).await?;
    match b_shot(app).await {
        Ok(img) => {
            let k = *SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner());
            Ok(format!("{note}{text}\n\n(Foto della pagina allegata: i numeri arancioni sono gli elementi. Per cliccare un punto senza numero usa browser_click con x,y in pixel della foto{}.){IMG_MARK}{img}", if (k - 1.0).abs() > 0.01 { format!(", scala {k:.2}") } else { String::new() }))
        }
        Err(_) => Ok(format!("{note}{text}")),
    }
}

/// Centre of element `id` (scrolled into view), or of the picture point x,y, in CSS px.
async fn target_point(app: &AppHandle, a: &Value, el_key: &str, xk: &str, yk: &str) -> Result<(f64, f64), String> {
    if let Some(id) = a.get(el_key).and_then(|v| v.as_u64()) {
        let r = b_eval(app, &center_js(id)).await?;
        let v: Vec<f64> = serde_json::from_str(&r).map_err(|_| r.clone())?;
        tokio::time::sleep(Duration::from_millis(250)).await; // after scrolling into view
        return Ok((v[0], v[1]));
    }
    let k = SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner()).max(0.05);
    match (a.get(xk).and_then(|v| v.as_f64()), a.get(yk).and_then(|v| v.as_f64())) {
        (Some(x), Some(y)) => Ok((x / k, y / k)),
        _ => Err(format!("Indica `{el_key}` (numero) oppure `{xk}` e `{yk}` (pixel della foto)")),
    }
}

/// Saves the images of the page (or of one post) into a folder; returns what was saved.
async fn save_images(app: &AppHandle, ws: &std::path::Path, a: &Value) -> Result<String, String> {
    use base64::Engine;
    let id = a.get("element").and_then(|v| v.as_u64());
    let min = a.get("min_size").and_then(|v| v.as_u64()).unwrap_or(150);
    let raw = b_eval(app, &images_js(id, min)).await?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Pagina non leggibile".to_string())?;
    let urls: Vec<String> = v["urls"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    if urls.is_empty() {
        return Ok("Nessuna immagine trovata (prova a scorrere la pagina per caricarle, o abbassa min_size).".into());
    }
    let title: String = v["title"].as_str().unwrap_or("immagini").chars().map(|c| if c.is_alphanumeric() || c == ' ' || c == '-' { c } else { ' ' }).collect::<String>().split_whitespace().take(8).collect::<Vec<_>>().join(" ");
    let dir = match a.get("folder").and_then(|v| v.as_str()).filter(|f| !f.trim().is_empty()) {
        Some(f) if std::path::Path::new(f).is_absolute() => std::path::PathBuf::from(f),
        Some(f) => ws.join(f),
        None => default_download_dir(ws).join(if title.is_empty() { "immagini".to_string() } else { title }),
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cartella non creata {}: {e}", dir.display()))?;
    let page = v["page"].as_str().unwrap_or("").to_string();
    let http = crate::http_client_builder().timeout(Duration::from_secs(60)).build().map_err(|e| e.to_string())?;
    let (mut ok, mut failed) = (Vec::new(), Vec::new());
    for u in urls.iter() {
        // first as a normal download (fast); pages behind a login: through the page, with its cookies
        let mut got: Option<(Vec<u8>, String)> = None;
        if let Ok(r) = http.get(u).header("Referer", &page).header("User-Agent", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15").send().await {
            let ct = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            if r.status().is_success() && ct.starts_with("image/") {
                if let Ok(b) = r.bytes().await {
                    got = Some((b.to_vec(), ct));
                }
            }
        }
        if got.is_none() {
            if let Ok(r) = b_eval(app, &fetch_b64_js(u)).await {
                if let Some((mime, b64)) = r.split_once('|') {
                    if mime.starts_with("image/") {
                        if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                            got = Some((b, mime.to_string()));
                        }
                    }
                }
            }
        }
        match got {
            Some((bytes, mime)) if bytes.len() > 500 => {
                let ext = mime.trim_start_matches("image/").split(';').next().unwrap_or("jpg").replace("jpeg", "jpg");
                let path = free_path(&dir, &file_name_from_url(u, &ext));
                match std::fs::write(&path, &bytes) {
                    Ok(_) => ok.push(path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                    Err(e) => failed.push(format!("{u} ({e})")),
                }
            }
            _ => failed.push(u.clone()),
        }
    }
    Ok(format!(
        "Salvate {} immagini in {}{}{}",
        ok.len(),
        dir.display(),
        if ok.is_empty() { String::new() } else { format!(":\n{}", ok.join("\n")) },
        if failed.is_empty() { String::new() } else { format!("\n\nNon scaricate ({}):\n{}", failed.len(), failed.iter().take(20).cloned().collect::<Vec<_>>().join("\n")) }
    ))
}

/// Where downloads go by default: the system Downloads folder (Linux), the work folder on Android.
fn default_download_dir(ws: &std::path::Path) -> std::path::PathBuf {
    #[cfg(any(target_os = "linux", windows))]
    {
        let _ = ws;
        downloads_dir()
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        ws.join("Download")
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
    // the user wants to see it: a page that was only hidden comes back as it is
    #[cfg(any(target_os = "linux", windows))]
    if desktop::unhide(&app) && url.as_deref().unwrap_or("").trim().is_empty() {
        return Ok(());
    }
    let u = url.filter(|u| !u.trim().is_empty()).unwrap_or_else(|| "https://duckduckgo.com/".into());
    b_open(&app, &normalize_url(&u)).await
}

fn normalize_url(u: &str) -> String {
    let u = u.trim();
    if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("file://") {
        u.to_string()
    } else if let Some(f) = Some(std::path::Path::new(u)).filter(|p| cfg!(windows) && p.is_absolute()).and_then(|p| url::Url::from_file_path(p).ok()) {
        f.to_string()
    } else if u.starts_with('/') {
        format!("file://{u}")
    } else {
        format!("https://{u}")
    }
}

// ---------------------------------------------------------------- the host

// ---------------------------------------------------------------- whose turn it is at the browser

/// The browser is one for all the chats: while one works with it the others wait. It is free again when the answer
/// ends, or when it has not been used for a while (the agent went on with something else).
#[derive(Default)]
struct Turns {
    /// The chat whose page is open
    chat: String,
    /// Its last action (None: its answer is over)
    last: Option<Instant>,
    /// The page a chat had open when another one took the browser: told to it when it comes back
    left: HashMap<String, String>,
}
const BROWSER_IDLE: Duration = Duration::from_secs(45);
static TURNS: std::sync::LazyLock<Mutex<Turns>> = std::sync::LazyLock::new(Default::default);

fn turns() -> std::sync::MutexGuard<'static, Turns> {
    TURNS.lock().unwrap_or_else(|e| e.into_inner())
}

fn uses_browser(tool: &str) -> bool {
    tool.starts_with("browser_") && tool != "browser_downloads" || tool == "preview_app"
}

/// An action of a chat in the browser: one at a time, and its turn lasts from the end of the last one.
struct Acting {
    chat: String,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}
impl Acting {
    async fn start(app: &AppHandle, chat: &str, tool: &str) -> Result<Self, String> {
        static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let alone = ONE.lock().await;
        let from_another = { let t = turns(); t.chat != chat && !t.chat.is_empty() };
        let url = if from_another { b_eval(app, "location.href").await.unwrap_or_default() } else { String::new() };
        turns().take(chat, tool, &url, Instant::now())?;
        Ok(Acting { chat: chat.to_string(), _alone: alone })
    }
}
impl Drop for Acting {
    fn drop(&mut self) {
        let mut t = turns();
        if t.chat == self.chat && t.last.is_some() { t.last = Some(Instant::now()); }
    }
}

impl Turns {
    fn busy_for(&self, chat: &str, now: Instant) -> bool {
        self.chat != chat && self.last.is_some_and(|t| now.duration_since(t) < BROWSER_IDLE)
    }

    /// `chat` wants to use the browser with `tool`; `url` = the page open now. Err: what the model is told instead.
    fn take(&mut self, chat: &str, tool: &str, url: &str, now: Instant) -> Result<(), String> {
        if self.busy_for(chat, now) {
            return Err("Il browser è ancora occupato da un'altra chat. Continua con web_search e fetch_url, oppure riprova più tardi.".into());
        }
        if self.chat != chat {
            let before = std::mem::replace(&mut self.chat, chat.to_string());
            if !before.is_empty() && !url.is_empty() {
                if self.left.len() > 50 { self.left.clear(); }
                self.left.insert(before, url.to_string());
            }
        }
        self.last = Some(now);
        if matches!(tool, "browser_open" | "preview_app") {
            self.left.remove(chat);
        } else if let Some(mine) = self.left.get(chat) {
            return Err(format!("La tua pagina non è più aperta: nel frattempo un'altra chat ha usato il browser. Riaprila con browser_open (era {mine}), poi riprova."));
        }
        Ok(())
    }

    fn done(&mut self, chat: &str) {
        if self.chat == chat { self.last = None; }
    }
}

/// The answer of this chat is over: the others can use the browser.
pub fn browser_free(chat: &str) {
    turns().done(chat);
}

pub struct AppToolHost {
    app: AppHandle,
    ctrl: Arc<AppController>,
    /// The chat it works for
    chat: String,
    workspace: std::path::PathBuf,
    browser: bool,
    /// picture / video makers the chat can use now (GPU sessions and the API picture model)
    media: Vec<(ModelCategory, String)>,
    /// agent mode: skills and plugins are available
    agent: bool,
    plugins: Vec<Arc<crate::mcp::Conn>>,
}

/// Which media model can the chat use right now (second session first, then the main one)
async fn media_sources(ctrl: &AppController) -> Vec<(ModelCategory, String)> {
    let api = crate::providers::image_target();
    let mut out: Vec<(ModelCategory, String)> = vec![];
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
            // pictures go to the API model when the user chose one (chat menu or Settings)
            let skip = m.is_llm() || (m.category == ModelCategory::Image && api.is_some());
            if !skip && !out.iter().any(|(c, _)| *c == m.category) {
                out.push((m.category, m.label.clone()));
            }
        }
    }
    if let Some((_, _, model, provider)) = api {
        out.push((ModelCategory::Image, format!("{model} ({provider}, via API)")));
    }
    out
}

/// true when a Colab session (second or main) runs a picture / video model right now
async fn gpu_media_on(ctrl: &AppController, cat: ModelCategory) -> bool {
    let mut slots: Vec<&AppController> = vec![];
    let ms = ctrl.media_slot();
    if let Some(m) = ms.as_deref() {
        slots.push(m);
    }
    slots.push(ctrl);
    for c in slots {
        let st = c.inner.lock().await;
        if st.snapshot.is_running && !st.snapshot.active_url.is_empty() && model_by_id(&st.snapshot.active_model_id).category == cat {
            return true;
        }
    }
    false
}

pub async fn build_host(app: &AppHandle, ctrl: &Arc<AppController>, chat: &str, workspace: std::path::PathBuf, agent_mode: bool, web: bool) -> Option<Arc<dyn ToolHost>> {
    // pictures and videos can be asked for in any chat, also without agent mode or web search
    let media = media_sources(ctrl).await;
    if !agent_mode && !web && media.is_empty() {
        return None;
    }
    let plugins = if agent_mode { crate::mcp::ready(Duration::from_secs(20)).await } else { vec![] };
    Some(Arc::new(AppToolHost { app: app.clone(), ctrl: Arc::clone(ctrl), chat: chat.to_string(), workspace, browser: agent_mode || web, media, agent: agent_mode, plugins }))
}

fn tool(name: &str, desc: &str, props: Value, required: &[&str]) -> Value {
    json!({ "type": "function", "function": { "name": name, "description": desc,
        "parameters": { "type": "object", "properties": props, "required": required } } })
}

impl ToolHost for AppToolHost {
    fn tools(&self) -> Vec<Value> {
        let mut v = vec![];
        if self.browser {
            v.push(tool("browser_open", "Apre un URL nel browser integrato (pagine dinamiche, siti che il semplice fetch non legge, moduli, login fatti dall'utente). Restituisce testo, elementi numerati e una foto della pagina.", json!({ "url": { "type": "string" } }), &["url"]));
            v.push(tool("browser_read", "Rilegge la pagina attuale del browser (testo, elementi numerati e foto).", json!({}), &[]));
            v.push(tool("browser_click", "Clicca con il mouse vero: l'elemento numerato (`element`) oppure un punto della foto (`x`,`y` in pixel della foto). `double`=doppio clic, `right`=tasto destro.", json!({
                "element": { "type": "integer" }, "x": { "type": "number" }, "y": { "type": "number" },
                "double": { "type": "boolean" }, "right": { "type": "boolean" } }), &[]));
            v.push(tool("browser_type", "Scrive come una tastiera: clicca il campo (`element`, oppure `x`,`y`) e digita il testo. `clear`=true (default) cancella prima il contenuto; `submit`=true preme Invio.", json!({
                "element": { "type": "integer" }, "x": { "type": "number" }, "y": { "type": "number" },
                "text": { "type": "string" }, "clear": { "type": "boolean" }, "submit": { "type": "boolean" } }), &["text"]));
            v.push(tool("browser_key", "Preme un tasto o una combinazione: Enter, Tab, Escape, Backspace, Delete, ArrowDown, PageDown, Home, End, Space, ctrl+a, ctrl+f, shift+Tab…", json!({ "key": { "type": "string" } }), &["key"]));
            v.push(tool("browser_scroll", "Scorre con la rotellina del mouse, su o giù. `amount` = schermate (default 0.8); `x`,`y` = punto della foto dove scorrere (per riquadri con scorrimento proprio).", json!({
                "direction": { "type": "string", "enum": ["down", "up"] }, "amount": { "type": "number" }, "x": { "type": "number" }, "y": { "type": "number" } }), &["direction"]));
            v.push(tool("browser_drag", "Trascina con il mouse (cursori, mappe, elementi da spostare): da `from_element` o (`from_x`,`from_y`) a (`to_x`,`to_y`), in pixel della foto.", json!({
                "from_element": { "type": "integer" }, "from_x": { "type": "number" }, "from_y": { "type": "number" }, "to_x": { "type": "number" }, "to_y": { "type": "number" } }), &["to_x", "to_y"]));
            v.push(tool("browser_back", "Torna alla pagina precedente.", json!({}), &[]));
            v.push(tool("browser_save_images", "Salva le immagini della pagina in una cartella (prende le versioni grandi quando la miniatura è un link). `element` = un elemento numerato dentro il messaggio/post da cui prendere solo le sue immagini. `folder` = cartella (relativa alla cartella di lavoro o assoluta; di base: Download/<titolo pagina>). `min_size` = lato minimo in px (default 150). Scorri prima la pagina se le immagini si caricano scorrendo.", json!({
                "element": { "type": "integer" }, "folder": { "type": "string" }, "min_size": { "type": "integer" } }), &[]));
            v.push(tool("browser_downloads", "Elenca i file scaricati dal browser (dopo un clic su un link di download) con il loro percorso.", json!({}), &[]));
            v.push(tool("preview_app", "Apre nel browser integrato un file HTML locale (es. il sito che hai creato) per provarlo; restituisce la pagina e gli errori JavaScript.", json!({ "path": { "type": "string", "description": "Percorso del file .html" } }), &["path"]));
        }
        for (cat, _) in &self.media {
            match cat {
            ModelCategory::Image => v.push(tool("generate_image", "Genera un'immagine con il modello immagini scelto (GPU o API). La salva nella galleria e nella cartella di lavoro (generati/).", json!({
                "prompt": { "type": "string", "description": "Descrizione dettagliata in inglese" },
                "width": { "type": "integer" }, "height": { "type": "integer" } }), &["prompt"])),
            ModelCategory::Video => v.push(tool("generate_video", "Genera un video con il modello video attivo sulla GPU (alcuni minuti). Lo salva nella galleria e in generati/.", json!({
                "prompt": { "type": "string", "description": "Descrizione dettagliata in inglese" },
                "seconds": { "type": "integer" } }), &["prompt"])),
            _ => {}
            }
        }
        if self.agent {
            v.extend(crate::skills::tool_defs());
        }
        v.extend(crate::mcp::tool_defs(&self.plugins));
        v
    }

    fn prompt_lines(&self) -> Vec<String> {
        let mut l = vec![];
        if self.browser {
            l.push("- Browser integrato con mouse e tastiera veri: `browser_open` per pagine dinamiche o che `fetch_url` non legge. Ricevi il testo, gli elementi numerati e (se vedi le immagini) una foto con i numeri disegnati. Usa `browser_click`/`browser_type` con il numero, oppure con x,y della foto per ciò che non ha numero; `browser_key`, `browser_scroll`, `browser_drag` come una persona. I file scaricati con un clic finiscono nei Download (`browser_downloads`); per le immagini di una pagina o di un post usa `browser_save_images`, poi spostale con gli strumenti dei file se servono altrove. Password, codici e captcha: chiedi all'utente di farli nella finestra del browser, poi continua. Per provare un sito che hai creato usa `preview_app`.".to_string());
        }
        for (cat, name) in &self.media {
            l.push(format!(
                "- È disponibile {name}: puoi creare {} con `{}` quando l'utente lo chiede o quando servono (es. immagini per un sito). Mostra il percorso del file creato.",
                if *cat == ModelCategory::Video { "video" } else { "immagini" },
                if *cat == ModelCategory::Video { "generate_video" } else { "generate_image" }
            ));
        }
        if self.agent {
            l.push(crate::skills::prompt_line());
        }
        l.push(crate::mcp::prompt_line(&self.plugins));
        l.retain(|x| !x.is_empty());
        l
    }

    fn step_label(&self, name: &str, args: &Value) -> (String, String) {
        let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("").chars().take(70).collect::<String>();
        match name {
            "browser_open" => ("browser".into(), format!("Apro nel browser: {}", s("url"))),
            "browser_read" => ("browser".into(), "Leggo la pagina del browser".into()),
            "browser_click" => ("browser".into(), match args.get("element") {
                Some(e) => format!("{} l'elemento {e}", if args["double"].as_bool() == Some(true) { "Doppio clic sul" } else { "Clicco" }).replace("sul l'", "sull'"),
                None => format!("Clicco nel punto {}, {}", args["x"], args["y"]),
            }),
            "browser_type" => ("browser".into(), format!("Scrivo \"{}\"", s("text"))),
            "browser_key" => ("browser".into(), format!("Premo {}", s("key"))),
            "browser_scroll" => ("browser".into(), format!("Scorro la pagina {}", if s("direction") == "up" { "su" } else { "giù" })),
            "browser_drag" => ("browser".into(), "Trascino con il mouse".into()),
            "browser_save_images" => ("download".into(), format!("Salvo le immagini della pagina{}", if s("folder").is_empty() { String::new() } else { format!(" in {}", s("folder")) })),
            "browser_downloads" => ("download".into(), "Controllo i download".into()),
            "browser_back" => ("browser".into(), "Torno indietro".into()),
            "preview_app" => ("browser".into(), format!("Provo l'app: {}", s("path"))),
            "generate_image" => ("image".into(), format!("Genero immagine: {}", s("prompt"))),
            "generate_video" => ("video".into(), format!("Genero video: {}", s("prompt"))),
            "skill_read" => ("skill".into(), format!("Leggo la skill {}", s("name"))),
            "skill_save" => ("skill".into(), format!("Salvo la skill {}", s("name"))),
            other => match crate::mcp::info(other) {
                Some(i) => ("plugin".into(), format!("{}: {}", i.plugin, i.tool)),
                None => ("shell".into(), other.to_string()),
            },
        }
    }

    fn busy(&self, name: &str) -> Option<String> {
        (uses_browser(name) && turns().busy_for(&self.chat, Instant::now()))
            .then(|| "Browser occupato: aspetto il mio turno…".into())
    }

    fn call(&self, name: &str, args: Value) -> HostFuture {
        let app = self.app.clone();
        let chat = self.chat.clone();
        let ctrl = Arc::clone(&self.ctrl);
        let ws = self.workspace.clone();
        let name = name.to_string();
        let plugins = self.plugins.clone();
        Box::pin(async move {
            if let Some(r) = crate::mcp::call(&plugins, &name, args.clone()).await {
                return r;
            }
            let _acting = if uses_browser(&name) { Some(Acting::start(&app, &chat, &name).await?) } else { None };
            #[cfg(any(target_os = "linux", windows))]
            if name.starts_with("browser_") || name == "preview_app" {
                desktop::wake(&app).await;
            }
            match name.as_str() {
                "skill_read" => crate::skills::tool_read(args["name"].as_str().unwrap_or(""), args["file"].as_str().unwrap_or("")),
                "skill_save" => {
                    let r = crate::skills::tool_save(&args)?;
                    let _ = app.emit("skills-changed", ());
                    Ok(r)
                }
                "browser_open" => {
                    let url = normalize_url(args.get("url").and_then(|v| v.as_str()).unwrap_or(""));
                    b_open(&app, &url).await?;
                    wait_loaded(&app).await;
                    observe(&app, "").await
                }
                "browser_read" => observe(&app, "").await,
                "browser_click" => {
                    let before = b_downloads(&app).await.len();
                    let (x, y) = target_point(&app, &args, "element", "x", "y").await?;
                    let button = if args["right"].as_bool() == Some(true) { 3 } else { 1 };
                    let count = if args["double"].as_bool() == Some(true) { 2 } else { 1 };
                    if let Err(e) = b_input(&app, "click", json!({ "x": x, "y": y, "button": button, "count": count })).await {
                        // no real mouse here: a click made in the page instead
                        match args.get("element").and_then(|v| v.as_u64()) {
                            Some(id) => { b_eval(&app, &click_js(id)).await?; }
                            None => return Err(format!("Clic non riuscito: {e}")),
                        }
                    }
                    after_action(&app, before, true).await
                }
                "browser_type" => {
                    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or("");
                    let submit = args.get("submit").and_then(|v| v.as_bool()).unwrap_or(false);
                    let clear = args.get("clear").and_then(|v| v.as_bool()).unwrap_or(true);
                    let has_target = args.get("element").is_some() || args.get("x").is_some();
                    let mut real = true;
                    if has_target {
                        let (x, y) = target_point(&app, &args, "element", "x", "y").await?;
                        real = b_input(&app, "click", json!({ "x": x, "y": y, "button": 1, "count": 1 })).await.is_ok();
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    if !real {
                        let id = args.get("element").and_then(|v| v.as_u64()).ok_or("Indica il campo con `element`")?;
                        let r = b_eval(&app, &type_js(id, text, submit)).await?;
                        if !r.contains("ok") {
                            return Ok(r);
                        }
                    } else {
                        if clear {
                            let _ = b_input(&app, "key", json!({ "key": "ctrl+a" })).await;
                            let _ = b_input(&app, "key", json!({ "key": "Delete" })).await;
                        }
                        let r = b_eval(&app, &insert_text_js(text)).await?;
                        if !r.contains("ok") {
                            return Ok(r);
                        }
                        if submit {
                            b_input(&app, "key", json!({ "key": "Enter" })).await?;
                        }
                    }
                    let before = b_downloads(&app).await.len();
                    after_action(&app, before, submit).await
                }
                "browser_key" => {
                    let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let before = b_downloads(&app).await.len();
                    b_input(&app, "key", json!({ "key": key })).await?;
                    after_action(&app, before, key.eq_ignore_ascii_case("enter")).await
                }
                "browser_scroll" => {
                    let up = args.get("direction").and_then(|v| v.as_str()) == Some("up");
                    let amount = args.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.8).clamp(0.1, 10.0);
                    let vp: Vec<f64> = serde_json::from_str(&b_eval(&app, "JSON.stringify([innerWidth,innerHeight])").await?).unwrap_or_else(|_| vec![800.0, 600.0]);
                    let (cx, cy) = if args.get("x").is_some() { target_point(&app, &args, "element", "x", "y").await? } else { (vp[0] / 2.0, vp[1] / 2.0) };
                    let dy = vp[1] * amount * if up { -1.0 } else { 1.0 };
                    // the part of the page under the pointer that scrolls: if the wheel did not move it, move it directly
                    let find = format!("(function(x,y){{let e=document.elementFromPoint(x,y);const r=document.scrollingElement;while(e&&e!==document.body&&e!==r&&!(e.scrollHeight>e.clientHeight+1&&/auto|scroll/.test(getComputedStyle(e).overflowY)))e=e.parentElement;window.__abScroll=(!e||e===document.body)?r:e;return String(window.__abScroll?.scrollTop??0)}})({cx},{cy})");
                    let at = b_eval(&app, &find).await.unwrap_or_default();
                    let _ = b_input(&app, "scroll", json!({ "x": cx, "y": cy, "dy": dy })).await;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    if b_eval(&app, "String(window.__abScroll?.scrollTop??0)").await.unwrap_or_default() == at {
                        b_eval(&app, &format!("(function(){{(window.__abScroll||window).scrollBy({{top:{dy},behavior:'instant'}});return 'ok'}})()")).await?;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    }
                    observe(&app, "").await
                }
                "browser_drag" => {
                    let (x1, y1) = target_point(&app, &args, "from_element", "from_x", "from_y").await?;
                    let k = SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner()).max(0.05);
                    let (x2, y2) = (args["to_x"].as_f64().unwrap_or(0.0) / k, args["to_y"].as_f64().unwrap_or(0.0) / k);
                    b_input(&app, "drag", json!({ "x1": x1, "y1": y1, "x2": x2, "y2": y2 })).await?;
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    observe(&app, "").await
                }
                "browser_back" => {
                    b_eval(&app, "(function(){history.back();return 'ok'})()").await?;
                    wait_loaded(&app).await;
                    observe(&app, "").await
                }
                "browser_save_images" => save_images(&app, &ws, &args).await,
                "browser_downloads" => {
                    let d = b_downloads(&app).await;
                    if d.is_empty() {
                        return Ok("Nessun file scaricato dal browser finora.".into());
                    }
                    Ok(d.iter().rev().take(30).map(|d| format!("{} {} ← {}", if d.ok { "✓" } else if d.done { "✗" } else { "…" }, d.path, d.url)).collect::<Vec<_>>().join("\n"))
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
    // pictures through the API picture model when the user chose one, or when no picture GPU is on
    if name == "generate_image" && (crate::providers::image_target().is_some() || !gpu_media_on(ctrl, ModelCategory::Image).await) {
        let (base, key, model, provider) = crate::providers::image_target().ok_or("Nessun modello immagini attivo (né GPU né API).")?;
        let w = args.get("width").and_then(|v| v.as_u64()).unwrap_or(1024);
        let h = args.get("height").and_then(|v| v.as_u64()).unwrap_or(1024);
        let names = crate::image_api::generate_to_gallery(ctrl, &base, &key, &model, &provider, &prompt, w, h).await?;
        let out_dir = ws.join("generati");
        let _ = std::fs::create_dir_all(&out_dir);
        let lines: Vec<String> = names.iter().map(|n| {
            let dst = out_dir.join(n);
            let _ = std::fs::copy(crate::media::gallery_file(ctrl, n), &dst);
            format!("{} · [gallery:{n}]", dst.display())
        }).collect();
        return Ok(format!("Creato con {model} ({provider}) e salvato (galleria + cartella di lavoro):\n{}", lines.join("\n")));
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
#[cfg(any(target_os = "linux", windows))]
async fn hold(tag: &str) {
    if let Some(secs) = std::env::var("COLAB_AB_HOLD").ok().and_then(|s| s.parse::<u64>().ok()) {
        let _ = std::fs::write(std::env::temp_dir().join("colab-ab-hold"), tag);
        tokio::time::sleep(Duration::from_secs(secs)).await;
    }
}

/// Self-test: tries an advert host and an ordinary one from the page. "fermata" only counts if the other one loads.
#[cfg(any(target_os = "linux", windows))]
async fn ads_seen(app: &AppHandle) -> String {
    let js = r#"(() => { window.__ads = {}; for (const [k, u] of [["pubblicità", "https://securepubads.g.doubleclick.net/tag/js/gpt.js"], ["normale", "https://en.wikipedia.org/favicon.ico"]]) {
        fetch(u, { mode: "no-cors", cache: "no-store" }).then(() => { window.__ads[k] = "caricata"; }, () => { window.__ads[k] = "fermata"; }); } return "ok"; })()"#;
    let _ = b_eval(app, js).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    b_eval(app, "JSON.stringify(window.__ads)").await.unwrap_or_else(|e| e)
}

pub fn spawn_selftest(app: AppHandle, ctrl: Arc<AppController>, out: std::path::PathBuf) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        // COLAB_AB_PAGE=/path/script.js: runs a script in the app's own page, with an LLM at COLAB_AB_LLM_URL taken for
        // the one on the GPU, and writes the report the script leaves in `window.__report` (COLAB_AB_WAIT: seconds)
        #[cfg(target_os = "linux")]
        if let Ok(js) = std::env::var("COLAB_AB_PAGE").map(|p| std::fs::read_to_string(p).unwrap_or_default()) {
            if let Ok(u) = std::env::var("COLAB_AB_LLM_URL") {
                {
                    let mut st = ctrl.inner.lock().await;
                    (st.snapshot.is_running, st.snapshot.active_url, st.snapshot.active_model_id) = (true, u.clone(), "qwen4".into());
                }
                ctrl.chat.reasoning(&u, &model_by_id("qwen4").alias).await;
                ctrl.emit_snapshot(&app).await;
            }
            let mut rep = desktop::eval_in(&app, "main", &js).await.err().unwrap_or_default();
            let secs = std::env::var("COLAB_AB_WAIT").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(60);
            for _ in 0..secs * 10 {
                if !rep.is_empty() { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
                rep = desktop::eval_in(&app, "main", "window.__report || ''").await.unwrap_or_default();
            }
            let _ = std::fs::write(&out, rep);
            app.exit(0);
            return;
        }
        let mut media = vec![];
        if let (Ok(u), Ok(m)) = (std::env::var("COLAB_AB_MEDIA_URL"), std::env::var("COLAB_AB_MEDIA_MODEL")) {
            // pretend the second session runs this media model (isolated data dir, nothing is started)
            let slot = ctrl.media_slot().unwrap_or_else(|| Arc::clone(&ctrl));
            let mut st = slot.inner.lock().await;
            st.snapshot.is_running = true;
            st.snapshot.active_url = u;
            st.snapshot.active_model_id = m.clone();
            let mm = model_by_id(&m);
            media = vec![(mm.category, mm.label.clone())];
        }
        let ws = std::env::temp_dir().join("colab-ai-selftest-ws");
        let _ = std::fs::create_dir_all(&ws);
        let host = AppToolHost { app: app.clone(), ctrl, chat: "prova".into(), workspace: ws, browser: true, media, agent: false, plugins: vec![] };
        if !host.media.is_empty() {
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
        #[cfg(any(target_os = "linux", windows))]
        if std::env::var("COLAB_AB_DOCK").is_ok() {
            rep.push_str(&format!("docked: {}\n", tauri::Manager::get_webview_window(&app, desktop::LABEL).is_none() && tauri::Manager::get_webview(&app, desktop::LABEL).is_some()));
            if let (Some(wv), Some(mw)) = (tauri::Manager::get_webview(&app, desktop::LABEL), tauri::Manager::get_window(&app, "main")) {
                let f = mw.scale_factor().unwrap_or(1.0);
                rep.push_str(&format!("main webview {:?} · ", tauri::Manager::get_webview(&app, "main").and_then(|m| m.size().ok()).map(|s| (s.width, s.height))));
                rep.push_str(&format!("finestra {:?} · browser pos {:?} size {:?} · scala {f} · rect UI {:?}\n", mw.inner_size().ok().map(|s| (s.width, s.height)), wv.position().ok().map(|p| (p.x, p.y)), wv.size().ok().map(|s| (s.width, s.height)), *desktop::RECT.lock().unwrap_or_else(|e| e.into_inner())));
            }
            hold("agganciato").await;
            // a page that doesn't limit by itself what it may load
            let _ = host.call("browser_open", json!({ "url": "https://example.com/" })).await;
            rep.push_str(&format!("pubblicità nel pannello: {}\n", ads_seen(&app).await));
            let r = desktop::detach(&app).await.map(|_| "ok".to_string());
            step("detach", &r, &mut rep);
            tokio::time::sleep(Duration::from_secs(2)).await;
            let r = host.call("browser_read", json!({})).await.map(|s| s.lines().take(2).collect::<Vec<_>>().join(" | "));
            step("read dopo detach", &r, &mut rep);
            rep.push_str(&format!("finestra separata: {}\n", tauri::Manager::get_webview_window(&app, desktop::LABEL).is_some()));
            rep.push_str(&format!("pubblicità nella finestra: {}\n", ads_seen(&app).await));
            hold("scollegato").await;
            let r = desktop::attach(&app).await.map(|_| "ok".to_string());
            step("attach", &r, &mut rep);
            tokio::time::sleep(Duration::from_secs(3)).await;
            let r = host.call("browser_read", json!({})).await.map(|s| s.lines().take(2).collect::<Vec<_>>().join(" | "));
            step("read dopo attach", &r, &mut rep);
            hold("riagganciato").await;
        }
        #[cfg(any(target_os = "linux", windows))]
        if std::env::var("COLAB_AB_HIDE").is_ok() {
            desktop::hide(&app); // from here on every step below works on a hidden browser
            tokio::time::sleep(Duration::from_secs(1)).await;
            let p = tauri::Manager::get_webview(&app, desktop::LABEL).and_then(|w| w.position().ok()).map(|p| (p.x, p.y));
            rep.push_str(&format!("nascosto: posizione {p:?}\n"));
            hold("nascosto").await;
        }
        // real mouse / keyboard / screenshot / downloads on a test page that logs what it receives
        if let Ok(u) = std::env::var("COLAB_AB_INPUT") {
            let logs = |app: AppHandle| async move { b_eval(&app, "document.getElementById('log').textContent").await.unwrap_or_default() };
            let r = host.call("browser_open", json!({ "url": u })).await;
            let txt = r.clone().unwrap_or_else(|e| e);
            let (t, img) = crate::chat::split_tool_image(&txt);
            rep.push_str(&format!("===== browser_open (input) =====\n{}\nfoto: {}\n", t.chars().take(1500).collect::<String>(), img.as_ref().map(|i| i.len()).unwrap_or(0)));
            if let Some(i) = img {
                use base64::Engine;
                if let Some(b) = i.split_once(',').and_then(|(_, b)| base64::engine::general_purpose::STANDARD.decode(b).ok()) {
                    let _ = std::fs::write(out.with_extension("png"), b);
                }
            }
            let num = |label: &str| t.lines().find(|l| l.starts_with('[') && l.contains(label)).and_then(|l| l.trim_start_matches('[').split(']').next()).and_then(|n| n.parse::<u64>().ok());
            if let Some(id) = num("Premi") {
                let r = host.call("browser_click", json!({ "element": id })).await.map(|s| s.lines().take(1).collect::<String>());
                step("click", &r, &mut rep);
            }
            if let Some(id) = num("input[text]") {
                let r = host.call("browser_type", json!({ "element": id, "text": "ciao mondo", "submit": true })).await.map(|s| s.lines().take(1).collect::<String>());
                step("type+invio", &r, &mut rep);
            }
            let r = host.call("browser_key", json!({ "key": "ctrl+a" })).await.map(|s| s.lines().take(1).collect::<String>());
            step("key ctrl+a", &r, &mut rep);
            let r = host.call("browser_scroll", json!({ "direction": "down", "amount": 1.0 })).await.map(|s| s.lines().find(|l| l.starts_with("Scorrimento")).unwrap_or("").to_string());
            step("scroll", &r, &mut rep);
            let r = host.call("browser_scroll", json!({ "direction": "up", "amount": 3.0 })).await.map(|s| s.lines().find(|l| l.starts_with("Scorrimento")).unwrap_or("").to_string());
            step("scroll su", &r, &mut rep);
            let pos = b_eval(&app, "(function(){var r=document.getElementById('r').getBoundingClientRect();return JSON.stringify([r.left+4,r.top+r.height/2,r.right-4])})()").await.unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<Vec<f64>>(&pos) {
                let k = *SHOT_SCALE.lock().unwrap_or_else(|e| e.into_inner());
                let r = host.call("browser_drag", json!({ "from_x": v[0] * k, "from_y": v[1] * k, "to_x": v[2] * k, "to_y": v[1] * k })).await.map(|_| "ok".to_string());
                step("drag", &r, &mut rep);
            }
            let t2 = snapshot(&app).await.unwrap_or_default();
            let num2 = |label: &str| t2.lines().find(|l| l.starts_with('[') && l.contains(label)).and_then(|l| l.trim_start_matches('[').split(']').next()).and_then(|n| n.parse::<u64>().ok());
            if let Some(id) = num2("Scarica file") {
                let r = host.call("browser_click", json!({ "element": id })).await.map(|s| s.lines().take(2).collect::<Vec<_>>().join(" | "));
                step("download", &r, &mut rep);
            }
            let r = host.call("browser_save_images", json!({ "folder": std::env::temp_dir().join("colab-ab-imgs").display().to_string() })).await;
            step("save_images", &r, &mut rep);
            rep.push_str(&format!("LOG PAGINA: {}\n", logs(app.clone()).await));
        }
        // the whole agent on a real model: "url|alias|request" (the server key is read from the user's app data, read only)
        if let Ok(spec) = std::env::var("COLAB_AB_CHAT") {
            let mut it = spec.splitn(3, '|');
            let (url, alias, prompt) = (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string());
            // the test's data folder is separate: copy in it only the server key entry (read from the user's prefs)
            if let Ok(h) = std::env::var("HOME") {
                let real = std::path::PathBuf::from(h).join(".local/share/com.colabaiserver.rust/prefs.json");
                let test = std::env::temp_dir().join("colab-ai-selftest").join("prefs.json");
                let key: Option<Value> = std::fs::read_to_string(&real).ok().and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
                    .and_then(|v| v.into_iter().find(|e| e["id"] == "server_key"));
                if let Some(k) = key {
                    let mut all: Vec<Value> = std::fs::read_to_string(&test).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
                    all.retain(|e| e["id"] != "server_key");
                    all.push(k);
                    let _ = std::fs::write(&test, serde_json::to_string(&all).unwrap_or_default());
                }
            }
            crate::permissions::set_mode("full");
            let client = crate::chat::LlmChatClient::new();
            let ws2 = std::env::temp_dir().join("colab-ai-selftest-ws");
            let host2: Arc<dyn ToolHost> = Arc::new(AppToolHost { app: app.clone(), ctrl: Arc::clone(&host.ctrl), chat: host.chat.clone(), workspace: ws2.clone(), browser: true, media: vec![], agent: false, plugins: vec![] });
            client.set_options(crate::chat::ChatOptions { host: Some(host2), ..Default::default() });
            let t0 = std::time::Instant::now();
            let mut lines = Vec::new();
            let mut answer = String::new();
            client.stream_chat(&url, &alias, vec![crate::chat::WireMessage::user(prompt)], "low", false, true, ws2, None, 0.6, "selftest".into(), |ev| {
                if let Some(st) = &ev.tool_step {
                    if st.done {
                        lines.push(format!("[{:>4.0}s] {} · {}", t0.elapsed().as_secs_f64(), st.kind, st.label.chars().take(140).collect::<String>()));
                    }
                }
                if ev.done {
                    answer = format!("{}{}", ev.replace_content.clone().unwrap_or_default(), ev.error.clone().map(|e| format!("\nERRORE: {e}")).unwrap_or_default());
                }
            }).await;
            rep.push_str(&format!("===== chat agente ({:.0}s) =====\n{}\n--- risposta ---\n{}\n", t0.elapsed().as_secs_f64(), lines.join("\n"), answer));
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
    #[cfg(any(target_os = "linux", windows))]
    desktop::bounds(&app, x, y, w, h, visible);
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = (x, y, w, h, visible, app);
}

/// "Scollega" / "Riaggancia" / "Nascondi" / close for the in-app browser.
#[tauri::command]
pub async fn agent_browser_dock(action: String, app: AppHandle) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        match action.as_str() {
            "detach" => desktop::detach(&app).await,
            "attach" => desktop::attach(&app).await,
            "hide" => {
                desktop::hide(&app);
                Ok(())
            }
            _ => {
                desktop::close(&app);
                Ok(())
            }
        }
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (action, app);
        Ok(())
    }
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("agent_tools::parts", |s| { type_js(1, s, true); insert_text_js(s); fetch_b64_js(s); file_name_from_url(s, "png"); file_name_from_url(&format!("https://a.it/{s}"), "png"); let _ = cdp_key(s); normalize_url(s); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_goes_to_one_chat_at_a_time() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut t = Turns::default();
        assert_eq!(t.take("a", "browser_read", "https://utente.it/", at(0)), Ok(()), "a page the user opened can be read");
        assert!(!t.busy_for("a", at(1)) && t.busy_for("b", at(1)));
        assert!(t.take("b", "browser_open", "", at(44)).unwrap_err().contains("occupato"));
        // the first one has gone on with something else: the browser goes to the second
        assert!(!t.busy_for("b", at(45)));
        assert_eq!(t.take("b", "browser_open", "https://uno.it/", at(45)), Ok(()));
        // the first one comes back: it waits, then it must not click on the page of the other
        assert!(t.busy_for("a", at(50)));
        t.done("b");
        assert!(!t.busy_for("a", at(50)));
        let e = t.take("a", "browser_click", "https://due.it/", at(50)).unwrap_err();
        assert!(e.contains("browser_open") && e.contains("https://uno.it/"), "{e}");
        assert_eq!(t.take("a", "browser_open", "", at(51)), Ok(()));
        assert_eq!(t.take("a", "browser_click", "", at(52)), Ok(()));
        // the end of an answer that no longer has the browser changes nothing
        t.done("b");
        assert!(t.busy_for("b", at(53)));
        assert!(uses_browser("browser_click") && uses_browser("preview_app") && !uses_browser("browser_downloads") && !uses_browser("generate_image"));
    }

    #[test]
    fn devtools_keys() {
        let k = cdp_key("ctrl+a").unwrap();
        assert_eq!((k[0]["type"].as_str(), k[0]["windowsVirtualKeyCode"].as_u64(), k[0]["modifiers"].as_u64()), (Some("rawKeyDown"), Some(65), Some(2)));
        assert_eq!(cdp_key("invio").unwrap()[0]["text"], "\r");
        assert_eq!(cdp_key("è").unwrap()[0]["text"], "è");
        assert_eq!(cdp_key("F5").unwrap()[0]["windowsVirtualKeyCode"], 116);
        assert!(cdp_key("pippo").is_err() && cdp_key("super+a").is_err());
    }
}
