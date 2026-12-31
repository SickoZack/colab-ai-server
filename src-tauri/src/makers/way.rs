//! How a picture or a video is asked for. Services use different words for the same few things (what to draw, its shape, how
//! long, from which photo): a word is told by its name and by the values it takes, so a request can be written for a service
//! never seen before.

use crate::providers::facts::plain;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// What a word of the request is for.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Role {
    Model, Prompt, Negative, Count, Ratio, Tier, Size, SizeName, Width, Height, Seconds, Frames, Fps, Seed, Quality, Audio, Photo, Photos, Last, Mask,
    /// Text and photos together, in one list
    Parts,
    /// In what form the result comes back
    Answer,
    /// Always the same value
    #[default]
    Fixed,
}

/// One word of a request. `at` = where it stands ("size", "input.prompt").
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Field {
    pub at: String,
    pub role: Role,
    /// 's' text, 'n' whole number, 'f' number, 'b' yes or no, 'l' list, 'o' object
    #[serde(default)]
    pub kind: char,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub must: bool,
    /// How a photo is written ("$url", {"image_url": {"url": "$url"}}), or the value that never changes
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub form: Value,
}

impl Field {
    pub fn new(at: &str, role: Role, kind: char) -> Field { Field { at: at.into(), role, kind, ..Default::default() } }
    pub fn form(mut self, form: Value) -> Field { self.form = form; self }
}

/// A place where pictures or videos are asked for.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Way {
    /// "{model}" = the name of the model goes in the address
    pub url: String,
    pub video: bool,
    /// It starts from photos (an address only for changes)
    #[serde(default)]
    pub edits: bool,
    /// The words come from a description of the service. Otherwise they are the usual ones, corrected by its refusals
    #[serde(default)]
    pub told: bool,
    #[serde(default)]
    pub files: bool,
    #[serde(default)]
    pub fields: Vec<Field>,
    /// Where a job is followed, with "{id}" ("" = found from the answer)
    #[serde(default)]
    pub poll: String,
    /// Headers it cannot do without, always the same ("x-version: 2024-11-06")
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub heads: Vec<(String, String)>,
    /// It cannot do without a word the app does not know: tried after the others
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub poor: bool,
    #[serde(default)]
    pub sign: String,
}

/// What a service taught by refusing: words it does not want, the only values it takes, its limits, words it cannot do without.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Lessons {
    #[serde(default)]
    pub no: Vec<String>,
    #[serde(default)]
    pub only: BTreeMap<String, Vec<Value>>,
    #[serde(default)]
    pub most: BTreeMap<String, f64>,
    #[serde(default)]
    pub least: BTreeMap<String, f64>,
    #[serde(default)]
    pub kind: BTreeMap<String, char>,
    #[serde(default)]
    pub also: Vec<Field>,
    /// The word it wants for the photos
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub photo: String,
}

#[derive(Clone, Default, Debug)]
pub struct Photo { pub mime: String, pub b64: String }
impl Photo { pub fn url(&self) -> String { format!("data:{};base64,{}", self.mime, self.b64) } }

/// What the user wants, in the words of the app.
#[derive(Clone, Default, Debug)]
pub struct Wish {
    pub video: bool,
    pub prompt: String,
    pub negative: String,
    /// "16:9" ("" = as the model likes)
    pub ratio: String,
    /// "2K", "1080p" ("" = as the model likes)
    pub tier: String,
    pub w: u32,
    pub h: u32,
    pub n: u32,
    pub seconds: u32,
    pub seed: Option<u64>,
    pub quality: String,
    pub audio: Option<bool>,
    pub photos: Vec<Photo>,
    pub last: Option<Photo>,
    pub mask: Option<Photo>,
}

// ------------------------------------------------------------------ values
/// "16:9", "landscape_16_9", "square_hd", "1920x1080" → 1.78
pub fn ratio_of(t: &str) -> Option<f64> {
    let l = t.trim().to_lowercase();
    if l.starts_with("square") { return Some(1.0); }
    let n: Vec<f64> = l.split(|c: char| !c.is_ascii_digit() && c != '.').filter_map(|x| x.parse().ok()).filter(|n| *n > 0.0).collect();
    let r = match n[..] { [a, b] => a / b, _ if l.starts_with("landscape") || l == "horizontal" => 1.5, _ if l.starts_with("portrait") || l == "vertical" => 1.0 / 1.5, _ => return None };
    // "portrait_16_9" is a 9:16
    Some(if l.starts_with("portrait") && r > 1.0 || l.starts_with("landscape") && r < 1.0 { 1.0 / r } else { r })
}

/// "1536x1024", "1536*1024", "1360:768"
pub fn sides_of(t: &str) -> Option<(u32, u32)> {
    let (a, b) = t.trim().split_once(['x', 'X', '*', '×', ':'])?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?)).filter(|(a, b)| *a >= 64 && *b >= 64)
}

/// How many pixels a size has by name: "1K", "720p", "4k", "1080", "hd". Videos count by the short side.
pub fn pixels_of(t: &str, video: bool) -> Option<f64> {
    let l = t.trim().to_lowercase();
    if let Some((a, b)) = sides_of(&l) { return Some(a as f64 * b as f64); }
    let short = match l.as_str() { "sd" => 480.0, "hd" => 720.0, "fhd" | "fullhd" | "full_hd" => 1080.0, "uhd" | "ultrahd" => 2160.0, _ => {
        let (n, unit) = l.split_at(l.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(l.len()));
        let n: f64 = n.parse().ok()?;
        match unit.trim() {
            "k" if video => match n as u32 { 1 => 1024.0, 2 => 1440.0, 4 => 2160.0, _ => n * 540.0 },
            "k" => return Some((n * 1024.0).powi(2)),
            "mp" | "megapixels" => return Some(n * 1e6),
            "p" | "px" | "" if n >= 128.0 => if video || unit.trim() == "p" { n } else { return Some(n * n) },
            _ => return None,
        }
    } };
    Some(short * short * 16.0 / 9.0)
}

fn text_of(v: &Value) -> String { v.as_str().map(String::from).unwrap_or_else(|| v.to_string()) }

/// The option nearest to a figure, on the scale the eye uses.
fn nearest(options: &[Value], target: f64, measure: impl Fn(&str) -> Option<f64>) -> Option<&Value> {
    options.iter().filter_map(|o| Some((o, (measure(&text_of(o))? / target).ln().abs()))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0)
}

/// "5", 5, "5s" → 5
pub fn seconds_of(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.trim().trim_end_matches(|c: char| c.is_alphabetic()).trim().parse().ok()).filter(|n| *n > 0.0)
}

// ------------------------------------------------------------------ words
/// What a word is for. None = nothing the app has to say.
pub fn role_of(name: &str, kind: char, options: &[Value], video: bool) -> Option<Role> {
    let k = plain(name.rsplit('.').next().unwrap_or(name));
    let has = |l: &[&str]| l.iter().any(|x| k.contains(x));
    let texts: Vec<String> = options.iter().map(text_of).collect();
    let sides = texts.iter().any(|t| sides_of(t).is_some());
    let ratios = !sides && texts.iter().any(|t| t.contains(':') && ratio_of(t).is_some());
    let named = texts.iter().any(|t| t.starts_with("square") || t.starts_with("landscape") || t.starts_with("portrait"));
    if matches!(k.as_str(), "model" | "modelid" | "modelname" | "modelslug" | "engine") { return Some(Role::Model); }
    if has(&["negative"]) { return Some(Role::Negative); }
    if matches!(k.as_str(), "prompt" | "prompts" | "text" | "textprompt" | "textprompts" | "prompttext" | "inputtext" | "description" | "instruction" | "instructions" | "caption" | "input" | "inputs" | "query") && !matches!(kind, 'b' | 'n' | 'f') { return Some(Role::Prompt); }
    if k == "seed" || k.ends_with("seed") && kind != 'b' { return Some(Role::Seed); }
    if has(&["mask"]) && matches!(kind, 's' | 'o') { return Some(Role::Mask); }
    if !sides && (k.ends_with("ratio") || k.contains("aspectratio") || ratios) { return Some(Role::Ratio); } // not "duration", nor "generation"
    if named { return Some(Role::SizeName); }
    if sides { return Some(Role::Size); }
    if matches!(kind, 'n' | 'f') || kind == '?' {
        if k.ends_with("width") { return Some(Role::Width); }
        if k.ends_with("height") { return Some(Role::Height); }
        if has(&["fps", "framerate", "framespersecond"]) { return Some(Role::Fps); }
        if has(&["numframes", "totalframes", "framenumber", "numberofframes"]) || k == "frames" { return Some(Role::Frames); }
    }
    if has(&["duration", "seconds", "videolength", "cliplength"]) && !has(&["frameduration", "ms"]) || video && k == "length" { return Some(Role::Seconds); }
    if matches!(k.as_str(), "n" | "samples" | "count" | "batch" | "batchsize" | "samplecount") || has(&["numimages", "numoutputs", "numvideos", "numsamples", "numresults", "numberofimages", "numberofvideos", "imagecount", "imagesnum", "numberresults", "outputcount"]) { return Some(Role::Count); }
    if k == "resolution" || k.ends_with("resolution") || !options.is_empty() && has(&["size", "resolution", "quality"]) && texts.iter().any(|t| pixels_of(t, video).is_some()) { return Some(Role::Tier); }
    if kind == 's' && (matches!(k.as_str(), "size" | "dimensions" | "imagesize" | "videosize" | "outputsize" | "imagedimensions")) { return Some(Role::Size); }
    if k == "quality" || k.ends_with("quality") && !has(&["jpeg", "webp", "compress"]) { return Some(Role::Quality); }
    if kind == 'b' && has(&["audio", "sound"]) { return Some(Role::Audio); }
    if matches!(k.as_str(), "responseformat" | "returnformat" | "outputtype") && texts.iter().any(|t| t.contains("b64") || t.contains("base64") || t == "url") { return Some(Role::Answer); }
    // the photos: by their name, when they are not a figure or a switch about them
    let about = has(&["size", "count", "format", "num", "quality", "strength", "weight", "guidance", "scale", "generat", "detail", "type", "mode", "markup", "enable", "return", "search", "id", "compress", "background", "prompt", "style", "position", "video", "audio", "control", "layer", "lora"]) && !matches!(k.trim_end_matches('s'), "promptimage" | "imageprompt");
    if matches!(kind, 's' | 'l' | 'o' | '?') && options.is_empty() && !about && (has(&["image", "photo", "picture", "img", "reference"]) || has(&["frame"]) && !has(&["rate"])) {
        let end = ["last", "tail", "final", "end"].iter().any(|w| k.starts_with(w)) || has(&["lastframe", "endframe", "endimage", "lastimage", "tailimage"]);
        return Some(if end { Role::Last } else if kind == 'l' { Role::Photos } else { Role::Photo });
    }
    None
}

/// Writes a photo in the form a service wants. `end` = it is the last frame.
pub fn photo_in(form: &Value, p: &Photo, end: bool) -> Value {
    match form {
        Value::String(s) if s == "$url" => json!(p.url()),
        Value::String(s) if s == "$b64" => json!(p.b64),
        Value::String(s) if s == "$mime" => json!(p.mime),
        // "$frame first last": which end it is, in the words of the service
        Value::String(s) if s.starts_with("$frame") => { let mut w = s.split(' ').skip(1); let (a, b) = (w.next().unwrap_or("first_frame"), w.next().unwrap_or("last_frame")); json!(if end { b } else { a }) }
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), photo_in(v, p, end))).collect()),
        Value::Array(l) => Value::Array(l.iter().map(|v| photo_in(v, p, end)).collect()),
        v => v.clone(),
    }
}

/// The words tried where nobody says which ones are right, the likeliest first. Each group is one thing said in many ways: a
/// refusal of a word brings the next way.
fn usual(way: &Way, w: &Wish, known: &Lessons) -> Vec<Vec<Vec<Field>>> {
    use Role::*;
    let f = Field::new;
    let url = || json!("$url");
    let shape = || vec![f("aspect_ratio", Ratio, 's'), f("resolution", Tier, 's')];
    let size = || vec![f("size", Size, 's')];
    let sides = || vec![f("width", Width, 'n'), f("height", Height, 'n')];
    let mut groups = vec![vec![vec![f("model", Model, 's')]], vec![vec![f("prompt", Prompt, 's')], vec![f("text", Prompt, 's')], vec![f("input", Prompt, 's')]]];
    groups.push(if way.video { vec![shape(), vec![f("aspect_ratio", Ratio, 's')], vec![f("resolution", Tier, 's')], size(), sides()] } else { vec![size(), shape(), vec![f("aspect_ratio", Ratio, 's')], sides(), vec![f("image_size", Size, 's')]] });
    if way.video { groups.push(vec![vec![f("duration", Seconds, 'n')], vec![f("seconds", Seconds, 's')], vec![f("duration_seconds", Seconds, 'n')]]); }
    if w.n > 1 { groups.push(vec![vec![f("n", Count, 'n')], vec![f("num_images", Count, 'n')], vec![f("num_outputs", Count, 'n')]]); }
    if w.seed.is_some() { groups.push(vec![vec![f("seed", Seed, 'n')]]); }
    if !w.negative.is_empty() { groups.push(vec![vec![f("negative_prompt", Negative, 's')]]); }
    if w.mask.is_some() { groups.push(vec![vec![f("mask", Mask, 's').form(url())], vec![f("mask_url", Mask, 's').form(url())], vec![f("mask_image", Mask, 's').form(url())]]); }
    if !w.photos.is_empty() {
        let one = |at: &str, form: Value| vec![f(at, Photo, 's').form(form)];
        let more = |at: &str, form: Value| vec![f(at, Photos, 'l').form(form)];
        let part = json!({ "type": "image_url", "image_url": { "url": "$url" } });
        let its = known.photo.as_str();
        groups.push(if !its.is_empty() { vec![one(its, url()), more(its, url()), one(its, json!({ "url": "$url" })), more(its, json!({ "url": "$url" })), more(its, json!({ "image_url": "$url" })), one(its, json!({ "url": "$url", "type": "image_url" })), more(its, json!({ "url": "$url", "type": "image_url" })), more(its, part), one(its, json!("$b64")), more(its, json!("$b64"))] }
            else if way.files { vec![more("image[]", url()), one("image", url())] }
            else if way.edits { vec![more("images", json!({ "image_url": "$url" })), more("images", json!({ "url": "$url", "type": "image_url" })), one("image", json!({ "url": "$url", "type": "image_url" })), more("image", url()), one("image", url()), more("image_urls", url()), one("image_url", url())] }
            else if way.video { vec![one("image_url", url()), one("image", url()), one("image", json!({ "url": "$url" })), one("first_frame_image", url()), one("start_image_url", url()), one("input_image", url()), more("images", url()), one("prompt_image", url()), more("frame_images", json!({ "type": "image_url", "image_url": { "url": "$url" }, "frame_type": "$frame" }))] }
            else { vec![more("image_urls", url()), one("image_url", url()), one("image", url()), more("images", url()), more("input_images", url()), more("reference_images", url()), one("input_image", url()), more("input_references", part)] });
    }
    if let (Some(_), true) = (&w.last, way.video) { groups.push(vec![one_last("end_image_url"), one_last("last_frame_image"), one_last("last_image"), one_last("end_image")]); }
    groups
}
fn one_last(at: &str) -> Vec<Field> { vec![Field::new(at, Role::Last, 's').form(json!("$url"))] }

/// "input_image_3" → ("inputimage", 3): photos after the first can have a word each.
fn numbered(at: &str) -> (String, usize) {
    let k = plain(at);
    let name = k.trim_end_matches(|c: char| c.is_ascii_digit());
    (name.to_string(), k[name.len()..].parse().unwrap_or(1))
}

/// How many photos fit in the words that take one each.
pub fn row_of(l: &[Field], first: &Field) -> usize {
    let (name, n) = numbered(&first.at);
    1 + l.iter().filter(|f| f.role == Role::Photo).map(|f| numbered(&f.at)).filter(|(s, i)| *s == name && *i > n).map(|x| x.1).collect::<std::collections::HashSet<_>>().len()
}

/// A word with the shape of what it holds: two ways of writing "images" are two words for a refusal, and to refuse one of them
/// is not to refuse the word.
pub fn mark(f: &Field) -> String { if f.form.is_null() { f.at.clone() } else { format!("{} {}{}", f.at, if f.kind == 'l' { "list of " } else { "" }, f.form) } }

impl Way {
    /// The words to use now, after what was learned.
    pub fn words(&self, w: &Wish, known: &Lessons) -> Vec<Field> {
        let bad = |f: &Field| known.no.contains(&f.at) || known.no.contains(&mark(f));
        let mut l: Vec<Field> = if self.told { self.fields.iter().filter(|f| f.must || !bad(f)).cloned().collect() }
            else { usual(self, w, known).into_iter().filter_map(|g| g.into_iter().find(|set| !set.iter().any(&bad))).flatten().collect() };
        for f in &known.also { if !l.iter().any(|x| x.at == f.at) { l.push(f.clone()); } }
        for f in &mut l {
            if let Some(o) = known.only.get(&f.at) { f.options = o.clone(); }
            if let Some(n) = known.most.get(&f.at) { f.max = Some(*n); }
            if let Some(n) = known.least.get(&f.at) { f.min = Some(*n); }
            if let Some(k) = known.kind.get(&f.at) { f.kind = *k; }
        }
        l
    }

    /// After a refusal nobody can read: the word most likely to blame is put aside. None = there is nothing left to change.
    pub fn suspect(&self, w: &Wish, known: &Lessons) -> Option<String> {
        use Role::*;
        let l = self.words(w, known);
        [Photos, Photo, Last, Quality, Audio, Negative, Seed, Tier, Size, SizeName, Ratio, Width, Seconds, Count].iter().find_map(|r| l.iter().find(|f| f.role == *r && !f.must)).map(mark)
    }

    /// The request, as words and values. What the wish does not say is left to the service.
    pub fn write(&self, model: &str, w: &Wish, known: &Lessons) -> Value {
        use Role::*;
        let l = self.words(w, known);
        let has = |r: &[Role]| l.iter().any(|f| r.contains(&f.role));
        // the shape is said once: by its proportions when they are there, else by its sides, else by name
        let by_ratio = has(&[Ratio]) && (!w.ratio.is_empty());
        let by_sides = !by_ratio && has(&[Width]) && has(&[Height]);
        let by_size = !by_ratio && !by_sides && has(&[Size]);
        let here = self.photo_word(&l, w);
        let first = here.as_deref().map(numbered);
        let mut out = json!({});
        for f in &l {
            // the photo this word is for: the first, or the one with its number
            let mut turn = 0;
            if matches!(f.role, Photo | Photos) && Some(&f.at) != here.as_ref() {
                let (name, n) = numbered(&f.at);
                turn = first.as_ref().filter(|x| f.role == Photo && x.0 == name && n > x.1).map(|x| n - x.1).unwrap_or(0);
                if !f.must && (turn == 0 || turn >= w.photos.len()) { continue; }
            }
            let v = match f.role {
                // a form for one model only has its name in it
                Model => self.fields.iter().find(|x| x.role == Model && x.options.len() == 1).map(|x| x.options[0].clone()).unwrap_or_else(|| json!(model)),
                Prompt => if f.kind == 'l' { json!([if f.form.is_object() { f.form.clone() } else { json!("$text") }]) } else { json!("$text") },
                Negative => if w.negative.is_empty() { Value::Null } else { json!(w.negative) },
                Count => if w.n > 1 || f.must { whole(f, w.n.max(1) as f64) } else { Value::Null },
                Ratio => match ratio_of(&w.ratio) {
                    Some(r) if f.options.is_empty() => { let _ = r; json!(w.ratio) }
                    Some(r) => nearest(&f.options, r, ratio_of).cloned().unwrap_or(Value::Null),
                    None => Value::Null,
                },
                Tier => match pixels_of(&w.tier, w.video) {
                    Some(_) if f.options.is_empty() => json!(w.tier),
                    Some(p) => nearest(&f.options, p, |t| pixels_of(t, w.video)).cloned().unwrap_or(Value::Null),
                    None => Value::Null,
                },
                Size if by_size || f.must => size(f, w),
                SizeName if !by_ratio && !by_sides && !by_size || f.must => ratio_of(&w.ratio).or_else(|| (w.h > 0).then(|| w.w as f64 / w.h as f64)).and_then(|r| f.options.iter().filter_map(|o| Some((o, (ratio_of(&text_of(o))? / r).ln().abs()))).min_by(|a, b| a.1.total_cmp(&b.1))).map(|x| x.0.clone()).unwrap_or(Value::Null),
                Width if by_sides || f.must => side(f, w.w),
                Height if by_sides || f.must => side(f, w.h),
                Seconds => if w.seconds == 0 { Value::Null } else { time(f, w.seconds) },
                Frames if !has(&[Seconds]) && w.seconds > 0 => whole(f, (w.seconds * 24 + 1) as f64),
                Seed => w.seed.map(|n| whole(f, n as f64)).unwrap_or(Value::Null),
                Quality => if w.quality.is_empty() || !f.options.is_empty() && !f.options.contains(&json!(w.quality)) { Value::Null } else { json!(w.quality) },
                Audio => w.audio.map(|a| json!(a)).unwrap_or(Value::Null),
                Photo => w.photos.get(turn).or(w.photos.first()).map(|p| photo_in(&f.form, p, false)).unwrap_or(Value::Null),
                Photos => {
                    let most = f.max.map(|n| n as usize).unwrap_or(16);
                    let framed = f.form.to_string().contains("$frame");
                    let mut l: Vec<Value> = w.photos.iter().take(if framed { 1 } else { most }).map(|p| photo_in(&f.form, p, false)).collect();
                    if framed { l.extend(w.last.iter().map(|p| photo_in(&f.form, p, true))); }
                    if l.is_empty() { Value::Null } else { json!(l) }
                }
                Last => w.last.as_ref().map(|p| photo_in(&f.form, p, true)).unwrap_or(Value::Null),
                Mask => w.mask.as_ref().map(|p| photo_in(&f.form, p, false)).unwrap_or(Value::Null),
                Parts => {
                    let mut l: Vec<Value> = w.photos.iter().chain(&w.last).map(|p| photo_in(&f.form["photo"], p, false)).collect();
                    l.push(f.form["text"].clone());
                    wrap(&f.form["around"], json!(l))
                }
                Answer => f.options.iter().find(|o| { let t = text_of(o); t.contains("b64") || t.contains("base64") }).cloned().unwrap_or(Value::Null),
                Fixed => f.form.clone(),
                _ => Value::Null,
            };
            let v = if v.is_null() && f.must { anyhow(f, w.video) } else { v };
            if !v.is_null() { put(&mut out, &f.at, say(v, &w.prompt)); }
        }
        out
    }

    /// Are the photos of the wish in this request? One that lost them would be paid for something else.
    pub fn holds(body: &Value, p: &Photo) -> bool {
        match body {
            Value::String(s) => s.len() >= p.b64.len() && s.ends_with(&p.b64),
            Value::Array(l) => l.iter().any(|v| Way::holds(v, p)),
            Value::Object(o) => o.values().any(|v| Way::holds(v, p)),
            _ => false,
        }
    }

    /// Where the photos go when more than one word could take them: for a film the word of its first frame, for a change the
    /// word that takes more of them.
    fn photo_word(&self, l: &[Field], w: &Wish) -> Option<String> {
        let all: Vec<&Field> = l.iter().filter(|f| matches!(f.role, Role::Photo | Role::Photos)).collect();
        let framed = |f: &&&Field| f.form.to_string().contains("$frame");
        let first = |f: &&&Field| { let k = plain(f.at.rsplit('.').next().unwrap_or("")); ["start", "first", "init"].iter().any(|x| k.contains(x)) };
        let one = |f: &&&Field| f.role == Role::Photo;
        let many = |f: &&&Field| f.role == Role::Photos;
        (if w.video { all.iter().find(framed).or_else(|| all.iter().find(first)).or_else(|| all.iter().find(one)) } else { all.iter().find(many) }).or_else(|| all.first()).map(|f| f.at.clone())
    }
}

/// The list of the parts, in the box the service wants around it.
fn wrap(around: &Value, l: Value) -> Value {
    match around {
        Value::Null => l,
        Value::String(s) if s == "$parts" => l,
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), wrap(if v.is_null() { &Value::Bool(false) } else { v }, l.clone()))).collect()),
        Value::Array(a) => Value::Array(a.iter().map(|v| wrap(v, l.clone())).collect()),
        v => v.clone(),
    }
}

/// A word that cannot be left out and of which the user said nothing: its first value, or an ordinary one.
fn anyhow(f: &Field, video: bool) -> Value {
    if let Some(o) = f.options.iter().find(|o| *o != "auto").or(f.options.first()) { return o.clone(); }
    match f.role {
        Role::Ratio => json!(if video { "16:9" } else { "1:1" }),
        Role::Tier => json!(if video { "720p" } else { "1K" }),
        Role::Size => json!(if video { "1280x720" } else { "1024x1024" }),
        Role::Width => json!(if video { 1280 } else { 1024 }),
        Role::Height => json!(if video { 720 } else { 1024 }),
        Role::Seconds => time(f, 5),
        Role::Fps => json!(24),
        Role::Frames => json!(121),
        Role::Seed => json!(0),
        Role::Audio => json!(true),
        _ => Value::Null,
    }
}

/// "$text" becomes what the user wrote.
fn say(v: Value, prompt: &str) -> Value {
    match v {
        Value::String(s) if s == "$text" => json!(prompt),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, say(v, prompt))).collect()),
        Value::Array(l) => Value::Array(l.into_iter().map(|v| say(v, prompt)).collect()),
        v => v,
    }
}

/// "input.prompt": each step is a box inside the one before.
fn put(out: &mut Value, at: &str, v: Value) {
    let mut here = out;
    let steps: Vec<&str> = at.split('.').collect();
    for s in &steps[..steps.len() - 1] { if !here[*s].is_object() { here[*s] = json!({}); } here = &mut here[*s]; }
    here[steps[steps.len() - 1]] = v;
}

fn safe_clamp(v: f64, lo: f64, hi: f64) -> f64 {
    let lo = if lo.is_finite() { lo } else { f64::MIN };
    let hi = if hi.is_finite() { hi } else { f64::MAX };
    let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
    let v = if v.is_finite() { v } else { lo };
    v.clamp(lo, hi)
}

fn whole(f: &Field, n: f64) -> Value {
    let n = safe_clamp(n, f.min.unwrap_or(f64::MIN), f.max.unwrap_or(f64::MAX));
    if !f.options.is_empty() { return f.options.iter().filter_map(|o| Some((o, (seconds_of(o)? - n).abs()))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|x| x.0.clone()).unwrap_or(Value::Null); }
    if f.kind == 's' { json!(format!("{}", n as i64)) } else { json!(n as i64) }
}

fn time(f: &Field, s: u32) -> Value {
    match whole(f, s as f64) {
        // "$ns" → "5s"
        v if f.form.as_str().is_some_and(|t| t.contains("$n")) => json!(f.form.as_str().unwrap_or("").replace("$n", &text_of(&v))),
        v => v,
    }
}

fn side(f: &Field, n: u32) -> Value {
    if n == 0 { return if f.must { json!(f.max.filter(|x| x.is_finite()).unwrap_or(1024.0).min(1024.0) as i64) } else { Value::Null }; }
    if !f.options.is_empty() { return whole(f, n as f64); }
    let n = safe_clamp(n as f64, f.min.unwrap_or(64.0), f.max.unwrap_or(16384.0));
    json!(safe_clamp((n / 16.0).round() * 16.0, f.min.unwrap_or(16.0), f.max.unwrap_or(16384.0)) as i64)
}

fn size(f: &Field, w: &Wish) -> Value {
    if w.w == 0 || w.h == 0 { return Value::Null; }
    // the shape counts more than how many pixels
    let (r, p) = (w.w as f64 / w.h as f64, w.w as f64 * w.h as f64);
    let best = f.options.iter().filter_map(|o| { let (a, b) = sides_of(&text_of(o))?; Some((o, (a as f64 / b as f64 / r).ln().abs() * 4.0 + (a as f64 * b as f64 / p).ln().abs())) }).min_by(|a, b| a.1.total_cmp(&b.1));
    if let Some((o, _)) = best { return o.clone(); }
    if !f.options.is_empty() { return Value::Null; }
    json!(format!("{}x{}", w.w, w.h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_told_by_their_name_and_their_values() {
        use Role::*;
        let o = |l: &[&str]| l.iter().map(|x| json!(x)).collect::<Vec<_>>();
        for (name, kind, options, video, role) in [
            ("prompt", 's', o(&[]), false, Some(Prompt)), ("input.text", 's', o(&[]), false, Some(Prompt)), ("negative_prompt", 's', o(&[]), false, Some(Negative)),
            ("size", 's', o(&["1024x1024", "auto"]), false, Some(Size)), ("size", 's', o(&[]), false, Some(Size)), ("size", 's', o(&["1K", "2K"]), false, Some(Tier)), ("image_size", 's', o(&["square_hd", "landscape_16_9"]), false, Some(SizeName)),
            ("aspectRatio", 's', o(&[]), true, Some(Ratio)), ("format", 's', o(&["16:9", "1:1"]), false, Some(Ratio)), ("resolution", 's', o(&["720p"]), true, Some(Tier)), ("video_quality", 's', o(&["480p", "720p"]), true, Some(Tier)),
            ("n", 'n', vec![], false, Some(Count)), ("numberOfImages", 'n', vec![], false, Some(Count)), ("duration", 'n', vec![], true, Some(Seconds)), ("seconds", 's', o(&["4", "8"]), true, Some(Seconds)), ("frame_duration_ms", 'n', vec![], false, None),
            ("image_url", 's', vec![], false, Some(Photo)), ("image_urls", 'l', vec![], false, Some(Photos)), ("start_image_url", 's', vec![], true, Some(Photo)), ("end_image_url", 's', vec![], true, Some(Last)), ("last_frame", 'o', vec![], true, Some(Last)),
            ("input_references", 'l', vec![], false, Some(Photos)), ("mask_url", 's', vec![], false, Some(Mask)), ("generate_audio", 'b', vec![], true, Some(Audio)), ("image_prompt_strength", 'f', vec![], false, None), ("enable_image_search", 'b', vec![], false, None),
            ("image_prompt", 's', vec![], false, Some(Photo)), ("promptImage", 's', vec![], true, Some(Photo)), ("ratio", 's', o(&["1360:768", "768:1360"]), false, Some(Size)), ("outputCount", 'n', vec![], false, Some(Count)), ("response_format", 's', o(&["url", "b64_json"]), false, Some(Answer)), ("quality", 's', o(&["low", "high"]), false, Some(Quality)), ("num_inference_steps", 'n', vec![], false, None), ("video_url", 's', vec![], true, None), ("background", 's', o(&["auto"]), false, None),
        ] { assert_eq!(role_of(name, kind, &options, video), role, "{name}"); }
    }

    #[test]
    fn sizes_by_name() {
        assert_eq!([ratio_of("16:9"), ratio_of("portrait_16_9"), ratio_of("square_hd"), ratio_of("auto")].map(|r| r.map(|r| (r * 100.0).round())), [Some(178.0), Some(56.0), Some(100.0), None]);
        assert_eq!((pixels_of("1K", false), pixels_of("4k", false), pixels_of("512", false)), (Some(1048576.0), Some(16777216.0), Some(262144.0)));
        assert!(pixels_of("720p", true).unwrap() < pixels_of("1080p", true).unwrap() && pixels_of("1080p", true).unwrap() < pixels_of("4K", true).unwrap() && pixels_of("auto", true).is_none());
    }

    #[test]
    fn a_request_is_written_in_the_words_of_the_service() {
        let f = Field::new;
        let mut fields = vec![f("input.prompt", Role::Prompt, 's'), f("input.aspect_ratio", Role::Ratio, 's'), f("input.duration", Role::Seconds, 's'), f("input.refs", Role::Photos, 'l').form(json!({ "image_url": { "url": "$url" } })), f("version", Role::Fixed, 's').form(json!("v2"))];
        fields[1].options = vec![json!("auto"), json!("1:1"), json!("16:9")];
        fields[2].options = vec![json!("5"), json!("10")];
        let w = Way { told: true, video: true, fields, ..Default::default() };
        let wish = Wish { video: true, prompt: "un gatto".into(), ratio: "3:2".into(), seconds: 8, photos: vec![Photo { mime: "image/png".into(), b64: "QQ==".into() }], ..Default::default() };
        assert_eq!(w.write("m", &wish, &Lessons::default()), json!({ "input": { "prompt": "un gatto", "aspect_ratio": "16:9", "duration": "10", "refs": [{ "image_url": { "url": "data:image/png;base64,QQ==" } }] }, "version": "v2" }));
        // nobody says which words: the usual ones, and after a refusal the next ones
        let w = Way::default();
        let wish = Wish { prompt: "un gatto".into(), ratio: "16:9".into(), tier: "1K".into(), w: 1360, h: 768, ..Default::default() };
        assert_eq!(w.write("m", &wish, &Lessons::default()), json!({ "model": "m", "prompt": "un gatto", "size": "1360x768" }));
        let l = Lessons { no: vec!["size".into()], ..Default::default() };
        assert_eq!(w.write("m", &wish, &l), json!({ "model": "m", "prompt": "un gatto", "aspect_ratio": "16:9", "resolution": "1K" }));
        let l = Lessons { no: vec!["size".into(), "resolution".into()], only: [("aspect_ratio".to_string(), vec![json!("4:3"), json!("1:1")])].into(), ..Default::default() };
        assert_eq!(w.write("m", &wish, &l), json!({ "model": "m", "prompt": "un gatto", "aspect_ratio": "4:3" }));
    }

    #[test]
    fn more_photos_have_a_word_each_or_say_which_end_they_are() {
        let photo = |n: &str| Photo { mime: "image/png".into(), b64: n.into() };
        let one = |at: &str| Field::new(at, Role::Photo, 's').form(json!("$b64"));
        let w = Way { told: true, fields: vec![one("input_image"), one("input_image_2"), one("input_image_3"), one("imageUrl"), one("image_url")], ..Default::default() };
        assert_eq!(w.write("m", &Wish { photos: vec![photo("A"), photo("B")], ..Default::default() }, &Lessons::default()), json!({ "input_image": "A", "input_image_2": "B" }));
        assert_eq!(row_of(&w.fields, &w.fields[0]), 3);
        let w = Way { told: true, video: true, fields: vec![Field::new("promptImage", Role::Photos, 'l').form(json!({ "uri": "$b64", "position": "$frame first last" }))], ..Default::default() };
        assert_eq!(w.write("m", &Wish { video: true, photos: vec![photo("A")], last: Some(photo("Z")), ..Default::default() }, &Lessons::default()), json!({ "promptImage": [{ "uri": "A", "position": "first" }, { "uri": "Z", "position": "last" }] }));
        // shapes given by their sides, with two dots in the middle
        let shape = Field { options: ["1024:1024", "1360:768", "1920:1080"].map(|t| json!(t)).to_vec(), ..Field::new("ratio", role_of("ratio", 's', &["1360:768"].map(|t| json!(t)), false).unwrap(), 's') };
        let w = Way { told: true, fields: vec![shape], ..Default::default() };
        assert_eq!(w.write("m", &Wish { ratio: "16:9".into(), w: 1360, h: 768, ..Default::default() }, &Lessons::default()), json!({ "ratio": "1360:768" }));
    }
}
