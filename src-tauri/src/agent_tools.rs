//! Tools the chat agent gets from the app itself: an in-app browser it can drive (Linux: its own
//! window, Android: a native WebView over the app), a preview of web apps it builds, and image/video
//! generation on the GPU session that runs a media model.

use crate::chat::prompt::tool;
use crate::catalog::{model_by_id, ModelCategory};
use crate::chat::{HostFuture, ToolHost};
use crate::AppController;
use base64::{engine::general_purpose::STANDARD, Engine as _};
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
    var d = window.__daemon, con = null;
    if (d) { con = d.log.filter(function(x){ return x.n > d.seen; }); d.seen = d.n; }
    return JSON.stringify({ url: location.href, title: document.title, text: text, els: els, con: con, scroll: Math.round(scrollY), height: document.body ? document.body.scrollHeight : 0 });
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
  var m = document.getElementById('__daemon_mouse'); if (m) m.style.visibility = 'hidden';
  var box = document.createElement('div'); box.id = '__ai_marks';
  box.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647';
  var vw = innerWidth, vh = innerHeight, n = 0;
  document.querySelectorAll('[data-ai-id]').forEach(function(e){
    var r = e.getBoundingClientRect();
    if (r.bottom < 0 || r.right < 0 || r.top > vh || r.left > vw || n > 120) return;
    n++;
    // a link on two lines: one frame for each piece, the number on the first
    var l = [].slice.call(e.getClientRects()).filter(function(p){ return p.width > 1 && p.height > 1; }).slice(0, 4);
    if (l.length < 2) l = [r];
    l.forEach(function(p){
      var o = document.createElement('div');
      o.style.cssText = 'position:fixed;border:1.5px solid #e8590c;border-radius:3px;left:'+p.left+'px;top:'+p.top+'px;width:'+p.width+'px;height:'+p.height+'px';
      box.appendChild(o);
    });
    r = l[0];
    var t = document.createElement('div'); t.textContent = e.getAttribute('data-ai-id');
    t.style.cssText = 'position:fixed;left:'+Math.max(0,r.left-1)+'px;top:'+Math.max(0,r.top-15)+'px;background:#e8590c;color:#fff;font:bold 11px/14px sans-serif;padding:0 3px;border-radius:3px';
    box.appendChild(t);
  });
  document.documentElement.appendChild(box);
  return JSON.stringify([innerWidth, innerHeight]);
})()"#;
const UNMARK_JS: &str = "(function(){var o=document.getElementById('__ai_marks');if(o)o.remove();var m=document.getElementById('__daemon_mouse');if(m)m.style.visibility='';return 'ok'})()";

/// In the pages of this same device, before their own scripts: what the console says and what does not load.
const HOOK_JS: &str = include_str!("page/hook.js");
/// What looks wrong in the page, as a JSON list of sentences.
const CHECK_JS: &str = include_str!("page/check.js");
/// The mouse of the agent, drawn on the page.
const MOUSE_JS: &str = include_str!("page/cursor.js");

/// Where that mouse is, in CSS px: it stays there when another page comes.
static MOUSE: Mutex<Option<(f64, f64)>> = Mutex::new(None);

/// `what`: move (in `ms`), press, think (the ring turns), still, gone.
fn mouse_js(what: &str, at: Option<(f64, f64)>, ms: u64) -> String {
    let (x, y) = at.map(|(x, y)| (format!("{x:.1}"), format!("{y:.1}"))).unwrap_or_else(|| ("null".into(), "null".into()));
    // where the page is drawn smaller the mouse is not
    #[cfg(any(target_os = "linux", windows))]
    let size = 1.0 / desktop::zoom().max(0.1);
    #[cfg(not(any(target_os = "linux", windows)))]
    let size = 1.0;
    format!("{}(\"{what}\",{x},{y},{ms},{size:.3})", MOUSE_JS.trim_end())
}

/// Where the page of the agent is: in the window of the app or, on a phone with the app closed, in no window at all (the bot
/// works on it all the same, bot/phone.rs).
#[derive(Clone)]
pub struct Ui(pub Option<AppHandle>);

impl From<&AppHandle> for Ui {
    fn from(a: &AppHandle) -> Self {
        Ui(Some(a.clone()))
    }
}

impl Ui {
    #[allow(dead_code)]
    fn app(&self) -> Result<&AppHandle, String> {
        self.0.as_ref().ok_or_else(|| "Il browser non è disponibile adesso.".to_string())
    }
    fn tell(&self, event: &str, v: impl serde::Serialize + Clone) {
        if let Some(a) = &self.0 { let _ = a.emit(event, v); }
    }
}

async fn mouse(app: &Ui, what: &str) {
    let at = *MOUSE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = b_eval(app, &mouse_js(what, at, 0)).await;
}

/// The mouse goes where it is about to act, slowly enough for who is looking to follow it. Nobody is: at once.
async fn glide(app: &Ui, to: (f64, f64)) {
    let from = MOUSE.lock().unwrap_or_else(|e| e.into_inner()).replace(to).unwrap_or((to.0 + 160.0, to.1 + 120.0));
    let far = (to.0 - from.0).hypot(to.1 - from.1);
    let ms = if seen(app) && far > 3.0 { (260.0 + far * 0.6).clamp(300.0, 950.0) as u64 } else { 0 };
    // another page has come in the meantime: there it starts from where it was, it does not appear at the end
    let _ = b_eval(app, &mouse_js("still", Some(from), 0)).await;
    let _ = b_eval(app, &mouse_js("move", Some(to), ms)).await;
    // the page feels it pass: what opens under a mouse opens (a finger does not do that)
    #[cfg(any(target_os = "linux", windows))]
    for i in 1..=ms / 45 {
        let t = 1.0 - (1.0 - i as f64 / (ms / 45) as f64).powf(2.2);
        let _ = b_input(app, "move", json!({ "x": from.0 + (to.0 - from.0) * t, "y": from.1 + (to.1 - from.1) * t })).await;
        tokio::time::sleep(Duration::from_millis(45)).await;
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

/// A click where the mouse has just arrived.
async fn press(app: &Ui, (x, y): (f64, f64), button: u32, count: u32) -> Result<(), String> {
    glide(app, (x, y)).await;
    let _ = b_eval(app, &mouse_js("press", Some((x, y)), 0)).await;
    b_input(app, "click", json!({ "x": x, "y": y, "button": button, "count": count })).await
}

/// Is somebody looking at the page?
fn seen(app: &Ui) -> bool {
    #[cfg(any(target_os = "linux", windows))]
    { app.app().is_ok_and(desktop::seen) }
    #[cfg(not(any(target_os = "linux", windows)))]
    { let _ = app; SEEN.load(Ordering::SeqCst) }
}
#[allow(dead_code)]
static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The part of an element to press. A link that goes on a second line has the middle of the whole out of itself, often in the
/// empty space between the two: its biggest piece is taken, among those that nothing covers.
const PIECE_JS: &str = "(function(e){var l=[].slice.call(e.getClientRects()).filter(function(r){return r.width>1&&r.height>1});if(l.length<2)return e.getBoundingClientRect();\
l.sort(function(a,b){return b.width*b.height-a.width*a.height});return l.find(function(r){var t=document.elementFromPoint(r.left+r.width/2,r.top+r.height/2);return t&&e.contains(t)})||l[0];})";

/// Scrolls element `id` into view and returns the point to press in CSS px, "[x,y]".
fn center_js(id: u64) -> String {
    format!(
        r#"(function(){{var e=document.querySelector('[data-ai-id="{id}"]');if(!e)return 'Elemento {id} non trovato: rileggi la pagina';e.scrollIntoView({{block:'center',inline:'center'}});var r={PIECE_JS}(e);return JSON.stringify([r.left+r.width/2,r.top+r.height/2]);}})()"#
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
async fn via_ui(app: &Ui, op: &str, arg: &str) -> Result<String, String> {
    let req = NEXT_REQ.fetch_add(1, Ordering::SeqCst);
    let (tx, rx) = oneshot::channel();
    if let Ok(mut m) = pending().lock() {
        m.insert(req, tx);
    }
    match &app.0 {
        Some(a) => { let _ = a.emit("agent-browser", json!({ "req": req, "op": op, "arg": arg })); }
        None => crate::bot::phone::browser(req, op, arg),
    }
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

    /// Size a page is tried at, in CSS px: a phone, a tablet, a computer (None: as big as the panel).
    static VIEW: Mutex<Option<(f64, f64)>> = Mutex::new(None);
    /// How much the page is made smaller to fit in the panel.
    static ZOOM: Mutex<f64> = Mutex::new(1.0);
    type Rect = (f64, f64, f64, f64);

    pub fn zoom() -> f64 {
        *ZOOM.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The page in the panel `r`: a phone stands in the middle, a computer is shrunk.
    fn placed((x, y, w, h): Rect, view: Option<(f64, f64)>) -> (Rect, f64) {
        let Some((vw, vh)) = view else { return ((x, y, w, h), 1.0) };
        let z = (w / vw).min(1.0);
        let (pw, ph) = (vw * z, (vh * z).min(h));
        ((x + ((w - pw) / 2.0).floor(), y + ((h - ph) / 2.0).floor(), pw, ph), z)
    }

    fn put(wv: &tauri::Webview, (x, y, w, h): Rect, z: f64) {
        let old = std::mem::replace(&mut *ZOOM.lock().unwrap_or_else(|e| e.into_inner()), z);
        if (old - z).abs() > 0.001 { let _ = wv.set_zoom(z); }
        let _ = wv.set_position(LogicalPosition::new(x, y));
        let _ = wv.set_size(LogicalSize::new(w, h));
        let _ = wv.show();
    }

    /// "phone", "tablet", "desktop" (a computer) or "" (the panel as it is).
    pub fn set_view(app: &AppHandle, kind: &str) {
        let v = match kind { "phone" => Some((390.0, 844.0)), "tablet" => Some((820.0, 1180.0)), "desktop" => Some((1280.0, 800.0)), _ => None };
        let changed = std::mem::replace(&mut *VIEW.lock().unwrap_or_else(|e| e.into_inner()), v) != v;
        let _ = app.emit("agent-browser-view", if v.is_some() { kind } else { "" });
        if !changed { return; }
        if let Some(w) = app.get_webview_window(LABEL) {
            let (vw, vh) = v.unwrap_or((1180.0, 860.0));
            let _ = w.set_size(LogicalSize::new(vw, vh));
        } else if AWAY.load(Ordering::SeqCst) {
            put_away(app);
        } else if let Some(wv) = app.get_webview(LABEL) {
            let known = *RECT.lock().unwrap_or_else(|e| e.into_inner()); // the lock is not kept while the page is moved
            if let Some((r, z)) = known.map(|r| placed(r, v)) { put(&wv, r, z); }
        }
    }

    /// Somebody may be looking at the page now.
    pub fn seen(app: &AppHandle) -> bool {
        let up = app.get_window(if is_window(app) { LABEL } else { "main" }).is_some_and(|w| w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false));
        up && (is_window(app) || !AWAY.load(Ordering::SeqCst))
    }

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
    fn parked(app: &AppHandle) -> Rect {
        let (_, _, w, h) = rect(app);
        let (w, h) = VIEW.lock().unwrap_or_else(|e| e.into_inner()).unwrap_or((w, h));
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
            see_through(&wv, true);
            put(&wv, parked(app), 1.0);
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

    /// For the work of the bot: a page opened meanwhile stays behind. The next chat that opens one shows it as usual.
    pub fn behind(app: &AppHandle, on: bool) {
        static MINE: AtomicBool = AtomicBool::new(false);
        if on && app.get_webview(LABEL).is_none() && !HIDDEN.swap(true, Ordering::SeqCst) {
            MINE.store(true, Ordering::SeqCst);
        } else if !on && MINE.swap(false, Ordering::SeqCst) {
            HIDDEN.store(false, Ordering::SeqCst);
        }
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

    /// Where the panel is, or would be. The lock is let go before the window is asked for its size: the window answers from its
    /// own thread, and there the page may be giving the new place of the panel, waiting for this same lock.
    fn rect(app: &AppHandle) -> (f64, f64, f64, f64) {
        let known = *RECT.lock().unwrap_or_else(|e| e.into_inner());
        known.unwrap_or_else(|| default_rect(app))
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

    /// A link that wants a window of its own (`target=_blank`, `window.open`) opens here: there is one page.
    fn another(app: &AppHandle, url: tauri::Url) -> tauri::webview::NewWindowResponse<tauri::Wry> {
        if matches!(url.scheme(), "http" | "https") {
            let app = app.clone();
            tauri::async_runtime::spawn(async move { if let Some(w) = app.get_webview(LABEL) { let _ = w.navigate(url); } });
        }
        tauri::webview::NewWindowResponse::Deny
    }

    async fn build_window(app: &AppHandle, url: tauri::Url) -> Result<(), String> {
        let app2 = app.clone();
        let (tx, rx) = oneshot::channel();
        app.run_on_main_thread(move || {
            let r = WebviewWindowBuilder::new(&app2, LABEL, WebviewUrl::External(url))
                .initialization_script(super::HOOK_JS)
                .on_download(on_download)
                .on_new_window({ let app = app2.clone(); move |url, _| another(&app, url) })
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
        *ZOOM.lock().unwrap_or_else(|e| e.into_inner()) = 1.0; // a new view
        let ((x, y, w, h), z) = if hidden { (parked(app), 1.0) } else { placed(rect(app), *VIEW.lock().unwrap_or_else(|e| e.into_inner())) };
        let win = app.get_window("main").ok_or("Finestra principale non trovata")?;
        let app2 = app.clone();
        tokio::task::spawn_blocking(move || {
            win.add_child(WebviewBuilder::new(LABEL, WebviewUrl::External(url)).initialization_script(super::HOOK_JS).on_download(on_download).on_new_window(move |url, _| another(&app2, url)), LogicalPosition::new(x, y), LogicalSize::new(w, h))
                .map(|wv| put(&wv, (x, y, w, h), z))
                .map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())?
    }

    /// The same as `another`, asked to WebKit itself: for a view inside a window `on_new_window` is not called.
    #[cfg(target_os = "linux")]
    fn here(view: &webkit2gtk::WebView) {
        use webkit2gtk::{glib::object::Cast, NavigationPolicyDecisionExt, PolicyDecisionExt, PolicyDecisionType, URIRequestExt, WebViewExt};
        view.connect_decide_policy(|v, d, kind| {
            if kind != PolicyDecisionType::NewWindowAction { return false; }
            let url = d.downcast_ref::<webkit2gtk::NavigationPolicyDecision>().and_then(|n| n.navigation_action()).and_then(|a| a.request()).and_then(|r| r.uri());
            d.ignore();
            if let Some(u) = url.filter(|u| u.starts_with("http://") || u.starts_with("https://")) { v.load_uri(&u); }
            true
        });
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
                here(&pv.inner());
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
        // while it was being made the panel may have been hidden, or have moved
        if r.is_ok() && AWAY.load(Ordering::SeqCst) {
            put_away(app);
        } else if let Some(wv) = app.get_webview(LABEL).filter(|_| r.is_ok() && !is_window(app)) {
            let (p, z) = placed(rect(app), *VIEW.lock().unwrap_or_else(|e| e.into_inner()));
            put(&wv, p, z);
        }
        r
    }

    #[cfg(target_os = "linux")]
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

    pub fn go(app: &AppHandle, what: &str) -> Result<(), String> {
        let w = app.get_webview(LABEL).ok_or("Il browser non è aperto: usa prima browser_open.")?;
        let what = what.to_string();
        w.with_webview(move |pv| {
            #[cfg(target_os = "linux")]
            {
                use webkit2gtk::WebViewExt;
                let v = pv.inner();
                match what.as_str() { "back" => v.go_back(), "forward" => v.go_forward(), "stop" => v.stop_loading(), _ => v.reload() }
            }
            #[cfg(windows)]
            unsafe {
                if let Ok(c) = pv.controller().CoreWebView2() { let _ = match what.as_str() { "back" => c.GoBack(), "forward" => c.GoForward(), "stop" => c.Stop(), _ => c.Reload() }; }
            }
        })
        .map_err(|e| e.to_string())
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
                    // a page made smaller to fit has no more detail than what is drawn
                    let k = (max_w / css_w).min(1.0).min(if zoom() < 1.0 { sw * 1.4 / css_w } else { 1.0 });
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
        Move { x: f64, y: f64 },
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
        let mut how = json!({ "format": "png" });
        // the part to take is counted before the zoom: a page made smaller is taken whole
        if zoom() >= 1.0 { how["clip"] = json!({ "x": g(0, 0.0), "y": g(1, 0.0), "width": css_w, "height": css_h, "scale": k }); }
        let r = cdp(app, "Page.captureScreenshot", how).await?;
        let png = STANDARD.decode(r["data"].as_str().unwrap_or("")).map_err(|_| "foto non leggibile".to_string())?;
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
            Input::Move { x, y } => { cdp(app, M, mouse("mouseMoved", x, y, "none", 0, 0)).await?; }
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
        let prev_focus = if AWAY.load(Ordering::SeqCst) {
            w.toplevel().and_then(|t| t.downcast::<gtk::Window>().ok()).and_then(|top| top.focused_widget())
        } else {
            None
        };
        if !matches!(ev, Input::Scroll { .. }) {
            w.grab_focus();
        }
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
            Input::Move { x, y } => motion(x, y, 0),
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
        if let Some(prev) = prev_focus {
            if prev != w {
                prev.grab_focus();
            }
        }
        Ok(())
    }

    /// Where the panel is now. True = the page is there; false = it is away, or it is still being made.
    pub fn bounds(app: &AppHandle, x: f64, y: f64, w: f64, h: f64, visible: bool) -> bool {
        if visible && w > 20.0 && h > 20.0 {
            *RECT.lock().unwrap_or_else(|e| e.into_inner()) = Some((x, y, w, h));
        }
        if is_window(app) {
            return true;
        }
        if !visible || w <= 20.0 || h <= 20.0 || HIDDEN.load(Ordering::SeqCst) {
            put_away(app);
            return false;
        }
        // also when the page is still being made: it must not be born away, with a panel that waits for it
        let was = AWAY.swap(false, Ordering::SeqCst);
        let Some(wv) = app.get_webview(LABEL) else { return false };
        if was { see_through(&wv, false); }
        let view = *VIEW.lock().unwrap_or_else(|e| e.into_inner());
        let (r, z) = placed((x, y, w, h), view);
        put(&wv, r, z);
        true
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

async fn b_open(app: &Ui, url: &str) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        desktop::open(app.app()?, url).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        via_ui(app, "open", url).await.map(|_| ())
    }
}

async fn b_eval(app: &Ui, js: &str) -> Result<String, String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        desktop::eval(app.app()?, js).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        via_ui(app, "eval", js).await
    }
}

/// "back", "forward", "reload", "stop": with the history of the browser. The one a page can ask for skips what it wants.
async fn b_go(app: &Ui, what: &str) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    { desktop::go(app.app()?, what) }
    #[cfg(not(any(target_os = "linux", windows)))]
    { via_ui(app, "go", what).await.map(|_| ()) }
}

/// Picture pixels per CSS pixel of the last screenshot, and the point of the page in its corner (the model clicks on
/// picture coordinates).
static SHOT: Mutex<(f64, f64, f64)> = Mutex::new((1.0, 0.0, 0.0));

fn shot_scale() -> f64 {
    SHOT.lock().unwrap_or_else(|e| e.into_inner()).0.max(0.05)
}

/// A point of the last screenshot → the same point of the page.
fn from_shot(x: f64, y: f64) -> (f64, f64) {
    let (k, ox, oy) = *SHOT.lock().unwrap_or_else(|e| e.into_inner());
    (x / k.max(0.05) + ox, y / k.max(0.05) + oy)
}

/// On a phone the page can be drawn smaller (a site made for computers) or bigger (two fingers) than its own points:
/// how much, and the point in the corner of what is seen.
#[cfg(not(any(target_os = "linux", windows)))]
async fn page_view(app: &Ui) -> (f64, f64, f64) {
    let r = b_eval(app, "(function(){var v=window.visualViewport;return v?JSON.stringify([v.scale,v.offsetLeft,v.offsetTop]):'[1,0,0]'})()").await.unwrap_or_default();
    match serde_json::from_str::<Vec<f64>>(&r).unwrap_or_default()[..] {
        [k, x, y] if k > 0.05 => (k, x, y),
        _ => (1.0, 0.0, 0.0),
    }
}
const IMG_MARK: &str = "\u{1}IMG\u{1}";

/// Screenshot of what the browser shows, with the element numbers drawn on it, as a data URL.
async fn b_shot(app: &Ui) -> Result<String, String> {
    let vp = b_eval(app, MARKS_JS).await?;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let r = shot_raw(app, &vp).await;
    let _ = b_eval(app, UNMARK_JS).await;
    r
}

#[cfg(any(target_os = "linux", windows))]
async fn shot_raw(app: &Ui, vp: &str) -> Result<String, String> {
    use base64::Engine;
    let v: Vec<f64> = serde_json::from_str(vp).unwrap_or_else(|_| vec![1000.0, 800.0]);
    let (cw, ch) = (v.first().copied().unwrap_or(1000.0).max(50.0), v.get(1).copied().unwrap_or(800.0).max(50.0));
    let (png, w, _h) = desktop::screenshot(app.app()?, cw, ch, 1280.0).await?;
    *SHOT.lock().unwrap_or_else(|e| e.into_inner()) = (w as f64 / cw, 0.0, 0.0);
    Ok(format!("data:image/png;base64,{}", STANDARD.encode(png)))
}

#[cfg(not(any(target_os = "linux", windows)))]
async fn shot_raw(app: &Ui, vp: &str) -> Result<String, String> {
    // one pixel of the picture for each point of the page, so that a site made for computers can be read too
    let wide = serde_json::from_str::<Vec<f64>>(vp).ok().and_then(|v| v.first().copied()).unwrap_or(1280.0).clamp(360.0, 1280.0);
    let raw = via_ui(app, "shot", &wide.to_string()).await?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Foto non riuscita".to_string())?;
    let (w, css) = (v["w"].as_f64().unwrap_or(1.0), v["cssW"].as_f64().unwrap_or(1.0).max(1.0));
    let (k, ox, oy) = page_view(app).await;
    *SHOT.lock().unwrap_or_else(|e| e.into_inner()) = (w / css * k, ox, oy);
    v["img"].as_str().map(String::from).ok_or_else(|| "Foto non riuscita".to_string())
}

/// Real mouse / keyboard input. `op`: move {x,y} · click {x,y,button,count} · scroll {x,y,dy} · drag {x1,y1,x2,y2} · key {key}
async fn b_input(app: &Ui, op: &str, a: Value) -> Result<(), String> {
    #[cfg(any(target_os = "linux", windows))]
    {
        // points of the page → points of the view, where the page may be drawn smaller (WebView2 counts in points of the page)
        let zoom = if cfg!(windows) { 1.0 } else { desktop::zoom() };
        let f = |k: &str| a.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0) * zoom;
        let ev = match op {
            "move" => desktop::Input::Move { x: f("x"), y: f("y") },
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
        desktop::input(app.app()?, ev).await
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        // points of the page → points of the screen
        let mut a = a;
        if op != "key" {
            let (k, ox, oy) = page_view(app).await;
            for (names, corner) in [(["x", "x1", "x2"], ox), (["y", "y1", "y2"], oy), (["dy", "", ""], 0.0)] {
                for n in names {
                    if let Some(v) = a.get(n).and_then(|v| v.as_f64()) {
                        a[n] = json!((v - corner) * k);
                    }
                }
            }
        }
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
pub fn downloads_dir() -> std::path::PathBuf {
    webkit2gtk::glib::user_special_dir(webkit2gtk::glib::UserDirectory::Downloads)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads"))
}
#[cfg(windows)]
fn downloads_dir() -> std::path::PathBuf {
    dirs::download_dir().unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads"))
}

/// Files downloaded by the page so far.
async fn b_downloads(app: &Ui) -> Vec<Download> {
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

/// The files the browser of the agent has saved since the app is open: it may read what it has just downloaded without a question.
static CAME: std::sync::LazyLock<Mutex<std::collections::HashSet<std::path::PathBuf>>> = std::sync::LazyLock::new(Default::default);
pub fn came_from_the_browser(p: &std::path::Path) -> bool { CAME.lock().unwrap_or_else(|e| e.into_inner()).contains(p) }

/// After an action: page loaded, downloads it started (waited for, up to a minute), what is on screen now.
async fn after_action(app: &Ui, downloads_before: usize, navigates: bool) -> Result<String, String> {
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
        CAME.lock().unwrap_or_else(|e| e.into_inner()).extend(new.iter().filter(|d| d.ok && !d.path.is_empty()).map(|d| crate::permissions::real(std::path::Path::new(&d.path))));
        note = new.iter().map(|d| if d.ok { format!("Scaricato: {}", d.path) } else if d.done { format!("Download non riuscito: {}", d.url) } else { format!("Download ancora in corso: {}", d.path) }).collect::<Vec<_>>().join("\n") + "\n\n";
    }
    observe(app, &note).await
}

/// The page as text + numbered elements, and (when it works) a screenshot for models that see images.
async fn observe(app: &Ui, note: &str) -> Result<String, String> {
    let text = snapshot(app).await?;
    match b_shot(app).await {
        Ok(img) => {
            let k = shot_scale();
            Ok(format!("{note}{text}\n\n(Foto della pagina allegata: i numeri arancioni sono gli elementi. Per cliccare un punto senza numero usa browser_click con x,y in pixel della foto{}.){IMG_MARK}{img}", if (k - 1.0).abs() > 0.01 { format!(", scala {k:.2}") } else { String::new() }))
        }
        Err(_) => Ok(format!("{note}{text}")),
    }
}

/// Centre of element `id` (scrolled into view), or of the picture point x,y, in CSS px.
async fn target_point(app: &Ui, a: &Value, el_key: &str, xk: &str, yk: &str) -> Result<(f64, f64), String> {
    if let Some(id) = a.get(el_key).and_then(|v| v.as_u64()) {
        let r = b_eval(app, &center_js(id)).await?;
        let v: Vec<f64> = serde_json::from_str(&r).map_err(|_| r.clone())?;
        let [x, y, ..] = v.as_slice() else {
            return Err("Coordinate elemento non valide".into());
        };
        tokio::time::sleep(Duration::from_millis(250)).await; // after scrolling into view
        return Ok((*x, *y));
    }
    match (a.get(xk).and_then(|v| v.as_f64()), a.get(yk).and_then(|v| v.as_f64())) {
        (Some(x), Some(y)) => Ok(from_shot(x, y)),
        _ => Err(format!("Indica `{el_key}` (numero) oppure `{xk}` e `{yk}` (pixel della foto)")),
    }
}

/// Saves the images of the page (or of one post) into a folder; returns what was saved.
async fn save_images(app: &Ui, ws: &std::path::Path, a: &Value) -> Result<String, String> {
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
                        if let Ok(b) = STANDARD.decode(b64.trim()) {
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
                match saved_with_journal(&dir, &path, &bytes, "browser_save_images") {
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
async fn wait_loaded(app: &Ui) {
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

async fn snapshot(app: &Ui) -> Result<String, String> {
    let raw = b_eval(app, SNAPSHOT_JS).await?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| "Pagina non leggibile".to_string())?;
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Err(format!("Errore nella pagina: {e}"));
    }
    let url = v["url"].as_str().unwrap_or("");
    app.tell("agent-browser-url", url);
    let file = crate::preview::file_of(url).map(|f| format!(" (file {})", crate::places::usual(f).display())).unwrap_or_default();
    // a page of this device says what its console has written since the last look
    let console = v["con"].as_array().map(|l| {
        let t: Vec<String> = l.iter().map(|x| format!("[{}] {}{}", x["kind"].as_str().unwrap_or(""), x["text"].as_str().unwrap_or(""), x["times"].as_u64().map(|n| format!(" (×{n})")).unwrap_or_default())).collect();
        format!("--- Console, new messages ---\n{}\n\n", if t.is_empty() { "nothing".to_string() } else { t.join("\n") })
    }).unwrap_or_default();
    let els: Vec<String> = v.get("els").and_then(|a| a.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(format!(
        "URL: {url}{file}\nTitolo: {}\nScorrimento: {} / {} px\n\n{console}--- Testo visibile ---\n{}\n\n--- Elementi interattivi (usa il numero con browser_click / browser_type) ---\n{}",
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
    b_open(&Ui::from(&app), &web_address(&u)?).await
}

/// "Prova" on a page the agent has made: it opens as it would on the web, in the browser of the app.
#[tauri::command]
pub async fn try_page(path: String, app: AppHandle, ctrl: tauri::State<'_, Arc<AppController>>) -> Result<(), String> {
    let file = std::path::PathBuf::from(&path);
    let work = ctrl.workspace_dir.lock().await.clone();
    let ws = if file.starts_with(&work) { work } else { file.parent().map(|p| p.to_path_buf()).unwrap_or(work) };
    let url = crate::preview::address(&file, &ws).await?;
    #[cfg(any(target_os = "linux", windows))]
    desktop::unhide(&app);
    b_open(&Ui::from(&app), &url).await
}

/// "▶ Browser" on an HTML/SVG/JSX/TSX code block in chat: opens it directly in the integrated browser with console & viewport tools.
#[tauri::command]
pub async fn try_html(html: String, kind: Option<String>, app: AppHandle, ctrl: tauri::State<'_, Arc<AppController>>) -> Result<(), String> {
    let url = crate::preview::address_html(&html, kind.as_deref(), &ctrl.data_dir).await?;
    #[cfg(any(target_os = "linux", windows))]
    desktop::unhide(&app);
    b_open(&Ui::from(&app), &url).await
}

/// The address of a site: only the web. A page or a model that asks for `file:`, `data:`, `javascript:`… gets nothing.
fn web_address(u: &str) -> Result<String, String> {
    let u = u.trim();
    let local = u.split(['/', ':', '?', '#']).next().is_some_and(|h| h == "localhost" || h.ends_with(".localhost") || h.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.is_loopback() || a.is_unspecified() || a.is_private()));
    let full = if u.contains("://") { u.to_string() } else { format!("{}://{u}", if local { "http" } else { "https" }) };
    let mut url = url::Url::parse(&full).map_err(|_| format!("Indirizzo non valido: {u}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!("Il browser apre solo indirizzi http e https, non «{}:». Per provare una pagina di questo dispositivo usa preview_app.", url.scheme()));
    }
    if matches!(url.host_str(), Some("tauri.localhost" | "ipc.localhost" | "gallery.localhost" | "visual.localhost")) {
        return Err("Indirizzo interno dell'app non apribile nel browser.".into());
    }
    if url.host_str() == Some("0.0.0.0") { let _ = url.set_host(Some("127.0.0.1")); }
    Ok(url.to_string())
}

/// What a person writes in the bar of a browser: an address, also without its beginning, or words to look for.
fn asked_for(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() { return Err("Scrivi un indirizzo o qualcosa da cercare.".into()); }
    let host = t.split(['/', '?', '#']).next().unwrap_or("");
    let (name, port) = host.rsplit_once(':').filter(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())).map_or((host, false), |(n, _)| (n, true));
    // "example.com" is a site; "3.14", "main.rs?" and "hello" are not. A last part that is only letters makes a name of the web
    let site = name.contains('.') && !name.starts_with('.') && !name.contains("..") && name.rsplit('.').next().is_some_and(|l| l.chars().count() >= 2 && l.chars().all(char::is_alphabetic) || l.starts_with("xn--"));
    let number = name.parse::<std::net::Ipv4Addr>().is_ok();
    let scheme = t.split_once(':').map(|(s, _)| s.to_lowercase()).unwrap_or_default();
    if !t.contains(char::is_whitespace) {
        if matches!(scheme.as_str(), "http" | "https") { return web_address(t); }
        // these are not words to look for: they are refused, and it is said why
        if t.contains("://") || matches!(scheme.as_str(), "file" | "javascript" | "data" | "blob" | "about" | "chrome" | "view-source") { return web_address(&if t.contains("://") { t.to_string() } else { format!("{scheme}://x") }); }
        if name == "localhost" || name.ends_with(".localhost") || site || number { return web_address(&if port && !site || number { format!("http://{t}") } else { t.to_string() }); }
    }
    let mut u = url::Url::parse("https://duckduckgo.com/").expect("an address");
    u.query_pairs_mut().append_pair("q", t);
    Ok(u.to_string())
}

/// The bar of the browser, used by the user. The address it leads to comes back (Android opens it in its own view).
#[tauri::command]
pub async fn agent_browser_type(text: String, open: bool, app: AppHandle) -> Result<String, String> {
    let url = asked_for(&text)?;
    if open {
        #[cfg(any(target_os = "linux", windows))]
        desktop::unhide(&app);
        b_open(&Ui::from(&app), &url).await?;
    }
    Ok(url)
}

/// Where the browser is now: the bar follows the pages, also the ones that change address by themselves.
#[tauri::command]
pub async fn agent_browser_where(app: AppHandle) -> Result<Value, String> {
    let raw = b_eval(&Ui::from(&app), "JSON.stringify({url:location.href,title:document.title.slice(0,200),loading:document.readyState==='loading'})").await?;
    serde_json::from_str(&raw).map_err(|e| e.to_string())
}

/// A file of this device given as the address of a page ("/home/x/a.html", "file:///…").
pub(crate) fn local_file(u: &str) -> Option<std::path::PathBuf> {
    let u = u.trim();
    if u.len() >= 5 && u.is_char_boundary(5) && u[..5].eq_ignore_ascii_case("file:") {
        return Some(url::Url::parse(u).ok().and_then(|u| u.to_file_path().ok()).unwrap_or_else(|| std::path::PathBuf::from(u[5..].trim_start_matches("//"))));
    }
    (std::path::Path::new(u).is_absolute() || u.starts_with('/') || u.starts_with("~/")).then(|| std::path::PathBuf::from(u))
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
    async fn start(app: &Ui, chat: &str, tool: &str) -> Result<Self, String> {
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

/// The bot works by itself: a browser that is not there yet opens behind, without coming in front of what the user is doing.
pub fn browser_behind(app: &AppHandle, on: bool) {
    #[cfg(any(target_os = "linux", windows))]
    desktop::behind(app, on);
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = (app, on);
}

/// The answer of this chat is over: the others can use the browser, and its mouse goes away.
pub fn browser_free(app: &AppHandle, chat: &str) {
    let mine = { let t = turns(); t.chat == chat && t.last.is_some() };
    turns().done(chat);
    if mine {
        let ui = Ui::from(app);
        tauri::async_runtime::spawn(async move { mouse(&ui, "gone").await; });
    }
}

pub struct AppToolHost {
    app: Ui,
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
    let api = |video: bool| crate::providers::media_target(video);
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
            // they go to the API model when the user chose one (page of the pictures, chat menu or Settings)
            let skip = m.is_llm() || api(m.category == ModelCategory::Video).is_some();
            if !skip && !out.iter().any(|(c, _)| *c == m.category) {
                out.push((m.category, m.label.clone()));
            }
        }
    }
    for (video, cat) in [(false, ModelCategory::Image), (true, ModelCategory::Video)] {
        if let Some((pid, model)) = api(video).as_deref().and_then(|t| t.split_once('|')) { out.push((cat, format!("{model} ({}, via API)", crate::providers::name_of(pid)))); }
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

pub async fn build_host(app: Ui, ctrl: &Arc<AppController>, chat: &str, workspace: std::path::PathBuf, agent_mode: bool, web: bool) -> Option<Arc<dyn ToolHost>> {
    // pictures and videos can be asked for in any chat, also without agent mode or web search
    let media = media_sources(ctrl).await;
    if !agent_mode && !web && media.is_empty() {
        return None;
    }
    let plugins = if agent_mode { crate::mcp::ready(Duration::from_secs(20)).await } else { vec![] };
    Some(Arc::new(AppToolHost { app, ctrl: Arc::clone(ctrl), chat: chat.to_string(), workspace, browser: agent_mode || web, media, agent: agent_mode, plugins }))
}

impl ToolHost for AppToolHost {
    fn tools(&self) -> Vec<Value> {
        let mut v = vec![];
        if self.browser {
            let (int, num, yes) = (|| json!({ "type": "integer" }), || json!({ "type": "number" }), || json!({ "type": "boolean" }));
            v.push(tool("browser_open", "Open an address in the browser. Returns the text of the page, its elements with a number, and a picture.", json!({ "url": { "type": "string" } }), &["url"]));
            v.push(tool("browser_read", "Look again at the page: text, elements, picture.", json!({}), &[]));
            v.push(tool("browser_click", "Click an element by its number, or a point of the picture.", json!({ "element": int(), "x": num(), "y": num(), "double": yes(), "right": yes() }), &[]));
            v.push(tool("browser_type", "Click a field and type in it.", json!({
                "element": int(), "x": num(), "y": num(), "text": { "type": "string" },
                "clear": { "type": "boolean", "description": "Empty it first, default true" }, "submit": { "type": "boolean", "description": "Press Enter after" } }), &["text"]));
            v.push(tool("browser_key", "Press a key: Enter, Tab, Escape, ArrowDown, PageDown, ctrl+a, shift+Tab…", json!({ "key": { "type": "string" } }), &["key"]));
            v.push(tool("browser_scroll", "Turn the mouse wheel.", json!({
                "direction": { "type": "string", "enum": ["down", "up"] }, "amount": { "type": "number", "description": "Screens, default 0.8" }, "x": num(), "y": num() }), &["direction"]));
            v.push(tool("browser_drag", "Drag with the mouse, from an element or a point to a point of the picture.", json!({ "from_element": int(), "from_x": num(), "from_y": num(), "to_x": num(), "to_y": num() }), &["to_x", "to_y"]));
            v.push(tool("browser_back", "Go back to the page before.", json!({}), &[]));
            v.push(tool("browser_save_images", "Save the pictures of the page in a folder, the big ones where there is a link. Scroll first if they load while scrolling.", json!({
                "element": { "type": "integer", "description": "Only the ones of the post or message with this element" }, "folder": { "type": "string", "description": "Default Downloads/<title>" }, "min_size": { "type": "integer", "description": "Shortest side in pixels, default 150" } }), &[]));
            v.push(tool("browser_downloads", "The files downloaded by the browser, with their path.", json!({}), &[]));
        }
        if self.browser && self.agent {
            v.push(tool("preview_app", "Open in the browser a page or an app you are making, and use it with the browser_ tools. Returns the page, the errors of its console and what looks wrong.", json!({
                "path": { "type": "string", "description": "An .html file, or a folder with index.html" },
                "url": { "type": "string", "description": "Instead of path: the address of its server on this computer (http://localhost:5173), started before with run_shell in the background" },
                "size": { "type": "string", "enum": ["phone", "tablet", "desktop"], "description": "Screen to try it on" } }), &[]));
        }
        for (cat, _) in &self.media {
            match cat {
                ModelCategory::Image => v.push(tool("generate_image", "Make a picture, or change photos. The user sees it at once in the chat; it is also in the gallery and in `generati/` of the work folder.", json!({
                    "prompt": { "type": "string", "description": "Detailed, in English. With `images`: only what to change (\"put the hat of photo 2 on the person of photo 1\")" },
                    "images": { "type": "array", "items": { "type": "string" }, "description": "Paths of the photos to change, up to 4" },
                    "width": { "type": "integer" }, "height": { "type": "integer" }, "enlarge": { "type": "integer", "enum": [2, 4], "description": "Times bigger at the end, up to 4K" } }), &["prompt"])),
                ModelCategory::Video => v.push(tool("generate_video", "Make a video, it takes some minutes. The user sees it at once in the chat; it is also in the gallery and in `generati/` of the work folder.", json!({
                    "prompt": { "type": "string", "description": "Detailed, in English" }, "image": { "type": "string", "description": "Path of the picture it starts from" }, "seconds": { "type": "integer" } }), &["prompt"])),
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
            l.push("- Browser with real mouse and keyboard, for pages `fetch_url` cannot read, forms, sites where the user is signed in. Use the numbers of the elements; x,y of the picture only for what has no number. Passwords, codes and captchas: ask the user to do them in the browser window, then go on.".to_string());
            if self.agent {
                l.push("- A site or an app you made is tried before saying it is done: `preview_app`, then use it like a person. Press every button, fill in the forms with right and wrong values, look at it at `phone` and `desktop` size. New errors of the console come with each action. Repair and try again until it works.".to_string());
            }
        }
        for (cat, name) in &self.media {
            let video = *cat == ModelCategory::Video;
            l.push(format!("- {name} makes {} with `{}`: when the user asks, or when the work needs them. The chat shows them by itself: say in a few words what you made, without path or file name.", if video { "videos" } else { "pictures and changes photos" }, if video { "generate_video" } else { "generate_image" }));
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
            "preview_app" => ("browser".into(), format!("Provo l'app: {}{}", Some(s("url")).filter(|u| !u.is_empty()).unwrap_or_else(|| Some(s("path")).filter(|p| !p.is_empty()).unwrap_or_else(|| ".".into())), match s("size").as_str() { "phone" => " · telefono", "tablet" => " · tablet", "desktop" => " · computer", _ => "" })),
            "generate_image" => ("image".into(), format!("Genero immagine: {}", s("prompt"))),
            "generate_video" => ("video".into(), format!("Genero video: {}", s("prompt"))),
            "skill_read" => ("skill".into(), format!("Leggo la skill {}", s("name"))),
            crate::mcp::FIND => ("plugin".into(), format!("Cerco nei plugin: {}", s("query"))),
            "skill_save" => ("skill".into(), format!("Salvo la skill {}", s("name"))),
            other => match crate::mcp::info(other) {
                Some(i) => ("plugin".into(), format!("{}: {}", i.plugin, i.tool)),
                None => ("shell".into(), other.to_string()),
            },
        }
    }

    fn risk(&self, name: &str, args: &Value) -> crate::chat::RiskFuture {
        let (app, name, args, chat) = (self.app.clone(), name.to_string(), args.clone(), self.chat.clone());
        Box::pin(async move {
            if !matches!(name.as_str(), "browser_click" | "browser_type" | "browser_key") { return None; }
            let id = args.get("element").and_then(|v| v.as_u64());
            let at = match (args.get("x").and_then(|v| v.as_f64()), args.get("y").and_then(|v| v.as_f64())) { (Some(x), Some(y)) if id.is_none() => Some(from_shot(x, y)), _ => None };
            let js = format!("{}({},{},{})", crate::guard::TARGET_JS, id.map_or("null".into(), |n| n.to_string()), at.map_or("null".into(), |p| p.0.to_string()), at.map_or("null".into(), |p| p.1.to_string()));
            let raw = tokio::time::timeout(Duration::from_secs(4), b_eval(&app, &js)).await.ok()?.ok()?;
            let target: Value = serde_json::from_str(&raw).ok()?;
            if let Some(port) = crate::guard::program_here(&target).filter(|p| !crate::fence::sites::granted(&chat, &format!("localhost:{p}"))) {
                return Some((format!("agisce su un programma già acceso su questo computer (porta {port})"), Some(format!("localhost:{port}"))));
            }
            crate::guard::on_page(&name, &args, &target).map(|w| (w, None))
        })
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
            let acting = if uses_browser(&name) { Some(Acting::start(&app, &chat, &name).await?) } else { None };
            #[cfg(any(target_os = "linux", windows))]
            if name.starts_with("browser_") || name == "preview_app" {
                desktop::wake(app.app()?).await;
            }
            if acting.is_some() {
                let _ = b_eval(&app, "window.__daemon&&(window.__daemon.agent=Date.now()+60000);'ok'").await;
                mouse(&app, "still").await;
            }
            let done = act(&app, &ctrl, &ws, &name, &args, &plugins).await;
            // from here the model thinks about what it has seen
            if acting.is_some() { mouse(&app, "think").await; }
            done
        })
    }
}

/// What a tool of the app does.
async fn act(app: &Ui, ctrl: &Arc<AppController>, ws: &std::path::Path, name: &str, args: &Value, plugins: &[Arc<crate::mcp::Conn>]) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let yes = |k: &str| args.get(k).and_then(|v| v.as_bool());
    match name {
        crate::mcp::FIND => Ok(crate::mcp::find(plugins, s("query"))),
        "skill_read" => crate::skills::tool_read(s("name"), s("file")),
        "skill_save" => {
            let r = crate::skills::tool_save(args)?;
            app.tell("skills-changed", ());
            Ok(r)
        }
        "browser_open" => {
            let url = match local_file(s("url")) {
                Some(f) => crate::preview::address(&crate::harness::resolve_path(ws, &f.to_string_lossy()), ws).await?,
                None => web_address(s("url"))?,
            };
            if !crate::preview::is_local(&url) { view(app, "").await; } // the size was for the app being tried
            b_open(app, &url).await?;
            wait_loaded(app).await;
            observe(app, "").await
        }
        "browser_read" => observe(app, "").await,
        "browser_click" => {
            let before = b_downloads(app).await.len();
            let at = target_point(app, args, "element", "x", "y").await?;
            let button = if yes("right") == Some(true) { 3 } else { 1 };
            let count = if yes("double") == Some(true) { 2 } else { 1 };
            if let Err(e) = press(app, at, button, count).await {
                // no real mouse here: a click made in the page instead
                match args.get("element").and_then(|v| v.as_u64()) {
                    Some(id) => { b_eval(app, &click_js(id)).await?; }
                    None => return Err(format!("Clic non riuscito: {e}")),
                }
            }
            after_action(app, before, true).await
        }
        "browser_type" => {
            let text = s("text");
            let submit = yes("submit").unwrap_or(false);
            let mut real = true;
            if args.get("element").is_some() || args.get("x").is_some() {
                let at = target_point(app, args, "element", "x", "y").await?;
                real = press(app, at, 1, 1).await.is_ok();
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            if !real {
                let id = args.get("element").and_then(|v| v.as_u64()).ok_or("Indica il campo con `element`")?;
                let r = b_eval(app, &type_js(id, text, submit)).await?;
                if !r.contains("ok") { return Ok(r); }
            } else {
                if yes("clear").unwrap_or(true) {
                    let _ = b_input(app, "key", json!({ "key": "ctrl+a" })).await;
                    let _ = b_input(app, "key", json!({ "key": "Delete" })).await;
                }
                for piece in typed(text, seen(app)) {
                    let r = b_eval(app, &insert_text_js(&piece)).await?;
                    if !r.contains("ok") { return Ok(r); }
                    if piece.len() < text.len() { tokio::time::sleep(Duration::from_millis(35)).await; }
                }
                if submit { b_input(app, "key", json!({ "key": "Enter" })).await?; }
            }
            let before = b_downloads(app).await.len();
            after_action(app, before, submit).await
        }
        "browser_key" => {
            let before = b_downloads(app).await.len();
            b_input(app, "key", json!({ "key": s("key") })).await?;
            after_action(app, before, s("key").eq_ignore_ascii_case("enter")).await
        }
        "browser_scroll" => {
            let up = s("direction") == "up";
            let amount = args.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.8).clamp(0.1, 10.0);
            let vp: Vec<f64> = serde_json::from_str(&b_eval(app, "JSON.stringify([innerWidth,innerHeight])").await?).unwrap_or_else(|_| vec![800.0, 600.0]);
            let (vw, vh) = match vp.as_slice() {
                [w, h, ..] if w.is_finite() && h.is_finite() && *w > 0.0 && *h > 0.0 => (*w, *h),
                _ => (800.0, 600.0),
            };
            let (cx, cy) = if args.get("x").is_some() { target_point(app, args, "element", "x", "y").await? } else { (vw / 2.0, vh / 2.0) };
            glide(app, (cx, cy)).await;
            let dy = vh * amount * if up { -1.0 } else { 1.0 };
            // the part of the page under the pointer that scrolls: if the wheel did not move it, move it directly
            let find = format!("(function(x,y){{let e=document.elementFromPoint(x,y);const r=document.scrollingElement;while(e&&e!==document.body&&e!==r&&!(e.scrollHeight>e.clientHeight+1&&/auto|scroll/.test(getComputedStyle(e).overflowY)))e=e.parentElement;window.__abScroll=(!e||e===document.body)?r:e;return String(window.__abScroll?.scrollTop??0)}})({cx},{cy})");
            let at = b_eval(app, &find).await.unwrap_or_default();
            // one turn of the wheel after the other, not all of them at once (a finger already moves like that)
            let turns = if seen(app) && cfg!(any(target_os = "linux", windows)) { (dy.abs() / 90.0).ceil().clamp(1.0, 14.0) } else { 1.0 };
            for _ in 0..turns as u32 {
                let _ = b_input(app, "scroll", json!({ "x": cx, "y": cy, "dy": dy / turns })).await;
                if turns > 1.0 { tokio::time::sleep(Duration::from_millis(28)).await; }
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
            if b_eval(app, "String(window.__abScroll?.scrollTop??0)").await.unwrap_or_default() == at {
                b_eval(app, &format!("(function(){{(window.__abScroll||window).scrollBy({{top:{dy},behavior:'instant'}});return 'ok'}})()")).await?;
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
            observe(app, "").await
        }
        "browser_drag" => {
            let from = target_point(app, args, "from_element", "from_x", "from_y").await?;
            glide(app, from).await;
            let to = from_shot(args["to_x"].as_f64().unwrap_or(0.0), args["to_y"].as_f64().unwrap_or(0.0));
            let _ = b_eval(app, &mouse_js("move", Some(to), 320)).await;
            *MOUSE.lock().unwrap_or_else(|e| e.into_inner()) = Some(to);
            b_input(app, "drag", json!({ "x1": from.0, "y1": from.1, "x2": to.0, "y2": to.1 })).await?;
            tokio::time::sleep(Duration::from_millis(400)).await;
            observe(app, "").await
        }
        "browser_back" => {
            b_go(app, "back").await?;
            wait_loaded(app).await;
            observe(app, "").await
        }
        "browser_save_images" => save_images(app, ws, args).await,
        "browser_downloads" => {
            let d = b_downloads(app).await;
            if d.is_empty() {
                return Ok("Nessun file scaricato dal browser finora.".into());
            }
            Ok(d.iter().rev().take(30).map(|d| format!("{} {} ← {}", if d.ok { "✓" } else if d.done { "✗" } else { "…" }, d.path, d.url)).collect::<Vec<_>>().join("\n"))
        }
        "preview_app" => {
            let url = if s("url").trim().is_empty() {
                let p = crate::harness::resolve_path(ws, &local_file(s("path")).map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| s("path").to_string()));
                if !p.exists() { return Err(format!("File non trovato: {}", p.display())); }
                crate::preview::address(&p, ws).await?
            } else {
                let u = web_address(s("url"))?;
                if !crate::preview::is_local(&u) {
                    return Err("preview_app is for what runs on this device (localhost). For a site use browser_open.".into());
                }
                if !crate::preview::wait_for(&u, 25).await {
                    return Err(format!("Nobody answers at {u}. Start its server with run_shell and background: true, then look at what it prints with shell_job: there are the address and the errors."));
                }
                u
            };
            view(app, s("size")).await;
            b_open(app, &url).await?;
            wait_loaded(app).await;
            let wrong: Vec<String> = b_eval(app, CHECK_JS).await.ok().and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
            let note = format!("--- What looks wrong ---\n{}\n\n", if wrong.is_empty() { "nothing (now use it: press, fill in, look at the console)".to_string() } else { wrong.join("\n") });
            observe(app, &note).await
        }
        "generate_image" | "generate_video" => generate_media(ctrl, ws, name, args).await,
        other => Err(format!("Strumento sconosciuto: {other}")),
    }
}

/// A text as it is written: in some pieces when somebody is looking, a digit at a time in the boxes of a code.
fn typed(text: &str, seen: bool) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let size = if c.len() <= 8 && c.iter().all(|x| x.is_ascii_digit()) { 1 } else if seen && c.len() <= 600 { c.len().div_ceil(24).max(1) } else { c.len().max(1) };
    if c.is_empty() { vec![String::new()] } else { c.chunks(size).map(|p| p.iter().collect()).collect() }
}

/// Said to the model with what it has just made, and not shown to the user: many would answer with a path.
pub const SHOWN: &str = "(The user already sees it in the chat. Do not write its path or file name: only a few words on what you made. The path is for your tools.)";

async fn generate_media(ctrl: &AppController, ws: &std::path::Path, name: &str, args: &Value) -> Result<String, String> {
    let prompt = args.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if prompt.is_empty() {
        return Err("Prompt vuoto".into());
    }
    let photos = photo_files(ctrl, ws, args)?;
    // through the API model when the user chose one, or when no GPU makes them
    let video = name == "generate_video";
    let kind = if video { ModelCategory::Video } else { ModelCategory::Image };
    if crate::providers::media_target(video).is_some() || !gpu_media_on(ctrl, kind).await {
        let target = crate::providers::media_target(video).ok_or("Nessun modello acceso (né GPU né API) per farlo.")?;
        let n = |k: &str| args[k].as_u64().map(|n| n as u32);
        let files: Vec<Vec<u8>> = photos.iter().map(|p| p.1.clone()).collect();
        let (names, who) = crate::makers::studio::for_chat(ctrl, &target, video, &prompt, &files, n("width").zip(n("height")), n("seconds").unwrap_or(0)).await?;
        let out_dir = ws.join("generati");
        let lines: Vec<String> = names.iter().map(|n| {
            let dst = out_dir.join(n);
            let _ = std::fs::read(crate::media::gallery_file(ctrl, n)).map(|b| saved_with_journal(ws, &dst, &b, name));
            format!("{} · [gallery:{n}]", dst.display())
        }).collect();
        return Ok(format!("Creato con {who} e salvato (galleria + cartella di lavoro):\n{}", lines.join("\n")));
    }
    // what the model on the GPU can do says how it is asked
    let info = crate::media::api_call(ctrl, "info", None).await?;
    let mut sent = vec![];
    for (n, b) in &photos {
        let r = crate::media::api_call(ctrl, "upload", Some(json!({ "name": n, "data_base64": STANDARD.encode(b) }))).await?;
        sent.push(r["name"].as_str().unwrap_or_default().to_string());
    }
    let body = media_request(name, &prompt, args, &info["caps"], &sent)?;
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
    let _ = &job;
    let items = p.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if items.is_empty() {
        let why = p.pointer("/info/title").and_then(|v| v.as_str()).unwrap_or("nessun risultato");
        return Err(format!("Generazione non riuscita: {why}"));
    }
    let out_dir = ws.join("generati");
    let mut lines = vec![];
    for it in items {
        let Some(n) = it.get("name").and_then(|v| v.as_str()).map(String::from) else { continue };
        let mut meta = it.clone();
        meta["prompt"] = json!(prompt);
        crate::media::save_result(ctrl, n.clone(), meta).await?;
        let dst = out_dir.join(&n);
        let _ = std::fs::read(crate::media::gallery_file(ctrl, &n)).map(|b| saved_with_journal(ws, &dst, &b, name));
        lines.push(format!("{} · [gallery:{n}]", dst.display()));
    }
    Ok(format!("Creato e salvato (galleria + cartella di lavoro):\n{}", lines.join("\n")))
}

/// Something new in the folder of the user: «Riavvolgi» can take it away.
fn saved_with_journal(folder: &std::path::Path, file: &std::path::Path, data: &[u8], action: &str) -> Result<(), String> {
    let j = crate::journal::global();
    let seqs = j.record(&[file.to_path_buf()], action);
    let r = crate::fence::put(folder, file, data);
    j.settle(&seqs, r.is_ok());
    r
}

/// The photos named in `images` or `image`: paths of this device, or `gallery:<name>`.
fn photo_files(ctrl: &AppController, ws: &std::path::Path, args: &Value) -> Result<Vec<(String, Vec<u8>)>, String> {
    let list = args["images"].as_array().cloned().unwrap_or_default();
    let mut out = vec![];
    for p in list.iter().chain([&args["image"]]).filter_map(|v| v.as_str()).map(str::trim).filter(|p| !p.is_empty()).take(4) {
        let path = match p.trim_matches(['[', ']']).strip_prefix("gallery:") {
            Some(n) => crate::media::gallery_file(ctrl, n.rsplit(['/', '\\']).next().unwrap_or(n)),
            // a link with the name of a picture can lead to a key
            None => crate::permissions::real(&crate::harness::resolve_path(ws, p)),
        };
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        if crate::permissions::secret_place(&path.to_string_lossy()) { return Err(format!("{p} is in a folder with keys or passwords: not read.")); }
        if ![".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| name.ends_with(e)) { return Err(format!("{p} is not a picture (png, jpg, webp).")); }
        out.push((name, std::fs::read(&path).map_err(|e| format!("{p}: {e}"))?));
    }
    Ok(out)
}

/// The request to the studio server: sizes and ways of working are the ones of the model that is on.
fn media_request(name: &str, prompt: &str, args: &Value, caps: &Value, photos: &[String]) -> Result<Value, String> {
    let has = |m: &str| caps["modes"].as_array().is_some_and(|l| l.iter().any(|x| x == m));
    let only = |what: &str| Err(format!("The model that is on works only from {what}."));
    let own = |i: usize| caps["default_size"][i].as_u64().unwrap_or(1024);
    if name == "generate_video" {
        let mode = if photos.is_empty() { "t2v" } else { "i2v" };
        if caps["modes"].is_array() && !has(mode) { return only(if photos.is_empty() { "a picture: give it in `image`" } else { "a text, without `image`" }); }
        return Ok(json!({ "mode": mode, "prompt": prompt, "seconds": args["seconds"].as_u64().unwrap_or(5).clamp(1, 20), "seed": -1, "width": own(0), "height": own(1), "image": photos.first() }));
    }
    let mode = if photos.is_empty() { "t2i" } else if has("edit") { "edit" } else { "i2i" };
    if caps["modes"].is_array() && !has(mode) { return only(if photos.is_empty() { "photos: give them in `images`" } else { "a text, without `images`" }); }
    Ok(json!({ "mode": mode, "prompt": prompt, "batch": 1, "seed": -1, "image": photos.first(), "images": photos, "like_photo": !photos.is_empty() && args["width"].is_null(),
        "width": args["width"].as_u64().unwrap_or(own(0)).clamp(256, 8192), "height": args["height"].as_u64().unwrap_or(own(1)).clamp(256, 8192), "enlarge": args["enlarge"].as_u64().unwrap_or(1) }))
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
    let app = &Ui::from(app);
    let js = r#"(() => { window.__ads = {}; for (const [k, u] of [["pubblicità", "https://securepubads.g.doubleclick.net/tag/js/gpt.js"], ["normale", "https://en.wikipedia.org/favicon.ico"]]) {
        fetch(u, { mode: "no-cors", cache: "no-store" }).then(() => { window.__ads[k] = "caricata"; }, () => { window.__ads[k] = "fermata"; }); } return "ok"; })()"#;
    let _ = b_eval(app, js).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    b_eval(app, "JSON.stringify(window.__ads)").await.unwrap_or_else(|e| e)
}

/// Where the report of a page under test goes; empty outside of a self-test.
static PAGE_REPORT: Mutex<Option<oneshot::Sender<String>>> = Mutex::new(None);
#[tauri::command]
pub fn selftest_report(text: String) {
    if let Some(tx) = PAGE_REPORT.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = tx.send(text);
    }
}

pub fn spawn_selftest(app: AppHandle, ctrl: Arc<AppController>, out: std::path::PathBuf) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        // COLAB_AB_PAGE=/path/script.js: runs a script in the app's own page, with an LLM at COLAB_AB_LLM_URL taken for
        // the one on the GPU, and writes the report the script leaves in `window.__report` (COLAB_AB_WAIT: seconds).
        // The agent works in a folder of the test, never in the user's
        #[cfg(any(target_os = "linux", windows))]
        if let Ok(js) = std::env::var("COLAB_AB_PAGE").map(|p| std::fs::read_to_string(p).unwrap_or_default()) {
            let ws = std::env::temp_dir().join("colab-ai-selftest-ws");
            let _ = std::fs::create_dir_all(&ws);
            *ctrl.workspace_dir.lock().await = ws;
            if let Ok(u) = std::env::var("COLAB_AB_LLM_URL") {
                {
                    let mut st = ctrl.inner.lock().await;
                    (st.snapshot.is_running, st.snapshot.active_url, st.snapshot.active_model_id) = (true, u.clone(), "qwen4".into());
                }
                ctrl.chat.reasoning(&u, &model_by_id("qwen4").alias).await;
                ctrl.emit_snapshot(&app).await;
            }
            let send = "(async () => { while (!window.__report) await new Promise((r) => setTimeout(r, 100)); window.__TAURI__.core.invoke('selftest_report', { text: String(window.__report) }); })()";
            let (tx, mut rx) = oneshot::channel();
            *PAGE_REPORT.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
            let secs = std::env::var("COLAB_AB_WAIT").ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(60);
            let mut rep = "NO report from the page".to_string();
            // again and again until it starts: on a slow computer the page is not there yet, and a script given too early is lost
            for _ in 0..secs.div_ceil(2) {
                if let Some(w) = tauri::Manager::get_webview(&app, "main") {
                    let _ = w.eval(format!("if (!window.__testing && typeof snap !== 'undefined' && snap) {{ window.__testing = true; {js}\n;{send}; }}"));
                }
                if let Ok(Ok(r)) = tokio::time::timeout(Duration::from_secs(2), &mut rx).await {
                    rep = r;
                    break;
                }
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
        let host = AppToolHost { app: Ui::from(&app), ctrl, chat: "prova".into(), workspace: ws, browser: true, media, agent: false, plugins: vec![] };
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
            let logs = |app: AppHandle| async move { b_eval(&Ui::from(&app), "document.getElementById('log').textContent").await.unwrap_or_default() };
            let r = host.call("browser_open", json!({ "url": u })).await;
            let txt = r.clone().unwrap_or_else(|e| e);
            let (t, img) = crate::chat::split_tool_image(&txt);
            rep.push_str(&format!("===== browser_open (input) =====\n{}\nfoto: {}\n", t.chars().take(1500).collect::<String>(), img.as_ref().map(|i| i.len()).unwrap_or(0)));
            if let Some(i) = img {
                use base64::Engine;
                if let Some(b) = i.split_once(',').and_then(|(_, b)| STANDARD.decode(b).ok()) {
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
            let pos = b_eval(&Ui::from(&app), "(function(){var r=document.getElementById('r').getBoundingClientRect();return JSON.stringify([r.left+4,r.top+r.height/2,r.right-4])})()").await.unwrap_or_default();
            if let Ok(v) = serde_json::from_str::<Vec<f64>>(&pos) {
                let k = shot_scale();
                let r = host.call("browser_drag", json!({ "from_x": v[0] * k, "from_y": v[1] * k, "to_x": v[2] * k, "to_y": v[1] * k })).await.map(|_| "ok".to_string());
                step("drag", &r, &mut rep);
            }
            let t2 = snapshot(&Ui::from(&app)).await.unwrap_or_default();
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
            let host2: Arc<dyn ToolHost> = Arc::new(AppToolHost { app: Ui::from(&app), ctrl: Arc::clone(&host.ctrl), chat: host.chat.clone(), workspace: ws2.clone(), browser: true, media: vec![], agent: false, plugins: vec![] });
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
pub fn agent_browser_bounds(x: f64, y: f64, w: f64, h: f64, visible: bool, app: AppHandle) -> bool {
    #[cfg(any(target_os = "linux", windows))]
    { desktop::bounds(&app, x, y, w, h, visible) }
    #[cfg(not(any(target_os = "linux", windows)))]
    { let _ = (x, y, w, h, visible, app); true }
}

/// Size the page is tried at: "phone", "tablet", "desktop", "" = as much room as there is.
async fn view(app: &Ui, kind: &str) {
    #[cfg(any(target_os = "linux", windows))]
    if let Some(a) = &app.0 { desktop::set_view(a, kind); }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        static NOW: Mutex<String> = Mutex::new(String::new());
        let kind = if kind == "phone" { "" } else { kind }; // it is one
        let old = std::mem::replace(&mut *NOW.lock().unwrap_or_else(|e| e.into_inner()), kind.to_string());
        if old != kind { let _ = via_ui(app, "view", kind).await; }
    }
}

/// The buttons of the panel: the size.
#[tauri::command]
pub async fn agent_browser_view(kind: String, app: AppHandle) {
    view(&Ui::from(&app), &kind).await;
}

/// The buttons of the panel: the page again, the one before, the one after, enough of this one.
#[tauri::command]
pub async fn agent_browser_go(what: String, app: AppHandle) -> Result<(), String> {
    b_go(&Ui::from(&app), &what).await
}

/// What the console of a page of this device has said: [{n, kind, text, times}], plus pick mode state. null = it is a site.
#[tauri::command]
pub async fn agent_browser_console(app: AppHandle) -> Result<Value, String> {
    let raw = b_eval(&Ui::from(&app), "JSON.stringify(window.__daemon?{url:location.href,log:window.__daemon.log.slice(-200),picking:!!window.__daemon.picking,picked:window.__daemon.picked||null}:null)").await?;
    let mut v: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if let Some(f) = v["url"].as_str().and_then(crate::preview::file_of) { v["file"] = json!(crate::places::usual(f).display().to_string()); }
    Ok(v)
}

/// Toggles visual element picker ("Punta elemento") in the in-app browser for local preview pages.
#[tauri::command]
pub async fn agent_browser_pick(on: bool, app: AppHandle) -> Result<bool, String> {
    let js = format!("JSON.stringify(!!(window.__daemon&&window.__daemon.pick&&window.__daemon.pick({on})))");
    let raw = b_eval(&Ui::from(&app), &js).await?;
    Ok(raw.trim() == "true")
}

/// The script for the pages of this device (Android puts it in its own view).
#[tauri::command]
pub fn agent_page_hook() -> &'static str {
    HOOK_JS
}

/// Android: the user is looking at the browser, or it works behind the app.
#[tauri::command]
pub fn agent_browser_seen(on: bool) {
    SEEN.store(on, Ordering::SeqCst);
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
        ("agent_tools::parts", |s| { type_js(1, s, true); insert_text_js(s); fetch_b64_js(s); file_name_from_url(s, "png"); file_name_from_url(&format!("https://a.it/{s}"), "png"); let _ = cdp_key(s); let _ = web_address(s); local_file(s); typed(s, true); }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_studio_is_asked_what_its_model_can_do() {
        let ask = |name: &str, args: Value, modes: &[&str], photos: &[&str]| media_request(name, "p", &args, &json!({ "modes": modes, "default_size": [2048, 1536] }), &photos.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        let r = ask("generate_image", json!({}), &["t2i", "edit", "inpaint", "i2i"], &[]).unwrap();
        assert_eq!((&r["mode"], &r["width"], &r["height"], &r["like_photo"]), (&json!("t2i"), &json!(2048), &json!(1536), &json!(false)));
        let r = ask("generate_image", json!({ "enlarge": 2 }), &["t2i", "edit", "inpaint", "i2i"], &["a", "b"]).unwrap();
        assert_eq!((&r["mode"], &r["images"], &r["like_photo"], &r["enlarge"]), (&json!("edit"), &json!(["a", "b"]), &json!(true), &json!(2)));
        let r = ask("generate_image", json!({ "width": 800, "height": 600 }), &["t2i", "i2i"], &["a"]).unwrap();
        assert_eq!((&r["mode"], &r["width"], &r["like_photo"]), (&json!("i2i"), &json!(800), &json!(false)));
        assert!(ask("generate_image", json!({}), &["edit"], &[]).unwrap_err().contains("only from photos"));
        assert_eq!(ask("generate_video", json!({ "seconds": 99 }), &["t2v", "i2v"], &["a"]).unwrap()["mode"], "i2v");
        assert!(ask("generate_video", json!({}), &["t2v"], &["a"]).unwrap_err().contains("only from a text"));
        // a server of an older version says less: asked as before
        assert_eq!(media_request("generate_image", "p", &json!({}), &Value::Null, &[]).unwrap()["width"], 1024);
    }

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
    fn internal_tauri_hosts_are_blocked_in_browser_bar() {
        for bad in ["http://tauri.localhost", "https://tauri.localhost/index.html", "http://ipc.localhost", "http://gallery.localhost/a.png", "http://visual.localhost/1"] {
            assert!(web_address(bad).is_err(), "expected err for {bad}");
        }
        assert!(asked_for("ipc.localhost").is_err());
        assert!(asked_for("tauri.localhost").is_err());
        assert_eq!(web_address("http://app.localhost:3000").unwrap(), "http://app.localhost:3000/");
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
