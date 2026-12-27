//! Some services keep pictures and videos at another address than their chat, and their chat does not tell. Here is only where
//! to look: what is there, and with which words, is read by the app as for any other service.

use super::spec;
use super::way::{Field, Role, Way};
use super::{stem, Maker};
use crate::providers::{door, facts};
use futures_util::StreamExt;
use serde_json::{json, Value};

#[derive(Default)]
pub struct House {
    /// Good for all its models
    pub ways: Vec<Way>,
    pub makers: Vec<Maker>,
    /// Something did not answer: there may be more
    pub short: bool,
}

fn is(base: &str, end: &str) -> bool { door::host(base).is_some_and(|h| h == end || h.ends_with(&format!(".{end}"))) }

/// Services that make pictures and videos and nothing else: they have no models for the chat.
pub fn only_media(base: &str) -> bool { ["fal.run", "fal.ai", "replicate.com"].iter().any(|e| is(base, e)) }

/// Is this address of the service itself? Only there its key can go, and what is made with it. fal.ai has two houses: the one
/// with the list of its models, and the one where they work.
pub fn same_service(at: &str, base: &str) -> bool {
    let fal = |u: &str| is(u, "fal.run") || is(u, "fal.ai");
    door::same_house(at, base) || at.starts_with("https://") && fal(at) && fal(base)
}

pub async fn of(http: &reqwest::Client, base: &str, key: &str) -> Result<House, String> {
    match () {
        _ if is(base, "googleapis.com") => Ok(google(base)),
        _ if is(base, "nvidia.com") => Ok(nvidia(http, key).await),
        _ if is(base, "fal.run") || is(base, "fal.ai") => fal(http, key).await,
        _ if is(base, "replicate.com") => replicate(http, key).await,
        _ => Ok(House::default()),
    }
}

/// One address for pictures and films, with text and photos in a list.
fn google(base: &str) -> House {
    let house = url::Url::parse(base).map(|u| u.origin().ascii_serialization()).unwrap_or_default();
    let f = Field::new;
    let must = |f: Field| Field { must: true, ..f };
    let parts = json!({ "around": "$parts", "photo": { "type": "image", "data": "$b64", "mime_type": "$mime" }, "text": { "type": "text", "text": "$text" } });
    let way = |video: bool, mut l: Vec<Field>| {
        let mut fields = vec![must(f("model", Role::Model, 's')), must(f("input", Role::Parts, 'l').form(parts.clone())), must(f("response_format.type", Role::Fixed, 's').form(json!(if video { "video" } else { "image" }))), f("response_format.aspect_ratio", Role::Ratio, 's')];
        fields.append(&mut l);
        Way { url: format!("{house}/v1beta/interactions"), video, told: true, fields, sign: "x-goog-api-key".into(), ..Default::default() }
    };
    House { ways: vec![way(false, vec![f("response_format.image_size", Role::Tier, 's')]),
        way(true, vec![Field { options: ["360p", "720p", "1080p", "4k"].map(|t| json!(t)).to_vec(), ..f("response_format.resolution", Role::Tier, 's') }, Field { min: Some(3.0), max: Some(15.0), form: json!("$ns"), ..f("response_format.duration", Role::Seconds, 's') }])], ..Default::default() }
}

/// The guide has a page for each model, with the description of its address. The ones that answer are there; the others are gone.
async fn nvidia(http: &reqwest::Client, key: &str) -> House {
    let page = |u: String| async move { door::patient(http.get(u).timeout(std::time::Duration::from_secs(20))).await?.error_for_status().ok()?.text().await.ok() };
    let Some(guide) = page("https://docs.api.nvidia.com/nim/reference/visual-models-apis.md".into()).await else { return House { short: true, ..Default::default() } };
    let missed = std::sync::atomic::AtomicBool::new(false);
    let lost = &missed;
    let mut links: Vec<String> = guide.split(['(', ')', ' ']).filter(|t| t.starts_with("https://docs.api.nvidia.com/") && t.ends_with("-infer")).map(|t| format!("{t}.md")).collect();
    links.sort();
    links.dedup();
    let found: Vec<Way> = futures_util::stream::iter(links).map(|u| async move {
        let Some(text) = page(u).await else { lost.store(true, std::sync::atomic::Ordering::Relaxed); return None };
        if text.contains("\"glb\"") { return None; } // solid shapes, not pictures
        let ways: Vec<Way> = spec::blocks(&text).iter().flat_map(|v| { let at = v["servers"][0]["url"].as_str().unwrap_or(""); spec::read(v, at, None).ways.into_iter().chain(spec::read(v, at, Some(false)).ways) }).filter(|w| w.url.starts_with("https://") && w.url.contains("/genai/")).collect();
        let w = ways.into_iter().next()?;
        let video = w.url.contains("video");
        // the guide is not always exact: "flux.3-…" is "flux-3-…"
        let (head, name) = w.url.rsplit_once('/')?;
        for url in [w.url.clone(), format!("{head}/{}", name.replace('.', "-"))] {
            // it is in the guide: only a clear "nobody here" takes it away
            let r = door::patient(door::signed(http.post(&url), "", key).json(&json!({ "prompt": 0 })).timeout(std::time::Duration::from_secs(15))).await;
            if r.is_none_or(|r| ![404, 405, 410].contains(&r.status().as_u16())) { return Some(Way { url, video, ..w }); }
        }
        None
    }).buffered(5).filter_map(|w| async move { w }).collect().await;
    let makers = found.into_iter().map(|w| { let id = w.url.split("/genai/").nth(1).unwrap_or("").to_string(); Maker { name: super::spell(&id), id, video: w.video, ways: vec![w], ..Default::default() } }).collect();
    House { ways: vec![], makers, short: missed.into_inner() }
}

async fn fal(http: &reqwest::Client, key: &str) -> Result<House, String> {
    let api = "https://api.fal.ai/v1/models";
    if !key.is_empty() {
        let r = door::signed(http.get(format!("{api}/pricing?endpoint_id=fal-ai/flux/schnell")), "key", key).timeout(std::time::Duration::from_secs(20)).send().await;
        if r.is_ok_and(|r| matches!(r.status().as_u16(), 401 | 403)) { return Err("fal.ai non ha accettato la chiave API: controlla di averla copiata tutta.".into()); }
    }
    let lists = futures_util::future::join_all(["text-to-image", "image-to-image", "text-to-video", "image-to-video"].map(|c| async move { (c, spec::load(http, &format!("{api}?category={c}&status=active&limit=100&sort=relevant"), "", "").await.unwrap_or_default()) })).await;
    let mut makers: Vec<Maker> = vec![];
    for (c, v) in lists {
        let video = c.ends_with("video");
        for m in facts::list_of(&v) {
            let Some(id) = facts::id_of(&m) else { continue };
            let name = stem(&id);
            // tools that work on a photo (cut out, enlarge, read) are not for a prompt
            if c == "image-to-image" && !["edit", "kontext", "image-to-image", "fill", "inpaint"].iter().any(|w| id.contains(w)) || c == "image-to-video" && !id.contains("image-to-video") { continue; }
            match makers.iter_mut().find(|m| m.id == name && m.video == video) {
                Some(m) => m.about[0].push_str(&format!("&endpoint_id={id}")), // both descriptions with one request
                None => makers.push(Maker { id: name, name: facts::name_of(&m).unwrap_or_else(|| id.clone()), video, about: vec![format!("{api}?expand=openapi-3.0&endpoint_id={id}")], sign: "key".into(), ..Default::default() }),
            }
        }
    }
    if makers.is_empty() { return Err("L'elenco dei modelli di fal.ai non si è aperto: riprova tra poco.".into()); }
    Ok(House { makers, ..Default::default() })
}

async fn replicate(http: &reqwest::Client, key: &str) -> Result<House, String> {
    let api = "https://api.replicate.com/v1";
    let ask = |c: &'static str| async move {
        let r = door::signed(http.get(format!("{api}/collections/{c}")), "", key).timeout(std::time::Duration::from_secs(40)).send().await.map_err(|_| 0u16)?;
        if !r.status().is_success() { return Err(r.status().as_u16()); }
        r.json::<Value>().await.map(|v| (c.contains("video"), v)).map_err(|_| 0)
    };
    let mut makers: Vec<Maker> = vec![];
    for l in futures_util::future::join_all(["text-to-image", "image-editing", "text-to-video", "image-to-video"].map(ask)).await {
        let (video, v) = match l { Ok(x) => x, Err(401 | 403) => return Err("Replicate non ha accettato la chiave API: controlla di averla copiata tutta.".into()), Err(_) => continue };
        for m in v["models"].as_array().into_iter().flatten() {
            let (Some(owner), Some(name)) = (m["owner"].as_str(), m["name"].as_str()) else { continue };
            let id = format!("{owner}/{name}");
            if !makers.iter().any(|m| m.id == id && m.video == video) { makers.push(Maker { id: id.clone(), name: super::spell(name), video, about: vec![format!("{api}/models/{id}")], ..Default::default() }); }
        }
    }
    if makers.is_empty() { return Err("L'elenco dei modelli di Replicate non si è aperto: riprova tra poco.".into()); }
    Ok(House { makers, ..Default::default() })
}

#[cfg(test)]
mod tests {
    use super::super::way::{Lessons, Photo, Wish};
    use super::*;

    #[test]
    fn google_wants_text_and_photos_together() {
        let h = google("https://generativelanguage.googleapis.com/v1beta/openai");
        let photo = Photo { mime: "image/jpeg".into(), b64: "QQ==".into() };
        let w = Wish { prompt: "un gatto".into(), ratio: "16:9".into(), tier: "2K".into(), photos: vec![photo.clone()], ..Default::default() };
        assert_eq!(h.ways[0].write("gemini-nano-banana-3", &w, &Lessons::default()), json!({ "model": "gemini-nano-banana-3", "input": [{ "type": "image", "data": "QQ==", "mime_type": "image/jpeg" }, { "type": "text", "text": "un gatto" }], "response_format": { "type": "image", "aspect_ratio": "16:9", "image_size": "2K" } }));
        let w = Wish { video: true, prompt: "un gatto".into(), ratio: "9:16".into(), tier: "4K".into(), seconds: 20, ..Default::default() };
        assert_eq!(h.ways[1].write("gemini-omni-1.2-flash", &w, &Lessons::default()), json!({ "model": "gemini-omni-1.2-flash", "input": [{ "type": "text", "text": "un gatto" }], "response_format": { "type": "video", "aspect_ratio": "9:16", "resolution": "4k", "duration": "15s" } }));
        assert!(same_service("https://queue.fal.run/x", "https://fal.ai") && same_service("https://api.x.dev/a", "https://x.dev") && !same_service("http://queue.fal.run/x", "https://fal.ai"));
        for bad in ["https://fal.run.evil.com/x", "https://evilfal.run", "https://evil.com/fal.run", "https://fal.run@evil.com/", "https://replicate.com.evil.dev", ""] { assert!(!same_service(bad, "https://fal.run") && !same_service(bad, "https://api.replicate.com"), "{bad}"); }
        assert!(only_media("https://fal.run") && !only_media("https://openrouter.ai/api") && !only_media("https://nonfal.run"));
        assert_eq!([stem("kling/v4/text-to-video"), stem("fal-ai/ltx-2.3/image-to-video/fast"), stem("google/nano-banana-3/edit")], ["kling/v4", "fal-ai/ltx-2.3/fast", "google/nano-banana-3"]);
    }
}
