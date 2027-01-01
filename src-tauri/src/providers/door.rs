//! The door of a service, from whatever the user has: its site, the address of a guide, one that ends with
//! "/v1/chat/completions". The places where services usually are get tried, and so do the ways of showing a key.

use super::{facts, known::Book};
use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::time::Duration;

/// Ways of showing a key: name, header, what goes before the key. A service can have one of its own, that it names itself:
/// "@x-key", "@authorization Api-Key".
const SIGNS: [(&str, &str, &str); 6] = [("bearer", "authorization", "Bearer "), ("x-api-key", "x-api-key", ""), ("api-key", "api-key", ""), ("x-goog-api-key", "x-goog-api-key", ""), ("key", "authorization", "Key "), ("token", "authorization", "Token ")];

/// The client of the requests with a key: sent somewhere else, they stop. reqwest takes "Authorization" away when the host
/// changes, but not the headers the services invent for their keys.
fn keyed() -> reqwest::Client {
    fn new() -> reqwest::Client {
        let stay = reqwest::redirect::Policy::custom(|a| {
            let home = a.previous().last().is_some_and(|u| same_house(u.as_str(), a.url().as_str()) && (u.scheme() == a.url().scheme() || a.url().scheme() == "https"));
            if home && a.previous().len() < 6 { a.follow() } else { a.stop() }
        });
        crate::http_client_builder().user_agent(super::US).tcp_keepalive(Duration::from_secs(15)).connect_timeout(Duration::from_secs(20)).redirect(stay).build().unwrap_or_default()
    }
    static ONE: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(new);
    // each test has a world of its own, that ends with it
    if cfg!(test) { new() } else { ONE.clone() }
}

/// The key goes with the request in the way chosen ("" = the usual one), and never out of the house of the service.
pub fn signed(req: reqwest::RequestBuilder, how: &str, key: &str) -> reqwest::RequestBuilder {
    if key.is_empty() { return req; }
    match dressed(req, how, key).build_split() { (_, Ok(r)) => reqwest::RequestBuilder::from_parts(keyed(), r), (c, Err(_)) => c.get("") }
}

/// The header of the key, on a request that stays with its own client.
fn dressed(req: reqwest::RequestBuilder, how: &str, key: &str) -> reqwest::RequestBuilder {
    let (header, before) = match how.strip_prefix('@') {
        Some(own) => match own.split_once(' ') { Some((h, b)) => (h, format!("{b} ")), None => (own, String::new()) },
        None => { let s = SIGNS.into_iter().find(|s| s.0 == how).unwrap_or(SIGNS[0]); (s.1, s.2.to_string()) }
    };
    let mut v = match reqwest::header::HeaderValue::from_str(&format!("{before}{key}")) { Ok(v) => v, Err(_) => return req };
    v.set_sensitive(true);
    let req = req.header(header, v);
    if how == "x-api-key" { req.header("anthropic-version", "2023-06-01") } else { req }
}

/// The name of a way, from its header and the word before the key. None = it is not a header for a key.
pub fn sign_of(header: &str, before: &str) -> Option<String> {
    let (h, b) = (header.trim().to_ascii_lowercase(), before.trim());
    let word = |t: &str, more: char| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == more);
    if h.is_empty() || h.len() > 60 || b.len() > 20 || !word(&h, '_') || !word(b, '-') || !["key", "auth", "token", "secret"].iter().any(|w| h.contains(w)) { return None; }
    let usual = SIGNS.iter().find(|s| s.1 == h && s.2.trim().eq_ignore_ascii_case(b)).map(|s| usual(s.0));
    Some(usual.unwrap_or_else(|| format!("@{h} {b}").trim_end().to_string()))
}

/// What a refusal says of how the key has to be shown: "Missing header: x-key", "use Authorization: Api-Key <key>".
pub fn sign_told(refusal: &str) -> Option<String> {
    let t: String = refusal.chars().take(4000).filter(char::is_ascii).collect();
    let low = t.to_ascii_lowercase();
    if let Some(i) = low.find("authorization: ") {
        let rest = t[i + 15..].trim_start_matches(['"', '\'', '`']);
        let word: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        if !word.is_empty() && rest[word.len()..].starts_with(' ') { if let Some(s) = sign_of("authorization", &word) { return Some(s); } }
    }
    let named = |w: &str| w.contains('-') && (w.ends_with("key") || w.ends_with("token")) && (w.starts_with('x') || w.contains("api") || w.contains("auth") || w.contains("subscription"));
    low.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).find(|w| named(w)).and_then(|w| sign_of(w, ""))
}

/// The ways of showing a key, one after the other: the one that should be right, the ones the refusals name, the usual ones.
pub struct Signs { left: VecDeque<String>, done: HashSet<String> }
impl Signs {
    pub fn from(first: &str) -> Signs {
        let mut left: VecDeque<String> = SIGNS.iter().map(|s| usual(s.0)).collect();
        left.retain(|s| s != first);
        left.push_front(first.into());
        Signs { left, done: HashSet::new() }
    }
    pub fn hear(&mut self, refusal: &str) {
        if let Some(s) = sign_told(refusal).filter(|s| !self.done.contains(s)) { self.left.retain(|x| *x != s); self.left.push_front(s); }
    }
}
impl Iterator for Signs {
    type Item = String;
    fn next(&mut self) -> Option<String> { let s = self.left.pop_front()?; self.done.insert(s.clone()); Some(s) }
}

/// The header where a service wants to be told which conversation a request is of ("Request is missing x-acme-session"), to
/// answer from the machine that already has it in memory. None = the refusal is about something else.
pub fn session_told(refusal: &str) -> Option<String> {
    let low: String = refusal.chars().take(4000).collect::<String>().to_lowercase();
    if !["missing", "require", "must", "need", "without"].iter().any(|w| low.contains(w)) { return None; }
    low.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).find(|w| w.starts_with("x-") && w.contains("session") && w.len() <= 60).map(String::from)
}

/// The same for who does not refuse, but says in its guide that it keeps a conversation in memory only so (read on 31 Dec 2026).
pub fn session_known(url: &str) -> Option<&'static str> {
    (host(url)?.as_str() == "opencode.ai").then_some("x-opencode-session")
}

/// Sends a question that can be asked twice: a lost answer, or a service that is busy for a moment, is not a "no".
pub async fn patient(req: reqwest::RequestBuilder) -> Option<reqwest::Response> {
    for wait in [1u64, 2] {
        match req.try_clone()?.send().await { Ok(r) if !matches!(r.status().as_u16(), 429 | 502 | 503 | 504) => return Some(r), _ => {} }
        tokio::time::sleep(Duration::from_millis(if cfg!(test) { 5 } else { wait * 1000 })).await;
    }
    req.send().await.ok()
}

/// Where an answer sends to, when it is out of the house: there one goes without the key.
pub fn elsewhere(r: &reqwest::Response) -> Option<String> {
    if !r.status().is_redirection() { return None; }
    let to = r.url().join(r.headers().get("location")?.to_str().ok()?).ok()?;
    (to.scheme() == "https" && crate::guard::home_network(to.as_str()).is_none()).then(|| to.to_string())
}

pub fn host(address: &str) -> Option<String> {
    url::Url::parse(address).ok()?.host_str().map(|h| h.trim_end_matches('.').to_lowercase())
}

/// Names under which everybody can have an address: who is under the same one is not of the same house.
const SHARED: [&str; 40] = ["workers.dev", "pages.dev", "vercel.app", "netlify.app", "hf.space", "run.app", "web.app", "firebaseapp.com", "cloudfunctions.net", "github.io", "gitlab.io", "fly.dev", "onrender.com", "railway.app", "herokuapp.com", "azurewebsites.net", "azure.com", "azure-api.net", "amazonaws.com", "cloudfront.net", "on.aws", "ngrok.io", "ngrok.app",
    "ngrok-free.app", "ngrok-free.dev", "trycloudflare.com", "loca.lt", "ts.net", "duckdns.org", "modal.run", "replit.app", "repl.co", "supabase.co", "gradio.live", "runpod.net", "runpod.ai", "deno.dev", "glitch.me", "surge.sh", "lhr.life"];

/// The house of a host: "api.x.dev" → "x.dev", "api.x.co.uk" → "x.co.uk". An address in numbers has none.
pub fn house(host: &str) -> Option<String> {
    let l: Vec<&str> = host.split('.').collect();
    if l.len() < 2 || host.parse::<std::net::IpAddr>().is_ok() || l.iter().any(|p| p.is_empty()) { return None; }
    if SHARED.iter().any(|s| host.strip_suffix(s).is_some_and(|r| r.is_empty() || r.ends_with('.'))) { return Some(host.to_string()); }
    let country = l[l.len() - 1].len() == 2 && ["co", "com", "net", "org", "gov", "edu", "ac", "or", "ne", "go", "gob", "ltd", "plc", "sch", "nom", "mil"].contains(&l[l.len() - 2]);
    let n = if country { 3 } else { 2 };
    (l.len() >= n).then(|| l[l.len() - n..].join("."))
}

/// "api.x.dev" and "files.x.dev" are of the same house: a key can go to both. An address in numbers only to itself.
pub fn same_house(a: &str, b: &str) -> bool {
    let (Some(a), Some(b)) = (host(a), host(b)) else { return false };
    a == b || house(&a).is_some_and(|x| Some(x) == house(&b))
}

/// What people paste, without what is not the address: the scheme is added, the end of a guide's example goes.
pub fn tidy(typed: &str) -> String {
    let t = typed.trim().trim_matches(['"', '\'', '`', '<', '>']).split(['?', '#', ' ']).next().unwrap_or("").trim_end_matches('/');
    let home = |t: &str| { let h = t.split(['/', ':']).next().unwrap_or(""); h == "localhost" || h.parse::<std::net::Ipv4Addr>().is_ok() || h.ends_with(".local") };
    let mut t = if t.contains("://") || t.is_empty() { t.to_string() } else { format!("{}://{t}", if home(t) { "http" } else { "https" }) };
    for end in ["/chat/completions", "/completions", "/responses", "/messages", "/embeddings", "/images/generations", "/images/edits", "/images", "/videos", "/models"] {
        if let Some(s) = t.strip_suffix(end) { t = s.trim_end_matches('/').to_string(); break; }
    }
    t
}

/// Where the service can be, the likeliest first.
fn places(base: &str, book: Option<&Book>) -> Vec<String> {
    let Ok(u) = url::Url::parse(base) else { return vec![] };
    let (house, path) = (u.origin().ascii_serialization(), u.path().trim_end_matches('/').to_string());
    let versioned = path.rsplit('/').next().is_some_and(|l| l.strip_prefix('v').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit())));
    let known = book.into_iter().flat_map(|b| b.shops_at(base)).map(|s| s.api.clone()).filter(|a| !a.is_empty());
    let mut l: Vec<String> = vec![];
    if !path.is_empty() {
        if versioned || path.ends_with("openai") && path.contains("/v1") { l.push(base.to_string()); }
        l.push(format!("{base}/v1"));
        l.push(base.to_string());
    }
    l.extend(known);
    if path.is_empty() {
        l.extend(["/v1", "/api/v1", "/openai/v1", "/v1beta/openai", "/v1/openai", "/inference/v1", "/compatible-mode/v1", "/compatibility/v1", "/api/openai/v1", "/api/paas/v4", "/api", ""].map(|p| format!("{house}{p}")));
    }
    let mut seen = std::collections::HashSet::new();
    l.retain(|a| seen.insert(a.trim_end_matches('/').to_string()));
    l
}

#[derive(Default, Debug)]
pub struct Door {
    /// What "/models" and "/chat/completions" are added to
    pub root: String,
    /// How the key is shown where the answers are written ("" = the usual way)
    pub sign: String,
    pub list: Vec<Value>,
    /// The header for the conversation, where one is wanted ("" = none)
    pub session: String,
    /// Was the key accepted where the answers are written? None = it could not be told
    pub key: Option<bool>,
}

pub enum Found { List(Vec<Value>), Locked, Nothing, /** Not a word: nobody at that address, or no network */ Mute }

/// The models at an address.
pub async fn list_at(http: &reqwest::Client, root: &str, key: &str) -> Found {
    let mut locked = false;
    let mut signs = Signs::from("");
    while let Some(how) = signs.next() {
        let Ok(r) = signed(http.get(format!("{root}/models")), &how, key).timeout(Duration::from_secs(15)).send().await else { return if locked { Found::Locked } else { Found::Mute } };
        let code = r.status().as_u16();
        if (200..300).contains(&code) {
            let mut v = r.json::<Value>().await.unwrap_or(Value::Null);
            let mut l = facts::list_of(&v);
            if l.is_empty() { break; }
            // long lists come in pieces
            for _ in 0..20 {
                let Some((name, at)) = next_piece(&v) else { break };
                let Ok(r) = signed(http.get(format!("{root}/models")).query(&[(name, at)]), &how, key).timeout(Duration::from_secs(15)).send().await else { break };
                v = r.json::<Value>().await.unwrap_or(Value::Null);
                let more = facts::list_of(&v);
                if more.is_empty() || facts::id_of(&more[0]) == facts::id_of(&l[0]) { break; }
                l.extend(more);
            }
            return Found::List(l);
        }
        // 400 too: some answer so to a key shown in a way they do not know
        if ![400, 401, 403].contains(&code) { break; }
        locked = true;
        if key.is_empty() { break; }
        signs.hear(&r.text().await.unwrap_or_default());
    }
    if locked { Found::Locked } else { Found::Nothing }
}

fn next_piece(v: &Value) -> Option<(&'static str, String)> {
    let text = |k: &str| v[k].as_str().filter(|t| !t.is_empty()).map(String::from);
    if let Some(t) = text("nextPageToken").or_else(|| text("next_page_token")) { return Some((if v["nextPageToken"].is_string() { "pageToken" } else { "page_token" }, t)); }
    if v["has_more"] == true { return text("next_cursor").map(|t| ("cursor", t)).or_else(|| text("last_id").map(|t| ("after_id", t))); }
    None
}

/// Is this "no" about the key? A 403 can also be about the model asked for.
fn of_the_key(why: &str) -> bool {
    let low = why.to_lowercase();
    ["api key", "api_key", "apikey", "credential", "authenticat", "unauthorized", "token"].iter().any(|w| low.contains(w))
}

/// A request that no server can carry out: what comes back tells whether there is somebody, whether the key is good and how
/// it has to be shown. Nothing is written and nothing is spent.
async fn chat_at(http: &reqwest::Client, root: &str, key: &str, session: &mut String) -> Option<(bool, String)> {
    let mut refused = false;
    let mut signs = Signs::from("");
    if let Some(h) = session_known(root) { *session = h.into(); }
    while let Some(how) = signs.next() {
        let ask = |session: &str, key: &str, body: Value| {
            let req = signed(http.post(format!("{root}/chat/completions")), &how, key).json(&body).timeout(Duration::from_secs(15));
            if session.is_empty() { req } else { req.header(session, "ses_prova") }
        };
        let blank = json!({ "model": "-", "messages": "-" });
        let mut r = ask(session, key, blank.clone()).send().await.ok()?;
        if r.status().as_u16() == 400 && session.is_empty() {
            // it looks at the conversation before the key: only with one does it say whether the key is good
            if let Some(h) = session_told(&r.text().await.unwrap_or_default()) { *session = h; }
            r = ask(session, key, blank.clone()).send().await.ok()?;
        }
        let (code, page) = (r.status().as_u16(), r.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.contains("html")));
        let open = match code {
            401 | 403 if !page => { signs.hear(&r.text().await.unwrap_or_default()); false }
            404 | 405 => { if page || !r.text().await.is_ok_and(|t| t.to_lowercase().contains("model")) { return None; } true } // "the model - does not exist"
            // some look at the question before the key: one written well, for a model that does not exist, gets them to the key
            400 | 422 if !key.is_empty() => match ask(session, key, json!({ "model": "-", "messages": [{ "role": "user", "content": "-" }], "max_tokens": 1 })).send().await {
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    let (code, why) = (r.status().as_u16(), r.text().await.unwrap_or_default());
                    let no = code == 401 || of_the_key(&why);
                    if no { signs.hear(&why); }
                    !no
                }
                _ => true,
            },
            400 | 402 | 409 | 413 | 415 | 422 | 429 => true,
            _ => return None,
        };
        if open {
            // refused when it was shown one way and let in another: is the key read there, or is that how it answers to anybody?
            let anybody = refused && ask(session, "", blank).send().await.is_ok_and(|r| !matches!(r.status().as_u16(), 401 | 403));
            if !anybody { return Some((true, how)); }
        }
        refused = true;
        if key.is_empty() { break; }
    }
    refused.then(|| (false, String::new()))
}

/// Is the key good? Asked at a page that can only be read with one ("credits", "me"): (good, how it is shown).
pub async fn gate(http: &reqwest::Client, page: &str, sign: &str, key: &str) -> Option<(bool, String)> {
    let mut signs = Signs::from(sign);
    let mut refused = false;
    while let Some(how) = signs.next() {
        let r = signed(http.get(page), &how, key).timeout(Duration::from_secs(15)).send().await.ok()?;
        match r.status().as_u16() {
            200..=299 | 402 | 429 => return Some((true, how)),
            400 | 401 | 403 | 422 => { refused = true; signs.hear(&r.text().await.unwrap_or_default()); }
            _ => return None,
        }
        if key.is_empty() { break; }
    }
    refused.then(|| (false, sign.to_string()))
}

/// A place for pictures or films, with a request nobody can carry out: is the key good, and how is it shown?
pub async fn knock_at(http: &reqwest::Client, url: &str, heads: &[(String, String)], sign: &str, key: &str) -> Option<(bool, String)> {
    let mut signs = Signs::from(sign);
    let mut refused = false;
    while let Some(how) = signs.next() {
        let req = heads.iter().fold(signed(http.post(url), &how, key), |r, (k, v)| r.header(k, v));
        let r = req.json(&json!({ "model": "-", "prompt": 0 })).timeout(Duration::from_secs(15)).send().await.ok()?;
        match r.status().as_u16() {
            401 | 403 => { refused = true; signs.hear(&r.text().await.unwrap_or_default()); }
            _ => return Some((true, how)),
        }
        if key.is_empty() { break; }
    }
    refused.then(|| (false, sign.to_string()))
}

fn usual(how: &str) -> String { if how == "bearer" { String::new() } else { how.to_string() } }

/// The name of a house, for people: "https://api.dev.x-y.com" → "x-y"
pub fn house_name(base: &str) -> String {
    let h = host(base).unwrap_or_default();
    house(&h).and_then(|x| x.split('.').next().map(String::from)).unwrap_or(h)
}

/// Why nobody opened, for the user. `key` = somebody is there, and did not take the key; `mute` = not a word from there.
#[derive(Default)]
pub struct Shut { pub key: bool, pub mute: bool, pub why: String }

pub fn bad_key(base: &str) -> String { format!("{} non ha accettato la chiave API: controlla di averla copiata tutta.", host(base).unwrap_or_else(|| base.to_string())) }

/// Finds the service.
pub async fn knock(http: &reqwest::Client, base: &str, key: &str, book: Option<&Book>) -> Result<Door, Shut> {
    use futures_util::StreamExt;
    let all = places(base, book);
    let mut locked: Option<String> = None;
    let who = host(base).unwrap_or_else(|| base.to_string());
    // the first ones asked together, all without an answer: the others would be the same, and somebody is waiting
    let enough = all.iter().filter(|r| host(r) == host(base)).count().min(4);
    let mut mute = 0;
    // a few at a time, and the likeliest one wins
    let mut tries = futures_util::stream::iter(all.clone()).map(|r| async move { (list_at(http, &r, key).await, r) }).buffered(4);
    while let Some((found, root)) = tries.next().await {
        match found {
            Found::List(list) => {
                drop(tries);
                let mut session = String::new();
                let said = chat_at(http, &root, key, &mut session).await;
                return Ok(Door { root, session, key: said.as_ref().map(|s| s.0), sign: said.map(|s| s.1).unwrap_or_default(), list });
            }
            Found::Locked => { mute = -99; locked.get_or_insert(root); }
            Found::Nothing => mute = -99,
            Found::Mute if host(&root) == host(base) => {
                mute += 1;
                if mute == enough as i32 { return Err(Shut { mute: true, why: format!("{who} non risponde: controlla l'indirizzo, o riprova tra poco."), ..Default::default() }); }
            }
            Found::Mute => {}
        }
    }
    drop(tries);
    // no list of models: is there somebody who answers?
    for root in locked.clone().iter().chain(all.iter().take(5)) {
        let mut session = String::new();
        if let Some((good, how)) = chat_at(http, root, key, &mut session).await {
            if !good { locked.get_or_insert_with(|| root.clone()); break; }
            return Ok(Door { root: root.clone(), sign: how, session, key: Some(true), ..Default::default() });
        }
    }
    Err(if locked.is_some() { Shut { key: true, why: bad_key(base), ..Default::default() } } else { Shut { why: format!("A {who} non risponde nessun servizio di modelli: controlla l'indirizzo."), ..Default::default() } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_understood_as_it_is_pasted() {
        for (typed, clean) in [("https://openrouter.ai/api/v1/", "https://openrouter.ai/api/v1"), ("api.groq.com/openai/v1/chat/completions", "https://api.groq.com/openai/v1"), ("localhost:11434", "http://localhost:11434"),
            (" 192.168.1.20:8080/v1 ", "http://192.168.1.20:8080/v1"), ("https://x.dev/v1/images/generations?key=1", "https://x.dev/v1"), ("`https://x.dev/v1/models`", "https://x.dev/v1"), ("", "")] { assert_eq!(tidy(typed), clean, "{typed}"); }
        assert_eq!(places("https://api.z.ai/api/paas/v4", None)[0], "https://api.z.ai/api/paas/v4");
        assert_eq!(places("https://x.dev/openai", None), ["https://x.dev/openai/v1", "https://x.dev/openai"]);
        assert_eq!(places("https://x.dev", None)[0], "https://x.dev/v1");
    }

    #[test]
    fn a_service_says_how_it_wants_the_key() {
        for (said, how) in [(r#"{"detail":"Missing header: x-key"}"#, Some("@x-key")), ("No 'X-API-Key' header", Some("x-api-key")), ("Use Authorization: Api-Key <key>", Some("@authorization Api-Key")), ("expected `Authorization: Key YOUR_KEY`", Some("key")),
            ("authorization: Bearer <key>", Some("")), ("Ocp-Apim-Subscription-Key is missing", Some("@ocp-apim-subscription-key")), ("unauthorized", None), ("a low-key error", None), ("è sbagliata — x-key", Some("@x-key"))] { assert_eq!(sign_told(said).as_deref(), how, "{said}"); }
        // only headers for keys: a description cannot make the app write any other
        assert_eq!([sign_of("Host", ""), sign_of("cookie", ""), sign_of("x-key\r\nhost", ""), sign_of("Authorization", "Bearer")], [None, None, None, Some(String::new())]);
        let mut s = Signs::from("@x-key");
        assert_eq!((s.next().as_deref(), s.next().as_deref()), (Some("@x-key"), Some("")));
        s.hear("where is xi-api-key?");
        assert_eq!(s.next().as_deref(), Some("@xi-api-key"));
        s.hear("where is xi-api-key?");
        assert_eq!((s.next().as_deref(), s.count()), (Some("x-api-key"), 4));
        assert_eq!([house_name("https://api.dev.runwayml.com/v1"), house_name("https://api.a.co.uk"), house_name("http://10.0.0.2:80")], ["runwayml", "a", "10.0.0.2"]);
    }

    #[test]
    fn a_key_stays_in_the_house() {
        for (a, b, yes) in [("https://api.x.dev/v1", "https://eu.x.dev/jobs/1", true), ("https://openrouter.ai/api", "https://eu.openrouter.ai/x", true), ("https://api.x.dev", "https://x.dev.evil.com", false), ("https://api.x.dev", "https://evilx.dev", false),
            ("http://127.0.0.1:1", "http://127.0.0.1:2", true), ("http://10.0.0.1", "http://10.0.0.2", false), ("https://api.a.co.uk", "https://api.b.co.uk", false), ("https://api.a.co.uk", "https://files.a.co.uk", true), ("https://api.kie.ai", "https://docs.kie.ai", true), ("https://x.ai", "https://api.x.ai", true),
            ("https://a.workers.dev", "https://b.workers.dev", false), ("https://api.a.workers.dev", "https://a.workers.dev", false), ("https://a.workers.dev", "https://a.workers.dev/x", true), ("https://com.br", "https://a.com.br", false), ("http://localhost:1", "http://localhost:2", true)] { assert_eq!(same_house(a, b), yes, "{a} {b}"); }
    }
}
