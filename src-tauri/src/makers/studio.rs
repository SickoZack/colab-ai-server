//! The Images page asks as it asks the server on the GPU ("info", "generate", "progress"…): here the answers come from a
//! provider of APIs. The work goes on in the app also when the page is closed, and a film left at a service is found again
//! after the app was closed: it has been paid.

use super::limits::Limits;
use super::media::{self, Job, Pass};
use super::way::{pixels_of, ratio_of, sides_of, Photo, Role, Way, Wish};
use super::{houses, keep, make, read_about, shelf, stock, told, Made, Maker, Order, Shelf, Step};
use crate::providers::{self, look};
use crate::AppController;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DAY: i64 = 86_400;

/// What was just found of a provider's chat: the search for its pictures comes a moment later and starts from there.
static JUST: Mutex<Option<(String, Instant, Arc<look::Look>)>> = Mutex::new(None);

/// The models of a provider for the chat, looked for again and saved with it. `asked` = by the user: a key that is not good is
/// told, and what the refusals taught is learned again.
pub async fn chat_of(pid: &str, asked: bool) -> Result<Arc<look::Look>, String> {
    let (base, key) = providers::place_of(pid).ok_or("Provider non trovato")?;
    let l = Arc::new(look::look(&media::web(), &base, &key).await?);
    // it had a chat: it does not answer now, it has not become one that only makes pictures
    if l.paper.is_some() && providers::has_chat(pid) { return Err(format!("{} non risponde in questo momento: riprova tra poco.", providers::name_of(pid))); }
    if l.key == Some(false) && asked { return Err(format!("{} non ha accettato la chiave API: controlla di averla copiata tutta.", providers::name_of(pid))); }
    providers::remember(pid, Some(&l), shelf(pid, &base).as_ref(), asked)?;
    *JUST.lock().unwrap_or_else(|e| e.into_inner()) = Some((pid.into(), Instant::now(), Arc::clone(&l)));
    Ok(l)
}

/// Looks again for everything a provider makes. `asked` = by the user: what was learned is forgotten.
pub async fn refresh(pid: &str, asked: bool) -> Result<Shelf, String> {
    let (base, key) = providers::place_of(pid).ok_or("Provider non trovato")?;
    let just = JUST.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|j| j.0 == pid && j.1.elapsed() < Duration::from_secs(90)).map(|j| j.2);
    let chat = match just { _ if houses::only_media(&base) => None, Some(l) => Some(l), None => Some(chat_of(pid, false).await?) };
    let mut s = stock(&media::web(), &base, &key, chat.as_deref(), asked).await?;
    if s.short {
        s.mend(shelf(pid, &base).map(|o| o.makers).unwrap_or_default());
        if s.makers.is_empty() { return Err(format!("La guida di {} adesso non risponde: riprova tra qualche minuto.", providers::name_of(pid))); }
    }
    if let Some(old) = shelf(pid, &base).filter(|_| !asked) {
        for m in &mut s.makers {
            let Some(o) = old.makers.iter().find(|o| o.id == m.id && o.video == m.video) else { continue };
            (m.known, m.good) = (o.known.clone(), o.good.clone());
            if m.ways.is_empty() && !o.ways.is_empty() { (m.ways, m.about) = (o.ways.clone(), o.about.clone()); }
        }
    }
    keep(pid, |x| *x = s.clone());
    providers::remember(pid, None, Some(&s), false)?;
    Ok(s)
}

/// What a provider makes: from this device, or looked for now. An old shelf is good, and is looked for again meanwhile.
async fn stocked(pid: &str, again: bool) -> Result<Shelf, String> {
    let (base, _) = providers::place_of(pid).ok_or("Provider non trovato")?;
    match shelf(pid, &base).filter(|_| !again) {
        Some(s) => {
            if chrono::Utc::now().timestamp() - s.at > if s.short { DAY / 24 } else if s.far { 7 * DAY } else { DAY } {
                let pid = pid.to_string();
                tokio::spawn(async move { let _ = refresh(&pid, false).await; });
            }
            Ok(s)
        }
        None => refresh(pid, again).await,
    }
}

/// A maker ready to work: its description is read the first time it is chosen.
async fn order(target: &str, video: bool) -> Result<Order, String> {
    let (pid, model) = target.split_once('|').ok_or("Modello sconosciuto.")?;
    let (base, key) = providers::place_of(pid).ok_or("Il provider di questo modello non c'è più: scegline un altro.")?;
    let s = stocked(pid, false).await?;
    let same = |m: &&Maker| m.id == model && m.video == video;
    let mut maker = s.makers.iter().find(same).cloned().unwrap_or_else(|| Maker { id: model.into(), name: model.rsplit('/').next().unwrap_or(model).into(), video, ..Default::default() });
    if maker.ways.is_empty() && !maker.about.is_empty() && read_about(&media::web(), &mut maker, &key).await {
        keep(pid, |s| if let Some(m) = s.makers.iter_mut().find(|m| m.id == model && m.video == video) { *m = maker.clone(); });
    }
    if maker.ways.is_empty() && !maker.about.is_empty() { return Err(format!("{} non mi dice come usare questo modello: riprova tra poco.", providers::name_of(pid))); }
    Ok(Order { pid: pid.into(), provider: providers::name_of(pid), base, key, maker, ways: s.ways })
}

// ------------------------------------------------------------------ what the page shows
const SHAPES: [&str; 12] = ["1:1", "4:5", "3:4", "2:3", "9:16", "5:4", "4:3", "3:2", "16:9", "21:9", "1:2", "2:1"];

impl Order {
    /// What it can do: what was learned, then its description, then the words of its requests. The words of an address that serves
    /// many models are for all of them together: of a model that is described they add nothing.
    fn limits(&self) -> (Limits, bool) {
        let (m, video) = (&self.maker, self.maker.video);
        let own: Vec<&Way> = if m.ways.is_empty() { self.ways.iter() } else { m.ways.iter() }.filter(|w| w.video == video).collect();
        let known = |w: &Way| m.known.get(&w.url).cloned().unwrap_or_default();
        let learned = own.iter().filter(|w| w.url == m.good && known(w) != Default::default()).fold(Limits::default(), |l, w| l.or(&Limits::of_way(&Way { told: false, ..(*w).clone() }, &known(w))));
        let mut l = learned.or(&m.limits);
        let described = m.ways.is_empty() && !(m.limits.ratios.is_empty() && m.limits.tiers.is_empty() && m.limits.sizes.is_empty() && m.limits.seconds.is_empty());
        let told: Vec<Limits> = own.iter().filter(|w| w.told).map(|w| Limits::of_way(w, &known(w))).collect();
        if !described { for x in &told { l = l.or(x); } }
        // from words alone, from photos, or both: one address may do the first and another the second
        let text = own.is_empty() || own.iter().any(|w| !w.edits);
        let takes = |w: &&Way| w.edits || !w.told || w.fields.iter().any(|f| matches!(f.role, Role::Photo | Role::Photos | Role::Parts));
        let able = own.is_empty() || own.iter().any(takes);
        let most = told.iter().filter_map(|x| x.photos).map(|p| p.1).max().unwrap_or(0).max(if own.iter().any(|w| w.edits && !w.told) { 4 } else { 0 });
        l.photos = Some(match m.limits.photos {
            _ if !able => (0, 0),
            Some((a, b)) if text => (a, b),
            Some((_, b)) => (1, b.max(1)),
            None => ((!text).into(), if most > 0 { most } else { video.into() }),
        });
        (l, own.iter().any(|w| w.told && w.fields.iter().any(|f| f.role == Role::Negative)))
    }

    fn sizes(&self, l: &Limits) -> Vec<Value> {
        let video = self.maker.video;
        let one = |w: u32, h: u32, aspect: &str, tier: &str| json!({ "w": w, "h": h, "aspect": aspect, "tier": tier });
        if !l.sizes.is_empty() && l.ratios.is_empty() {
            return l.sizes.iter().filter_map(|t| sides_of(t)).map(|(w, h)| {
                let r = w as f64 / h as f64;
                let name = SHAPES.iter().min_by(|a, b| { let off = |s: &str| (ratio_of(s).unwrap_or(1.0) / r).ln().abs(); off(a).total_cmp(&off(b)) }).filter(|s| (ratio_of(s).unwrap_or(1.0) / r).ln().abs() < 0.05).map(|s| s.to_string()).unwrap_or_else(|| format!("{w}:{h}"));
                one(w, h, &name, &format!("{}", if video { w.min(h) } else { (w * h).isqrt() / 64 * 64 }))
            }).collect();
        }
        let usual = if video { vec!["16:9", "9:16", "1:1"] } else { vec!["1:1", "4:5", "3:4", "2:3", "9:16", "5:4", "4:3", "3:2", "16:9"] };
        let mut ratios: Vec<&str> = SHAPES.iter().copied().filter(|s| l.ratios.iter().any(|r| r == s)).collect();
        if ratios.is_empty() { ratios = if l.ratios.is_empty() { usual } else { l.ratios.iter().map(String::as_str).take(12).collect() }; }
        let mut tiers: Vec<&str> = l.tiers.iter().map(String::as_str).collect();
        tiers.sort_by(|a, b| pixels_of(a, video).unwrap_or(0.0).total_cmp(&pixels_of(b, video).unwrap_or(0.0)));
        if tiers.is_empty() { tiers = vec![""]; }
        ratios.iter().flat_map(|a| tiers.iter().map(move |t| (*a, *t))).filter_map(|(a, t)| {
            let r = ratio_of(a)?;
            let (w, h) = if video {
                let short = (pixels_of(if t.is_empty() { "720p" } else { t }, true)? * 9.0 / 16.0).sqrt();
                if r >= 1.0 { (short * r, short) } else { (short, short / r) }
            } else { let w = (pixels_of(if t.is_empty() { "1K" } else { t }, false)? * r).sqrt(); (w, w / r) };
            let step = if video { 2.0 } else { 16.0 };
            Some(one(((w / step).round() * step) as u32, ((h / step).round() * step) as u32, a, t))
        }).collect()
    }

    /// Like `/api/v1/info` of the server on the GPU: the page shows only what this model can do.
    pub(super) fn info(&self) -> Value {
        let (l, negative) = self.limits();
        let (m, video) = (&self.maker, self.maker.video);
        let sizes = self.sizes(&l);
        let (least, most) = l.photos.unwrap_or((0, 0));
        let mut modes = vec![];
        if least == 0 { modes.push(if video { "t2v" } else { "t2i" }); }
        if most > 0 { modes.push(if video { "i2v" } else { "edit" }); }
        let first = sizes.iter().filter(|z| z["aspect"] == if video { "16:9" } else { "1:1" }).min_by_key(|z| (z["w"].as_i64().unwrap_or(0) * z["h"].as_i64().unwrap_or(0) - if video { 921_600 } else { 1_048_576 }).abs()).or(sizes.first()).cloned().unwrap_or(json!({ "w": 1024, "h": 1024 }));
        let mut caps = json!({ "native": true, "api": true, "video": video, "modes": modes, "batch": if video { 1 } else { 4 }, "refs": most.min(8), "custom_size": false, "seed": l.seed != Some(false), "quality": l.quality, "negative": negative, "default_size": [first["w"], first["h"]], "shape": !(l.ratios.is_empty() && l.sizes.is_empty() && l.tiers.is_empty()) });
        if let (Some(a), Some(b)) = (l.seconds.first(), l.seconds.last()) {
            caps["seconds"] = json!([a, b, l.seconds.iter().min_by_key(|n| (**n as i32 - 5).abs()).unwrap_or(a)]);
            caps["seconds_list"] = json!(l.seconds);
        }
        if video { caps["last_frame"] = json!(l.last == Some(true)); caps["audio_choice"] = json!(l.audio == Some(true)); }
        json!({ "name": m.name, "gpu": self.provider, "family": format!("api:{}", m.id), "arch": "", "api": true, "caps": caps, "sizes": sizes, "size_step": 16, "max_side": 8192, "price": m.price })
    }
}

/// One line for the list of models of the page.
pub(super) fn line(pid: &str, provider: &str, m: &Maker) -> Value {
    let p = m.limits.photos;
    json!({ "target": format!("{pid}|{}", m.id), "pid": pid, "where": provider, "id": m.id, "name": m.name, "video": m.video, "photos": p.map(|p| p.1 > 0), "text": p.is_none_or(|p| p.0 == 0), "audio": m.limits.audio == Some(true), "seconds": m.limits.seconds.last(), "price": m.price })
}

/// Who makes the pictures (or the films) asked for in a chat, when it is paid with a key. `price` = dollars for a second of film or
/// for a picture, the least it says (0 = nobody says it).
#[derive(Debug)]
pub struct Who { pub target: String, pub name: String, pub price: f64 }

pub fn who_makes(video: bool) -> Option<Who> {
    let target = providers::media_target(video)?;
    let (pid, model) = target.split_once('|')?;
    let (base, _) = providers::place_of(pid)?;
    let m = shelf(pid, &base).and_then(|s| s.makers.into_iter().find(|m| m.id == model && m.video == video));
    let price = m.as_ref().and_then(|m| m.price.values().copied().min_by(f64::total_cmp)).unwrap_or(0.0);
    let name = m.map(|m| m.name).unwrap_or_else(|| model.rsplit('/').next().unwrap_or(model).to_string());
    Some(Who { name: format!("{name} ({})", providers::name_of(pid)), price, target })
}

/// The models of pictures and films of one provider.
#[tauri::command]
pub async fn studio_models(pid: String, again: Option<bool>) -> Result<Vec<Value>, String> {
    let s = stocked(&pid, again == Some(true)).await?;
    let name = providers::name_of(&pid);
    Ok(s.makers.iter().map(|m| line(&pid, &name, m)).collect())
}

// ------------------------------------------------------------------ the work
#[derive(Clone)]
struct Work { id: u64, state: &'static str, title: String, pct: Option<f64>, phase: &'static str, since: Instant, took: Option<Duration>, expect: f64, items: Vec<Value>, detail: String }

/// One work for pictures and one for films, each with the page that follows it.
static WORKS: Mutex<[Option<Work>; 2]> = Mutex::new([None, None]);
static TASKS: Mutex<[Option<tokio::task::JoinHandle<()>>; 2]> = Mutex::new([None, None]);

fn work(video: bool, change: impl FnOnce(&mut Work)) { if let Some(w) = WORKS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(video)].as_mut() { change(w); } }

fn progress(video: bool) -> Value {
    let l = WORKS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(w) = &l[usize::from(video)] else { return json!({ "running": false, "info": { "state": "idle" }, "items": [] }) };
    let t = w.took.unwrap_or_else(|| w.since.elapsed()).as_secs_f64();
    // how far it is: as the service says, else from how long this model usually takes
    let pct = match (w.state, w.pct) { ("done", _) => 100.0, (_, Some(p)) => p.clamp(3.0, 97.0), _ => 3.0 + 90.0 * (1.0 - (-1.8 * t / w.expect).exp()) };
    json!({ "running": w.state == "busy", "job_id": w.id, "items": w.items, "info": { "state": w.state, "title": w.title, "pct": pct, "phase": w.phase, "elapsed": t, "detail": w.detail } })
}

fn room(ctrl: &AppController) -> PathBuf {
    let d = ctrl.data_dir.join("studio");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A photo to start from stays on this device until it is asked for. The old ones go away.
fn receive(ctrl: &AppController, b64: &str) -> Result<Value, String> {
    use sha2::Digest;
    let bytes = STANDARD.decode(b64.trim()).map_err(|_| "Immagine non leggibile.")?;
    let (ext, _) = media::kind_of(&bytes).filter(|k| !k.1).ok_or("Usa un'immagine PNG, JPG o WebP.")?;
    let dir = room(ctrl);
    let name = format!("{}.{ext}", sha2::Sha256::digest(&bytes).iter().take(10).map(|b| format!("{b:02x}")).collect::<String>());
    for f in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let old = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t > Duration::from_secs(3 * DAY as u64));
        if old && f.file_name() != "jobs.json" { let _ = std::fs::remove_file(f.path()); }
    }
    std::fs::write(dir.join(&name), bytes).map_err(|e| format!("Immagine non salvata: {e}"))?;
    Ok(json!({ "name": name }))
}

fn photo(ctrl: &AppController, name: &str) -> Result<Photo, String> {
    let safe = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') && !name.starts_with('.');
    let bytes = safe.then(|| std::fs::read(room(ctrl).join(name)).ok()).flatten().ok_or("La foto non c'è più: sceglila di nuovo.")?;
    Ok(photo_of(&bytes))
}
fn photo_of(bytes: &[u8]) -> Photo { Photo { mime: format!("image/{}", match media::kind_of(bytes) { Some(("jpg", _)) => "jpeg", Some((e, _)) => e, None => "png" }), b64: STANDARD.encode(bytes) } }

fn wish(ctrl: &AppController, video: bool, b: &Value) -> Result<Wish, String> {
    let text = |k: &str| b[k].as_str().unwrap_or("").trim().to_string();
    let n = |k: &str| b[k].as_f64().unwrap_or(0.0).max(0.0) as u32;
    let mut names: Vec<&str> = b["images"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    if names.is_empty() { names.extend(b["image"].as_str()); }
    if matches!(b["mode"].as_str(), Some("t2i" | "t2v")) { names.clear(); }
    let one = |k: &str| b[k].as_str().filter(|n| !n.is_empty()).map(|n| photo(ctrl, n)).transpose();
    Ok(Wish { video, prompt: text("prompt"), negative: text("negative"), ratio: text("aspect"), tier: text("tier"), w: n("width"), h: n("height"), n: n("batch").clamp(1, 4), seconds: n("seconds"), seed: b["seed"].as_i64().filter(|s| *s >= 0).map(|s| s as u64), quality: text("quality"), audio: b["audio"].as_bool(),
        photos: names.into_iter().map(|n| photo(ctrl, n)).collect::<Result<_, _>>()?, last: if names_empty(b) { None } else { one("last_image")? }, mask: one("mask")? })
}
fn names_empty(b: &Value) -> bool { matches!(b["mode"].as_str(), Some("t2i" | "t2v")) }

/// More pictures than the model makes at a time are asked for together.
async fn make_all(o: &Order, w: &Wish, tell: &(dyn Fn(Step) + Send + Sync)) -> Result<(Vec<Made>, Option<f64>), String> {
    let http = media::web();
    let at_once = o.limits().0.count.unwrap_or(1).max(1);
    if w.n <= at_once { return make(&http, o, w, tell).await; }
    // the first one alone: what it learns by being refused serves the others
    let part = |n: u32, k: u32| Wish { n, seed: w.seed.map(|s| s + k as u64), ..w.clone() };
    let (mut out, mut cost) = make(&http, o, &part(at_once, 0), tell).await?;
    let o2 = order(&format!("{}|{}", o.pid, o.maker.id), w.video).await.unwrap_or_else(|_| o.clone());
    let rest: Vec<Wish> = (1..w.n.div_ceil(at_once)).map(|k| part(at_once.min(w.n - k * at_once), k)).collect();
    for (l, c) in futures_util::future::join_all(rest.iter().map(|w| make(&http, &o2, w, tell))).await.into_iter().flatten() { out.extend(l); cost = cost.zip(c).map(|(a, b)| a + b); }
    Ok((out, cost))
}

/// In the gallery, with everything needed to make another one like it.
async fn store(ctrl: &AppController, made: Vec<Made>, meta: &Value) -> Result<Vec<Value>, String> {
    let stamp = chrono::Utc::now().format("%Y%m%d_%H%M%S%3f").to_string();
    let (mut items, each) = (vec![], meta["cost"].as_f64().map(|c| c / made.len().max(1) as f64)); // what each one cost
    for (k, m) in made.into_iter().enumerate() {
        let name = format!("api_{stamp}_{k}.{}", m.ext);
        crate::media::store_local(ctrl, &name, &m.bytes)?;
        let mut it = meta.clone();
        it["batch_index"] = json!(k);
        if let Some(c) = each { it["cost"] = json!(c); }
        if let Some((w, h)) = media::sides(&m.bytes) { (it["width"], it["height"]) = (json!(w), json!(h)); }
        if let Some(s) = media::length(&m.bytes) { it["length"] = json!((s * 10.0).round() / 10.0); }
        items.push(crate::media::save_result(ctrl, name, it).await?);
    }
    Ok(items)
}

// ------------------------------------------------------------------ films left at a service
fn left(ctrl: &AppController, change: impl FnOnce(&mut Vec<Value>)) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let f = room(ctrl).join("jobs.json");
    let mut l: Vec<Value> = crate::storage::read_json_with_backup(&f).unwrap_or_default();
    change(&mut l);
    let _ = serde_json::to_vec(&l).map(|b| crate::storage::atomic_write(&f, &b, false));
}

/// After the app was closed: the works that were left are followed again, and end in the gallery.
pub async fn resume(ctrl: Arc<AppController>) {
    let mut l = vec![];
    left(&ctrl, |x| { x.retain(|j| chrono::Utc::now().timestamp() - j["at"].as_i64().unwrap_or(0) < 2 * DAY); l = x.clone(); });
    for j in l {
        let (id, video) = (j["id"].clone(), j["video"] == true);
        let (Some((base, key)), Ok(job)) = (j["pid"].as_str().and_then(providers::place_of), serde_json::from_value::<Job>(j["job"].clone())) else { left(&ctrl, |l| l.retain(|x| x["id"] != id)); continue };
        let ctrl = Arc::clone(&ctrl);
        tokio::spawn(async move {
            let (http, pass) = (media::web(), Pass { house: base, key, sign: j["sign"].as_str().unwrap_or("").into() });
            let found = media::follow(&http, &job, &pass, video, Duration::from_secs(3600), &|_| {}, &|_| {}).await;
            let mut made = vec![];
            for f in found.unwrap_or_default() {
                let b = match f { media::Found::Bytes(b) => b, media::Found::Link(l) => media::fetch(&http, &l, &pass).await.unwrap_or_default() };
                if let Some((ext, v)) = media::kind_of(&b).filter(|k| k.1 == video) { made.push(Made { bytes: b, ext, video: v }); }
            }
            let some = !made.is_empty();
            let _ = store(&ctrl, made, &j["meta"]).await;
            left(&ctrl, |l| l.retain(|x| x["id"] != j["id"]));
            if some { crate::storage::log_event("INFO", "studio", &format!("{} finito dopo la chiusura dell'app", if video { "video" } else { "immagine" })); }
        });
    }
}

// ------------------------------------------------------------------ the page and the agent
fn start(ctrl: Arc<AppController>, o: Order, w: Wish, body: Value) -> Result<u64, String> {
    let video = o.maker.video;
    let mut works = WORKS.lock().unwrap_or_else(|e| e.into_inner());
    if works[usize::from(video)].as_ref().is_some_and(|w| w.state == "busy") { return Err("C'è già una generazione in corso.".into()); }
    let id = chrono::Utc::now().timestamp_millis() as u64;
    // how long the last one of this model took
    let family = format!("api:{}", o.maker.id);
    let expect = crate::media::read_index(&ctrl).iter().find(|g| g["family"] == family.as_str()).and_then(|g| g["took"].as_f64()).unwrap_or(if video { 120.0 } else { 20.0 }).max(4.0);
    works[usize::from(video)] = Some(Work { id, state: "busy", title: format!("Mando la richiesta a {}…", o.provider), pct: None, phase: "queue", since: Instant::now(), took: None, expect, items: vec![], detail: String::new() });
    drop(works);
    let task = tokio::spawn(async move {
        let t0 = Instant::now();
        let meta = json!({ "prompt": w.prompt, "neg": w.negative, "width": w.w, "height": w.h, "seed": w.seed, "model": o.maker.name, "gpu": o.provider, "family": family, "api": format!("{}|{}", o.pid, o.maker.id),
            "opts": { "mode": body["mode"], "seconds": body["seconds"], "aspect": w.ratio, "tier": w.tier, "quality": w.quality, "batch": w.n, "base": [w.w, w.h] } });
        let (name, c2) = (o.maker.name.clone(), Arc::clone(&ctrl));
        let tell = |s: Step| match s {
            Step::Asking => work(video, |x| if x.phase == "queue" { x.phase = "sample"; x.title = format!("{name} sta lavorando…"); }),
            Step::Waiting(p) => work(video, |x| { x.phase = "sample"; x.title = format!("{name} sta lavorando…"); if p.is_some() { x.pct = p; } }),
            Step::Saving => work(video, |x| { x.phase = "save"; x.title = "Scarico il risultato…".into(); }),
            Step::Left(job, sign) => left(&c2, |l| l.push(json!({ "id": id, "pid": o.pid, "video": video, "sign": sign, "job": job, "meta": meta, "at": chrono::Utc::now().timestamp() }))),
        };
        let r = make_all(&o, &w, &tell).await;
        let done = match r {
            Ok((made, cost)) => {
                let mut meta = meta.clone();
                meta["took"] = json!(t0.elapsed().as_secs());
                if let Some(c) = cost { meta["cost"] = json!(c); }
                store(&ctrl, made, &meta).await
            }
            Err(e) => Err(e),
        };
        left(&ctrl, |l| l.retain(|x| x["id"] != id));
        work(video, |x| {
            x.took = Some(t0.elapsed());
            match done {
                Ok(items) => { x.state = "done"; x.phase = "save"; x.title = if video { "Video pronto".into() } else if items.len() > 1 { format!("{} immagini pronte", items.len()) } else { "Immagine pronta".into() }; x.items = items; }
                Err(e) => { x.state = "error"; x.title = e; }
            }
        });
    });
    TASKS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(video)] = Some(task);
    Ok(id)
}

#[tauri::command]
pub async fn studio_api(target: String, video: bool, path: String, body: Option<Value>, ctrl: tauri::State<'_, Arc<AppController>>) -> Result<Value, String> {
    let b = body.unwrap_or_default();
    match path.as_str() {
        "info" => Ok(order(&target, video).await?.info()),
        "upload" => receive(&ctrl, b["data_base64"].as_str().unwrap_or("")),
        "progress" => Ok(progress(video)),
        "jobs" => Ok(json!({ "jobs": [] })),
        "cancel" => {
            if let Some(t) = TASKS.lock().unwrap_or_else(|e| e.into_inner())[usize::from(video)].take() { t.abort(); }
            let mut id = 0;
            work(video, |x| if x.state == "busy" { id = x.id; x.state = "error"; x.took = Some(x.since.elapsed()); x.title = "Fermato: il provider può averlo già contato.".into(); });
            left(&ctrl, |l| l.retain(|x| x["id"] != id));
            Ok(json!({ "ok": true }))
        }
        "generate" => {
            let w = wish(&ctrl, video, &b)?;
            if w.prompt.is_empty() && w.photos.is_empty() { return Err("Scrivi prima un prompt.".into()); }
            let o = order(&target, video).await?;
            Ok(json!({ "job_id": start(Arc::clone(&ctrl), o, w, b)? }))
        }
        _ => Err("Con un provider API questo non si può fare.".into()),
    }
}

/// The small picture of a file of the gallery, made by the page (a film has none of its own).
#[tauri::command]
pub async fn studio_thumb(name: String, data_base64: String, ctrl: tauri::State<'_, Arc<AppController>>) -> Result<(), String> {
    let bytes = STANDARD.decode(data_base64.trim()).map_err(|_| "Immagine non leggibile.")?;
    if bytes.len() > 2_000_000 || media::kind_of(&bytes).is_none_or(|k| k.0 != "jpg") { return Err("Anteprima non valida.".into()); }
    crate::media::store_thumb(&ctrl, &name, &bytes)
}

/// For the agent and the chat: made now, saved in the gallery, and the names come back.
pub async fn for_chat(ctrl: &AppController, target: &str, video: bool, prompt: &str, photos: &[Vec<u8>], size: Option<(u32, u32)>, seconds: u32) -> Result<(Vec<String>, String), String> {
    let o = order(target, video).await?;
    let (l, _) = o.limits();
    let sizes = o.sizes(&l);
    // the shape asked for, in the nearest one the model has
    let near = size.filter(|s| s.0 > 0 && s.1 > 0).and_then(|(w, h)| { let (r, p) = (w as f64 / h as f64, w as f64 * h as f64); let n = |z: &Value, k: &str| z[k].as_f64().unwrap_or(1.0); sizes.iter().min_by(|a, b| { let off = |z: &Value| (n(z, "w") / n(z, "h") / r).ln().abs() * 4.0 + (n(z, "w") * n(z, "h") / p).ln().abs(); off(a).total_cmp(&off(b)) }).cloned() });
    let z = near.unwrap_or(if photos.is_empty() { let i = o.info(); json!({ "w": i["caps"]["default_size"][0], "h": i["caps"]["default_size"][1], "aspect": if video { "16:9" } else { "1:1" }, "tier": "" }) } else { json!({ "w": 0, "h": 0, "aspect": "", "tier": "" }) });
    let seconds = if l.seconds.is_empty() { 0 } else { l.seconds.iter().copied().min_by_key(|n| n.abs_diff(if seconds > 0 { seconds } else { 5 })).unwrap_or(0) };
    let w = Wish { video, prompt: prompt.into(), ratio: z["aspect"].as_str().unwrap_or("").into(), tier: z["tier"].as_str().unwrap_or("").into(), w: z["w"].as_u64().unwrap_or(0) as u32, h: z["h"].as_u64().unwrap_or(0) as u32, n: 1, seconds, photos: photos.iter().map(|b| photo_of(b)).collect(), ..Default::default() };
    let t0 = Instant::now();
    let (made, cost) = make_all(&o, &w, &|_| {}).await?;
    let mut meta = json!({ "prompt": prompt, "width": w.w, "height": w.h, "model": o.maker.name, "gpu": o.provider, "family": format!("api:{}", o.maker.id), "api": target, "took": t0.elapsed().as_secs(), "opts": { "seconds": (seconds > 0).then_some(seconds), "aspect": w.ratio, "tier": w.tier } });
    if let Some(c) = cost { meta["cost"] = json!(c); }
    let items = store(ctrl, made, &meta).await?;
    let names: Vec<String> = items.iter().filter_map(|i| i["name"].as_str().map(String::from)).collect();
    if names.is_empty() { return Err(told(&o.provider, 400, "")); }
    Ok((names, format!("{} ({})", o.maker.name, o.provider)))
}
