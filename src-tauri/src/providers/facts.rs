//! Reading a model as its provider describes it. Every service has its own words for the same things ("context_length",
//! "max_model_len", "limit": {"context": …}, "info": {"contextLength": …}): what counts here is what a word is made of and
//! where it stands, so a service never seen before is read like the others.

use super::LEVELS;
use serde_json::Value;
use std::collections::VecDeque;

/// A name without its dressing: "max_model_len", "maxModelLen" and "max-model-len" are the same.
pub fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Every value inside, the nearest first, with the names that lead to it. What is in a list has the name of the list.
pub fn inside(v: &Value) -> Vec<(Vec<String>, &Value)> {
    let (mut all, mut row) = (vec![], VecDeque::from([(Vec::<String>::new(), v)]));
    while let Some((way, v)) = row.pop_front() {
        if way.len() > 6 || all.len() > 5000 { continue; }
        match v {
            Value::Object(o) => for (k, x) in o {
                let mut w = way.clone();
                w.push(plain(k));
                all.push((w.clone(), x));
                if x.is_object() || x.is_array() { row.push_back((w, x)); }
            },
            Value::Array(l) => row.extend(l.iter().take(60).filter(|x| x.is_object() || x.is_array()).map(|x| (way.clone(), x))),
            _ => {}
        }
    }
    all
}

/// 131072, "131,072", "128k tokens", "1M", 1048576.0
pub fn tokens(v: &Value) -> Option<u64> {
    if let Some(n) = v.as_f64() { return (n >= 1.0).then_some(n as u64); }
    let t = v.as_str()?.trim().to_lowercase().replace([',', '_', ' '], "");
    let t = t.trim_end_matches("tokens").trim_end_matches("token");
    let (digits, times) = [('k', 1e3), ('m', 1e6)].into_iter().find_map(|(c, n)| t.strip_suffix(c).map(|d| (d, n))).unwrap_or((t, 1.0));
    digits.parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| (n * times) as u64)
}

const SOMETHING_ELSE: [&str; 13] = ["pric", "cost", "cach", "over", "above", "output", "completion", "search", "rate", "support", "tier", "url", "recommend"];

/// The context window, in tokens.
pub fn ctx_of(m: &Value) -> Option<u64> {
    let mut best: Option<(u8, usize, u64)> = None;
    for (way, v) in inside(m) {
        let Some(n) = tokens(v).filter(|n| (1024..=100_000_000).contains(n)) else { continue };
        if way.iter().any(|w| SOMETHING_ELSE.iter().any(|x| w.contains(x))) { continue; }
        let (k, parent) = (way.last().map(String::as_str).unwrap_or(""), way.len().checked_sub(2).map(|i| way[i].as_str()).unwrap_or(""));
        let has = |l: &[&str]| l.iter().any(|x| k.contains(x));
        let rank = if k.contains("context") || matches!(k, "nctx" | "ctx" | "ctxlen" | "ctxsize" | "maxctx") { 0 }
            else if has(&["input", "prompt"]) && has(&["token", "len", "size"]) && (has(&["max", "limit"]) || parent.contains("limit")) { 1 }
            else if has(&["maxmodellen", "maxseqlen", "maxsequencelen", "maxposition", "modelmaxlen", "maxtotaltoken", "tokenlimit", "maxlength", "nctxtrain", "windowsize"]) { 2 }
            else { continue };
        // the server at work before what the model was trained for; the nearest before the ones deeper inside
        if best.is_none_or(|(r, d, _)| (rank, way.len()) < (r, d)) { best = Some((rank, way.len(), n)); }
    }
    best.map(|(.., n)| n)
}

/// The words of a list, also when each one is in its own box: ["low", "high"], [{"effort": "low"}, …].
fn words(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| {
        x.as_str().or_else(|| ["value", "effort", "level", "id", "name", "type"].iter().find_map(|k| x[*k].as_str())).map(str::to_lowercase)
    }).collect()
}

/// Does it look at pictures? None = it does not say.
pub fn sees_of(m: &Value) -> Option<bool> {
    let all = inside(m);
    let picture = |w: &str| { let k = plain(w); ["image", "vision", "picture", "multimodal"].iter().any(|x| k.contains(x)) };
    // what goes in, said as such: "input_modalities", "modalities": {"input": …}, "modality": "text+image->text"
    for (way, v) in all.iter().filter(|(way, _)| way.len() <= 3) {
        let (k, before) = (way.last().map(String::as_str).unwrap_or(""), way[..way.len() - 1].iter().any(|w| w.contains("modal")));
        if k.contains("input") && (k.contains("modal") || before || k.ends_with("types")) {
            let l = match v { Value::String(s) => s.split([',', '+', ' ']).map(str::to_lowercase).collect(), _ => words(v) };
            if !l.is_empty() { return Some(l.iter().any(|w| picture(w))); }
        }
        if let Some((from, _)) = v.as_str().filter(|_| k.contains("modal")).and_then(|s| s.split_once("->")) { return Some(picture(from)); }
        if let Some(from) = v.as_str().filter(|_| matches!(k, "pipelinetag" | "task" | "type")).and_then(|s| s.split_once("-to-")).map(|x| x.0) { if from.contains("text") { return Some(picture(from)); } }
    }
    for (way, v) in all.iter().filter(|(way, _)| way.len() <= 3) {
        let k = way.last().map(String::as_str).unwrap_or("");
        // "supports_vision": true, "capabilities": {"vision": false}; pictures made are another thing
        if let Some(yes) = v.as_bool() { if picture(k) && !["gen", "output", "edit", "create"].iter().any(|x| k.contains(x)) { return Some(yes); } }
        if v.is_array() && ["capabilities", "features", "supportedfeatures", "tags"].contains(&k) && words(v).iter().any(|w| { let k = plain(w); k.contains("vision") || k.contains("multimodal") || k.contains("image") && (k.contains("input") || k.contains("understand")) }) { return Some(true); }
    }
    None
}

/// "It reasons", and nothing of how: not a level is told, so who knows more is asked (the public catalogue, the guides, and at last
/// the model itself, when it refuses). Never saved.
pub const REASONS: &str = "?";
/// It reasons, and the list of what can be chosen is there and empty.
pub const FIXED: &str = "!";

/// How it reasons, in the short form saved with the provider (see `Thinking`), or one of the two words above. None = it does not say.
pub fn think_of(m: &Value) -> Option<String> {
    let all = inside(m);
    let about = |way: &[String]| way.iter().any(|w| ["reason", "effort", "think"].iter().any(|x| w.contains(x))) && !way.iter().any(|w| ["pric", "cost", "token", "default", "budget"].iter().any(|x| w.contains(x)));
    let yes = |name: &[&str]| all.iter().any(|(way, v)| about(way) && v.as_bool() == Some(true) && way.last().is_some_and(|k| name.iter().any(|n| k.contains(n))));
    let off = |l: &[String]| l.iter().any(|w| matches!(w.as_str(), "none" | "off" | "disabled" | "toggle"));
    let text = |levels: Vec<&str>, off: bool| levels.into_iter().chain(off.then_some("none")).collect::<Vec<_>>().join(" ");
    // the levels, by name
    let lists: Vec<Vec<String>> = all.iter().filter(|(way, v)| v.is_array() && about(way)).map(|(_, v)| words(v)).collect();
    // the switch and the levels can be in two boxes: [{"type": "toggle"}, {"type": "effort", "values": […]}]
    let switch = lists.iter().any(|l| off(l));
    for said in &lists {
        let levels: Vec<&str> = LEVELS.into_iter().filter(|l| said.iter().any(|s| s == l)).collect();
        if !levels.is_empty() {
            let mandatory = all.iter().find(|(w, _)| about(w) && w.last().is_some_and(|k| k.contains("mandatory") || k.contains("required"))).and_then(|(_, v)| v.as_bool());
            return Some(text(levels, switch || mandatory == Some(false) || yes(&["toggle", "disable", "optional"])));
        }
    }
    if switch { return Some("none".into()); } // only on and off
    let empty = all.iter().any(|(way, v)| v.as_array().is_some_and(|l| l.is_empty()) && about(way) && way.last().is_some_and(|k| ["option", "effort", "level"].iter().any(|x| k.contains(x))));
    // yes or no
    let told = all.iter().filter(|(way, v)| way.len() <= 3 && v.is_boolean() && about(way)).find(|(way, _)| {
        way.last().is_some_and(|k| ["reasoning", "thinking", "reason", "think", "enabled", "supported", "supportsreasoning", "supportsthinking", "isreasoning", "hasreasoning"].contains(&k.as_str()) || k.ends_with("reasoning") || k.ends_with("thinking"))
    });
    if let Some((_, v)) = told { return Some(if v.as_bool() != Some(true) { "-" } else if empty { FIXED } else { REASONS }.into()); }
    // a list of what it can do, or of the settings it takes
    let lists = all.iter().filter(|(way, v)| way.len() <= 3 && v.is_array() && way.last().is_some_and(|k| ["capabilit", "feature", "parameter", "param", "tag"].iter().any(|x| k.contains(x))));
    for (way, v) in lists {
        let said = words(v);
        if said.iter().any(|w| w.contains("reason") || w.contains("think")) { return Some(REASONS.into()); }
        if way.last().is_some_and(|k| k.contains("param")) && said.iter().any(|w| w == "temperature" || w == "max_tokens" || w == "tools") { return Some("-".into()); }
    }
    None
}

/// What comes out of a model. `sure` = its description lists what comes out, it is not only told from its trade.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Makes { pub said: bool, pub sure: bool, pub text: bool, pub image: bool, pub video: bool }

impl Makes {
    /// Neither words nor pictures nor videos: search by meaning, voices, filters…
    pub fn mute(&self) -> bool { self.said && !(self.text || self.image || self.video) }
    /// The same model written more than once, each time for another use.
    pub fn and(self, o: Makes) -> Makes { Makes { said: self.said || o.said, sure: self.sure || o.sure, text: self.text || o.text, image: self.image || o.image, video: self.video || o.video } }
    /// The last word on a model, from its descriptions, from the public catalogue ("t", "i", "v", "-") and from its name.
    pub fn settle(self, id: &str, catalogue: &str) -> Makes {
        if self.sure { return self; }
        let name = makes_by_name(id);
        let (image, video) = (self.image || name.image || catalogue == "i", self.video || name.video || catalogue.contains('v'));
        let mute = self.mute() || name.mute() || !self.said && catalogue == "-";
        Makes { said: true, sure: false, text: !mute && (self.text || !self.said && !(image || video) || catalogue.contains('t')), image: image && !mute, video: video && !mute }
    }
    fn add(&mut self, word: &str) -> bool {
        match what(word) {
            Some('t') => self.text = true,
            Some('i') => self.image = true,
            Some('v') => self.video = true,
            Some(_) => {}
            None => return false,
        }
        self.said = true;
        true
    }
}

/// What a word says of the result: 't' text, 'i' pictures, 'v' videos, '-' something else. None = it says nothing.
fn what(word: &str) -> Option<char> {
    let low = word.trim().to_lowercase();
    // "text+image->text", "image-text-to-text", "txt2img": what counts is where it gets
    let out = low.rsplit("->").next().unwrap_or(&low);
    let out = ["-to-", "_to_", " to ", "2"].iter().find_map(|s| out.rsplit_once(s).map(|x| x.1).filter(|x| x.chars().all(|c| !c.is_ascii_digit()))).unwrap_or(out);
    let k = plain(out);
    let has = |l: &[&str]| l.iter().any(|x| k.contains(x));
    if k.is_empty() { return None; }
    if has(&["embed", "rerank", "moderat", "speech", "audio", "transcri", "tts", "stt", "asr", "music", "classif", "detect", "decision", "rank", "voice", "segment", "guard", "evaluat", "extract", "realtime"]) { return Some('-'); }
    if matches!(k.as_str(), "i2v" | "t2v" | "v2v" | "r2v") || has(&["video"]) && !has(&["understand", "input"]) || k.contains("predictlongrunning") { return Some('v'); }
    if matches!(k.as_str(), "i2i" | "t2i" | "img") || has(&["image", "picture", "imagine"]) && !has(&["understand", "input", "caption"]) { return Some('i'); }
    if has(&["chat", "text", "llm", "completion", "language", "generatecontent", "messages", "responses", "code", "vlm", "vision", "multimodal", "instruct"]) { return Some('t'); }
    None
}

/// Only what the description says; a name is not enough (see `makes_by_name`).
pub fn makes_of(m: &Value) -> Makes {
    let (all, mut out) = (inside(m), Makes::default());
    // who writes down a voice or gives marks has words coming out too, but nobody can talk with it: its trade counts more
    if ["type", "model_type", "task", "category", "kind", "pipeline_tag"].iter().filter_map(|k| m[*k].as_str()).any(|w| what(w) == Some('-')) { return Makes { said: true, sure: true, ..Default::default() }; }
    let each = |v: &Value, f: &mut dyn FnMut(&str)| match v { Value::String(s) => f(s), Value::Array(_) => words(v).iter().for_each(|w| f(w)), _ => {} };
    // what comes out, said as such: "output_modalities", "modalities": {"output": …}, "modality": "text->image"
    for (way, v) in all.iter().filter(|(way, _)| way.len() <= 3) {
        let (k, before) = (way.last().map(String::as_str).unwrap_or(""), way[..way.len() - 1].iter().any(|w| w.contains("modal")));
        // one that says to make everything says nothing: its name is more exact
        if k.contains("output") && ["text", "image", "video", "audio"].iter().all(|t| words(v).iter().any(|w| w == t)) {
            let named = makes_by_name(&id_of(m).unwrap_or_default());
            return Makes { said: true, sure: true, text: true, image: named.image, video: named.video };
        }
        if k.contains("output") && (k.contains("modal") || before || k.ends_with("types")) { each(v, &mut |w| { out.add(w); }); }
        if let Some((_, after)) = v.as_str().filter(|_| k.contains("modal")).and_then(|s| s.split_once("->")) { after.split(['+', ',']).for_each(|w| { out.add(w); }); }
        if out.said { out.sure = true; return out; }
    }
    // the kind of model
    const KINDS: [&str; 15] = ["type", "modeltype", "task", "tasks", "tasktype", "category", "categories", "kind", "mode", "pipelinetag", "modality", "subtype", "modelkind", "usecase", "capabilities"];
    for (way, v) in all.iter().filter(|(way, _)| way.len() <= 2) {
        if way.last().is_some_and(|k| KINDS.contains(&k.as_str())) { each(v, &mut |w| { out.add(w); }); }
        // "capabilities": {"image_generation": true}
        if v.as_bool() == Some(true) && way.last().is_some_and(|k| k.contains("gen") && (k.contains("image") || k.contains("video"))) { out.add(way.last().unwrap()); }
    }
    if out.said { return out; }
    // where it answers: "supported_endpoints": ["/v1/chat/completions"]
    for (_, v) in all.iter().filter(|(way, _)| way.len() <= 2 && way.last().is_some_and(|k| (k.contains("endpoint") || k.contains("method")) && !k.contains("pric"))) {
        // an address that is none of the known ones is another trade; a plain word ("openai") says nothing
        each(v, &mut |w| { if !out.add(w) && w.contains('/') { out.said = true; } });
    }
    out
}

/// The names people know, for the lists that only have names.
pub fn makes_by_name(id: &str) -> Makes {
    let l = id.to_lowercase();
    let words: Vec<&str> = l.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let is = |set: &[&str]| words.iter().any(|w| set.iter().any(|x| w.strip_prefix(x).is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()))));
    let video = is(&["video", "t2v", "i2v", "veo", "sora", "kling", "seedance", "hailuo", "runway", "pixverse", "vidu", "cogvideox", "hunyuanvideo", "mochi", "ltx", "happyhorse", "omni"]) && !is(&["detector", "understanding", "caption"])
        && (!is(&["omni"]) || l.contains("gemini-omni"));
    let image = !video && (is(&["image", "dall", "imagen", "flux", "sdxl", "sd3", "seedream", "recraft", "ideogram", "midjourney", "t2i", "kontext", "photon", "riverflow"]) || l.contains("stable-diffusion") || l.contains("nano-banana"));
    let mute = is(&["embed", "embedqa", "embedding", "embeddings", "rerank", "reranker", "retriever", "nvclip", "clip", "gliner", "guard", "nemoguard", "moderation", "whisper", "tts", "asr", "stt", "transcribe", "detector", "realtime", "speech"]);
    Makes { said: video || image || mute, image, video, ..Default::default() }
}

/// Dollars for a million tokens, read and written ("0.3/2.5"). A figure for one token is told from one for a million by its size.
pub fn cost_of(m: &Value) -> Option<String> {
    let (read, written) = prices_of(m)?;
    // two figures are enough to choose
    let short = |n: f64| { let digits = if n >= 10.0 { 0 } else { 1 - n.max(1e-4).log10().floor() as i32 }.max(0) as usize; let t = format!("{n:.digits$}"); if t.contains('.') { t.trim_end_matches('0').trim_end_matches('.').to_string() } else { t } };
    (read + written > 0.0).then(|| format!("{}/{}", short(read), short(written)))
}

/// The same as numbers; (0, 0) = it says that it is free.
pub fn prices_of(m: &Value) -> Option<(f64, f64)> {
    let all = inside(m);
    let priced = |way: &[String]| way.len() <= 4 && way.iter().any(|w| w.contains("pric") || w.contains("cost"));
    if all.iter().any(|(way, v)| priced(way) && way.last().is_some_and(|k| k == "currency") && v.as_str().is_some_and(|c| !c.eq_ignore_ascii_case("usd"))) { return None; }
    let unit = all.iter().find(|(way, v)| priced(way) && v.is_string() && way.last().is_some_and(|k| k.contains("unit") || k.contains("basis"))).and_then(|(_, v)| v.as_str()).map(plain).unwrap_or_default();
    let of = |names: &[&str]| all.iter().filter(|(way, _)| priced(way)).find_map(|(way, v)| {
        // {"input": {"price": 2}}: the name is one step before
        let k = way.last().filter(|k| !matches!(k.as_str(), "price" | "amount" | "cost" | "usd")).or(way.len().checked_sub(2).map(|i| &way[i]))?;
        if way.len() > 3 && way.last() == Some(k) { return None; }
        if !names.iter().any(|n| k.contains(n)) || ["cach", "image", "audio", "video", "reason", "above", "priority", "flex", "batch", "over", "min", "request", "search", "fast", "discount", "original", "tier", "regional", "multipl"].iter().any(|x| way.iter().any(|w| w.contains(x))) { return None; }
        let n = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().trim_start_matches('$').parse().ok())).filter(|n| *n >= 0.0)?;
        let words = format!("{unit} {k}");
        Some(n * if words.contains("million") || words.contains("1m") || words.contains("mtok") { 1.0 } else if words.contains("1k") || words.contains("thousand") { 1e3 } else if n < 1e-3 { 1e6 } else { 1.0 })
    });
    let (read, written) = (of(&["prompt", "input"])?, of(&["completion", "output"])?);
    Some((read, written))
}

/// Its description gives the address where it answers ("api": {"images": {"base_url": …}}), and it is not this one: there it has
/// the language of who made it.
pub fn answers_elsewhere(m: &Value, root: &str) -> bool {
    let said: Vec<&str> = inside(m).into_iter().filter(|(way, _)| way.len() <= 4 && way.last().is_some_and(|k| k == "baseurl")).filter_map(|(_, v)| v.as_str()).filter(|u| u.starts_with("http")).collect();
    !said.is_empty() && !said.iter().any(|u| u.trim_end_matches('/') == root.trim_end_matches('/'))
}

/// The name a request has to use.
pub fn id_of(m: &Value) -> Option<String> {
    let said = m.as_str().or_else(|| ["id", "model", "endpoint_id", "model_id", "modelId", "slug", "name", "model_name", "key"].iter().find_map(|k| m[*k].as_str()))?.trim();
    (!said.is_empty() && said.len() < 200).then(|| said.strip_prefix("models/").unwrap_or(said).to_string()) // Google writes "models/gemini-…"
}

/// The name for people, when it has one of its own.
pub fn name_of(m: &Value) -> Option<String> {
    ["display_name", "displayName", "title", "label", "name"].iter().find_map(|k| m[*k].as_str().or_else(|| m["metadata"][*k].as_str())).map(str::trim).filter(|n| !n.is_empty() && !n.starts_with("models/")).map(String::from)
}

/// The models of an answer, whatever box they are in: {"data": […]}, {"models": […]}, a bare list, {"name": {…}, …}.
pub fn list_of(v: &Value) -> Vec<Value> {
    let models = |l: &[Value]| !l.is_empty() && l.iter().take(5).all(|m| id_of(m).is_some());
    if let Some(l) = v.as_array() { return if models(l) { l.clone() } else { vec![] }; }
    let Some(o) = v.as_object() else { return vec![] };
    // the usual names first, then the longest list there is
    if let Some(l) = ["data", "models", "result", "results", "items"].iter().find_map(|k| o.get(*k)?.as_array().filter(|l| models(l))) { return l.clone(); }
    if let Some(l) = o.values().filter_map(|x| x.as_array()).filter(|l| models(l)).max_by_key(|l| l.len()) { return l.clone(); }
    for x in ["data", "result", "models"].iter().filter_map(|k| o.get(*k)).filter(|x| x.is_object()) {
        let l = list_of(x);
        if !l.is_empty() { return l; }
    }
    // each model under its own name
    if o.len() >= 2 && o.values().all(|x| x.is_object()) {
        return o.iter().map(|(k, x)| { let mut x = x.clone(); if id_of(&x).is_none() { x["id"] = Value::String(k.clone()); } x }).collect();
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The same thing, said by services that do not know each other.
    #[test]
    fn the_context_is_found_under_any_name() {
        for (m, n) in [
            (json!({ "id": "a", "context_length": 262144 }), 262144),
            (json!({ "id": "a", "top_provider": { "context_length": 131072 } }), 131072),
            (json!({ "id": "a", "context_window": 32768 }), 32768),
            (json!({ "name": "models/x", "inputTokenLimit": 1048576, "outputTokenLimit": 65536 }), 1048576),
            (json!({ "id": "a", "max_context_length": "128000" }), 128000),
            (json!({ "id": "a", "limit": { "context": 1000000, "output": 64000 } }), 1000000),
            (json!({ "id": "a", "info": { "contextLength": 1048576, "maxTokens": 8192 } }), 1048576),
            (json!({ "id": "a", "max_model_len": 40960 }), 40960),
            (json!({ "id": "a", "meta": { "n_ctx_train": 262144, "n_ctx": 16384 } }), 16384),
            (json!({ "id": "a", "contextSize": "128k tokens" }), 128000),
            (json!({ "id": "a", "ctx": "1M" }), 1000000),
            (json!({ "model_info": { "llama.context_length": 8192 } }), 8192),
            (json!({ "id": "a", "providers": [{ "provider": "x", "context_length": 65536 }] }), 65536),
            (json!({ "id": "a", "capabilities": { "limits": { "max_prompt_tokens": 128000, "max_output_tokens": 16000 } } }), 128000),
            (json!({ "id": "a", "endpoints": [{ "context_length": 1 }], "context_length": 200000 }), 200000),
        ] { assert_eq!(ctx_of(&m), Some(n), "{m}"); }
        // figures that look like it: prices, thresholds, what it writes
        for m in [json!({ "id": "a" }), json!({ "id": "a", "context_length": null }), json!({ "id": "a", "max_output_tokens": 65536 }),
            json!({ "pricing": { "context_over_200k": 400000 } }), json!({ "id": "a", "created": 1766700000 }), json!({ "id": "a", "supports_url_context": true })] { assert_eq!(ctx_of(&m), None, "{m}"); }
    }

    #[test]
    fn the_levels_are_found_under_any_name() {
        for (m, t) in [
            (json!({ "reasoning": { "supported_efforts": ["high", "low"], "mandatory": true } }), "low high"),
            (json!({ "reasoning": { "supported_efforts": ["high", "none"] } }), "high none"),
            (json!({ "supported_reasoning_levels": [{ "effort": "low", "description": "x" }, { "effort": "xhigh", "description": "y" }] }), "low xhigh"),
            (json!({ "reasoning": { "effort_levels": [{ "value": "medium", "display": "Medium" }], "default": "medium" } }), "medium"),
            (json!({ "capabilities": { "reasoning": { "effort": ["low", "medium"] } } }), "low medium"),
            (json!({ "reasoning_options": [{ "type": "effort", "values": ["none", "low", "high"] }] }), "low high none"),
            (json!({ "reasoning_options": [{ "type": "toggle" }] }), "none"),
            (json!({ "supports_thinking": true }), REASONS),
            (json!({ "reasoning": true, "reasoning_options": [] }), FIXED), (json!({ "reasoning": true, "reasoning_options": [{ "type": "budget_tokens" }] }), REASONS),
            (json!({ "reasoning": false }), "-"),
            (json!({ "capabilities": ["chat", "reasoning"] }), REASONS),
            (json!({ "supported_parameters": ["max_tokens", "temperature"] }), "-"),
        ] { assert_eq!(think_of(&m).as_deref(), Some(t), "{m}"); }
        assert_eq!(think_of(&json!({ "id": "a", "pricing": { "internal_reasoning": "0" } })), None);
    }

    #[test]
    fn who_looks_at_pictures_is_told_from_the_description() {
        for (m, sees) in [
            (json!({ "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] } }), Some(true)),
            (json!({ "architecture": { "modality": "text->text", "tokenizer": "x" } }), Some(false)),
            (json!({ "architecture": { "modality": "text+image->text" } }), Some(true)),
            (json!({ "modalities": { "input": ["text"], "output": ["text", "image"] } }), Some(false)),
            (json!({ "modalities": { "input": ["text", "image", "pdf"], "output": ["text"] } }), Some(true)),
            (json!({ "pipeline_tag": "image-text-to-text" }), Some(true)),
            (json!({ "task": "text-to-image" }), Some(false)),
            (json!({ "capabilities": { "vision": false, "tools": true } }), Some(false)),
            (json!({ "supports_vision": true }), Some(true)),
            (json!({ "capabilities": ["tools", "vision"] }), Some(true)),
            (json!({ "capabilities": { "image_generation": true } }), None),
            (json!({ "id": "x", "context_length": 128000 }), None),
        ] { assert_eq!(sees_of(&m), sees, "{m}"); }
    }

    #[test]
    fn what_comes_out_is_told_from_the_description() {
        let k = |m: Value| { let x = makes_of(&m); (x.said, x.text, x.image, x.video) };
        assert_eq!(k(json!({ "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["text"] } })), (true, true, false, false));
        assert_eq!(k(json!({ "architecture": { "modality": "text+image->text+image", "output_modalities": ["image", "text"] } })), (true, true, true, false));
        assert_eq!(k(json!({ "modalities": { "input": ["text"], "output": ["video"] } })), (true, false, false, true));
        assert_eq!(k(json!({ "type": "image", "object": "model" })), (true, false, true, false));
        assert_eq!(k(json!({ "task": "image-to-video" })), (true, false, false, true));
        assert_eq!(k(json!({ "pipeline_tag": "image-text-to-text" })), (true, true, false, false));
        assert_eq!(k(json!({ "mode": "image_generation" })), (true, false, true, false));
        assert_eq!(k(json!({ "type": "embedding" })), (true, false, false, false));
        assert_eq!(k(json!({ "supported_endpoints": ["/v1/decisions"] })), (true, false, false, false));
        assert_eq!(k(json!({ "supportedGenerationMethods": ["embedContent"] })), (true, false, false, false));
        assert_eq!(k(json!({ "supportedGenerationMethods": ["generateContent", "countTokens"] })), (true, true, false, false));
        assert_eq!(k(json!({ "capabilities": { "image_generation": true, "vision": true } })), (true, false, true, false));
        assert_eq!(k(json!({ "id": "x", "type": "model", "object": "model" })), (false, false, false, false));
        for (id, w) in [("gpt-image-2.6-flare", "i"), ("qwen/qwen-image-3", "i"), ("black-forest-labs/flux.2-pro", "i"), ("gemini-nano-banana-3", "i"), ("gemini-omni-1.2-flash", "v"), ("kling-v2-6", "v"), ("nvidia/nv-embedqa-mistral-7b-v2", "-"),
            ("text-embedding-3-large", "-"), ("nvidia/nemotron-3.5-super-vl-120b-a12b", ""), ("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning", ""), ("nvidia/ai-synthetic-video-detector", "-"), ("imagination-7b", "")] {
            let m = makes_by_name(id);
            assert_eq!(if m.video { "v" } else if m.image { "i" } else if m.mute() { "-" } else { "" }, w, "{id}");
        }
        let last = |m: Value, id: &str, c: &str| { let k = makes_of(&m).settle(id, c); [k.text, k.image, k.video].map(u8::from) };
        assert_eq!(last(json!({ "supportedGenerationMethods": ["generateContent"] }), "gemini-nano-banana-3", ""), [1, 1, 0]);
        assert_eq!(last(json!({ "supportedGenerationMethods": ["generateContent"] }), "deep-research-preview", "ti"), [1, 0, 0]);
        assert_eq!(last(json!({ "supportedGenerationMethods": ["generateContent"] }), "gemini-3.8-flash-tts", ""), [0, 0, 0]);
        assert_eq!(last(json!({}), "qwen/qwen-edit", "i"), [0, 1, 0]);
        assert_eq!(last(json!({}), "un-nome-mai-visto", ""), [1, 0, 0]);
        assert_eq!(last(json!({ "output_modalities": ["text"] }), "openai/gpt-image-like-name", "i"), [1, 0, 0]); // its own list wins
        let twice = makes_of(&json!({ "type": "internal/decisions" })).and(makes_of(&json!({ "type": "openai/chat-completions" })));
        assert!(!twice.mute() && twice.text);
    }

    #[test]
    fn prices_for_a_token_and_for_a_million() {
        for (m, t) in [
            (json!({ "pricing": { "prompt": "0.0000003", "completion": "0.0000025" } }), Some("0.3/2.5")),
            (json!({ "pricing": { "input": 0.3, "output": 1.2, "cached_input": 0.006 } }), Some("0.3/1.2")),
            (json!({ "pricing": { "input_cost_per_token": 3e-6, "output_cost_per_token": 1.5e-5 } }), Some("3/15")),
            (json!({ "pricing": { "input": 0.0002, "output": 0.0008, "unit": "per_1k_tokens" } }), Some("0.2/0.8")),
            (json!({ "cost": { "input": 0.15, "output": 0.5 } }), Some("0.15/0.5")),
            (json!({ "pricing": { "input": 1.0, "output": 2.0, "currency": "EUR" } }), None),
            (json!({ "pricing": { "prompt": "0", "completion": "0" } }), None),
        ] { assert_eq!(cost_of(&m).as_deref(), t, "{m}"); }
    }

    #[test]
    fn a_list_in_any_box() {
        let two = json!([{ "id": "a" }, { "id": "b" }]);
        for v in [json!({ "object": "list", "data": two }), json!({ "models": two }), two.clone(), json!({ "result": { "items": two } }), json!({ "ok": true, "available_models": two }), json!({ "a": { "ctx": 1 }, "b": { "ctx": 2 } })] {
            assert_eq!(list_of(&v).iter().filter_map(id_of).collect::<Vec<_>>(), ["a", "b"], "{v}");
        }
        assert_eq!(list_of(&json!(["a", "b"])).len(), 2);
        assert_eq!(list_of(&json!({ "models": [{ "name": "models/gemini-4" }] })).iter().filter_map(id_of).collect::<Vec<_>>(), ["gemini-4"]);
        assert!(list_of(&json!({ "error": { "message": "no" } })).is_empty() && list_of(&json!("x")).is_empty());
    }

    /// The lists of real services, saved in a folder: `ELENCHI=<folder> cargo test --lib real_lists -- --ignored --nocapture`
    #[ignore]
    #[test]
    fn real_lists() {
        let dir = std::env::var("ELENCHI").expect("ELENCHI=<folder>");
        let (mut n, mut with, mut think, mut makes, mut cost, mut none) = (0, 0, 0, 0, 0, vec![]);
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let v: Value = serde_json::from_slice(&std::fs::read(f.path()).unwrap()).unwrap();
            let l = list_of(&v["body"]);
            let c = l.iter().filter(|m| ctx_of(m).is_some()).count();
            n += l.len(); with += c;
            think += l.iter().filter(|m| think_of(m).is_some()).count();
            makes += l.iter().filter(|m| makes_of(m).said).count();
            cost += l.iter().filter(|m| cost_of(m).is_some()).count();
            println!("{:32} modelli {:5} · contesto {:5} · ragionamento {:5} · uscite {:5} · prezzi {:5}", v["id"].as_str().unwrap_or(""), l.len(), c, l.iter().filter(|m| think_of(m).is_some()).count(), l.iter().filter(|m| makes_of(m).said).count(), l.iter().filter(|m| cost_of(m).is_some()).count());
            if c == 0 { none.push(v["id"].as_str().unwrap_or("").to_string()); }
        }
        if std::env::var_os("MUTI").is_some() { for f in std::fs::read_dir(std::env::var("ELENCHI").unwrap()).unwrap().flatten() {
            let v: Value = serde_json::from_slice(&std::fs::read(f.path()).unwrap()).unwrap();
            let (mut said, mut named) = (vec![], vec![]);
            for m in list_of(&v["body"]) { let id = id_of(&m).unwrap_or_default(); let k = makes_of(&m); if k.mute() { said.push(id); } else if !k.said && makes_by_name(&id).mute() { named.push(id); } }
            if !said.is_empty() || !named.is_empty() { println!("MUTI {} detto: {:?} · dal nome: {:?}", v["id"].as_str().unwrap_or(""), &said[..said.len().min(60)], &named[..named.len().min(30)]); }
        } }
        println!("TOTALE modelli {n} · contesto {with} · ragionamento {think} · uscite {makes} · prezzi {cost}\nsenza contesto: {none:?}");
    }
}
