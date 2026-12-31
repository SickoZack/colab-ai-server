//! A refused request costs nothing and says a lot: which word is not known, which values are taken, what is missing. It is
//! read here, in the forms the services use (a list of errors with their place, one sentence, a table by name), and the next
//! request is written accordingly.

use super::way::{mark, pixels_of, ratio_of, role_of, seconds_of, sides_of, Field, Lessons, Role};
use crate::providers::facts::plain;
use serde_json::{json, Value};
use std::sync::LazyLock;

/// One complaint: about which word, in the service's sentence.
#[derive(Debug, Clone, Default, PartialEq)]
struct Complaint { name: String, text: String, expected: String }

fn re(r: &str) -> regex::Regex { regex::Regex::new(r).unwrap() }

/// "body.input.images[0]", ["body", "input", "images", 0] → "input.images"
fn place(v: &Value) -> String {
    let all = match v {
        Value::String(s) => s.replace(['[', ']', '/'], "."),
        Value::Array(l) => l.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>().join("."),
        _ => return String::new(),
    };
    all.split('.').filter(|p| !p.is_empty() && !p.chars().all(|c| c.is_ascii_digit()) && !matches!(*p, "body" | "json" | "query" | "$" | "data" | "root" | "__root__")).collect::<Vec<_>>().join(".")
}

fn complaints(v: &Value, out: &mut Vec<Complaint>, deep: usize) {
    if deep > 6 || out.len() > 30 { return; }
    match v {
        Value::Array(l) => l.iter().for_each(|x| complaints(x, out, deep + 1)),
        Value::String(s) => {
            // some put the list of errors inside a sentence
            match serde_json::from_str::<Value>(s).ok().or_else(|| s.find(['{', '[']).and_then(|i| serde_json::from_str(&s[i..]).ok())).filter(|v| v.is_object() || v.is_array()) {
                Some(v) => complaints(&v, out, deep + 1),
                None => if !s.trim().is_empty() { out.push(Complaint { text: s.clone(), ..Default::default() }) },
            }
        }
        Value::Object(o) => {
            let text = ["msg", "message", "detail", "description", "reason", "title"].iter().find_map(|k| o.get(*k)?.as_str());
            let name = ["param", "loc", "path", "field", "parameter", "property", "name", "instancePath", "argument"].iter().find_map(|k| Some(place(o.get(*k)?)).filter(|p| !p.is_empty())).unwrap_or_default();
            let expected = ["expected", "enum_values", "allowedValues", "options", "values", "enum", "permitted"].iter().find_map(|k| o.get(*k).or_else(|| o.get("ctx")?.get(*k)).or_else(|| o.get("params")?.get(*k))).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())).unwrap_or_default();
            let kind = ["type", "code", "error_code"].iter().filter_map(|k| o.get(*k)?.as_str()).collect::<Vec<_>>().join(" ").replace('_', " ");
            if let Some(t) = text {
                let inner = serde_json::from_str::<Value>(t).ok().filter(|v| v.is_object() || v.is_array());
                match inner { Some(v) => complaints(&v, out, deep + 1), None => out.push(Complaint { name, text: format!("{t} ({kind})"), expected }) }
            } else if let Some(keys) = o.get("keys").and_then(|k| k.as_array()) {
                for k in keys { out.push(Complaint { name: k.as_str().unwrap_or("").into(), text: "unrecognized key".into(), ..Default::default() }); }
            }
            for (k, x) in o {
                if matches!(k.as_str(), "input" | "ctx" | "params" | "request" | "url" | "param" | "loc" | "path" | "field" | "parameter" | "property" | "name" | "instancePath" | "argument" | "expected" | "options" | "values" | "enum") || x.as_str().is_some_and(|s| Some(s) == text) { continue; }
                match x {
                    Value::Object(_) if matches!(k.as_str(), "errors" | "detail" | "details" | "fieldErrors" | "field_errors") => {
                        // {"errors": {"duration": ["must be 5 or 10"]}}
                        for (name, said) in x.as_object().unwrap() {
                            let l: Vec<&str> = said.as_array().into_iter().flatten().filter_map(|t| t.as_str()).chain(said.as_str()).collect();
                            if l.is_empty() { complaints(said, out, deep + 1); } else { for t in l { out.push(Complaint { name: name.clone(), text: t.into(), ..Default::default() }); } }
                        }
                    }
                    Value::Object(_) | Value::Array(_) => complaints(x, out, deep + 1),
                    Value::String(s) if matches!(k.as_str(), "error" | "detail" | "errors") && text.is_none_or(|t| t != s) => complaints(x, out, deep + 1),
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// The values listed in a sentence: "must be one of '5', '10'", "Supported values are: 16:9, 1:1 and 9:16", "Input should be 'a' or 'b'".
fn choices(text: &str) -> Vec<String> {
    static AFTER: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)\b(?:one of|(?:supported|allowed|valid|accepted|available|permitted|possible)\s+(?:\w+\s+)?(?:values?|options?|sizes?|ratios?|resolutions?|durations?|lengths?)?\s*(?:for\s+\S+\s+)?(?:are|is|include)?|choose from|(?:must|should|can only|has to) be(?: either)?|expected|accepts(?: only)?|either)\s*:?\s*"));
    static QUOTED: LazyLock<regex::Regex> = LazyLock::new(|| re(r#"'([^']{1,40})'|"([^"]{1,40})"|`([^`]{1,40})`|“([^”]{1,40})”"#));
    static PLAIN: LazyLock<regex::Regex> = LazyLock::new(|| re(r"^(?:\d+(?:\.\d+)?(?:[:x×*]\d+(?:\.\d+)?|p|k|K|s|MP)?|auto|low|medium|high|standard|hd|landscape\w*|portrait\w*|square\w*)$"));
    // the last place that starts a list, and the list goes on to the end of the sentence
    let Some(m) = AFTER.find_iter(text).filter(|m| !text[m.end()..].trim().is_empty()).max_by_key(|m| {
        let rest = &text[m.end()..];
        (QUOTED.find_iter(rest).count().max(rest.split([',', '|', '/', ' ']).filter(|t| PLAIN.is_match(t.trim_matches(|c: char| !c.is_alphanumeric()))).count()), m.end())
    }) else { return vec![] };
    let rest = text[m.end()..].split(". ").next().unwrap_or("").split(", received").next().unwrap_or("").split(" but ").next().unwrap_or("");
    let quoted: Vec<String> = QUOTED.captures_iter(rest).filter_map(|c| (1..=4).find_map(|i| c.get(i)).map(|m| m.as_str().trim().to_string())).collect();
    let l = if quoted.is_empty() {
        rest.replace(" or ", ",").replace(" and ", ",").split([',', '|', ' ', '[', ']', '(', ')', ';']).map(|t| t.trim().trim_matches(|c: char| !c.is_alphanumeric()).to_string()).filter(|t| PLAIN.is_match(t)).collect()
    } else { quoted };
    let mut seen = std::collections::HashSet::new();
    l.into_iter().filter(|t| !t.is_empty() && !matches!(t.as_str(), "string" | "number" | "integer" | "boolean" | "array" | "object" | "null") && seen.insert(t.clone())).collect()
}

/// (least, most) of a sentence: "less than or equal to 10", "between 3 and 15", "at most 4".
fn limits(text: &str) -> (Option<f64>, Option<f64>) {
    static BETWEEN: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)(?:between|range(?: of)?|from)\s*\[?\(?(\d+(?:\.\d+)?)\s*(?:s|seconds)?\s*(?:,|and|to|-|–)\s*(\d+(?:\.\d+)?)"));
    static MOST: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)(?:less than or equal to|<=|≤|at most|no more than|(?:must |can)?not exceed|cannot exceed|exceeds?(?: the)?(?: maximum)?(?: of)?|maximum(?: value| allowed| number| duration| length)?(?: is| of|:)?|max(?: is|:)?|up to|smaller than or equal to)\D{0,12}?(\d+(?:\.\d+)?)"));
    static LEAST: LazyLock<regex::Regex> = LazyLock::new(|| re(r"(?i)(?:greater than or equal to|>=|≥|at least|no less than|minimum(?: value| allowed| number)?(?: is| of|:)?|min(?: is|:)?|larger than or equal to)\D{0,12}?(\d+(?:\.\d+)?)"));
    let n = |c: Option<regex::Captures>, i: usize| c.and_then(|c| c[i].parse().ok());
    if let Some(c) = BETWEEN.captures(text) {
        let a: Option<f64> = c[1].parse().ok().filter(|x: &f64| x.is_finite());
        let b: Option<f64> = c[2].parse().ok().filter(|x: &f64| x.is_finite());
        return match (a, b) { (Some(x), Some(y)) if x > y => (Some(y), Some(x)), pair => pair };
    }
    let a = n(LEAST.captures(text), 1).filter(|x: &f64| x.is_finite());
    let b = n(MOST.captures(text), 1).filter(|x: &f64| x.is_finite());
    match (a, b) { (Some(x), Some(y)) if x > y => (Some(y), Some(x)), pair => pair }
}

/// What was sent under a word ("input.size").
fn value<'a>(sent: &'a Value, at: &str) -> &'a Value { at.split('.').fold(sent, |v, k| &v[k]) }

/// The word a complaint is about, among the ones that were sent or, when it is missing, by its name.
fn about<'a>(c: &Complaint, words: &'a [Field], sent: &Value) -> (Option<&'a Field>, String) {
    let same = |f: &&Field, n: &str| f.at == n || plain(&f.at) == plain(n) || n.starts_with(&format!("{}.", f.at)) || f.at.rsplit('.').next().map(plain) == n.rsplit('.').next().map(plain);
    if !c.name.is_empty() { return (words.iter().find(|f| f.at == c.name).or_else(|| words.iter().find(|f| same(f, &c.name))), c.name.clone()); }
    // in the sentence: between quotes first, then as a word of its own
    static QUOTED: LazyLock<regex::Regex> = LazyLock::new(|| re(r#"['"`]([A-Za-z_][\w.\[\]-]{0,40})['"`]"#));
    let quoted: Vec<String> = QUOTED.captures_iter(&c.text).map(|m| place(&json!(&m[1]))).collect();
    if let Some(f) = quoted.iter().find_map(|q| words.iter().find(|f| same(f, q) && !matches!(f.role, Role::Model))) { return (Some(f), f.at.clone()); }
    let low = c.text.to_lowercase();
    let there = |f: &&Field| { let n = f.at.rsplit('.').next().unwrap_or("").to_lowercase(); n.len() > 1 && [n.clone(), n.replace('_', " ")].iter().any(|n| low.match_indices(n.as_str()).any(|(i, _)| !low[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') && !low[i + n.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))) };
    let mut l: Vec<&Field> = words.iter().filter(there).filter(|f| f.role != Role::Model).collect();
    l.sort_by_key(|f| (f.role == Role::Prompt, std::cmp::Reverse(f.at.len())));
    if let Some(f) = l.first() { return (Some(f), f.at.clone()); }
    // it only repeats the value ("Invalid value: '1360x768'"), or lists values that go with one word only
    let named = |f: &&Field| { let v = value(sent, &f.at); let t = v.as_str().map(String::from).unwrap_or_else(|| v.to_string()); !matches!(f.role, Role::Model | Role::Prompt | Role::Photo | Role::Photos | Role::Parts) && t.len() > 1 && !v.is_null() && low.split(|c: char| !(c.is_alphanumeric() || matches!(c, ':' | '.' | '_' | '-' | '*'))).any(|w| w.trim_end_matches(['.', ':']) == t.to_lowercase()) };
    if let Some(f) = words.iter().find(named) { return (Some(f), f.at.clone()); }
    let l = choices(&c.text);
    let all = |t: fn(&str) -> bool| !l.is_empty() && l.iter().filter(|x| *x != "auto").all(|x| t(x));
    let role = if all(|t| sides_of(t).is_some()) { Some(Role::Size) } else if all(|t| t.contains(':') && ratio_of(t).is_some()) { Some(Role::Ratio) } else if all(|t| pixels_of(t, true).is_some() && !t.chars().all(|c| c.is_ascii_digit())) { Some(Role::Tier) } else { None };
    if let Some(f) = role.and_then(|r| words.iter().find(|f| f.role == r)) { return (Some(f), f.at.clone()); }
    // a word that was not sent: "Missing required parameter: 'aspect_ratio'"
    (None, quoted.into_iter().find(|q| role_of(q, '?', &[], true).is_some_and(|r| r != Role::Model)).unwrap_or_default())
}

/// Changes what is known of a service after its refusal. True = the next request will be different.
pub fn learn(known: &mut Lessons, words: &[Field], sent: &Value, body: &str) -> bool {
    let before = known.clone();
    let v: Value = serde_json::from_str(body).unwrap_or_else(|_| json!(body.chars().take(3000).collect::<String>()));
    let mut all = vec![];
    complaints(&v, &mut all, 0);
    for c in &all {
        let (word, name) = about(c, words, sent);
        let low = c.text.to_lowercase();
        let has = |l: &[&str]| l.iter().any(|x| low.contains(x));
        let is_photo = word.is_some_and(|f| matches!(f.role, Role::Photo | Role::Photos | Role::Last | Role::Mask));
        if has(&["required", "missing", "must provide", "must be provided", "is needed", "cannot be empty", "cannot be blank", "must not be empty"]) && word.is_none() {
            if name.is_empty() { continue; }
            known.no.retain(|n| *n != name);
            let role = role_of(&name, '?', &[], true);
            // the photos under another word: that one, in one form after the other
            if matches!(role, Some(Role::Photo | Role::Photos)) && words.iter().any(|f| matches!(f.role, Role::Photo | Role::Photos)) { known.photo = name; continue; }
            if let Some(role) = role {
                let kind = match role { Role::Seconds | Role::Count | Role::Width | Role::Height | Role::Fps | Role::Frames | Role::Seed => 'n', Role::Photos => 'l', Role::Audio => 'b', _ => 's' };
                if !known.also.iter().any(|f| f.at == name) { known.also.push(Field { must: true, form: if matches!(role, Role::Photo | Role::Photos | Role::Last | Role::Mask) { json!("$url") } else { Value::Null }, ..Field::new(&name, role, kind) }); }
            }
            continue;
        }
        let Some(f) = word else { continue };
        if f.role == Role::Model || f.role == Role::Prompt && !has(&["unknown", "unrecognized", "extra", "unexpected"]) { continue; }
        let strange = has(&["unknown", "unrecognized", "unrecognised", "unexpected", "extra ", "extra_", "not permitted", "additional propert", "no such", "unsupported parameter", "unsupported field", "invalid parameter", "not a valid parameter", "is not supported", "not supported", "does not support", "not allowed", "not available", "cannot be used", "is not configurable"]);
        let values = { let e = choices(&format!("expected {}", c.expected)); if c.expected.is_empty() || e.is_empty() { choices(&c.text) } else { e } };
        let (least, most) = limits(&c.text);
        // it is a photo in a form it does not read: the next form is tried
        if is_photo && !strange && most.is_none() { known.no.push(mark(f)); continue; }
        if most.is_some() || least.is_some() {
            if let Some(n) = most { known.most.insert(f.at.clone(), n); }
            if let Some(n) = least { known.least.insert(f.at.clone(), n); }
        } else if !values.is_empty() && !(strange && values.len() == 1 && has(&["parameter", "field"])) {
            // numbers stay numbers where a number was sent
            let l: Vec<Value> = values.iter().map(|t| match t.parse::<i64>() { Ok(n) if f.kind == 'n' && !c.text.contains(&format!("'{t}'")) && !c.text.contains(&format!("\"{t}\"")) => json!(n), _ => json!(t) }).collect();
            if known.only.get(&f.at) == Some(&l) { known.no.push(mark(f)); } else { known.only.insert(f.at.clone(), l); }
        } else if strange { known.no.push(f.at.clone()); } // the word itself, in any form
        else if has(&["string"]) && has(&["valid string", "be a string", "expected string", "string type", "must be string"]) && f.kind != 's' { known.kind.insert(f.at.clone(), 's'); }
        else if has(&["integer", "number", "numeric", "int "]) && f.kind == 's' && f.role != Role::Size { known.kind.insert(f.at.clone(), 'n'); }
        else { known.no.push(mark(f)); }
    }
    known.no.dedup();
    *known != before
}

/// The word that a service says it cannot do without, when it is one the app never sends.
pub fn sentence(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or_else(|_| json!(body));
    let mut all = vec![];
    complaints(&v, &mut all, 0);
    let t = all.iter().map(|c| { let t = c.text.trim_end_matches(" ()"); if c.name.is_empty() || t.contains(&c.name) { t.to_string() } else { format!("{}: {t}", c.name) } }).find(|t| t.len() > 3).unwrap_or_else(|| body.to_string());
    let t: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(260).collect();
    if t.starts_with('<') { String::new() } else { t }
}

/// The figures of a list of values, for the slider of the page.
pub fn figures(l: &[Value]) -> Vec<u32> {
    let mut n: Vec<u32> = l.iter().filter_map(seconds_of).map(|n| n.round() as u32).filter(|n| *n > 0).collect();
    n.sort();
    n.dedup();
    n
}

#[cfg(test)]
mod tests {
    use super::super::way::{Way, Wish};
    use super::*;

    fn after(way: &Way, w: &Wish, bodies: &[Value]) -> (Value, Lessons) {
        let mut l = Lessons::default();
        for b in bodies { let (words, sent) = (way.words(w, &l), way.write("m", w, &l)); assert!(learn(&mut l, &words, &sent, &b.to_string()), "{b}"); }
        (way.write("m", w, &l), l)
    }

    /// The words of services that do not know each other.
    #[test]
    fn a_refusal_changes_the_next_request() {
        let film = Way { video: true, ..Default::default() };
        let w = Wish { video: true, prompt: "x".into(), ratio: "16:9".into(), tier: "1080p".into(), w: 1920, h: 1080, seconds: 7, seed: Some(3), ..Default::default() };
        assert_eq!(film.write("m", &w, &Lessons::default()), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": 7, "seed": 3 }));
        for (said, wanted) in [
            // a list with the place of each error
            (json!({ "detail": [{ "loc": ["body", "duration"], "msg": "Input should be '5' or '10'", "type": "literal_error", "ctx": { "expected": "'5' or '10'" } }, { "loc": ["body", "seed"], "msg": "Extra inputs are not permitted", "type": "extra_forbidden" }] }),
                json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": "5" })),
            // one sentence
            (json!({ "error": { "message": "Invalid value: '1080p'. Supported values are: '480p' and '720p'.", "param": "resolution", "code": "invalid_value" } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "720p", "duration": 7, "seed": 3 })),
            (json!({ "error": { "message": "'1080p' is not a valid choice. Valid options are 480p, 720p" } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "720p", "duration": 7, "seed": 3 })),
            (json!({ "error": "duration must be between 3 and 6 seconds" }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": 6, "seed": 3 })),
            (json!({ "message": "Unknown parameter: `resolution`" }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "duration": 7, "seed": 3 })),
            // a table by name
            (json!({ "errors": { "aspect_ratio": ["The aspect ratio must be one of 1:1, 4:3."] } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "4:3", "resolution": "1080p", "duration": 7, "seed": 3 })),
            // a list of errors inside a sentence
            (json!({ "error": { "message": "[{\"code\":\"unrecognized_keys\",\"keys\":[\"seed\"],\"path\":[]},{\"path\":[\"duration\"],\"message\":\"Invalid option: expected one of 4|8\"}]" } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": 8 })),
            (json!({ "error": { "message": "Missing required parameter: 'width'." } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": 7, "seed": 3, "width": 1920 })),
            (json!({ "error": { "message": "duration: expected string, received number" } }), json!({ "model": "m", "prompt": "x", "aspect_ratio": "16:9", "resolution": "1080p", "duration": "7", "seed": 3 })),
        ] { assert_eq!(after(&film, &w, std::slice::from_ref(&said)).0, wanted, "{said}"); }
        // the words go one after the other until one is taken
        let (v, _) = after(&film, &w, &[json!({ "error": "unknown field \"aspect_ratio\"" }), json!({ "error": "unknown field \"resolution\"" }), json!({ "error": "unknown field \"duration\"" })]);
        assert_eq!(v, json!({ "model": "m", "prompt": "x", "size": "1920x1080", "seconds": "7", "seed": 3 }));
        // what it cannot read teaches nothing: who asks puts a word aside by itself
        let mut l = Lessons::default();
        let words = film.words(&w, &l);
        assert!(!learn(&mut l, &words, &json!({}), "{\"error\":\"internal\"}"));
        assert_eq!(film.suspect(&w, &l).as_deref(), Some("seed"));
    }

    #[test]
    fn a_photo_is_offered_in_other_forms() {
        use super::super::way::Photo;
        let way = Way { edits: true, ..Default::default() };
        let w = Wish { prompt: "x".into(), photos: vec![Photo { mime: "image/png".into(), b64: "QQ==".into() }], ..Default::default() };
        let u = "data:image/png;base64,QQ==";
        assert_eq!(way.write("m", &w, &Lessons::default())["images"], json!([{ "image_url": u }]));
        assert_eq!(after(&way, &w, &[json!({ "error": { "message": "Invalid type for 'images[0]'", "param": "images[0]" } })]).0["images"], json!([{ "url": u, "type": "image_url" }]));
        assert_eq!(after(&way, &w, &[json!({ "error": "Unknown parameter: 'images'" })]).0, json!({ "model": "m", "prompt": "x", "image": { "url": u, "type": "image_url" } }));
    }

    #[test]
    fn values_and_limits_in_a_sentence() {
        for (t, l) in [("Invalid value: 'x'. Supported values are: '1024x1024', '1536x1024', and 'auto'.", vec!["1024x1024", "1536x1024", "auto"]), ("must be one of [\"5\", \"10\"]", vec!["5", "10"]), ("valid options are 16:9, 9:16 and 1:1", vec!["16:9", "9:16", "1:1"]),
            ("should be a valid integer", vec![]), ("size must be 512x512 or 1024x1024", vec!["512x512", "1024x1024"]), ("Allowed durations: 5, 10", vec!["5", "10"])] { assert_eq!(choices(t), l, "{t}"); }
        assert_eq!(limits("Input should be less than or equal to 10"), (None, Some(10.0)));
        assert_eq!(limits("n must be at most 4"), (None, Some(4.0)));
        assert_eq!(limits("duration must be in the range [3, 15]"), (Some(3.0), Some(15.0)));
        assert_eq!(sentence(r#"{"error":{"message":"Content was flagged","type":"x"}}"#), "Content was flagged (x)");
    }
}
