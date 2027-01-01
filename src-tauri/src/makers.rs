//! Pictures and videos from any provider of APIs. Nobody writes here how a provider works: the app finds which models make
//! something, where they are asked, with which words, and corrects itself when a request is refused. What it learns is kept
//! on this device (`makers.json`) and used the next time.

pub mod guide;
pub mod houses;
pub mod limits;
pub mod media;
pub mod refusal;
pub mod spec;
pub mod studio;
pub mod way;
#[cfg(test)]
mod tests;

use crate::providers::{door, facts, known, look::Look};
use spec::Paper;
use limits::Limits;
use media::{Found, Job, Pass, State};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use way::{Field, Lessons, Role, Way, Wish};

/// A model that makes pictures or videos.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
pub struct Maker {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub video: bool,
    /// Its own places; none = the ones of its provider
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ways: Vec<Way>,
    /// Where its description is, read when it is chosen
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<String>,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sign: String,
    /// Dollars, by size: for a second of film or for a picture ("" = any size)
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub price: BTreeMap<String, f64>,
    /// What each place taught by refusing, and the one that worked
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub known: BTreeMap<String, Lessons>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub good: String,
}

/// Everything a provider makes.
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Shelf {
    #[serde(default)]
    pub v: u32,
    pub at: i64,
    pub base: String,
    #[serde(default)]
    pub ways: Vec<Way>,
    #[serde(default)]
    pub makers: Vec<Maker>,
    /// Read in its guide, page after page: not every day
    #[serde(default)]
    pub far: bool,
    /// Something did not answer: there may be more, and it is looked for again soon
    #[serde(default)]
    pub short: bool,
}

/// Grows when the finder learns to look for more: what an older version saved is looked for again.
const FINDER: u32 = 1;

// ------------------------------------------------------------------ what is kept
static KEPT: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn file() -> Option<std::path::PathBuf> { crate::providers::data_dir().map(|d| d.join("makers.json")) }

fn all() -> BTreeMap<String, Shelf> { file().and_then(|f| crate::storage::read_json_with_backup(&f)).unwrap_or_default() }

/// The shelf of a provider, if it is of this address and of this finder.
pub fn shelf(pid: &str, base: &str) -> Option<Shelf> {
    all().remove(pid).filter(|s| s.v == FINDER && s.base == base)
}

fn keep(pid: &str, change: impl FnOnce(&mut Shelf)) {
    let _one = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let (Some(f), mut l) = (file(), all()) else { return };
    change(l.entry(pid.to_string()).or_default());
    let _ = serde_json::to_vec(&l).map(|b| crate::storage::atomic_write(&f, &b, false));
}

// ------------------------------------------------------------------ finding
/// The words of a chat that can answer with pictures.
fn chat_way(root: &str, sign: &str) -> Way {
    let f = Field::new;
    let must = |f: Field| Field { must: true, ..f };
    let form = json!({ "around": [{ "role": "user", "content": "$parts" }], "photo": { "type": "image_url", "image_url": { "url": "$url" } }, "text": { "type": "text", "text": "$text" } });
    Way { url: format!("{root}/chat/completions"), told: true, sign: sign.into(), fields: vec![must(f("model", Role::Model, 's')), must(f("messages", Role::Parts, 'l').form(form)), f("modalities", Role::Fixed, 'l').form(json!(["image", "text"])), f("image_config.aspect_ratio", Role::Ratio, 's'), f("image_config.image_size", Role::Tier, 's')], ..Default::default() }
}

/// The usual places, tried with a request that nobody can carry out: it costs nothing, and who refuses it is there. None = it
/// answers so to any address, also to one that nobody has: nothing can be told.
async fn probe(http: &reqwest::Client, root: &str, key: &str, sign: &str, video: bool) -> Option<Vec<Way>> {
    use futures_util::StreamExt;
    const PICTURES: [&str; 8] = ["images/generations", "images/edits", "images", "image/generations", "images/generate", "image/generate", "generate/image", "text-to-image"];
    const FILMS: [&str; 8] = ["videos", "videos/generations", "video/generations", "videos/generate", "video/generate", "video/submit", "generate/video", "text-to-video"];
    let mut l: Vec<String> = if video { FILMS } else { PICTURES }.iter().map(|p| format!("{root}/{p}")).collect();
    if let (true, Some(r)) = (video, root.strip_suffix("/v1")) { l.push(format!("{r}/v2/videos")); }
    let nobody = format!("{root}/images/nobody-has-this-name-0");
    l.push(nobody.clone());
    let found: Vec<Way> = futures_util::stream::iter(l).map(|url| async move {
        let r = door::signed(http.post(&url), sign, key).json(&json!({ "model": "-", "prompt": 0 })).timeout(Duration::from_secs(15)).send().await.ok()?;
        let (code, html) = (r.status().as_u16(), r.headers().get("content-type").and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("html")));
        let there = match code { 400 | 402 | 409 | 413 | 415 | 422 | 429 | 500 => !html, 401 | 403 | 404 => !html && r.text().await.is_ok_and(|t| t.to_lowercase().contains("model")), _ => false };
        there.then(|| Way { edits: url.contains("edit"), url, video, sign: sign.into(), ..Default::default() })
    }).buffered(4).filter_map(|w| async move { w }).collect().await;
    if found.last().is_some_and(|w| w.url == nobody) { return None; }
    Some(found)
}

/// Some have a place for each model, with its name in the address. There is one when the name of a model is answered and a name
/// that nobody has is not.
async fn probe_by_name(http: &reqwest::Client, root: &str, key: &str, sign: &str, video: bool, id: &str) -> Option<Way> {
    use futures_util::StreamExt;
    if id.is_empty() || id.contains([' ', '?', '#', '%']) || id.contains("..") { return None; }
    let there = |u: String| async move {
        let r = door::signed(http.post(&u), sign, key).json(&json!({ "model": "-", "prompt": 0 })).timeout(Duration::from_secs(15)).send().await.ok()?;
        Some(matches!(r.status().as_u16(), 400 | 402 | 409 | 415 | 422 | 429))
    };
    let kind = if video { "videos" } else { "images" };
    let l = ["{model}".to_string(), "v1/{model}".into(), "models/{model}".into(), format!("{kind}/{{model}}"), format!("{kind}/generations/{{model}}"), "inference/{model}".into(), "run/{model}".into(), "generate/{model}".into(), "predictions/{model}".into(), "models/{model}/predictions".into()].map(|p| format!("{root}/{p}"));
    let mut tries = futures_util::stream::iter(l).map(|u| async move { (there(u.replace("{model}", id)).await == Some(true) && there(u.replace("{model}", "nobody-has-this-name-0")).await == Some(false)).then_some(u) }).buffered(4);
    while let Some(x) = tries.next().await { if let Some(url) = x { return Some(Way { url, video, sign: sign.into(), ..Default::default() }); } }
    None
}

/// Dollars by size, where the list tells: {"duration_seconds_720p": "0.1"}, {"cents_per_video_output_second_480p": "2"}, {"per_image": {"1K": 0.04}}.
fn price_of(m: &Value, video: bool) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    for (way, v) in facts::inside(m) {
        let k = way.last().cloned().unwrap_or_default();
        let whole = way.join(" ");
        if !(whole.contains("pric") || whole.contains("cost")) || ["input", "token", "minimum", "withoutaudio", "discount", "cach", "prompt"].iter().any(|w| whole.contains(w)) { continue; }
        let Some(n) = v.as_f64().or_else(|| v.as_str()?.trim_start_matches('$').parse().ok()).filter(|n| *n > 0.0 && *n < 1000.0) else { continue };
        if !(if video { whole.contains("second") } else { whole.contains("image") && !whole.contains("second") }) { continue; }
        if !video && n < 5e-4 { continue; } // for a token, not for a picture
        let size = ["360p", "480p", "512", "720p", "768p", "1080p", "15k", "1k", "2k", "4k", "8k"].iter().find(|s| k.ends_with(*s) || k == **s).map(|s| if *s == "15k" { "1.5k" } else { s }).unwrap_or("");
        out.entry(size.to_string()).or_insert(if whole.contains("cent") { n / 100.0 } else { n });
    }
    out
}

/// The name for people: "OpenAI: GPT Image 2" → "GPT Image 2".
fn name_for(id: &str, m: &Value) -> String {
    let n = facts::name_of(m).filter(|n| n != id && n.len() < 60).unwrap_or_else(|| spell(id));
    n.split_once(": ").map(|x| x.1.to_string()).filter(|n| !n.is_empty()).unwrap_or(n)
}

/// Looks for everything a provider makes. `chat` = what was found of its models for the chat; `hard` = the user asked for it:
/// models that say nothing of themselves are offered too, when there is a place for pictures or films.
pub async fn stock(http: &reqwest::Client, base: &str, key: &str, chat: Option<&Look>, hard: bool) -> Result<Shelf, String> {
    let house = houses::of(http, base, key).await?;
    let mut s = Shelf { v: FINDER, at: chrono::Utc::now().timestamp(), base: base.into(), ways: house.ways, makers: house.makers, far: chat.is_some_and(|l| l.paper.is_some()), short: house.short };
    let Some(l) = chat else { return Ok(s) };
    let paper = match &l.paper { Some(p) => (**p).clone(), None => spec::find(http, &l.root, key, &l.sign).await.unwrap_or_default().of(base) };
    let mut lists = paper.lists.clone();
    for (p, video) in [("images/models", false), ("videos/models", true)] { let u = format!("{}/{p}", l.root); if !lists.iter().any(|x| x.1 == video) { lists.push((u, video)); } }
    let listed = futures_util::future::join_all(lists.into_iter().map(|(u, video)| async move { (video, spec::load(http, &u, key, &l.sign).await.map(|v| facts::list_of(&v)).unwrap_or_default()) })).await;
    let book = known::book(http, 24).await;
    let mut add = |id: &str, video: bool, m: &Value| {
        // drawings made of lines are not for the gallery; tools that work on a film or on a voice are not for a prompt
        let has = |k: &str, t: &dyn Fn(&Value) -> bool| facts::inside(m).iter().any(|(w, v)| w.iter().any(|x| x == k) && t(v));
        let wants = |v: &Value| v.as_array().is_some_and(|l| l.iter().any(|x| x == "audio" || x == "video"));
        if has("outputformat", &|v| v.as_array().is_some_and(|l| l.len() == 1 && l[0] == "svg")) || has("requiredinputmodalities", &wants) || ["upscale", "remove-background", "background-remov", "lipsync", "lip-sync", "faceswap", "face-swap", "esrgan"].iter().any(|w| id.to_lowercase().contains(w)) || lines_only(id) { return; }
        let mut new = Limits::of_model(m, video);
        if let Some(t) = book.as_ref().and_then(|b| b.twin(id, video)) { new = new.or(t); }
        let about: Vec<String> = facts::inside(m).iter().filter(|(w, _)| w.last().is_some_and(|k| k.contains("openapi") || k.contains("docsjson") || k.contains("schemaurl"))).filter_map(|(_, v)| v.as_str()).filter(|u| door::same_house(u, base)).map(String::from).collect();
        match s.makers.iter_mut().find(|x| x.id == id && x.video == video) {
            Some(x) => { x.limits = std::mem::take(&mut x.limits).or(&new); if x.price.is_empty() { x.price = price_of(m, video); } x.about.extend(about); }
            None => s.makers.push(Maker { id: id.into(), name: name_for(id, m), video, limits: new, price: price_of(m, video), about, ..Default::default() }),
        }
    };
    for (video, l) in &listed { for m in l { if let Some(id) = facts::id_of(m) { add(&id, *video, m); } } }
    for (id, video, m) in &l.raw { add(id, *video, m); }
    for (l, video) in [(&l.img, false), (&l.vid, true)] { for id in l { add(id, video, &Value::Null); } }
    let described = !paper.ways.is_empty();
    s.take(paper, &l.sign, book.as_deref());
    // nobody described them: the usual places
    let lost = |s: &Shelf, video: bool| s.makers.iter().any(|m| m.video == video && m.ways.is_empty() && m.about.is_empty()) && !s.ways.iter().any(|w| w.video == video);
    let mut wall = [false; 2];
    for video in [false, true] {
        if lost(&s, video) || hard && !described && !s.ways.iter().any(|w| w.video == video) {
            match probe(http, &l.root, key, &l.sign, video).await { Some(found) => s.ways.extend(found), None => wall[usize::from(video)] = true }
        }
    }
    for video in [false, true] {
        if !lost(&s, video) { continue; }
        let id = s.makers.iter().find(|m| m.video == video && m.ways.is_empty() && m.about.is_empty()).map(|m| m.id.clone()).unwrap_or_default();
        let found = probe_by_name(http, &l.root, key, &l.sign, video, &id).await;
        s.ways.extend(found);
    }
    // not there either: it is written in the guide
    if l.paper.is_none() && (lost(&s, false) || lost(&s, true) || hard && s.makers.is_empty() && s.ways.is_empty()) {
        let page = book.as_ref().and_then(|b| b.shops_at(base).first().map(|s| s.doc.clone())).filter(|d| !d.is_empty());
        s.take(guide::read(http, base, page.as_deref()).await, &l.sign, book.as_deref());
        s.far = true;
    }
    // it answers the same to everything: the likeliest place, and its refusals will tell
    for video in [false, true] {
        if wall[usize::from(video)] && lost(&s, video) { s.ways.push(Way { url: format!("{}/{}", l.root, if video { "videos/generations" } else { "images/generations" }), video, sign: l.sign.clone(), ..Default::default() }); }
    }
    for video in [false, true] {
        if hard && s.ways.iter().any(|w| w.video == video) && !s.makers.iter().any(|m| m.video == video) {
            for id in &l.unsure { s.makers.push(Maker { id: id.clone(), name: id.rsplit('/').next().unwrap_or(id).to_string(), video, ..Default::default() }); }
        }
    }
    if s.makers.iter().any(|m| !m.video && m.ways.is_empty() && m.about.is_empty()) && !s.ways.iter().any(|w| !w.video) { s.ways.push(chat_way(&l.root, &l.sign)); }
    // in the list, but nobody says how to ask for them, and they are in none of the usual places: they are not offered
    for video in [false, true] { if lost(&s, video) { s.makers.retain(|m| m.video != video || !m.ways.is_empty() || !m.about.is_empty()); } }
    Ok(s)
}

/// The name of a place that serves one model only: "/v1/flux-2-pro", "/v3/ideogram-v3/generate". "" = the address has none.
fn own_name(url: &str) -> String {
    const COMMON: [&str; 40] = ["api", "rest", "generate", "generations", "generation", "image", "images", "video", "videos", "create", "creations", "make", "run", "predict", "predictions", "inference", "text-to-image", "image-to-image", "text-to-video", "image-to-video", "text2image", "image2image", "text2video", "image2video", "generate-image", "generate-video", "edit", "edits", "submit", "async", "sync", "jobs", "tasks", "queue", "models", "model", "media", "beta", "public", "latest"];
    let path = url.split("://").last().and_then(|p| p.split_once('/')).map(|x| x.1).unwrap_or("");
    path.split(['/', '?']).filter(|p| { let l = p.to_lowercase().replace('_', "-"); !l.is_empty() && !COMMON.contains(&l.as_str()) && !l.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && r.len() < 9) }).collect::<Vec<_>>().join("/")
}

/// "x/text-to-image", "x/edit" and "x-image-to-image" are the same model, from words and from photos.
pub fn stem(id: &str) -> String {
    const SIDES: [&str; 8] = ["text-to-image", "image-to-image", "text-to-video", "image-to-video", "reference-to-video", "first-last-frame-to-video", "edit-image", "edit"];
    let parts: Vec<&str> = id.split('/').filter(|p| !SIDES.contains(&p.to_lowercase().replace('_', "-").as_str())).map(|p| {
        let l = p.to_lowercase().replace('_', "-");
        // "edit" at the end of a name can be another model: "qwen-image-edit"
        SIDES[..6].iter().find(|s| l.len() == p.len() && l.ends_with(&format!("-{s}"))).map(|s| &p[..p.len() - s.len() - 1]).unwrap_or(p)
    }).collect();
    if parts.is_empty() { id.to_string() } else { parts.join("/") }
}

/// A name to read from one for programs: "gpt_image_2_5_flare" → "GPT Image 2.5 Flare".
fn spell(id: &str) -> String {
    let id = stem(id);
    let parts: Vec<&str> = id.split('/').filter(|p| !p.is_empty()).collect();
    let last = parts.last().copied().unwrap_or(&id);
    // "seedream/5-lite": the end alone does not say who it is
    let whole = if parts.len() > 1 && (last.starts_with(|c: char| c.is_ascii_digit()) || last.chars().filter(|c| c.is_alphabetic()).count() < 3) { format!("{} {last}", parts[parts.len() - 2]) } else { last.to_string() };
    if whole.chars().any(|c| c.is_uppercase()) { return whole.replace('_', " "); }
    let mut out: Vec<String> = vec![];
    for w in whole.split(['-', '_', ' ']).filter(|w| !w.is_empty()) {
        let digit = |t: &str| t.len() == 1 && t.chars().all(|c| c.is_ascii_digit());
        if let Some(b) = out.last_mut().filter(|b| digit(w) && digit(b)) { *b = format!("{b}.{w}"); continue; }
        out.push(if ["gpt", "ai", "hd", "xl", "sdxl", "sd", "vl", "3d", "4k", "2k", "hq"].contains(&w) { w.to_uppercase() } else { let mut c = w.chars(); c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default() });
    }
    if out.is_empty() { whole } else { out.join(" ") }
}

/// Drawings made of lines are a file the gallery cannot show.
fn lines_only(id: &str) -> bool { let l = id.to_lowercase(); l.contains("vector") || l.contains("svg") }

impl Shelf {
    /// Who did not answer now is not gone: what was there stays.
    pub fn mend(&mut self, old: Vec<Maker>) {
        for m in old { if !self.makers.iter().any(|x| x.id == m.id && x.video == m.video) { self.makers.push(m); } }
    }

    /// Puts the places of a description where they belong: the ones of a model with that model, the others for everybody.
    fn take(&mut self, paper: Paper, sign: &str, book: Option<&known::Book>) {
        self.short |= paper.short;
        let sign = if sign.is_empty() { paper.sign.clone().unwrap_or_default() } else { sign.to_string() };
        let shown = |w: &Way| -> Vec<String> { w.fields.iter().find(|f| f.role == Role::Model).and_then(|f| f.form.as_array()).into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect() };
        let names_of = |w: &Way| -> Vec<String> { w.fields.iter().find(|f| f.role == Role::Model).map(|f| f.options.iter().filter_map(|o| o.as_str().map(String::from)).collect()).unwrap_or_default() };
        // what the address of the service has too says nothing of the model
        let home = self.base.trim_end_matches('/').to_string();
        let own_name = |w: &Way| own_name(&w.url.strip_prefix(&home).map(|p| format!("x://x{p}")).unwrap_or_else(|| w.url.clone()));
        let said = |w: &Way| w.url.contains("{model}") || w.fields.iter().any(|f| f.role == Role::Model);
        let mut ways: Vec<Way> = paper.ways.into_iter().map(|w| if w.sign.is_empty() { Way { sign: sign.clone(), ..w } } else { w }).collect();
        // from words first: the name of a model is the one of its first place
        ways.sort_by_key(|w| w.edits);
        let listed = [false, true].map(|v| self.makers.iter().any(|m| m.video == v));
        // forms with different models: each is for its own ones
        let apart = [false, true].map(|v| ways.iter().filter(|w| w.video == v).map(names_of).filter(|n| !n.is_empty()).collect::<std::collections::HashSet<_>>().len() > 1);
        // the same name after "generate/" and after "edit/" is one model too
        let first: std::collections::HashSet<(String, bool)> = ways.iter().filter(|w| !w.edits).map(|w| (own_name(w), w.video)).collect();
        for w in &ways {
            let (i, names) = (usize::from(w.video), names_of(w));
            // a word for the model and no name: good for all. The same when the service has its own list of them
            if said(w) && (names.is_empty() || listed[i] && names.len() > 1 && !apart[i]) {
                // the ones it names as an example are better than none
                for id in shown(w).into_iter().filter(|id| !listed[i] && names.is_empty() && !lines_only(id)) {
                    if !self.makers.iter().any(|m| m.video == w.video && m.id == id) { self.makers.push(Maker { name: spell(&id), limits: book.and_then(|b| b.twin(&id, w.video)).cloned().unwrap_or_default(), id, video: w.video, ..Default::default() }); }
                }
                if !self.ways.contains(w) { self.ways.push(w.clone()); }
                continue;
            }
            // no word for the model: the place is the model, unless the service lists its own (then it is a tool)
            if w.poor || !said(w) && listed[i] { continue; }
            let names = if said(w) { names } else {
                let own = own_name(w);
                let end = own.rsplit('/').next().unwrap_or("").to_string();
                vec![if w.edits && first.contains(&(end.clone(), w.video)) { end } else if own.is_empty() { door::house_name(&w.url) } else { own }]
            };
            for id in names.into_iter().filter(|id| !lines_only(id)).take(80) {
                let same = |m: &&mut Maker| m.video == w.video && (m.id.eq_ignore_ascii_case(&id) || !listed[i] && !m.ways.is_empty() && stem(&m.id).eq_ignore_ascii_case(&stem(&id)));
                match self.makers.iter_mut().find(same) {
                    Some(m) => if !m.ways.contains(w) { m.ways.push(w.clone()); },
                    None if listed[i] => {}
                    None => self.makers.push(Maker { name: spell(&if said(w) { id.clone() } else { id.replace('/', "-") }), limits: book.and_then(|b| b.twin(&id, w.video)).cloned().unwrap_or_default(), id, video: w.video, ways: vec![w.clone()], ..Default::default() }),
                }
            }
        }
        // the listed ones that no form names: at the same place, with the usual words
        for v in [false, true] {
            if self.ways.iter().any(|w| w.video == v) || !self.makers.iter().any(|m| m.video == v && m.ways.is_empty() && m.about.is_empty()) { continue; }
            if let Some(w) = ways.iter().find(|w| w.video == v && !w.edits && said(w)) { self.ways.push(Way { fields: vec![], told: false, poor: false, ..w.clone() }); }
        }
    }
}

/// Nobody talks at this address: does it make pictures or films? Its description says it, or its guide. Somebody is waiting:
/// not for long.
pub async fn alone(http: &reqwest::Client, base: &str, key: &str) -> Option<Look> {
    tokio::time::timeout(Duration::from_secs(30), only_makes(http, base, key)).await.ok().flatten()
}

async fn only_makes(http: &reqwest::Client, base: &str, key: &str) -> Option<Look> {
    let root = base.trim_end_matches('/').to_string();
    let mut paper = spec::find(http, &root, key, "").await.unwrap_or_default().of(base);
    if paper.ways.is_empty() {
        let book = known::book(http, 24).await;
        let page = book.as_ref().and_then(|b| b.shops_at(base).first().map(|s| s.doc.clone())).filter(|d| !d.is_empty());
        paper = guide::read(http, base, page.as_deref()).await;
    }
    let way = paper.ways.first()?.clone();
    // is the key good? A page only for who has one, or a request nobody can carry out
    let first = paper.sign.clone().unwrap_or_default();
    let said = match &paper.gate { Some(g) if !key.is_empty() => door::gate(http, g, &first, key).await, _ => None };
    let said = match said { Some(x) => Some(x), None if key.is_empty() => None, None => door::knock_at(http, &way.url.replace("{model}", "-"), &way.heads, &first, key).await };
    let (good, sign) = said.map(|(g, s)| (Some(g), s)).unwrap_or((None, first));
    Some(Look { root, sign, key: good, paper: Some(std::sync::Arc::new(paper)), ..Default::default() })
}

/// Reads the description of a model that has one of its own. True = something new was found.
pub async fn read_about(http: &reqwest::Client, m: &mut Maker, key: &str) -> bool {
    let before = m.ways.len();
    for u in std::mem::take(&mut m.about) {
        let Some(v) = spec::load(http, &u, key, &m.sign).await else { m.about.push(u); continue };
        // the description itself, or the answer that holds it
        let own: Vec<Value> = if spec::is_one(&v) { vec![v.clone()] } else { facts::list_of(&v).iter().chain([&v]).filter_map(|m| Some(m.get("openapi")?.clone()).filter(spec::is_one)).collect() };
        for o in &own { m.ways.extend(spec::read(o, &u, Some(m.video)).ways); }
        if own.is_empty() {
            // only the words of the request, and the model is in the address
            let o = &v["latest_version"]["openapi_schema"];
            let words = spec::words(&o["components"]["schemas"]["Input"], o, "input", m.video);
            if !words.is_empty() { m.ways.push(Way { url: format!("{u}/predictions"), video: m.video, edits: words.iter().any(|f| f.must && matches!(f.role, Role::Photo | Role::Photos)), told: true, fields: words, ..Default::default() }); }
        }
    }
    for w in &mut m.ways { if w.sign.is_empty() { w.sign = m.sign.clone(); } }
    m.ways.len() > before
}

// ------------------------------------------------------------------ asking
/// Who makes it, and with what is known of it.
#[derive(Clone, Default)]
pub struct Order { pub pid: String, pub provider: String, pub base: String, pub key: String, pub maker: Maker, pub ways: Vec<Way> }

/// How the work goes, for who is watching.
pub enum Step<'a> { Asking, Waiting(Option<f64>), Saving, /** A job goes on at the service: with this it can be found again */ Left(&'a Job, &'a str) }

pub struct Made { pub bytes: Vec<u8>, pub ext: &'static str, pub video: bool }

impl Order {
    /// The places to try for a wish, the likeliest first.
    fn places(&self, w: &Wish) -> Vec<Way> {
        let photos = !w.photos.is_empty();
        let mut l: Vec<Way> = if self.maker.ways.is_empty() { self.ways.iter() } else { self.maker.ways.iter() }.filter(|x| x.video == w.video).cloned().collect();
        let takes = |x: &Way| !x.told || x.fields.iter().any(|f| matches!(f.role, Role::Photo | Role::Photos | Role::Parts));
        l.retain(|x| if photos { x.edits || takes(x) } else { !x.edits });
        // first the one that worked, then for photos the ones made for them
        l.sort_by_key(|x| (x.url != self.maker.good, x.poor, photos && !x.edits && !x.told, photos && x.edits && !x.url.contains("edit")));
        l
    }
}

/// The dollars an answer says it cost.
fn cost_in(v: &Value) -> Option<f64> {
    facts::inside(v).iter().find_map(|(way, v)| {
        let k = way.last()?;
        let n = v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|n| *n > 0.0)?;
        if k.contains("costinusdticks") { return Some(n / 1e10); }
        (matches!(k.as_str(), "cost" | "costusd" | "costinusd" | "totalcost" | "pricecharged") && n < 1000.0).then_some(n)
    })
}

fn has(t: &str, l: &[&str]) -> bool { let t = t.to_lowercase(); l.iter().any(|w| t.contains(w)) }
/// Refused for what was asked, not for how.
fn against_rules(t: &str) -> bool { has(t, &["moderation", "content policy", "safety", "nsfw", "flagged", "prohibited", "content_filter", "content filter", "sensitive", "usage policies", "not allowed by our", "violat", "content_policy"]) }
fn no_model(t: &str) -> bool { has(t, &["model"]) && has(t, &["not found", "does not exist", "doesn't exist", "no such model", "unknown model", "invalid model", "not available", "not a valid model", "deprecated", "no endpoints", "end of life", "not support"]) }

/// Something went wrong at the service: said to the user in their words, with the ones of the service after.
fn told(name: &str, code: u16, body: &str) -> String {
    let why = refusal::sentence(body);
    let after = if why.is_empty() { String::new() } else { format!(" («{why}»)") };
    match code {
        _ if against_rules(body) => format!("{name} ha rifiutato la richiesta per le sue regole sui contenuti{after}."),
        401 | 403 => format!("{name} non ha accettato la chiave API, o la tua chiave non può usare questo modello{after}."),
        402 => format!("Crediti finiti su {name}{after}."),
        429 if has(body, &["credit", "balance", "billing", "payment"]) => format!("Crediti finiti su {name}{after}."),
        429 => format!("{name} dice che hai fatto troppe richieste: riprova più tardi{after}."),
        404 | 410 => format!("{name} non ha più questo modello{after}."),
        413 => format!("Le foto sono troppo grandi per {name}{after}."),
        500.. => format!("{name} ha un problema in questo momento: riprova tra poco{after}."),
        _ => format!("{name} non ha accettato la richiesta{after}."),
    }
}

async fn send(http: &reqwest::Client, way: &Way, url: &str, body: &Value, w: &Wish, pass: &Pass) -> Result<(u16, Vec<u8>), String> {
    let req = way.heads.iter().fold(door::signed(http.post(url), &pass.sign, &pass.key).timeout(Duration::from_secs(900)), |r, (k, v)| r.header(k, v));
    let req = if way.files {
        // a form with files: words as they are, photos as files
        let mut f = reqwest::multipart::Form::new();
        let all: Vec<&way::Photo> = w.photos.iter().chain(&w.last).chain(&w.mask).collect();
        for (k, v) in body.as_object().into_iter().flatten() {
            for v in v.as_array().map(|l| l.iter().collect::<Vec<_>>()).unwrap_or_else(|| vec![v]) {
                let Some(p) = all.iter().find(|p| Way::holds(v, p)) else { f = f.text(k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string())); continue };
                let bytes = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &p.b64).map_err(|_| "Una foto non si legge.".to_string())?;
                let part = reqwest::multipart::Part::bytes(bytes).file_name(format!("photo.{}", p.mime.rsplit('/').next().unwrap_or("png"))).mime_str(&p.mime).map_err(|e| e.to_string())?;
                f = f.part(k.clone(), part);
            }
        }
        req.multipart(f)
    } else { req.json(body) };
    let r = req.send().await.map_err(|e| if e.is_timeout() { "ci ha messo troppo".to_string() } else { "non risponde".to_string() })?;
    let code = r.status().as_u16();
    Ok((code, r.bytes().await.map_err(|_| "si è interrotto a metà".to_string())?.to_vec()))
}

/// Asks for a wish until somebody makes it: place after place, and at each place correcting the words after every refusal. A
/// refusal costs nothing; once a request is accepted it is never sent again. What was learned is kept.
pub async fn make(http: &reqwest::Client, o: &Order, w: &Wish, tell: &(dyn Fn(Step) + Send + Sync)) -> Result<(Vec<Made>, Option<f64>), String> {
    let name = &o.provider;
    // the answer that says most: a refused word counts more than an address with nobody
    let mut worst: Option<(u8, String)> = None;
    let mut say = |n: u8, t: String| if worst.as_ref().is_none_or(|x| x.0 < n) { worst = Some((n, t)); };
    for mut way in o.places(w) {
        way.poll = way.poll.replace("{model}", &o.maker.id);
        let mut known = o.maker.known.get(&way.url).cloned().unwrap_or_default();
        let (mut signs, mut again) = (door::Signs::from(&way.sign), 0);
        signs.next();
        let mut pass = Pass { house: o.base.clone(), key: o.key.clone(), sign: way.sign.clone() };
        // the key and the photos go to the house of the provider, whatever the description of a model says
        if !houses::same_service(&way.url, &o.base) { say(1, format!("{name} indica un indirizzo che non è suo: non mando niente lì.")); continue; }
        if way.poll.contains("://") && !houses::same_service(&way.poll, &o.base) { way.poll.clear(); }
        for _round in 0..14 {
            tell(Step::Asking);
            let words = way.words(w, &known);
            let body = way.write(&o.maker.id, w, &known);
            // refused after refusal the photo may have no word left: nothing is spent for a picture that does not look at it
            if w.photos.first().or(w.last.as_ref()).is_some_and(|p| !Way::holds(&body, p)) { say(6, format!("{name} non accetta foto con questo modello.")); break; }
            let url = way.url.replace("{model}", &o.maker.id);
            let (code, bytes) = send(http, &way, &url, &body, w, &pass).await.map_err(|e| format!("{name} {e}."))?;
            if (200..300).contains(&code) {
                let mut v = Value::Null;
                let files = if media::kind_of(&bytes).is_some_and(|k| k.1 == w.video) { vec![Found::Bytes(bytes)] } else {
                    v = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
                    let state = media::state_of(&v);
                    let now = media::results(&v, w.video);
                    match state {
                        State::Failed(why) => return Err(told(name, 400, &why)),
                        _ if !now.is_empty() && !matches!(state, State::Working(_)) => now,
                        _ => match media::job_in(&v, &way, &url) {
                            Some(job) => {
                                tell(Step::Left(&job, &pass.sign));
                                media::follow(http, &job, &pass, w.video, Duration::from_secs(if w.video { 3600 } else { 900 }), &|p| tell(Step::Waiting(p)), &|_| {}).await.map_err(|e| if against_rules(&e) || e.is_empty() { told(name, 400, &e) } else { format!("{name}: {e}") })?
                            }
                            None => { say(2, format!("{name} ha risposto senza {}: forse questo modello scrive soltanto.", if w.video { "un video" } else { "immagini" })); break; }
                        },
                    }
                };
                tell(Step::Saving);
                let mut out = vec![];
                let mut lost = String::new();
                for f in files {
                    let b = match f { Found::Bytes(b) => b, Found::Link(l) => match media::fetch(http, &l, &pass).await { Ok(b) => b, Err(e) => { lost = e; continue } } };
                    match media::kind_of(&b) { Some((ext, video)) if video == w.video => out.push(Made { bytes: b, ext, video }), _ => lost = "Il file ricevuto non è quello chiesto.".into() }
                }
                if out.is_empty() { return Err(lost); }
                let (url, sign) = (way.url.clone(), pass.sign.clone());
                keep(&o.pid, |s| {
                    let own = s.makers.iter_mut().find(|m| m.id == o.maker.id && m.video == o.maker.video);
                    if let Some(m) = own { m.good = url.clone(); if known != Lessons::default() { m.known.insert(url.clone(), known.clone()); } for x in m.ways.iter_mut().filter(|x| x.url == url) { x.sign = sign.clone(); } }
                    for x in s.ways.iter_mut().filter(|x| x.url == url) { x.sign = sign.clone(); }
                });
                return Ok((out, cost_in(&v)));
            }
            let text = String::from_utf8_lossy(&bytes).to_string();
            match code {
                // a key can be shown in more ways
                401 | 403 if !no_model(&text) && !against_rules(&text) => { signs.hear(&text); say(4, told(name, code, &text)); match signs.next() { Some(s) => { pass.sign = s; continue } None => break } }
                402 | 413 | 429 => return Err(told(name, code, &text)),
                404 | 405 | 410 | 501 => { say(if no_model(&text) { 3 } else { 1 }, told(name, 404, if text.contains('<') { "" } else { &text })); break; }
                400..=499 => {
                    if against_rules(&text) { return Err(told(name, code, &text)); }
                    say(5, told(name, code, &text));
                    let learned = refusal::learn(&mut known, &words, &body, &text);
                    if learned { continue; }
                    if no_model(&text) { break; }
                    match way.suspect(w, &known) { Some(x) => known.no.push(x), None => break }
                }
                // busy, or resting: the request was not taken
                502 | 503 | 529 if again < 2 => { again += 1; tokio::time::sleep(Duration::from_millis(if cfg!(test) { 10 } else { 3000 })).await; }
                _ => return Err(told(name, code, &text)),
            }
        }
    }
    Err(worst.map(|x| x.1).unwrap_or_else(|| if w.photos.is_empty() { format!("Non ho trovato come chiedere {} a {name}.", if w.video { "un video" } else { "un'immagine" }) } else { "Questo modello lavora solo da testo: non accetta foto.".into() }))
}

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("makers::media", |s| media::broken(s)),
        ("makers::guide", |s| guide::broken(s)),
        ("makers::spec", |s| { let v: Value = serde_json::from_str(s).unwrap_or(Value::String(s.into())); spec::read(&v, "https://x.dev/openapi.json", None); let p = spec::read(&json!({ "openapi": "3", "components": { "securitySchemes": { "a": { "type": "apiKey", "in": "header", "name": s, "description": s } } }, "paths": { s: { "parameters": [{ "in": "header", "required": true, "name": s, "schema": { "const": s } }], "get": { "parameters": [{ "in": "query", "name": s }] }, "post": { "summary": s, "requestBody": { "content": { "application/json": { "schema": v } } } } } } }), "https://x.dev", Some(true)); Shelf::default().take(p, "", None); own_name(s); price_of(&v, true); cost_in(&v); Limits::of_model(&v, true); }),
        ("makers::refusal", |s| { let (w, mut l) = (Way::default(), Lessons::default()); let wish = Wish { prompt: s.into(), ratio: "16:9".into(), tier: "1K".into(), seconds: 5, ..Default::default() }; for _ in 0..3 { let words = w.words(&wish, &l); refusal::learn(&mut l, &words, &json!({ "size": s }), s); w.write("m", &wish, &l); } refusal::sentence(s); told("x", 400, s); }),
    ]
}
