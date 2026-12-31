//! Many services publish a description of their API for programs to read (OpenAPI). When there is one, it says where pictures
//! and videos are asked for, with which words and which values: nothing has to be guessed.

use super::way::{role_of, Field, Role, Way};
use crate::providers::{door, facts::plain};
use serde_json::{json, Map, Value};

/// A place that lists models: its address, and whether they make videos.
pub type List = (String, bool);

/// What a description says of a service.
#[derive(Default, Clone, Debug)]
pub struct Paper {
    pub ways: Vec<Way>,
    pub lists: Vec<List>,
    /// How the key is shown, when it says so
    pub sign: Option<String>,
    /// A page that is read only with a good key: it tells whether the key is, and costs nothing
    pub gate: Option<String>,
    /// Where jobs are followed, with "{id}": the pieces of a guide say it in a page of its own
    pub follow: Vec<String>,
    /// Some pages did not answer: there may be more
    pub short: bool,
}

impl Paper {
    /// Only what is in the house of a service: its key goes nowhere else.
    pub fn of(mut self, base: &str) -> Paper {
        self.ways.retain(|w| door::same_house(&w.url, base));
        self.lists.retain(|l| door::same_house(&l.0, base));
        self.gate = self.gate.filter(|g| door::same_house(g, base));
        self.follow.retain(|f| door::same_house(f, base));
        self
    }
    pub fn add(&mut self, o: Paper) {
        for w in o.ways { if !self.ways.contains(&w) { self.ways.push(w); } }
        for l in o.lists { if !self.lists.contains(&l) { self.lists.push(l); } }
        for f in o.follow { if !self.follow.contains(&f) { self.follow.push(f); } }
        self.short |= o.short;
        if self.sign.is_none() { self.sign = o.sign; }
        if self.gate.is_none() { self.gate = o.gate; }
    }
    /// The places that do not say how a job is followed take the nearest address that does.
    pub fn joined(mut self) -> Paper {
        for w in self.ways.iter_mut().filter(|w| w.poll.is_empty()) {
            let near = |f: &String| f.bytes().zip(w.url.bytes()).take_while(|(a, b)| a == b).count();
            w.poll = self.follow.iter().filter(|f| door::same_house(f, &w.url)).max_by_key(|f| near(f)).cloned().unwrap_or_default();
        }
        self
    }
}

fn real<'a>(spec: &'a Value, mut s: &'a Value) -> &'a Value {
    for _ in 0..12 {
        let Some(r) = s["$ref"].as_str().and_then(|r| r.strip_prefix('#')) else { break };
        s = spec.pointer(r).unwrap_or(&Value::Null);
    }
    s
}

/// A schema without its forks: of more forms the one that says most, "or nothing" does not count.
fn plainly(spec: &Value, s: &Value, deep: usize) -> Value {
    let s = real(spec, s);
    if deep > 8 { return s.clone(); }
    if let Some(l) = s["allOf"].as_array() {
        let mut out = s.as_object().cloned().unwrap_or_default();
        out.shift_remove("allOf");
        let mut props = out.get("properties").and_then(|p| p.as_object()).cloned().unwrap_or_default();
        let mut must = out.get("required").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        for x in l {
            let x = plainly(spec, x, deep + 1);
            for (k, v) in x.as_object().into_iter().flatten() {
                match k.as_str() { "properties" => props.extend(v.as_object().cloned().unwrap_or_default()), "required" => must.extend(v.as_array().cloned().unwrap_or_default()), _ => { out.entry(k.clone()).or_insert(v.clone()); } }
            }
        }
        if !props.is_empty() { out.insert("properties".into(), Value::Object(props)); }
        if !must.is_empty() { out.insert("required".into(), json!(must)); }
        return Value::Object(out);
    }
    for k in ["anyOf", "oneOf"] {
        let Some(l) = s[k].as_array() else { continue };
        let l: Vec<Value> = l.iter().map(|x| plainly(spec, x, deep + 1)).filter(|x| x["type"] != "null").collect();
        // a picture among pictures, sounds and films; the sides of a size before its names; then what lists its values
        let picture = |x: &&Value| ["type", "kind"].iter().any(|k| { let t = &x["properties"][*k]; t["const"].as_str().or(t["enum"][0].as_str()).is_some_and(|t| t.contains("image")) });
        let sides = |x: &&Value| x["properties"]["width"].is_object() && x["properties"]["height"].is_object();
        let best = l.iter().find(picture).or_else(|| l.iter().find(sides)).or_else(|| l.iter().find(|x| x["enum"].is_array())).or_else(|| l.first());
        if let Some(b) = best {
            let mut b = b.clone();
            for k in ["default", "description", "minimum", "maximum"] { if b.get(k).is_none() && !s[k].is_null() { b[k] = s[k].clone(); } }
            return b;
        }
    }
    s.clone()
}

fn kind(s: &Value) -> char {
    let t = s["type"].as_str().or_else(|| s["type"].as_array()?.iter().filter_map(|t| t.as_str()).find(|t| *t != "null"));
    match t {
        Some("string") => 's', Some("integer") => 'n', Some("number") => 'f', Some("boolean") => 'b', Some("array") => 'l', Some("object") => 'o',
        _ if s["properties"].is_object() => 'o',
        _ if s["enum"][0].is_string() => 's',
        _ => '?',
    }
}

/// The words for the two ends of a film: "first_frame" and "last_frame", "first" and "last", "start" and "end".
fn ends(v: &Value) -> Option<String> {
    let l: Vec<&str> = v["enum"].as_array()?.iter().filter_map(|x| x.as_str()).collect();
    let one = |w: [&str; 2]| l.iter().find(|t| w.iter().any(|w| t.to_lowercase().contains(w)) && !t.contains(' '));
    Some(format!("$frame {} {}", one(["first", "start"])?, one(["last", "end"])?))
}

/// The forks of a value.
fn forks(spec: &Value, s: &Value) -> Vec<Value> {
    let s = real(spec, s);
    ["anyOf", "oneOf"].iter().find_map(|k| s[*k].as_array()).into_iter().flatten().map(|x| plainly(spec, x, 1)).filter(|x| x["type"] != "null").collect()
}

/// "One photo or a list of them": the list, when the name is of many or when each one says which end of the film it is.
fn many(spec: &Value, name: &str, s: &Value, video: bool) -> Option<Value> {
    let l: Vec<Value> = forks(spec, s).into_iter().filter(|x| kind(x) == 'l').collect();
    let framed = |x: &&Value| plainly(spec, &x["items"], 0)["properties"].as_object().is_some_and(|p| p.values().any(|v| ends(&plainly(spec, v, 0)).is_some()));
    let found = l.iter().find(|x| video && framed(x)).or_else(|| l.first().filter(|_| name.ends_with('s')))?;
    let mut found = found.clone();
    for k in ["maxItems", "minItems"] { if found[k].is_null() && !real(spec, s)[k].is_null() { found[k] = real(spec, s)[k].clone(); } }
    Some(found)
}

/// How a photo is written there: "$url", or a box with the address (or the bytes) in its place.
fn form(spec: &Value, s: &Value, deep: usize) -> Value {
    let s = plainly(spec, s, 0);
    let Some(props) = s["properties"].as_object().filter(|_| deep < 4) else { return if s["format"] == "byte" || s["contentEncoding"] == "base64" { json!("$b64") } else { json!("$url") } };
    let must: Vec<&str> = s["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let mut out = Map::new();
    for (k, v) in props {
        let (n, v) = (plain(k), plainly(spec, v, 0));
        let first = || v["const"].as_str().map(String::from).or_else(|| { let l: Vec<&str> = v["enum"].as_array()?.iter().filter_map(|x| x.as_str()).collect(); l.iter().find(|t| t.contains("image")).or(l.first()).map(|t| t.to_string()) });
        let value = if n.contains("url") || n.contains("uri") || n == "image" || kind(&v) == 'o' && (n.contains("image") || n.contains("source")) { form(spec, &v, deep + 1) }
            else if n.contains("b64") || n.contains("base64") || n.contains("bytes") || n == "data" { json!("$b64") }
            else if n.contains("mime") || n.contains("mediatype") || n.contains("contenttype") { json!("$mime") }
            else if let Some(f) = ends(&v) { json!(f) }
            else if n.contains("frametype") { json!("$frame") }
            else if n == "type" || must.contains(&k.as_str()) { match first() { Some(t) => json!(t), None => continue } }
            else { continue };
        // the address or the bytes, not both
        if value == "$b64" && !must.contains(&k.as_str()) && out.values().any(|x| x == "$url") { continue; }
        if value == "$url" && !must.contains(&k.as_str()) && out.values().any(|x| x == "$b64" || x == "$url") { continue; }
        out.insert(k.clone(), value);
    }
    if !Value::Object(out.clone()).to_string().contains("\"$url\"") && !Value::Object(out.clone()).to_string().contains("\"$b64\"") {
        // the photo is under a name of its own: the word of the ones that hold a file, or the only one left without a value
        let free = |k: &&String| !out.contains_key(*k) && matches!(kind(&plainly(spec, &props[*k], 0)), 's' | '?');
        let named = props.keys().filter(free).find(|k| ["src", "source", "file", "content", "link", "href", "value", "path"].contains(&plain(k).as_str()));
        if let Some(k) = named.or_else(|| props.keys().filter(free).find(|k| must.contains(&k.as_str()))) { out.insert(k.clone(), json!("$url")); }
    }
    if out.is_empty() { json!("$url") } else { Value::Object(out) }
}

fn is_photo(r: Option<Role>) -> bool { matches!(r, Some(Role::Photo | Role::Photos | Role::Last | Role::Mask)) }

/// Boxes that only hold the request. In the others ("markup", "trace") the same words mean something else.
const BOXES: [&str; 25] = ["keyframes", "keyframe", "frames", "input", "inputs", "parameters", "params", "request", "data", "body", "config", "options", "settings", "output", "payload", "args", "arguments", "generationconfig", "imageconfig", "videoconfig", "responseformat", "imagesize", "videosize", "size", "dimensions"];

/// The words of a request, with the ones inside other boxes. `lacks` = the ones it cannot do without and the app cannot fill.
fn fields(spec: &Value, s: &Value, before: &str, video: bool, deep: usize, out: &mut Vec<Field>, lacks: &mut Vec<String>) {
    let s = plainly(spec, s, 0);
    let must: Vec<&str> = s["required"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    for (name, v) in s["properties"].as_object().into_iter().flatten() {
        let list = many(spec, name, v, video).filter(|_| is_photo(role_of(name, 'l', &[], video)));
        let v = list.unwrap_or_else(|| plainly(spec, v, 0));
        if v["type"] == "null" { continue; } // a word that takes nothing
        let at = if before.is_empty() { name.clone() } else { format!("{before}.{name}") };
        let k = kind(&v);
        let options: Vec<Value> = v["enum"].as_array().cloned().or_else(|| v["const"].is_string().then(|| vec![v["const"].clone()])).unwrap_or_default().into_iter().filter(|x| !x.is_null()).collect();
        let mut role = role_of(&at, k, &options, video);
        if k == 'o' && !(is_photo(role) && v["properties"].as_object().is_some_and(|p| p.keys().any(|k| { let k = plain(k); k.contains("url") || k.contains("data") || k.contains("b64") || k.contains("bytes") || k.contains("uri") }))) {
            // {"width": …, "height": …} and the like: what is inside counts
            let need = must.contains(&name.as_str());
            if deep < 3 && (need || BOXES.contains(&plain(name).as_str())) {
                let (from, lost) = (out.len(), lacks.len());
                fields(spec, &v, &at, video, deep + 1, out, lacks);
                // {"frame0": …, "frame1": …}: the two ends of a film
                let two: Vec<usize> = (from..out.len()).filter(|i| out[*i].role == Role::Photo).collect();
                if let ([a, b], true) = (&two[..], video) { if out[*a].at.ends_with('0') && out[*b].at.ends_with('1') { out[*b].role = Role::Last; } }
                // what a box cannot do without counts only when the box itself is needed
                if need && out.len() == from { lacks.push(at.clone()); } // {"video": {"url", "file_id"}}: none of it is known
                if !need { lacks.truncate(lost); out[from..].iter_mut().for_each(|f| f.must = false); out.retain(|f| f.role != Role::Fixed || f.must || !f.at.starts_with(&format!("{at}."))); }
            } else if need { lacks.push(at); }
            continue;
        }
        if k == 'l' && matches!(role, Some(Role::Prompt)) && !plainly(spec, &v["items"], 0)["properties"].is_object() && kind(&plainly(spec, &v["items"], 0)) != 's' { role = None; }
        let need = must.contains(&name.as_str());
        let mut min = v["minimum"].as_f64().or(v["exclusiveMinimum"].as_f64()).filter(|x| x.is_finite());
        let mut max = v["maximum"].as_f64().or(v["exclusiveMaximum"].as_f64()).filter(|x| x.is_finite());
        if min.zip(max).is_some_and(|(a, b)| a > b) { std::mem::swap(&mut min, &mut max); }
        let mut f = Field { at, role: role.unwrap_or_default(), kind: k, options, min, max, must: need, form: Value::Null };
        match role {
            Some(Role::Photos) => {
                f.form = form(spec, &v["items"], 0);
                f.max = v["maxItems"].as_f64().filter(|x| x.is_finite());
                f.min = v["minItems"].as_f64().filter(|x| x.is_finite());
                if f.min.zip(f.max).is_some_and(|(a, b)| a > b) { std::mem::swap(&mut f.min, &mut f.max); }
            }
            Some(Role::Photo | Role::Last | Role::Mask) => f.form = form(spec, &v, 0),
            Some(Role::Prompt) if k == 'l' => if let Some(p) = plainly(spec, &v["items"], 0)["properties"].as_object() { f.form = Value::Object(p.keys().filter(|k| plain(k).contains("text")).take(1).map(|k| (k.clone(), json!("$text"))).collect()); },
            // no list of its models: the ones it names as an example
            Some(Role::Model) if f.options.is_empty() => {
                let l: Vec<Value> = v["examples"].as_array().cloned().unwrap_or_default().into_iter().chain([v["example"].clone(), v["default"].clone()]).filter(|x| x.as_str().is_some_and(|t| !t.is_empty() && t.len() < 100)).collect();
                if !l.is_empty() { f.form = json!(l); }
            }
            None => { // nothing the app has to say: only when it cannot be left out
                f.form = if v["default"].is_null() { f.options.first().cloned().unwrap_or(Value::Null) } else { v["default"].clone() };
                if need && f.form.is_null() { lacks.push(f.at.clone()); }
                if !need || f.form.is_null() { continue; }
            }
            _ => {}
        }
        out.push(f);
    }
}

/// Words of work that is not making something new from words or photos.
const OTHER: [&str; 56] = ["understand", "describe", "caption", "upscal", "remove", "background", "ocr", "detect", "moderat", "classif", "lipsync", "lip_sync", "lip-sync", "avatar", "transcri", "search", "embed", "chat", "completions", "responses", "webhook", "callback", "speech", "audio", "extend", "extension", "variation",
    "parse", "document", "recipe", "workflow", "template", "try-on", "tryon", "vto", "estimate", "pricing", "expand", "outpaint", "erase", "deblur", "finetun", "fine-tun", "train", "vector", "mesh", "3d", "upload", "interpolat", "deploy", "container", "cluster", "sandbox", "evaluat", "segment", "layeriz"];

/// Is this address for something else than making pictures and films?
pub fn another_trade(path: &str) -> bool { OTHER.iter().any(|w| path.contains(w)) }

/// Words of an address where the work starts from a photo.
const FROM: [&str; 12] = ["edit", "remix", "restyle", "reframe", "inpaint", "modify", "image-to-", "image_to_", "image2", "img2", "i2i", "i2v"];

/// A body can be written in more forms (one for each model, or one from words and one from photos): each is read by itself.
fn forms(spec: &Value, s: &Value) -> Vec<Value> {
    let s = real(spec, s);
    for k in ["oneOf", "anyOf"] {
        let Some(l) = s[k].as_array().filter(|l| l.iter().filter(|x| real(spec, x)["type"] != "null").count() > 1) else { continue };
        let mut rest = s.clone();
        if let Some(o) = rest.as_object_mut() { o.shift_remove(k); }
        // what all the forms have in common stays with each one
        let common = rest["properties"].is_object();
        return l.iter().filter(|x| real(spec, x)["type"] != "null").take(80).map(|x| if common { json!({ "allOf": [rest, x] }) } else { x.clone() }).collect();
    }
    vec![s.clone()]
}

/// Headers that cannot be left out and always have the same value ("X-Version: 2024-11-06").
fn heads(spec: &Value, ops: &Value, op: &Value) -> Vec<(String, String)> {
    [&ops["parameters"], &op["parameters"]].iter().flat_map(|l| l.as_array().into_iter().flatten()).filter_map(|p| {
        let p = real(spec, p);
        let name = p["name"].as_str()?.to_ascii_lowercase();
        if p["in"] != "header" || p["required"] != true || matches!(name.as_str(), "authorization" | "content-type" | "content-length" | "accept" | "host" | "cookie" | "connection" | "transfer-encoding") || door::sign_of(&name, "").is_some() { return None; }
        let s = plainly(spec, &p["schema"], 0);
        let v = [&s["const"], &s["default"], &s["enum"][0], &p["example"], &s["example"]].iter().find_map(|v| v.as_str().map(String::from))?;
        (name.len() < 60 && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') && v.len() < 200 && v.bytes().all(|c| (32..127).contains(&c))).then_some((name, v))
    }).collect()
}

/// How the key is shown.
fn sign(spec: &Value) -> Option<String> {
    let all = spec["components"]["securitySchemes"].as_object().or(spec["securityDefinitions"].as_object())?;
    let first: Vec<&str> = spec["security"].as_array().into_iter().flatten().filter_map(|x| x.as_object()?.keys().next().map(String::as_str)).collect();
    let mut l: Vec<(&String, &Value)> = all.iter().collect();
    l.sort_by_key(|x| first.iter().position(|f| f == x.0).unwrap_or(99));
    let l: Vec<String> = l.iter().filter_map(|(_, s)| {
        let s = real(spec, s);
        match (s["type"].as_str()?, s["in"].as_str()) {
            ("http", _) => { let how = s["scheme"].as_str()?; if how.eq_ignore_ascii_case("bearer") { Some(String::new()) } else if how.eq_ignore_ascii_case("basic") || how.eq_ignore_ascii_case("digest") { None } else { door::sign_of("authorization", how) } }
            // the word before the key is told in what is written about it
            ("apiKey", Some("header")) if s["name"].as_str()?.eq_ignore_ascii_case("authorization") => Some(door::sign_told(s["description"].as_str().unwrap_or("")).unwrap_or_default()),
            ("apiKey", Some("header")) => door::sign_of(s["name"].as_str()?, ""),
            _ => None,
        }
    }).collect();
    l.iter().find(|s| s.is_empty()).or(l.first()).cloned()
}

/// The word after the "?" that takes the number of a job.
fn number_word(spec: &Value, get: &Value) -> Option<String> {
    get["parameters"].as_array().into_iter().flatten().map(|q| real(spec, q)).filter(|q| q["in"] == "query").filter_map(|q| q["name"].as_str()).find(|q| ["id", "uuid", "taskid", "jobid", "requestid", "generationid", "runid", "predictionid"].contains(&plain(q).as_str())).map(String::from)
}

const TRACKS: [&str; 7] = ["status", "task", "job", "result", "prediction", "generation", "operation"];
const NOT_TRACKS: [&str; 18] = ["file", "content", "download", "cancel", "webhook", "endpoint", "models", "transaction", "payment", "invoice", "billing", "balance", "batch", "deploy", "conversation", "session", "avatar", "chat"];

/// Every address of a description where a job can be followed.
fn follows(spec: &Value, base: &str) -> Vec<String> {
    spec["paths"].as_object().into_iter().flatten().filter_map(|(p, o)| {
        let low = p.to_lowercase();
        if !o["get"].is_object() || NOT_TRACKS.iter().any(|w| low.contains(w)) || !(TRACKS.iter().any(|w| low.contains(w)) || low.contains("record")) { return None; }
        match p.matches('{').count() {
            1 => { let (i, j) = (p.find('{')?, p.find('}')?); (i < j).then(|| format!("{base}{}{{id}}{}", &p[..i], &p[j + 1..])) }
            0 => Some(format!("{base}{p}?{}={{id}}", number_word(spec, &o["get"])?)),
            _ => None,
        }
    }).take(20).collect()
}

/// Where a job is followed: an address with its number inside, or one that takes it after a "?".
fn poll(spec: &Value, path: &str, base: &str) -> String {
    let end = path.trim_end_matches('/');
    let near = end.rsplit_once('/').map(|x| x.0).unwrap_or("");
    let deep = path.matches('{').count();
    let mut best: Option<((u8, bool, usize), String)> = None;
    for (p, o) in spec["paths"].as_object().into_iter().flatten() {
        if !o["get"].is_object() { continue; }
        let low = p.to_lowercase();
        if NOT_TRACKS.iter().any(|w| low.contains(w)) || OTHER.iter().any(|w| low.contains(w) && !path.to_lowercase().contains(w)) { continue; }
        let surely = TRACKS.iter().any(|w| low.contains(w));
        let maybe = surely || ["request", "image", "video", "fetch", "query", "retrieve"].iter().any(|w| low.contains(w));
        let n = p.matches('{').count();
        let place = if p.starts_with(end) { 0 } else if maybe && p.starts_with(near) { 1 } else { 2 };
        let url = if n == deep + 1 && place < 2 {
            let i = p.rfind('{').unwrap_or(0);
            let j = p[i..].find('}').map(|j| i + j + 1).unwrap_or(p.len());
            // the one before is the model
            let head = match p[..i].find('{') { Some(a) => format!("{}{{model}}{}", &p[..a], p[a..i].split_once('}').map(|x| x.1).unwrap_or("")), None => p[..i].to_string() };
            format!("{base}{head}{{id}}{}", &p[j..])
        } else if n == 0 && surely {
            let Some(name) = number_word(spec, &o["get"]) else { continue };
            format!("{base}{p}?{name}={{id}}")
        } else { continue };
        let rank = (place, !surely, p.len());
        if best.as_ref().is_none_or(|b| rank < b.0) { best = Some((rank, url)); }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// Where pictures and videos are asked for, and where their models are listed. `sure` = the description is of one model, and it
/// is known whether it makes videos: then its words are enough.
pub fn read(spec: &Value, at: &str, sure: Option<bool>) -> Paper {
    let mut out = Paper { sign: sign(spec), ..Default::default() };
    let server = spec["servers"][0]["url"].as_str().or_else(|| spec["host"].as_str()).unwrap_or("");
    let base = url::Url::parse(at).ok().and_then(|u| u.join(if server.is_empty() { "/" } else { server }).ok()).map(|u| u.to_string()).unwrap_or_default();
    let base = base.trim_end_matches('/').to_string();
    if base.is_empty() || base.contains('{') { return out; }
    let mut gate = 99;
    out.follow = follows(spec, &base);
    for (path, ops) in spec["paths"].as_object().into_iter().flatten() {
        let low = path.to_lowercase();
        let film = low.contains("video") || low.contains("movie");
        let drawn = low.contains("image") || low.contains("picture") || low.contains("img");
        if ops["get"].is_object() && !path.contains('{') {
            if (film || drawn) && low.trim_end_matches('/').ends_with("models") { out.lists.push((format!("{base}{path}"), film)); }
            let asks = ops["get"]["parameters"].as_array().into_iter().flatten().any(|p| { let p = real(spec, p); p["required"] == true && p["in"] != "header" });
            let end = low.trim_end_matches('/').rsplit('/').next().unwrap_or("");
            if let Some(n) = ["credits", "credit", "balance", "me", "whoami", "quota", "usage", "user", "account", "organization"].iter().position(|w| *w == end).filter(|n| !asks && *n < gate) { gate = n; out.gate = Some(format!("{base}{path}")); }
        }
        let Some(op) = ops.get("post") else { continue };
        let about = format!("{} {}", op["operationId"].as_str().unwrap_or(""), op["summary"].as_str().unwrap_or("")).to_lowercase();
        if sure.is_none() && OTHER.iter().any(|w| low.contains(w)) { continue; }
        // a path that says nothing ("/fal-ai/flux/dev", "/predictions") is told by its words below
        let body = real(spec, &op["requestBody"]);
        let content = body["content"].as_object();
        let Some((kind_, media)) = content.and_then(|c| c.iter().find(|(k, _)| k.contains("json")).or_else(|| c.iter().find(|(k, _)| k.contains("multipart")))) else { continue };
        let gives = outcome(spec, op);
        let video = sure.unwrap_or(film || !drawn && (about.contains("video") || gives.contains("video")));
        if sure.is_none() && !(film || drawn || about.contains("image") || about.contains("video") || gives.contains("image") || gives.contains("video")) { continue; }
        let url = match path.find('{') { Some(i) if path[i..].matches('{').count() == 1 => format!("{base}{}{{model}}{}", &path[..i], path[i..].split_once('}').map(|x| x.1).unwrap_or("")), Some(_) => continue, None => format!("{base}{path}") };
        let (heads, poll) = (heads(spec, ops, op), poll(spec, path, &base));
        for form in forms(spec, &media["schema"]) {
            let (mut l, mut lacks) = (vec![], vec![]);
            fields(spec, &form, "", video, 0, &mut l, &mut lacks);
            let has = |r: &[Role]| l.iter().any(|f| r.contains(&f.role));
            let photo = has(&[Role::Photo, Role::Photos]);
            // without words of the user it is a tool that works on a photo; a question about a photo or a film is not this either
            if !(has(&[Role::Prompt]) || sure.is_some() && photo) || l.iter().any(|f| f.at == "messages") { continue; }
            // it starts from a film, a voice, a drawing over the photo
            if sure.is_none() && (low.contains("edit") && !photo || l.iter().any(|f| f.must && f.role == Role::Mask) || lacks.iter().any(|n| { let n = plain(n); ["video", "audio", "voice", "sound", "speech", "music", "file", "draft"].iter().any(|w| n.contains(w)) })) { continue; }
            let edits = photo && FROM.iter().any(|w| low.contains(w)) || l.iter().any(|f| f.must && matches!(f.role, Role::Photo | Role::Photos));
            let way = Way { url: url.clone(), video, edits, told: true, files: !kind_.contains("json"), fields: l, poll: poll.clone(), heads: heads.clone(), poor: !lacks.is_empty(), sign: String::new() };
            if !out.ways.contains(&way) { out.ways.push(way); }
        }
    }
    // the same thing done "now" and "as a job": the first, which is shorter
    out.ways.sort_by_key(|w| (w.url.contains("/jobs") || w.url.contains("/batch"), w.url.len()));
    out
}

/// The names of what an operation gives back.
fn outcome(spec: &Value, op: &Value) -> String {
    let r = op["responses"].as_object().and_then(|r| r.iter().find(|(c, _)| c.starts_with('2')).map(|x| real(spec, x.1)));
    let s = r.and_then(|r| r["content"].as_object()?.values().next().map(|c| plainly(spec, &c["schema"], 0)));
    let names = |s: &Value| s["properties"].as_object().map(|p| p.keys().map(|k| k.to_lowercase()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
    s.map(|s| [names(&s), names(&plainly(spec, &s["properties"]["assets"], 0)), names(&plainly(spec, &s["properties"]["output"], 0)), names(&plainly(spec, &s["properties"]["result"], 0))].join(" ")).unwrap_or_default()
}

/// Is this the description of an API?
pub fn is_one(v: &Value) -> bool { v["paths"].is_object() && (v["openapi"].is_string() || v["swagger"].is_string() || v["info"].is_object()) }

/// The words of a model that has a description of its own (`{"properties": {"prompt": …}}`).
pub fn words(schema: &Value, spec: &Value, before: &str, video: bool) -> Vec<Field> {
    let mut l = vec![];
    fields(spec, schema, before, video, 0, &mut l, &mut vec![]);
    l
}

/// The description a service keeps at one of the usual addresses.
pub async fn find(http: &reqwest::Client, root: &str, key: &str, sign: &str) -> Option<Paper> {
    let house = url::Url::parse(root).ok()?.origin().ascii_serialization();
    let near: Vec<String> = [root.to_string(), root.rsplit_once('/').map(|x| x.0.to_string()).unwrap_or_default(), house.clone()].into_iter().filter(|u| u.contains("://") && u.len() > 8).collect();
    let mut l: Vec<String> = near.iter().cloned().chain(["api", "docs", "v1", "api-docs"].map(|p| format!("{house}/{p}"))).map(|u| format!("{u}/openapi.json")).collect();
    l.extend(["swagger.json", "api-docs", ".well-known/openapi.json", "docs-json"].map(|p| format!("{house}/{p}")));
    l.extend(near.iter().map(|u| format!("{u}/openapi.yaml")));
    first(http, l, key, sign, root).await
}

/// The first of these addresses with a description where pictures or films are asked for.
pub async fn first(http: &reqwest::Client, mut l: Vec<String>, key: &str, sign: &str, base: &str) -> Option<Paper> {
    use futures_util::StreamExt;
    let mut seen = std::collections::HashSet::new();
    l.retain(|u| seen.insert(u.clone()));
    let mut tries = futures_util::stream::iter(l).map(|u| async move { let v = load(http, &u, key, sign).await.filter(is_one)?; Some(study(v, u, base).await) }).buffered(6);
    let mut some = None;
    while let Some(x) = tries.next().await { match x { Some(p) if !p.ways.is_empty() || !p.lists.is_empty() => return Some(p), x => some = some.or(x) } }
    some
}

/// Reads a description away from the work of the others: some are very long.
pub async fn study(v: Value, at: String, base: &str) -> Paper {
    // the guide is not where the service is: without an address of its own, the description speaks of the service
    let at = if v["servers"][0]["url"].as_str().is_some_and(|u| u.contains("://")) || door::same_house(&at, base) && door::host(&at) == door::host(base) { at } else { base.to_string() };
    tokio::task::spawn_blocking(move || read(&v, &at, None)).await.unwrap_or_default().of(base)
}

/// JSON, or YAML when it is a description.
pub fn parse(b: &[u8]) -> Option<Value> {
    let start = b.iter().position(|c| !c.is_ascii_whitespace())?;
    if matches!(b[start], b'{' | b'[') { return serde_json::from_slice(b).ok(); }
    if b.len() > 8_000_000 { return None; }
    let t = std::str::from_utf8(b).ok()?;
    let one = |l: &str| { let l = l.trim_start(); l.starts_with("openapi:") || l.starts_with("swagger:") };
    t.lines().take(400).any(one).then(|| serde_saphyr::from_str(t).ok()).flatten()
}

/// The descriptions written inside a page, between two rows of ```.
pub fn blocks(page: &str) -> Vec<Value> {
    let (mut out, mut open) = (vec![], None::<(usize, String)>);
    for line in page.lines() {
        let t = line.trim_start();
        let n = t.bytes().take_while(|b| *b == b'`').count();
        match &mut open {
            None => if n >= 3 { open = Some((n, String::new())); },
            Some((m, body)) if n >= *m && t[n..].trim().is_empty() => { out.extend(parse(body.as_bytes()).filter(is_one)); open = None; }
            Some((_, body)) => { body.push_str(line); body.push('\n'); }
        }
    }
    out
}

/// A page that should be JSON (or YAML), not too big.
pub async fn load(http: &reqwest::Client, u: &str, key: &str, sign: &str) -> Option<Value> {
    // who does not begin to answer in a few seconds is not there: a long file has the time to come
    let ask = || async { tokio::time::timeout(std::time::Duration::from_secs(8), door::signed(http.get(u), sign, key).timeout(std::time::Duration::from_secs(25)).send()).await.ok()?.ok() };
    let mut r = ask().await?;
    for wait in [1, 3] {
        if r.status().as_u16() != 429 { break; } // too many questions at a time: a moment later
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        r = ask().await?;
    }
    let r = r.error_for_status().ok()?;
    if r.content_length().is_some_and(|n| n > 40_000_000) || r.headers().get("content-type").and_then(|t| t.to_str().ok()).is_some_and(|t| t.contains("html")) { return None; }
    let b = r.bytes().await.ok()?;
    tokio::task::spawn_blocking(move || parse(&b)).await.ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::super::way::{Lessons, Photo, Wish};
    use super::*;

    #[test]
    fn a_description_says_everything() {
        let spec = json!({ "openapi": "3.1.0", "info": {}, "servers": [{ "url": "/api/v2" }],
            "components": { "schemas": {
                "Pic": { "type": "object", "properties": { "type": { "type": "string", "enum": ["image_url"] }, "image_url": { "type": "object", "properties": { "url": { "type": "string" } }, "required": ["url"] } }, "required": ["type", "image_url"] },
                "Side": { "type": "object", "properties": { "width": { "type": "integer", "minimum": 256, "maximum": 2048 }, "height": { "type": "integer" } } },
                "Draw": { "type": "object", "required": ["prompt", "engine_mode"], "properties": {
                    "model": { "type": "string" }, "prompt": { "type": "string" }, "engine_mode": { "type": "string", "enum": ["normal", "fast"] },
                    "aspect_ratio": { "anyOf": [{ "type": "string", "enum": ["1:1", "16:9"] }, { "type": "null" }] }, "canvas": { "anyOf": [{ "$ref": "#/components/schemas/Side" }, { "type": "string", "enum": ["square"] }] },
                    "input_references": { "type": "array", "maxItems": 4, "items": { "$ref": "#/components/schemas/Pic" } }, "cfg": { "type": "number", "default": 3 } } } } },
            "paths": {
                "/pictures/images": { "post": { "summary": "Create", "requestBody": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Draw" } } } } } },
                "/pictures/images/models": { "get": {} }, "/pictures/images/jobs/{jobId}": { "get": {} },
                "/video/describe": { "post": { "requestBody": { "content": { "application/json": { "schema": { "properties": { "prompt": { "type": "string" } } } } } } } },
                "/clips/{model}/run": { "post": { "summary": "Text to video", "requestBody": { "content": { "application/json": { "schema": { "properties": { "input": { "type": "object", "properties": { "text": { "type": "string" }, "duration": { "type": "integer", "minimum": 3, "maximum": 9 } } } } } } } } } },
                "/chat/completions": { "post": { "requestBody": { "content": { "application/json": { "schema": { "properties": { "messages": {}, "prompt": { "type": "string" } } } } } } } } } });
        let Paper { ways, lists, .. } = read(&spec, "https://x.dev/openapi.json", None);
        assert_eq!(lists, [("https://x.dev/api/v2/pictures/images/models".to_string(), false)]);
        assert_eq!(ways.iter().map(|w| (w.url.as_str(), w.video)).collect::<Vec<_>>(), [("https://x.dev/api/v2/pictures/images", false), ("https://x.dev/api/v2/clips/{model}/run", true)]);
        let ways = [ways[1].clone(), ways[0].clone()];
        assert_eq!(ways[1].poll, "https://x.dev/api/v2/pictures/images/jobs/{id}");
        let w = Wish { prompt: "x".into(), ratio: "5:4".into(), w: 1152, h: 896, photos: vec![Photo { mime: "image/png".into(), b64: "QQ==".into() }], ..Default::default() };
        assert_eq!(ways[1].write("m", &w, &Lessons::default()), json!({ "model": "m", "prompt": "x", "engine_mode": "normal", "aspect_ratio": "1:1", "input_references": [{ "type": "image_url", "image_url": { "url": "data:image/png;base64,QQ==" } }] }));
        assert_eq!(ways[0].write("m", &Wish { video: true, prompt: "x".into(), seconds: 20, ..Default::default() }, &Lessons::default()), json!({ "input": { "text": "x", "duration": 9 } }));
    }

    /// `SPEC=<openapi.json> cargo test --lib real_spec -- --ignored --nocapture`
    #[ignore]
    #[test]
    fn real_spec() {
        for f in std::env::var("SPEC").unwrap().split(',') {
            let b = std::fs::read(f).unwrap();
            let v = parse(&b).filter(|v| is_one(v) || v["models"].is_array()).or_else(|| blocks(&String::from_utf8_lossy(&b)).into_iter().next()).unwrap();
            let one: Vec<(Value, Option<bool>)> = v["models"].as_array().map(|l| l.iter().map(|m| (m["openapi"].clone(), Some(m["metadata"]["category"].as_str().unwrap_or("").contains("video")))).collect()).unwrap_or_else(|| vec![(v.clone(), None)]);
            for (v, sure) in one {
                let Paper { ways, lists, sign, gate, .. } = read(&v, "https://openrouter.ai/openapi.json", sure);
                println!("== {f} liste {lists:?} chiave {sign:?} controllo {gate:?}");
                for w in ways { println!("{} {} foto {} {:?} manca {} poll {}\n   {}", if w.video { "VIDEO" } else { "IMMAGINI" }, w.url, w.edits, w.heads, w.poor, w.poll, w.fields.iter().map(|f| format!("{}:{:?}{}{}", f.at, f.role, if f.must { "!" } else { "" }, if f.form.is_null() { String::new() } else { format!("={}", f.form) })).collect::<Vec<_>>().join(" · ")); }
            }
        }
    }
}
