//! The guide of a service, read by the app when the service itself does not describe how it is asked. Most guides have a
//! description for programs (OpenAPI), whole or a piece in each page, and an index of their pages for who is not a person
//! (`llms.txt`). The key never goes there: a guide is for everybody.

use super::spec::{self, Paper};
use super::way::Way;
use crate::providers::door;
use futures_util::StreamExt;
use std::time::Duration;

/// Pages read of one guide, at most.
const PAGES: usize = 140;

/// Where a guide can be, the likeliest first. `known` = where the public catalogue says it is.
fn homes(base: &str, known: Option<&str>) -> Vec<String> {
    let (Some(host), Ok(u)) = (door::host(base), url::Url::parse(base)) else { return vec![] };
    let origin = u.origin().ascii_serialization();
    let mut l: Vec<String> = known.into_iter().filter(|k| k.starts_with("https://")).flat_map(|k| {
        // the page of the catalogue, and the ones above it
        let k = k.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').to_string();
        let mut up: Vec<String> = std::iter::successors(Some(k), |k| k.rsplit_once('/').map(|x| x.0.to_string()).filter(|x| x.len() > "https://".len())).take(5).collect();
        up.reverse();
        up
    }).collect();
    if !host.contains('.') || host.parse::<std::net::IpAddr>().is_ok() || host.ends_with(".local") { let here = base.trim_end_matches('/').to_string(); l.extend([format!("{here}/docs"), here, format!("{origin}/docs"), origin]); }
    else {
        let house = door::house(&host).unwrap_or_else(|| host.clone());
        // "api.dev.x.com" → "dev.x.com", then "x.com"
        let near = if host.len() > house.len() { host.split_once('.').map(|x| x.1.to_string()).unwrap_or_else(|| house.clone()) } else { house.clone() };
        for h in [&near, &house] { for w in ["docs", "developer", "developers"] { l.push(format!("https://{w}.{h}")); } }
        l.extend([format!("{origin}/docs"), format!("https://{house}/docs"), format!("https://platform.{house}"), format!("https://{house}")]);
    }
    let mut seen = std::collections::HashSet::new();
    l.retain(|x| x.contains("://") && seen.insert(x.clone()));
    l
}

/// The links of an index: (what is written about it, address).
fn links(index: &str, home: &str) -> Vec<(String, String)> {
    let base = url::Url::parse(&format!("{}/", home.trim_end_matches('/'))).ok();
    index.lines().filter_map(|l| {
        let a = l.find("](")?;
        let title = l[..a].rsplit('[').next().unwrap_or("");
        let rest = &l[a + 2..];
        let u = rest[..rest.find(')')?].split_whitespace().next()?;
        let u = base.as_ref().and_then(|b| b.join(u).ok()).map(String::from)?;
        // a menu before the link ("Image Models > Flux") is about it too
        Some((format!("{} {title} {}", l[..a].split('[').next().unwrap_or(""), rest.split_once(')').map(|x| x.1).unwrap_or("").chars().take(160).collect::<String>()).to_lowercase(), u))
    }).collect()
}

/// Is this page about making pictures or films from words?
fn about_it(words: &str, address: &str) -> bool {
    let name = address.rsplit("://").next().unwrap_or("").split_once('/').map(|x| x.1).unwrap_or("").to_lowercase();
    let has = |t: &str, l: &[&str]| l.iter().any(|w| t.contains(w));
    has(&format!("{words} {name}"), &["image", "video", "picture", "text-to-", "photo", "generation"])
        && !has(&name, &["callback", "webhook", "upscal", "remove", "background", "audio", "speech", "voice", "music", "lip", "avatar", "chat", "changelog", "release", "pricing", "error", "3d", "mesh", "quickstart", "introduction", "blog", "legal", "sdk", "tutorial", "example", "cookbook", "embedding", "transcri", "caption", "vision", "understanding", "training", "fine-tun", "finetun", "rate-limit", "billing", "python", "javascript", "text-generation", "list", "delete", "cancel", "faq", "comparison"])
}

/// Is this page about how to see whether a job is done?
fn about_jobs(words: &str, address: &str) -> bool {
    let name = address.rsplit("://").next().unwrap_or("").split_once('/').map(|x| x.1).unwrap_or("").to_lowercase().replace('_', "-");
    let has = |t: &str, l: &[&str]| l.iter().any(|w| t.contains(w));
    has(&format!("{words} {name}"), &["task detail", "task-detail", "get-task", "task status", "task-status", "query task", "query-task", "task result", "task-result", "get-result", "get result", "job status", "job-status", "poll", "retrieve", "get-generation", "get a generation", "get-prediction", "record-info", "get-video", "get-image", "video-status", "image-status"])
        && !has(&name, &["chat", "audio", "speech", "voice", "music", "embedding", "batch", "file", "webhook", "callback", "credit", "fine-tun", "finetun", "error", "model"])
}

/// Only pages of the same guide or of the service, and never a device of the user's network.
fn safe(u: &str, home: &str, base: &str) -> bool {
    let own = door::host(u) == door::host(home) || door::same_house(u, base);
    own && (u.starts_with("https://") && crate::guard::home_network(u).is_none() || door::host(u) == door::host(base))
}

/// Some indexes only write where things are asked: "POST https://api.x.dev/v2/stable-image/generate/ultra — 8 credits".
fn asked_in(index: &str, base: &str) -> Vec<Way> {
    let files = index.to_lowercase().contains("multipart");
    let mut seen = std::collections::HashSet::new();
    index.lines().filter_map(|l| {
        let u = l.split_once("POST ")?.1.trim_start_matches(['`', '*', ' ']).split(|c: char| c.is_whitespace() || matches!(c, '`' | ')' | '"' | ',' | '*')).next()?.trim_end_matches('/').to_string();
        let path = u.strip_prefix("https://")?.split_once('/')?.1.to_lowercase();
        let (film, drawn) = (path.contains("video"), path.contains("image"));
        ((film || drawn) && !path.contains(['{', ':', '<']) && !spec::another_trade(&path) && door::same_house(&u, base) && seen.insert(u.clone())).then(|| Way { video: film, edits: path.contains("edit"), files, url: u, ..Default::default() })
    }).take(40).collect()
}

/// Everything the guide of a service says of pictures and films. Empty = nothing that a program can read.
pub async fn read(http: &reqwest::Client, base: &str, known: Option<&str>) -> Paper {
    tokio::time::timeout(Duration::from_secs(45), search(http, base, known)).await.unwrap_or_else(|_| Paper { short: true, ..Default::default() })
}

/// A page of the guide. A guide asked for many pages may want a breath. Err = it is there, but it does not answer now.
async fn page(http: &reqwest::Client, u: &str) -> Result<Option<String>, ()> {
    let r = door::patient(http.get(u).timeout(Duration::from_secs(10))).await.ok_or(())?;
    if matches!(r.status().as_u16(), 429 | 500..) { return Err(()); }
    if !r.status().is_success() || r.content_length().is_some_and(|n| n > 4_000_000) || r.headers().get("content-type").and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("html")) { return Ok(None); }
    Ok(r.text().await.ok().filter(|t| t.len() < 4_000_000))
}

async fn search(http: &reqwest::Client, base: &str, known: Option<&str>) -> Paper {
    // the places where somebody answers, and quickly; the index of each one, when there is
    let there: Vec<(String, Option<String>)> = futures_util::stream::iter(homes(base, known)).map(|h| async move {
        let r = tokio::time::timeout(Duration::from_secs(7), http.get(format!("{h}/llms.txt")).timeout(Duration::from_secs(20)).send()).await.ok()?.ok()?;
        let index = if r.status().is_success() && !r.headers().get("content-type").and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("html")) && r.content_length().is_none_or(|n| n < 4_000_000) { r.text().await.ok().filter(|t| t.len() < 4_000_000) } else { None };
        Some((h, index))
    }).buffered(12).filter_map(|x| async move { x }).collect().await;
    // a description of everything
    let whole: Vec<String> = there.iter().flat_map(|(h, _)| ["openapi.json", "openapi.yaml", "api-reference/openapi.json"].map(|f| format!("{h}/{f}"))).collect();
    let indexes: Vec<(String, String)> = there.into_iter().filter_map(|(h, t)| Some((h, t?))).collect();
    let mut told: Vec<String> = indexes.iter().flat_map(|(h, t)| links(t, h).into_iter().map(|x| x.1).filter(|u| { let l = u.to_lowercase(); (l.contains("openapi") || l.contains("swagger")) && l.split('?').next().is_some_and(|p| [".json", ".yaml", ".yml"].iter().any(|e| p.ends_with(e))) && safe(u, h, base) }).take(4).collect::<Vec<_>>()).collect();
    told.extend(whole);
    if let Some(p) = spec::first(http, told, "", "", base).await.filter(|p| !p.ways.is_empty()) { return p; }
    // a piece in each page: the ones that speak of requests come first
    for (home, index) in indexes {
        let mut l: Vec<String> = links(&index, &home).into_iter().filter(|(w, u)| about_it(w, u) && safe(u, &home, base)).map(|x| x.1).collect();
        l.sort_by_key(|u| (!["image", "video"].iter().any(|w| u.to_lowercase().contains(w)), !["api-reference", "/reference", "/api/", "/api-"].iter().any(|w| u.contains(w))));
        let mut seen = std::collections::HashSet::new();
        l.retain(|u| seen.insert(u.clone()));
        l.truncate(PAGES);
        let jobs: Vec<String> = links(&index, &home).into_iter().filter(|(w, u)| about_jobs(w, u) && safe(u, &home, base)).map(|x| x.1).filter(|u| seen.insert(u.clone())).take(12).collect();
        l.extend(jobs);
        let pages: Vec<Vec<Paper>> = futures_util::stream::iter(l).map(|u| async move {
            let page = if u.ends_with(".md") { u.clone() } else { format!("{}.md", u.trim_end_matches('/')) };
            let t = match self::page(http, &page).await { Ok(Some(t)) => t, Ok(None) => return vec![], Err(()) => return vec![Paper { short: true, ..Default::default() }] };
            let mut out = vec![];
            for v in spec::blocks(&t) { out.push(spec::study(v, page.clone(), base).await); }
            out
        }).buffered(10).collect().await;
        let mut all = Paper { ways: asked_in(&index, base), ..Default::default() };
        for p in pages.into_iter().flatten() { all.add(p); }
        if !all.ways.is_empty() { return all.joined(); }
    }
    Paper::default()
}

/// For the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn broken(s: &str) {
    for (w, u) in links(s, "https://docs.x.dev") { about_it(&w, &u); about_jobs(&w, &u); safe(&u, "https://docs.x.dev", "https://api.x.dev"); }
    links(&format!("- [{s}]({s}): {s}"), s);
    homes(s, Some(s));
    asked_in(&format!("- POST https://api.x.dev/image/{s} {s}"), "https://api.x.dev");
    spec::blocks(&format!("```yaml\nopenapi: 3\n{s}\n```"));
    spec::parse(format!("openapi: 3.0.0\npaths:\n  {s}").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guide_is_looked_for_near_the_service() {
        let l = homes("https://api.dev.fiamma.com/v1", Some("https://learn.fiamma.com/start?x=1"));
        assert_eq!(l[..4], ["https://learn.fiamma.com", "https://learn.fiamma.com/start", "https://docs.dev.fiamma.com", "https://developer.dev.fiamma.com"]);
        assert!(l.contains(&"https://docs.fiamma.com".to_string()) && l.contains(&"https://fiamma.com/docs".to_string()));
        assert_eq!(homes("http://192.168.1.20:8080/ai", None), ["http://192.168.1.20:8080/ai/docs", "http://192.168.1.20:8080/ai", "http://192.168.1.20:8080/docs", "http://192.168.1.20:8080"]);
        let index = "# Fiamma\n- [Create image](https://docs.fiamma.com/api-reference/images.md): Draws from words\n- Video Models > Onda [Onda 2](/onda/text-to-video.md)\n- [Chat with images](/api-reference/chat.md)\n- [Image callbacks](/image-callbacks.md)\n- [Terms](/terms.md)\n- [Photo router](http://192.168.1.1/image.md)";
        let l: Vec<String> = links(index, "https://docs.fiamma.com").into_iter().filter(|(w, u)| about_it(w, u) && safe(u, "https://docs.fiamma.com", "https://api.fiamma.com")).map(|x| x.1).collect();
        assert_eq!(l, ["https://docs.fiamma.com/api-reference/images.md", "https://docs.fiamma.com/onda/text-to-video.md"]);
        let l = asked_in("Multipart form POST.\n- POST https://api.fiamma.com/v2/image/generate/ultra — 8 credits\n- `POST https://api.fiamma.com/v2/image/upscale/fast`\n- POST https://api.fiamma.com/v2/audio/song\n- POST https://evil.dev/image/x", "https://api.fiamma.com");
        assert_eq!(l.iter().map(|w| (w.url.as_str(), w.files, w.told)).collect::<Vec<_>>(), [("https://api.fiamma.com/v2/image/generate/ultra", true, false)]);
    }
    /// What a guide says, from a page saved on this computer: `PAGINA=<file.md> BASE=<address> cargo test --lib real_guide -- --ignored --nocapture`
    #[ignore]
    #[tokio::test]
    async fn real_guide() {
        let base = std::env::var("BASE").unwrap();
        for f in std::env::var("PAGINA").unwrap_or_default().split(',').filter(|f| !f.is_empty()) {
            let t = std::fs::read_to_string(f).unwrap();
            println!("{f}: {} descrizioni", spec::blocks(&t).len());
            for v in spec::blocks(&t) { let p = spec::study(v, "https://docs.x.dev/p.md".into(), &base).await; println!("{:?}", p.ways); }
            if let Some(i) = t.find("```yaml") { let b = &t[i + 8..]; let b = &b[..b.find("\n```").unwrap_or(b.len())]; println!("{:?}", serde_saphyr::from_str::<serde_json::Value>(b).map(|v| v.to_string().len()).map_err(|e| e.to_string().chars().take(400).collect::<String>())); }
        }
        if std::env::var("PAGINA").is_ok() { return; }
        let http = super::super::media::web();
        println!("case {:?}", homes(&base, None));
        for h in homes(&base, None) {
            let Ok(Some(t)) = page(&http, &format!("{h}/llms.txt")).await else { continue };
            let l = links(&t, &h);
            println!("{h}: {} legami, {} adatti: {:?}", l.len(), l.iter().filter(|(w, u)| about_it(w, u) && safe(u, &h, &base)).count(), l.iter().filter(|(w, u)| about_it(w, u)).map(|x| &x.1).take(5).collect::<Vec<_>>());
        }
        let p = read(&http, &base, None).await;
        println!("{} modi, {} elenchi, chiave {:?}", p.ways.len(), p.lists.len(), p.sign);
    }
}
