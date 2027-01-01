//! What a provider leaves out of its list, looked for without bothering the user: in the public catalogue of models.dev
//! (MIT; a plain download, nothing is said of who asks or why), in the page of the model on Hugging Face, and at last from
//! the server itself, which tells its limit when it is asked for too much.

use super::{door, facts};
use crate::makers::limits::Limits;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const CATALOGUE: &str = "https://models.dev/api.json";
/// Two public lists that say what each model of pictures and films can do.
const TWINS: [(&str, bool); 2] = [("https://openrouter.ai/api/v1/images/models", false), ("https://openrouter.ai/api/v1/videos/models", true)];
const FILE: &str = "known_models.json";
/// How it is written: one of an older kind is downloaded again.
const FORM: u8 = 2;

/// What is known of a model: context, how it reasons, what it makes ("t", "i", "v"), its price, whether it looks at pictures.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known(pub u64, pub String, pub String, pub String, #[serde(default)] pub Option<bool>);

#[derive(Serialize, Deserialize, Default)]
pub struct Shop { pub id: String, pub name: String, pub api: String, /** Where its guide is */ #[serde(default)] pub doc: String, pub models: HashMap<String, Known> }

#[derive(Serialize, Deserialize, Default)]
pub struct Book {
    at: i64,
    #[serde(default)]
    form: u8,
    pub shops: Vec<Shop>,
    /// What the models of pictures (`p:`) and films (`f:`) can do, as a public list describes them
    #[serde(default)]
    pub twins: HashMap<String, Limits>,
    /// The same model at every provider: short name → what each one says
    #[serde(skip)]
    index: HashMap<String, Vec<(usize, String)>>,
    #[serde(skip)]
    loose_index: HashMap<String, Vec<(usize, String)>>,
}

/// "nvidia/Nemotron-3_5-Super:free" and "nemotron-3.5-super" are the same model.
fn short(id: &str) -> String {
    facts::plain(id.rsplit('/').next().unwrap_or(id).split(':').next().unwrap_or(id))
}

/// Without the words of a copy: how it is packed, when it came out.
fn loose(id: &str) -> String {
    let l = id.rsplit('/').next().unwrap_or(id).split(':').next().unwrap_or(id).to_lowercase();
    let maker = id.split('/').next().filter(|m| *m != id).map(str::to_lowercase).unwrap_or_default();
    const COPY: [&str; 18] = ["fp4", "fp8", "fp16", "bf16", "int4", "int8", "awq", "gptq", "gguf", "nvfp4", "nf4", "latest", "turbo", "fast", "free", "preview", "beta", "exp"];
    let words: Vec<&str> = l.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty() && !COPY.contains(w)).collect();
    let words = if words.len() > 2 && words[0] == maker { &words[1..] } else { &words[..] };
    let dated = words.last().is_some_and(|w| (w.len() == 4 || w.len() >= 6) && w.chars().all(|c| c.is_ascii_digit()));
    words[..words.len() - usize::from(dated && words.len() > 2)].concat()
}

/// Does it say how a model reasons, and not only that it does?
pub fn tells(t: &str) -> bool { !matches!(t, "" | facts::REASONS | facts::FIXED) }

/// The one said most often; between two, the smaller.
fn most<T: Ord + Clone + std::hash::Hash>(l: impl Iterator<Item = T>) -> Option<T> {
    let mut n: HashMap<T, usize> = HashMap::new();
    for x in l { *n.entry(x).or_default() += 1; }
    n.into_iter().max_by(|(a, i), (b, j)| i.cmp(j).then_with(|| b.cmp(a))).map(|(x, _)| x)
}

impl Book {
    /// From the catalogue as it is published.
    fn read(v: &Value) -> Book {
        let shops = v.as_object().into_iter().flatten().map(|(id, p)| Shop {
            id: id.clone(), name: p["name"].as_str().unwrap_or(id).to_string(), api: p["api"].as_str().filter(|a| a.starts_with("http") && !a.contains(['$', '{'])).unwrap_or("").trim_end_matches('/').to_string(),
            doc: p["doc"].as_str().unwrap_or("").to_string(),
            models: p["models"].as_object().into_iter().flatten().map(|(id, m)| {
                let k = facts::makes_of(m);
                let outs: String = [(k.text, 't'), (k.image, 'i'), (k.video, 'v')].into_iter().filter(|x| x.0).map(|x| x.1).chain(k.mute().then_some('-')).collect();
                (id.clone(), Known(facts::ctx_of(m).unwrap_or(0), facts::think_of(m).unwrap_or_default(), outs, facts::cost_of(m).unwrap_or_default(), facts::sees_of(m)))
            }).collect(),
        }).collect();
        Book { at: chrono::Utc::now().timestamp(), form: FORM, shops, ..Default::default() }.ready()
    }
    fn ready(mut self) -> Book {
        self.index.clear();
        self.loose_index.clear();
        for (i, s) in self.shops.iter().enumerate() {
            for id in s.models.keys() {
                self.index.entry(short(id)).or_default().push((i, id.clone()));
                self.loose_index.entry(loose(id)).or_default().push((i, id.clone()));
            }
        }
        self
    }

    /// The providers behind an address: the ones with the same host or, when the catalogue has no address, the same name.
    pub fn shops_at(&self, base: &str) -> Vec<&Shop> {
        let Some(host) = door::host(base) else { return vec![] };
        let mut same: Vec<&Shop> = self.shops.iter().filter(|s| door::host(&s.api).is_some_and(|h| h == host)).collect();
        // more than one at the same host: the nearest address first
        same.sort_by_key(|s| std::cmp::Reverse(base.trim_end_matches('/').bytes().zip(s.api.bytes()).take_while(|(a, b)| a == b).count()));
        if !same.is_empty() { return same; }
        let labels: Vec<&str> = host.split('.').collect();
        let (name, whole) = (labels.len().checked_sub(2).map(|i| labels[i]).unwrap_or(""), facts::plain(&labels[labels.len().saturating_sub(2)..].concat()));
        self.shops.iter().filter(|s| s.id == name || s.id == whole || s.id.len() > 4 && name.starts_with(&s.id)).collect()
    }

    /// What is known of a model of the provider at `base`. The price is only its own: elsewhere it is another one.
    pub fn find(&self, base: &str, id: &str) -> Option<Known> {
        let here = self.shops_at(base);
        let (name, bare) = (short(id), loose(id));
        for s in &here {
            if let Some(k) = s.models.get(id).or_else(|| s.models.iter().find(|(m, _)| short(m) == name).map(|x| x.1)) {
                let how = Some(k.1.clone()).filter(|t| tells(t)).or_else(|| self.reasons(id)).unwrap_or_else(|| k.1.clone());
                return Some(Known(k.0, how, k.2.clone(), k.3.clone(), k.4));
            }
        }
        let everywhere = |all: Vec<&Known>| (!all.is_empty()).then(|| Known(
            most(all.iter().map(|k| k.0).filter(|n| *n > 0)).unwrap_or(0),
            self.reasons(id).or_else(|| most(all.iter().map(|k| k.1.clone()).filter(|t| !t.is_empty()))).unwrap_or_default(),
            most(all.iter().map(|k| k.2.clone()).filter(|t| !t.is_empty())).unwrap_or_default(), String::new(), most(all.iter().filter_map(|k| k.4))));
        let same: Vec<&Known> = self.index.get(&name).into_iter().flatten().filter_map(|(i, m)| self.shops[*i].models.get(m)).collect();
        everywhere(same).or_else(|| everywhere(self.loose_index.get(&bare).into_iter().flatten().filter_map(|(i, m)| self.shops[*i].models.get(m)).collect()))
    }

    /// How a model reasons, by what is said of it everywhere: the answer given most often, among who gives one.
    fn reasons(&self, id: &str) -> Option<String> {
        let of = |l: Option<&Vec<(usize, String)>>| most(l.into_iter().flatten().filter_map(|(i, m)| self.shops[*i].models.get(m)).map(|k| k.1.clone()).filter(|t| !t.is_empty() && t != facts::REASONS));
        of(self.index.get(&short(id))).or_else(|| of(self.loose_index.get(&loose(id))))
    }

    /// The levels of a model known only by the name of its file ("Acme-4.1-Flash-Q4_K_M.gguf"): the longest name it begins with.
    pub fn levels_of_file(&self, file: &str) -> Option<String> {
        let name = facts::plain(file.rsplit(['/', '\\']).next().unwrap_or(file));
        let (_, l) = self.index.iter().filter(|(k, _)| k.len() >= 6 && name.starts_with(k.as_str())).max_by_key(|(k, _)| k.len())?;
        self.reasons(&l.first()?.1).filter(|t| t.split(' ').filter(|w| super::LEVELS.contains(w)).count() > 1)
    }

    /// The same model at another provider: its shapes, how long, how many photos.
    pub fn twin(&self, id: &str, video: bool) -> Option<&Limits> { self.twins.get(&format!("{}:{}", if video { 'f' } else { 'p' }, short(id))) }

    /// Providers for the search of the page: name, address, how many models. The ones without an address are left out.
    pub fn names(&self) -> Vec<Value> {
        let mut l: Vec<&Shop> = self.shops.iter().filter(|s| !s.api.is_empty()).collect();
        l.sort_by_key(|s| s.name.to_lowercase());
        l.iter().map(|s| json!({ "name": s.name, "base": s.api, "models": s.models.len() })).collect()
    }
}

static BOOK: Mutex<Option<Arc<Book>>> = Mutex::new(None);

/// The catalogue: from memory, from this device, or downloaded again when it is older than `hours`.
pub async fn book(http: &reqwest::Client, hours: i64) -> Option<Arc<Book>> {
    let fresh = |b: &Book| chrono::Utc::now().timestamp() - b.at < hours * 3600;
    let mut had = BOOK.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(b) = had.as_ref().filter(|b| fresh(b)) { return Some(b.clone()); }
    let file = super::data_dir().map(|d| d.join(FILE));
    if had.is_none() {
        let f = file.clone();
        had = tokio::task::spawn_blocking(move || serde_json::from_slice::<Book>(&std::fs::read(f?).ok()?).ok().filter(|b| b.form == FORM).map(|b| Arc::new(b.ready()))).await.ok().flatten();
    }
    let new = if had.as_ref().is_some_and(|b| fresh(b)) { None } else { download(http).await };
    if let Some(b) = &new {
        if let Some(f) = file {
            let b = Arc::clone(b);
            let _ = tokio::task::spawn_blocking(move || {
                if let Ok(bytes) = serde_json::to_vec(&*b) {
                    let _ = crate::storage::atomic_write(&f, &bytes, false);
                }
            }).await;
        }
    }
    let b = new.or(had)?;
    *BOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some(b.clone());
    Some(b)
}

async fn download(http: &reqwest::Client) -> Option<Arc<Book>> {
    // the app under test reads a catalogue of its own
    let at = std::env::var("COLAB_AB_CATALOGUE").ok().filter(|_| cfg!(test) || std::env::var_os("COLAB_AB_SELFTEST").is_some());
    if cfg!(test) && at.is_none() { return None; }
    let page = |u: String| async move { http.get(u).timeout(Duration::from_secs(40)).send().await.ok()?.error_for_status().ok()?.bytes().await.ok() };
    let (bytes, twins) = tokio::join!(page(at.clone().unwrap_or_else(|| CATALOGUE.into())), futures_util::future::join_all(TWINS.iter().filter(|_| at.is_none()).map(|(u, video)| async move { Some((*video, page(u.to_string()).await?)) })));
    tokio::task::spawn_blocking(move || {
        let mut b = Book::read(&serde_json::from_slice::<Value>(&bytes?).ok()?);
        for (video, l) in twins.into_iter().flatten() {
            for m in serde_json::from_slice::<Value>(&l).map(|v| facts::list_of(&v)).unwrap_or_default() {
                if let Some(id) = facts::id_of(&m) { b.twins.insert(format!("{}:{}", if video { 'f' } else { 'p' }, short(&id)), Limits::of_model(&m, video)); }
            }
        }
        (!b.shops.is_empty()).then(|| Arc::new(b))
    }).await.ok().flatten()
}

/// The size of one model that no list tells: asked to who made it, then to the server. (tokens, how it was found)
pub async fn look_for(http: &reqwest::Client, base: &str, root: &str, sign: &str, key: &str, model: &str) -> Option<(u64, &'static str)> {
    if let Some(n) = from_server(http, base, root, sign, key, model).await { return Some((n, "server")); }
    if let Some(n) = from_its_page(http, model).await { return Some((n, "page")); }
    ask(http, root, sign, key, model).await.map(|n| (n, "asked"))
}

/// Open models have a page with their settings.
async fn from_its_page(http: &reqwest::Client, model: &str) -> Option<u64> {
    let name = model.split(':').next().unwrap_or(model);
    if cfg!(test) || name.split('/').count() != 2 || name.contains(['?', '#', '%', ' ']) { return None; }
    let r = http.get(format!("https://huggingface.co/{name}/raw/main/config.json")).timeout(Duration::from_secs(10)).send().await.ok()?.error_for_status().ok()?;
    facts::ctx_of(&r.json::<Value>().await.ok()?)
}

/// The programs people run at home (llama.cpp, LM Studio, Ollama, LiteLLM, TGI, KoboldCpp) say it at an address of their own.
async fn from_server(http: &reqwest::Client, base: &str, root: &str, sign: &str, key: &str, model: &str) -> Option<u64> {
    let u = url::Url::parse(base).ok()?;
    let house = u.origin().ascii_serialization();
    let get = |a: String| async move {
        let r = door::signed(http.get(a), sign, key).timeout(Duration::from_secs(6)).send().await.ok()?.error_for_status().ok()?;
        r.json::<Value>().await.ok()
    };
    let one = |v: &Value| facts::list_of(v).iter().find(|m| facts::id_of(m).is_some_and(|i| i == model)).and_then(facts::ctx_of);
    let (own, props, studio, lite, tgi, kobold, ollama) = tokio::join!(
        get(format!("{root}/models/{model}")), get(format!("{house}/props")), get(format!("{house}/api/v0/models")), get(format!("{house}/model/info")), get(format!("{house}/info")), get(format!("{house}/api/v1/config/max_context_length")),
        async { http.post(format!("{house}/api/show")).json(&json!({ "model": model })).timeout(Duration::from_secs(6)).send().await.ok()?.error_for_status().ok()?.json::<Value>().await.ok() });
    own.as_ref().filter(|v| facts::id_of(v).is_some()).and_then(facts::ctx_of)
        .or_else(|| props.as_ref().and_then(facts::ctx_of)).or_else(|| studio.as_ref().and_then(one)).or_else(|| lite.as_ref().and_then(one))
        .or_else(|| ollama.as_ref().and_then(facts::ctx_of)).or_else(|| tgi.as_ref().and_then(facts::ctx_of)).or_else(|| kobold.as_ref().and_then(|v| facts::tokens(&v["value"])))
}

/// A server asked for an answer longer than any memory refuses, and says how much it has. Nothing is written, nothing is spent;
/// where it accepts, the line is closed at the first word.
async fn ask(http: &reqwest::Client, root: &str, sign: &str, key: &str, model: &str) -> Option<u64> {
    for word in ["max_tokens", "max_completion_tokens"] {
        let mut body = json!({ "model": model, "messages": [{ "role": "user", "content": "ok" }], "stream": true });
        body[word] = json!(99_999_999);
        let r = door::signed(http.post(format!("{root}/chat/completions")), sign, key).json(&body).timeout(Duration::from_secs(20)).send().await.ok()?;
        if r.status().is_success() { return None; }
        let why = r.text().await.ok()?;
        if let Some(n) = size_in(&why) { return Some(n); }
        if !why.contains("max_completion_tokens") { return None; }
    }
    None
}

/// The context told by a refusal: "maximum context length is 131072 tokens. However, you requested…", "215000 tokens > 200000 maximum",
/// "exceeds the available context size (8192 tokens)". The limit of the answer is another thing.
pub fn size_in(err: &str) -> Option<u64> {
    use std::sync::LazyLock;
    static SAID: LazyLock<Vec<regex::Regex>> = LazyLock::new(|| [
        r"context[ _](?:length|window|size|limit)[^0-9]{0,60}?(\d[\d,._]*[km]?)\b",
        r"(?:maximum|max|limit)[^0-9.;]{0,30}(?:context|prompt|input|total)[^0-9.;]{0,50}?(\d[\d,._]*[km]?)\b",
        r"(?:prompt|input|context)[^;]{0,120}?(?:maximum|limit)[^0-9.;]{0,50}?(\d[\d,._]*[km]?)\b",
        r"(?:prompt|input|context)[^;]{0,120}?(\d[\d,_]*)\s*(?:tokens?\s*)?(?:maximum|max\b|limit)",
    ].iter().map(|r| regex::Regex::new(r).unwrap()).collect());
    let low = err.to_lowercase();
    if !["context", "prompt", "input"].iter().any(|w| low.contains(w)) { return None; }
    SAID.iter().find_map(|r| {
        let n = facts::tokens(&Value::String(r.captures(&low)?[1].trim_end_matches(['.', ',']).to_string()))?;
        (1024..=100_000_000).contains(&n).then_some(n).filter(|n| *n != 99_999_999)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "It reasons" is not how: the levels come from who tells them, here or elsewhere.
    #[test]
    fn levels_told_by_others() {
        let m = |o: Value| json!({ "reasoning": true, "reasoning_options": o });
        let e = |l: &[&str]| json!([{ "type": "effort", "values": l }]);
        let b = Book::read(&json!({
            "gate": { "api": "https://api.gate.dev/v1", "models": { "acme/star-4.1": m(e(&["none", "low", "high", "max"])), "acme/mute-2": m(json!([])), "acme/moon-3": { "reasoning": true } } },
            "acme": { "api": "https://api.acme.dev", "models": { "star-4.1": m(e(&["low", "high", "max"])), "mute-2": m(json!([])), "moon-3": m(json!([{ "type": "toggle" }])), "star-4.1-mini": m(e(&["low", "medium"])) } },
            "shop": { "api": "https://shop.dev/v1", "models": { "moon-3": m(json!([{ "type": "toggle" }])), "star-4.1": m(e(&["low", "high", "max"])) } } }));
        let of = |base: &str, id: &str| b.find(base, id).unwrap().1;
        assert_eq!(of("https://api.gate.dev/v1", "acme/star-4.1"), "low high max none", "its own word first");
        assert_eq!((of("https://api.gate.dev/v1", "acme/moon-3"), of("https://api.gate.dev/v1", "acme/mute-2")), ("none".into(), facts::FIXED.into()));
        assert_eq!(of("http://192.168.1.9:4000", "acme/star-4.1"), "low high max", "a provider nobody knows");
        // the file of a server of one's own
        assert_eq!(b.levels_of_file("/content/models/Star-4.1-Q4_K_M.gguf").as_deref(), Some("low high max"));
        assert_eq!(b.levels_of_file("star-4.1-mini-UD-IQ2_XS.gguf").as_deref(), Some("low medium"));
        assert_eq!((b.levels_of_file("moon-3-Q8_0.gguf"), b.levels_of_file("another.gguf")), (None, None));
    }


    fn some() -> Book {
        Book::read(&json!({
            "nvidia": { "name": "Nvidia", "api": "https://integrate.api.nvidia.com/v1", "models": { "nvidia/nemotron-3.5-super-vl-120b-a12b": { "id": "x", "limit": { "context": 1048576, "output": 131072 }, "reasoning_options": [{ "type": "effort", "values": ["none", "low", "high"] }], "modalities": { "output": ["text"] }, "cost": { "input": 0, "output": 0 } }, "qwen/qwen-image": { "limit": { "context": 0 }, "modalities": { "output": ["image"] } } } },
            "groq": { "name": "Groq", "models": { "openai/gpt-oss-120b": { "limit": { "context": 131072 }, "cost": { "input": 0.15, "output": 0.6 } } } },
            "xai": { "name": "xAI", "models": { "grok-4.7": { "limit": { "context": 2000000 } } } },
            "a": { "name": "A", "api": "https://a.dev/v1", "models": { "meta/llama-9-70b": { "limit": { "context": 65536 } } } },
            "b": { "name": "B", "api": "https://b.dev/v1", "models": { "llama-9-70b": { "limit": { "context": 262144 } } } },
            "c": { "name": "C", "api": "https://c.dev/v1", "models": { "meta-llama/Llama-9-70B": { "limit": { "context": 262144 } } } }
        }))
    }

    #[test]
    fn what_a_list_leaves_out_is_in_the_catalogue() {
        let b = some();
        let k = b.find("https://integrate.api.nvidia.com", "nvidia/nemotron-3.5-super-vl-120b-a12b").unwrap();
        assert_eq!((k.0, k.1.as_str(), k.2.as_str(), k.3.as_str()), (1048576, "low high none", "t", ""));
        assert_eq!(b.find("https://integrate.api.nvidia.com", "qwen/qwen-image").unwrap().2, "i");
        // no address in the catalogue: the name of the site is enough
        assert_eq!(b.find("https://api.groq.com/openai", "openai/gpt-oss-120b").unwrap(), Known(131072, String::new(), String::new(), "0.15/0.6".into(), None));
        assert_eq!(b.find("https://api.x.ai", "grok-4.7").unwrap().0, 2000000);
        // a provider nobody knows: what most of the others say, without their price
        assert_eq!(b.find("https://mai-visto.example/v1", "meta-llama/Llama-9-70B").unwrap().0, 262144);
        assert_eq!(b.find("https://mai-visto.example/v1", "nvidia/NVIDIA-Nemotron-3_5-Super-VL-120B-A12B-FP8").unwrap().0, 1048576);
        assert_eq!(b.find("https://mai-visto.example/v1", "openai/gpt-oss-120b:free").unwrap().3, "");
        assert!(b.find("https://mai-visto.example/v1", "un-altro-modello").is_none());
        assert_eq!(b.names().len(), 4);
        // it comes back the same from the disk
        let again: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        assert_eq!(again.ready().find("https://mai-visto.example/v1", "llama-9-70b").unwrap().0, 262144);
    }

    /// The words of real services.
    #[test]
    fn a_refusal_tells_the_size() {
        for (e, n) in [
            ("This model's maximum context length is 131072 tokens. However, you requested 140000 tokens (123616 in the messages, 16384 in the completion).", Some(131072)),
            ("'max_tokens' or 'max_completion_tokens' is too large: 99999999. This model's maximum context length is 262144 tokens and your request has 12 input tokens (99999999 > 262144 - 12).", Some(262144)),
            ("prompt is too long: 215000 tokens > 200000 maximum", Some(200000)),
            ("This model's maximum prompt length is 131072 but the request contains 150000 tokens.", Some(131072)),
            ("The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).", Some(1048576)),
            ("the request exceeds the available context size (8192 tokens), try increasing it", Some(8192)),
            ("Please reduce the length of the messages or completion. Current length is 140000 while limit is 65536 (context)", None),
            ("Input length 9000 exceeds the maximum allowed input length of 8,192 tokens", Some(8192)),
            ("max_tokens is too large: 99999999. This model supports at most 16384 completion tokens, whereas you provided 99999999.", None),
            ("`max_tokens` must be less than or equal to `32768`", None),
            ("You exceeded your current quota", None),
        ] { assert_eq!(size_in(e), n, "{e}"); }
    }

    /// `ELENCO=<api.json> cargo test --lib real_catalogue -- --ignored --nocapture`
    #[ignore]
    #[test]
    fn real_catalogue() {
        let v: Value = serde_json::from_slice(&std::fs::read(std::env::var("ELENCO").unwrap()).unwrap()).unwrap();
        let t = std::time::Instant::now();
        let b = Book::read(&v);
        println!("fornitori {} · letto in {:?} · sul disco {} KB", b.shops.len(), t.elapsed(), serde_json::to_vec(&b).unwrap().len() / 1024);
        for (base, id) in [("https://integrate.api.nvidia.com", "nvidia/nemotron-3.5-super-vl-120b-a12b"), ("https://integrate.api.nvidia.com", "nvidia/nemotron-3.5-lightning-30b-a3b"), ("https://integrate.api.nvidia.com", "nvidia/nemotron-3-ultra-550b-a55b"),
            ("https://integrate.api.nvidia.com", "google/gemma-3-12b-it"), ("https://api.deepseek.com", "deepseek-v4-pro"), ("https://api.openai.com", "gpt-6.3-astra"), ("https://api.groq.com/openai", "openai/gpt-oss-120b"), ("https://mai-visto.example/v1", "NVIDIA-Nemotron-3.5-Super-VL-120B-A12B"), ("https://api.anthropic.com", "claude-opus-5-6")] {
            println!("{base} {id} → {:?}", b.find(base, id));
        }
    }
}
