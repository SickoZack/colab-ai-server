//! The result of a request: found in the answer wherever the service put it, or at the end of a job that is followed until it
//! is ready. No service is expected to use a certain word: a file is told by its first bytes, a job by its state.

use super::way::Way;
use crate::providers::{door, facts::{inside, plain}};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::Value;
use std::time::Duration;

/// The heaviest file taken from a service.
const MOST: usize = 400 * 1024 * 1024;

/// What a file is, from its first bytes: its ending, and whether it is a video.
pub fn kind_of(b: &[u8]) -> Option<(&'static str, bool)> {
    let at = |i: usize, w: &[u8]| b.get(i..i + w.len()) == Some(w);
    match () {
        _ if at(0, b"\x89PNG") => Some(("png", false)),
        _ if at(0, b"\xff\xd8\xff") => Some(("jpg", false)),
        _ if at(0, b"GIF8") => Some(("gif", false)),
        _ if at(0, b"RIFF") && at(8, b"WEBP") => Some(("webp", false)),
        _ if at(4, b"ftyp") => match b.get(8..12)? { b"avif" | b"avis" | b"heic" | b"mif1" => Some(("avif", false)), b"qt  " => Some(("mov", true)), _ => Some(("mp4", true)) },
        _ if at(0, b"\x1a\x45\xdf\xa3") => Some(("webm", true)),
        _ => None,
    }
}

/// Width and height, read from the file itself.
pub fn sides(b: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?));
    let le2 = |i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as u32);
    match kind_of(b)?.0 {
        "png" => Some((be(16)?, be(20)?)),
        "gif" => Some((le2(6)?, le2(8)?)),
        "webp" => match b.get(12..16)? {
            b"VP8 " => Some((le2(26)? & 0x3fff, le2(28)? & 0x3fff)),
            b"VP8L" => { let n = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?); Some(((n & 0x3fff) + 1, (n >> 14 & 0x3fff) + 1)) }
            _ => { let n = |i: usize| b.get(i..i + 3).map(|x| x[0] as u32 | (x[1] as u32) << 8 | (x[2] as u32) << 16); Some((n(24)? + 1, n(27)? + 1)) }
        },
        "jpg" => {
            let mut i = 2;
            loop {
                let (mark, size) = (*b.get(i + 1)?, u16::from_be_bytes(b.get(i + 2..i + 4)?.try_into().ok()?) as usize);
                if *b.get(i)? != 0xff { return None; }
                if (0xc0..=0xcf).contains(&mark) && ![0xc4, 0xc8, 0xcc].contains(&mark) { let n = |k: usize| Some(u16::from_be_bytes(b.get(k..k + 2)?.try_into().ok()?) as u32); return Some((n(i + 7)?, n(i + 5)?)); }
                i += 2 + size.max(2);
            }
        }
        "mp4" | "mov" => {
            // the largest track: the size is at the end of its header
            let mut best = None;
            for i in found(b, b"tkhd") {
                let end = i + (be(i.checked_sub(4)?)? as usize).saturating_sub(4);
                if let (Some(w), Some(h)) = (be(end.wrapping_sub(8)), be(end.wrapping_sub(4))) { let (w, h) = (w >> 16, h >> 16); if w > 0 && h > 0 && best.is_none_or(|(a, b): (u32, u32)| a * b < w * h) { best = Some((w, h)); } }
            }
            best
        }
        _ => None,
    }
}

fn found<'a>(b: &'a [u8], word: &'a [u8; 4]) -> impl Iterator<Item = usize> + 'a {
    // the headers of a film are at its beginning or at its end
    let (n, near) = (b.len(), 2_000_000);
    (0..n.saturating_sub(4)).filter(move |i| *i < near || n - i < near).filter(move |i| &b[*i..i + 4] == word).take(12)
}

/// How long a film is, in seconds.
pub fn length(b: &[u8]) -> Option<f64> {
    if !matches!(kind_of(b)?.0, "mp4" | "mov") { return None; }
    let i = found(b, b"mvhd").next()? + 4;
    let be = |i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as f64);
    let (scale, time) = if *b.get(i)? == 1 { (be(i + 20)?, be(i + 24)? * 4294967296.0 + be(i + 28)?) } else { (be(i + 12)?, be(i + 16)?) };
    (scale > 0.0).then(|| time / scale).filter(|s| *s > 0.0 && *s < 36000.0)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Found { Bytes(Vec<u8>), Link(String) }

fn ending(link: &str) -> Option<bool> {
    let path = link.split(['?', '#']).next()?.to_lowercase();
    let e = path.rsplit('/').next()?.rsplit_once('.')?.1.to_string();
    match e.as_str() { "mp4" | "webm" | "mov" | "m4v" | "mkv" => Some(true), "png" | "jpg" | "jpeg" | "webp" | "gif" | "avif" | "bmp" => Some(false), _ => None }
}

/// How likely a link is the result (0 = surely). None = it is something else: a small copy, the address of the job…
fn likely(way: &[String], link: &str, video: bool) -> Option<u8> {
    let has = |l: &[&str]| way.iter().any(|k| l.iter().any(|w| k.contains(w)));
    let last = way.last().map(String::as_str).unwrap_or("");
    if ["poll", "status", "cancel", "webhook", "callback", "docs", "help", "console", "dashboard", "stream", "next", "previous"].iter().any(|w| last.contains(w)) || matches!(last, "get" | "web" | "self") { return None; }
    if has(&["thumb", "preview", "poster", "cover", "avatar", "logo", "icon", "firstframe", "lastframe"]) { return None; }
    match ending(link) { Some(v) if v == video => return Some(0), Some(_) => return None, None => {} }
    if !has(&["url", "uri", "image", "video", "output", "sample", "result", "file", "download", "asset", "content", "media", "data", "artifact", "generat"]) { return None; }
    Some(if has(&[if video { "video" } else { "image" }]) { 1 } else if has(&[if video { "image" } else { "video" }]) { 3 } else { 2 })
}

/// The files of an answer, or where they are. What was sent comes back in many answers: it is not a result.
pub fn results(v: &Value, video: bool) -> Vec<Found> {
    fn go(v: &Value, way: &mut Vec<String>, video: bool, out: &mut Vec<(u8, String, Found)>) {
        if way.len() > 12 || out.len() > 200 { return; }
        match v {
            Value::Object(o) => {
                let mine = |k: &str| o.get(k).and_then(|x| x.as_str()).is_some_and(|t| t.contains("input") || t == "user");
                if mine("type") || mine("role") { return; }
                for (k, x) in o {
                    let k = plain(k);
                    if matches!(k.as_str(), "input" | "inputs" | "request" | "prompt" | "parameters" | "userinput" | "originalrequest") { continue; }
                    way.push(k);
                    go(x, way, video, out);
                    way.pop();
                }
            }
            Value::Array(l) => l.iter().for_each(|x| go(x, way, video, out)),
            Value::String(s) => {
                let t = s.trim();
                let group = way.join(".");
                // an answer inside an answer: "resultJson": "{\"resultUrls\": […]}"
                if t.starts_with(['{', '[']) && t.len() < 1_000_000 {
                    if let Ok(v) = serde_json::from_str::<Value>(t) { if v.is_object() || v.is_array() { way.push(String::new()); go(&v, way, video, out); way.pop(); } }
                    return;
                }
                if let Some(rest) = t.strip_prefix("data:") {
                    if let Some(b) = rest.split_once(',').and_then(|(_, d)| STANDARD.decode(d.trim()).ok()).filter(|b| kind_of(b).is_some_and(|k| k.1 == video)) { out.push((0, group, Found::Bytes(b))); }
                } else if t.starts_with("http://") || t.starts_with("https://") {
                    if let Some(n) = likely(way, t, video) { out.push((n, group, Found::Link(t.to_string()))); }
                } else if t.len() > 60 && t.bytes().take(200).all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=' | b'\n' | b'\r')) {
                    let head = &t.as_bytes()[..t.len().min(64) / 4 * 4];
                    if STANDARD.decode(head).ok().is_some_and(|b| kind_of(&b).is_some_and(|k| k.1 == video)) {
                        let clean: String = t.chars().filter(|c| !c.is_whitespace()).collect();
                        if let Ok(b) = STANDARD.decode(clean) { out.push((0, group, Found::Bytes(b))); }
                    }
                }
            }
            _ => {}
        }
    }
    let mut all = vec![];
    go(v, &mut vec![], video, &mut all);
    // the likeliest, and only from one place: some answers have the same file under two names
    let Some(first) = all.iter().min_by_key(|x| x.0).map(|x| (x.0, x.1.clone())) else { return vec![] };
    let mut out: Vec<Found> = vec![];
    for (_, _, f) in all.into_iter().filter(|x| (x.0, &x.1) == (first.0, &first.1)) { if !out.contains(&f) { out.push(f); } }
    out
}

// ------------------------------------------------------------------ jobs
/// Work that goes on at the service: where to ask how it is. More than one address until the right one is found.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Job { pub at: Vec<String>, #[serde(default)] pub result: Vec<String>, /** Headers it wants at every question */ #[serde(default, skip_serializing_if = "Vec::is_empty")] pub heads: Vec<(String, String)> }

fn up(u: &str) -> &str { u.rsplit_once('/').map(|x| x.0).filter(|p| !p.ends_with('/') && p.matches('/').count() > 2).unwrap_or(u) }

/// The job an answer talks about. `asked` = the address of the request.
pub fn job_in(v: &Value, way: &Way, asked: &str) -> Option<Job> {
    let all = inside(v);
    let link = |words: &[&str]| -> Vec<String> { all.iter().filter(|(w, x)| x.as_str().is_some_and(|s| s.starts_with("http")) && w.last().is_some_and(|k| words.iter().any(|p| k.contains(p)) && !k.contains("cancel") && !k.contains("webhook"))).filter_map(|(_, x)| x.as_str().map(String::from)).filter(|u| door::same_house(u, asked)).collect() };
    let mut at = link(&["poll", "status"]);
    at.extend(all.iter().filter(|(w, _)| w.last().is_some_and(|k| k == "get")).filter_map(|(_, x)| x.as_str().map(String::from)).filter(|u| door::same_house(u, asked)));
    let result = link(&["response", "result", "output", "content"]);
    if at.is_empty() { at = link(&["task", "job", "operation", "request", "self"]); }
    const IDS: [&str; 15] = ["taskid", "requestid", "jobid", "generationid", "predictionid", "videoid", "imageid", "operationid", "inferenceid", "runid", "id", "uuid", "taskuuid", "name", "operation"];
    let id = IDS.iter().find_map(|k| all.iter().find(|(w, x)| w.len() <= 3 && w.last().is_some_and(|l| l == k) && (x.is_string() || x.is_u64())).map(|x| x.1))
        .or_else(|| Some(&v["data"]).filter(|x| x.is_string())).map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).filter(|i| !i.is_empty() && i.len() < 300 && !i.contains([' ', '\n']));
    if let Some(id) = id {
        let a = asked.split('?').next().unwrap_or(asked).trim_end_matches('/');
        let (p, g) = (up(a), up(up(a)));
        if !way.poll.is_empty() { at.push(way.poll.replace("{id}", &if way.poll.contains('?') { urlencode(&id) } else { id.clone() })); }
        if id.contains("operations/") { at.push(format!("{}/{id}", up(p))); at.push(format!("{p}/{id}")); at.push(format!("{g}/{id}")); }
        let id = urlencode(&id);
        for u in [format!("{a}/{id}"), format!("{p}/{id}"), format!("{a}/{id}/status"), format!("{a}/status/{id}"), format!("{p}/status/{id}"), format!("{p}/tasks/{id}"), format!("{g}/tasks/{id}"), format!("{p}/jobs/{id}"), format!("{g}/jobs/{id}"), format!("{g}/generations/{id}"), format!("{g}/predictions/{id}"), format!("{p}/requests/{id}"), format!("{g}/requests/{id}"),
            format!("{a}?id={id}"), format!("{a}?task_id={id}"), format!("{p}/status?id={id}"), format!("{p}/status?task_id={id}"), format!("{p}/task-result?task_id={id}"), format!("{p}/query?task_id={id}"), format!("{g}/query/{}?task_id={id}", a.rsplit('/').next().unwrap_or(""))] { at.push(u); }
    }
    let mut seen = std::collections::HashSet::new();
    at.retain(|u| seen.insert(u.clone()));
    (!at.is_empty()).then_some(Job { at, result, heads: way.heads.clone() })
}

fn urlencode(t: &str) -> String { url::form_urlencoded::byte_serialize(t.as_bytes()).collect::<String>().replace("%3A", ":").replace('+', "%20") }

#[derive(Debug, PartialEq)]
pub enum State { Working(Option<f64>), Done, Failed(String), Silent }

/// How a job is, in any words.
pub fn state_of(v: &Value) -> State {
    let all = inside(v);
    let words: Vec<String> = all.iter().filter(|(w, x)| w.len() <= 4 && x.is_string() && w.last().is_some_and(|k| (k.ends_with("status") || k.ends_with("state") || k == "phase" || k == "stage") && !k.contains("detail"))).filter_map(|(_, x)| x.as_str().map(plain)).collect();
    let done = v["done"].as_bool().or_else(|| v["completed"].as_bool()).or_else(|| v["is_finished"].as_bool());
    let error = || all.iter().find(|(w, x)| w.len() <= 4 && w.last().is_some_and(|k| (k.contains("error") || k.contains("failure") || k.contains("failreason") || k == "reason") && !k.contains("code")) && (x.as_str().is_some_and(|s| !s.is_empty()) || x.is_object() && !x["message"].is_null()))
        .map(|(_, x)| x.as_str().map(String::from).unwrap_or_else(|| x["message"].as_str().unwrap_or("").to_string())).filter(|t| !t.is_empty());
    let is = |l: &[&str]| words.iter().any(|w| l.iter().any(|x| w.contains(x)));
    if is(&["fail", "error", "cancel", "expire", "reject", "moderat", "block", "abort", "timeout", "notfound", "denied"]) { return State::Failed(error().unwrap_or_default()); }
    if done == Some(true) { return error().map(State::Failed).unwrap_or(State::Done); }
    if is(&["incomplete", "notready", "unfinished"]) { return State::Working(None); }
    if words.iter().any(|w| ["complet", "succe", "finish", "ready", "generated", "available"].iter().any(|x| w.contains(x)) || matches!(w.as_str(), "done" | "ok" | "active" | "2" | "100")) { return State::Done; }
    let pct = all.iter().filter(|(w, _)| w.len() <= 4 && w.last().is_some_and(|k| k.contains("progress") || k.contains("percent"))).find_map(|(_, x)| x.as_f64().or_else(|| x.as_str()?.trim_end_matches('%').parse().ok())).map(|n| if n > 0.0 && n <= 1.0 { n * 100.0 } else { n }).filter(|n| (0.0..=100.0).contains(n));
    if !words.is_empty() || done == Some(false) || pct.is_some() { return State::Working(pct); }
    State::Silent
}

/// A client for the files of a service: a link never leads to a device of the user's network.
pub fn web() -> reqwest::Client {
    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        let policy = reqwest::redirect::Policy::custom(|a| if a.previous().len() > 5 || crate::guard::home_network(a.url().as_str()).is_some() { a.error("lontano") } else { a.follow() });
        crate::http_client_builder().user_agent(crate::providers::US).connect_timeout(Duration::from_secs(15)).redirect(policy).build().unwrap_or_default()
    });
    CLIENT.clone()
}

/// Who is asked: the house of the service and its key.
#[derive(Clone, Default, Debug)]
pub struct Pass { pub house: String, pub key: String, pub sign: String }

/// Downloads a result. The key goes along only when the service wants it, and only to its own house.
pub async fn fetch(http: &reqwest::Client, link: &str, pass: &Pass) -> Result<Vec<u8>, String> {
    let own = super::houses::same_service(link, &pass.house);
    if !link.starts_with("https://") && !own || crate::guard::home_network(link).is_some() && door::host(link) != door::host(&pass.house) { return Err("Il servizio ha dato un indirizzo che non è sicuro aprire.".into()); }
    let mut last = String::new();
    for key in [false, true] {
        if key && (!own || pass.key.is_empty()) { break; }
        let req = http.get(link).timeout(Duration::from_secs(600));
        let sent = match (if key { door::signed(req, &pass.sign, &pass.key) } else { req }).send().await {
            // the file is kept by somebody else: the key does not go there
            Ok(r) => match door::elsewhere(&r).filter(|_| key) { Some(to) => http.get(to).timeout(Duration::from_secs(600)).send().await, None => Ok(r) },
            Err(e) => Err(e),
        };
        let Ok(mut r) = sent else { last = "Il file non si è scaricato: la rete si è interrotta.".into(); continue };
        if !r.status().is_success() { last = format!("Il file non si è scaricato (HTTP {}).", r.status().as_u16()); continue; }
        if r.content_length().is_some_and(|n| n as usize > MOST) { return Err("Il file è troppo grande.".into()); }
        let mut b = vec![];
        while let Some(c) = r.chunk().await.map_err(|_| "Il file non si è scaricato tutto.".to_string())? { b.extend_from_slice(&c); if b.len() > MOST { return Err("Il file è troppo grande.".into()); } }
        return Ok(b);
    }
    Err(last)
}

/// One look at a job: a file, an answer, or nothing there.
async fn look(http: &reqwest::Client, u: &str, pass: &Pass, heads: &[(String, String)]) -> Result<Result<Vec<u8>, Value>, u16> {
    // a job kept on the disk, or an answer, could say to look somewhere else: nothing is asked there
    if !super::houses::same_service(u, &pass.house) { return Err(404); }
    let r = heads.iter().fold(door::signed(http.get(u), &pass.sign, &pass.key), |r, (k, v)| r.header(k, v)).timeout(Duration::from_secs(600)).send().await.map_err(|_| 0u16)?;
    let mut r = match door::elsewhere(&r) { Some(to) => http.get(to).timeout(Duration::from_secs(600)).send().await.map_err(|_| 0u16)?, None => r };
    let code = r.status().as_u16();
    if !r.status().is_success() { return Err(code); }
    if r.content_length().is_some_and(|n| n as usize > MOST) { return Err(413); }
    let mut b = Vec::new();
    while let Some(c) = r.chunk().await.map_err(|_| 0u16)? {
        b.extend_from_slice(&c);
        if b.len() > MOST { return Err(413); }
    }
    if kind_of(&b).is_some() { return Ok(Ok(b)); }
    serde_json::from_slice(&b).map(Err).map_err(|_| 404)
}

/// Follows a job until its files are ready. `tell` gets how far it is, when the service says it. `keep` gets the address that
/// answered: with it the job is found again after the app was closed.
pub async fn follow(http: &reqwest::Client, job: &Job, pass: &Pass, video: bool, patience: Duration, tell: &(dyn Fn(Option<f64>) + Send + Sync), keep: &(dyn Fn(&str) + Send + Sync)) -> Result<Vec<Found>, String> {
    let quick = cfg!(test);
    let t0 = std::time::Instant::now();
    let (mut at, mut lost) = (None::<String>, 0u32);
    while t0.elapsed() < patience {
        tokio::time::sleep(if quick { Duration::from_millis(15) } else { Duration::from_millis(if t0.elapsed().as_secs() < 30 { 2000 } else { 5000 }) }).await;
        let mut said = None;
        let mut code = 404;
        for u in at.iter().cloned().chain(if at.is_none() { job.at.clone() } else { vec![] }) {
            match look(http, &u, pass, &job.heads).await {
                // the page of something else: it knows nothing of this job
                Ok(Err(v)) if at.is_none() && state_of(&v) == State::Silent && results(&v, video).is_empty() => {}
                Ok(x) => { if at.is_none() { keep(&u); } said = Some((u.clone(), x)); at = Some(u); break; }
                Err(c) => { code = c; if at.is_none() && matches!(c, 0 | 401 | 403 | 429) { break; } }
            }
        }
        let Some((u, x)) = said else {
            // the network may be gone for a while; a job just made may not be there yet
            lost += 1;
            if matches!(code, 401 | 403) && lost > 2 { return Err("Il servizio non fa vedere come va il lavoro: la chiave non basta.".into()); }
            if at.is_none() && code != 0 && code != 429 && lost > 5 { return Err("Il servizio ha accettato il lavoro ma non dice dove trovarlo.".into()); }
            if lost > 120 { return Err("Il servizio non risponde più.".into()); }
            tokio::time::sleep(if quick { Duration::from_millis(5) } else { Duration::from_secs(3) }).await;
            continue;
        };
        lost = 0;
        let v = match x { Ok(file) => return Ok(vec![Found::Bytes(file)]), Err(v) => v };
        let files = results(&v, video);
        match state_of(&v) {
            State::Failed(why) => return Err(why),
            State::Working(p) => { tell(p); continue; }
            State::Silent if files.is_empty() => { tell(None); continue; }
            _ if !files.is_empty() => return Ok(files),
            _ => {}
        }
        // it is over, but the files are somewhere else
        let base = u.split('?').next().unwrap_or(&u).trim_end_matches("/status").to_string();
        let more = job_in(&v, &Way::default(), &u).map(|j| j.result).unwrap_or_default();
        for u in job.result.iter().cloned().chain(more).chain(["content", "result", "results", "output", "download", ""].map(|e| format!("{base}/{e}").trim_end_matches('/').to_string())) {
            match look(http, &u, pass, &job.heads).await {
                Ok(Ok(file)) => return Ok(vec![Found::Bytes(file)]),
                Ok(Err(v)) => { let l = results(&v, video); if !l.is_empty() { return Ok(l); }
                    if let State::Failed(why) = state_of(&v) { return Err(why); } }
                Err(_) => {}
            }
        }
        return Err("Il servizio ha finito ma non ha consegnato nessun file.".into());
    }
    Err("Ci sta mettendo troppo: ho smesso di aspettare.".into())
}

/// For the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn broken(s: &str) {
    use serde_json::json;
    let v: Value = serde_json::from_str(s).unwrap_or_else(|_| json!({ "status": s, "url": s, "id": s, "data": [{ "b64_json": s }] }));
    results(&v, true); results(&v, false); sides(s.as_bytes()); length(s.as_bytes()); for h in [&b"\xff\xd8\xff\xe0"[..], b"RIFF1234WEBPVP8X", b"\0\0\0\x18ftypisom\0\0\0\x20tkhd", b"\0\0\0\x18ftypisom\0\0\0\x20mvhd\x01"] { let b = [h, s.as_bytes()].concat(); sides(&b); length(&b); } state_of(&v); job_in(&v, &Way::default(), "https://x.dev/v1/videos"); kind_of(s.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn png() -> String { STANDARD.encode([b"\x89PNG\r\n\x1a\n".as_slice(), &[7; 60]].concat()) }

    #[test]
    fn files_are_found_wherever_they_are() {
        let (p, u) = (png(), "https://cdn.x.dev/a");
        let bytes = |v: Value| results(&v, false).iter().filter(|f| matches!(f, Found::Bytes(_))).count();
        for v in [json!({ "data": [{ "b64_json": p }] }), json!({ "artifacts": [{ "base64": p, "finishReason": "SUCCESS" }] }), json!({ "choices": [{ "message": { "images": [{ "image_url": { "url": format!("data:image/png;base64,{p}") } }] } }] }),
            json!({ "steps": [{ "type": "user_input", "content": [{ "data": p }] }, { "type": "model_output", "content": [{ "type": "image", "mime_type": "image/png", "data": p }] }] }), json!({ "candidates": [{ "content": { "parts": [{ "inlineData": { "mimeType": "image/png", "data": p } }] } }] })] { assert_eq!(bytes(v.clone()), 1, "{v}"); }
        let links = |v: Value, video: bool| results(&v, video).into_iter().filter_map(|f| match f { Found::Link(l) => Some(l), _ => None }).collect::<Vec<_>>();
        assert_eq!(links(json!({ "output": ["https://cdn.x.dev/1.png", "https://cdn.x.dev/2.png"], "input": { "image": "https://cdn.x.dev/0.png" }, "urls": { "get": u, "cancel": u } }), false).len(), 2);
        assert_eq!(links(json!({ "video": { "url": "https://cdn.x.dev/v.mp4", "thumbnail_url": "https://cdn.x.dev/v.png" }, "status_url": u }), true), ["https://cdn.x.dev/v.mp4"]);
        assert_eq!(links(json!({ "id": "1", "unsigned_urls": [u], "urls": ["https://cdn.x.dev/b"], "polling_url": "https://x.dev/p" }), true), [u]);
        assert_eq!(links(json!({ "result": { "sample": u } }), false), [u]);
        assert!(links(json!({ "status": "pending", "polling_url": u, "docs_url": u, "id": "x" }), true).is_empty());
        // a picture asked for, a video given (and the other way round): not that
        assert!(links(json!({ "url": "https://cdn.x.dev/v.mp4" }), false).is_empty() && results(&json!({ "data": [{ "b64_json": p }] }), true).is_empty());
    }

    #[test]
    fn a_state_in_any_words() {
        for (v, s) in [(json!({ "status": "in_progress", "progress": 40 }), State::Working(Some(40.0))), (json!({ "state": "queued" }), State::Working(None)), (json!({ "data": { "task_status": "succeed" } }), State::Done), (json!({ "status": "Ready", "result": {} }), State::Done),
            (json!({ "name": "operations/1", "done": false }), State::Working(None)), (json!({ "done": true, "response": {} }), State::Done), (json!({ "done": true, "error": { "code": 3, "message": "no" } }), State::Failed("no".into())), (json!({ "status": "failed", "error": "nsfw" }), State::Failed("nsfw".into())),
            (json!({ "status": "COMPLETED" }), State::Done), (json!({ "status": "succeeded", "output": [] }), State::Done), (json!({ "status": "Request Moderated" }), State::Failed(String::new())), (json!({ "status": "processing", "progress": 0.25 }), State::Working(Some(25.0))), (json!({ "hello": 1 }), State::Silent)] { assert_eq!(state_of(&v), s, "{v}"); }
    }

    #[test]
    fn a_job_is_looked_for_where_it_can_be() {
        let w = Way::default();
        let j = job_in(&json!({ "id": "a1", "polling_url": "https://eu.x.dev/api/v1/videos/a1", "status": "pending" }), &w, "https://x.dev/api/v1/videos").unwrap();
        assert_eq!((j.at[0].as_str(), j.at[1].as_str()), ("https://eu.x.dev/api/v1/videos/a1", "https://x.dev/api/v1/videos/a1"));
        assert_eq!(&job_in(&json!({ "request_id": "r-1" }), &w, "https://x.dev/v1/videos/generations").unwrap().at[..2], ["https://x.dev/v1/videos/generations/r-1", "https://x.dev/v1/videos/r-1"]);
        // the address of another house gets no key
        assert!(!job_in(&json!({ "id": "a", "polling_url": "https://evil.dev/x" }), &w, "https://x.dev/v1/videos").unwrap().at.iter().any(|u| u.contains("evil")));
        assert_eq!(job_in(&json!({ "status_url": "https://q.x.dev/r/1/status", "response_url": "https://q.x.dev/r/1", "request_id": "1" }), &w, "https://q.x.dev/m").unwrap().result, ["https://q.x.dev/r/1"]);
        assert!(job_in(&json!({ "error": "no" }), &w, "https://x.dev/v1/videos").is_none());
    }
}
