//! What a model can do, for the page: shapes, sizes, how long, how many photos. Read from its description, from the words of
//! its requests, from what its refusals taught, and at last from what others say of the same model.

use super::refusal::figures;
use super::way::{pixels_of, ratio_of, role_of, sides_of, Lessons, Role, Way};
use crate::providers::facts::inside;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Limits {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ratios: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sizes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seconds: Vec<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quality: Vec<String>,
    /// Photos it looks at: at least, at most. None = nobody says it
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photos: Option<(u32, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<bool>,
    /// The sound can be chosen
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<bool>,
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from).or_else(|| x.as_i64().map(|n| n.to_string()))).collect()
}

impl Limits {
    /// Where this one says nothing, the other one.
    pub fn or(self, o: &Limits) -> Limits {
        let l = |a: Vec<String>, b: &Vec<String>| if a.is_empty() { b.clone() } else { a };
        let sized = !(self.tiers.is_empty() && self.sizes.is_empty());
        Limits { ratios: l(self.ratios, &o.ratios), tiers: if sized { self.tiers } else { o.tiers.clone() }, sizes: if sized { self.sizes } else { o.sizes.clone() }, seconds: if self.seconds.is_empty() { o.seconds.clone() } else { self.seconds }, quality: l(self.quality, &o.quality),
            photos: self.photos.or(o.photos), count: self.count.or(o.count), last: self.last.or(o.last), audio: self.audio.or(o.audio), seed: self.seed.or(o.seed) }
    }

    /// From the model as its provider describes it: "supported_aspect_ratios": […], "input_references": {"max": 10}…
    pub fn of_model(m: &Value, video: bool) -> Limits {
        const LISTS: [&str; 9] = ["values", "enum", "options", "supported", "allowed", "items", "choices", "available", "value"];
        let mut out = Limits::default();
        let (mut takes, mut needs) = (None, false);
        for (way, v) in inside(m) {
            let Some(last) = way.last() else { continue };
            // "resolution": {"values": […]}: the word is the one before
            let (word, end) = if way.len() > 1 && (LISTS.contains(&last.as_str()) || matches!(last.as_str(), "min" | "max" | "minimum" | "maximum")) { (way[way.len() - 2].as_str(), last.as_str()) } else { (last.as_str(), "") };
            if way.iter().any(|w| ["pric", "cost", "sku", "passthrough", "descri", "endpoint"].iter().any(|x| w.contains(x))) { continue; }
            let word = ["supported", "allowed", "available", "valid", "possible"].iter().fold(word, |w, p| w.strip_prefix(p).unwrap_or(w));
            let l = texts(v);
            // the photos: how many, and whether it can do without
            if word.contains("modalit") && v.is_array() || word == "input" && v.is_array() {
                let words: Vec<String> = l.iter().cloned().chain(v.as_array().into_iter().flatten().filter_map(|x| x["type"].as_str().map(String::from))).collect();
                let image = words.iter().any(|t| t.contains("image"));
                if last.contains("required") || word.contains("required") { needs |= image; } else if !last.contains("output") && !way.iter().any(|w| w.contains("output")) { takes = Some(takes.unwrap_or(false) || image); }
                continue;
            }
            if l.iter().any(|t| t == "first_frame" || t == "last_frame") { takes = Some(true); out.last = Some(l.iter().any(|t| t == "last_frame")); continue; }
            let single = word.strip_suffix('s').filter(|w| !w.ends_with('s')).unwrap_or(word);
            let options: Vec<Value> = if v.is_array() { v.as_array().cloned().unwrap_or_default() } else { vec![] };
            let role = role_of(single, if v.is_boolean() { 'b' } else if v.is_number() || !end.is_empty() && l.is_empty() { 'n' } else { 's' }, &options, video).or_else(|| (matches!(end, "min" | "max" | "minimum" | "maximum") && (word.contains("reference") || word.contains("image"))).then_some(Role::Photos));
            match role {
                Some(Role::Ratio) if v.is_array() && out.ratios.is_empty() => out.ratios = l.into_iter().filter(|t| t.contains(':') && ratio_of(t).is_some()).collect(),
                Some(Role::Tier) if v.is_array() && out.tiers.is_empty() => out.tiers = l.into_iter().filter(|t| pixels_of(t, video).is_some() && sides_of(t).is_none()).collect(),
                Some(Role::Size) if v.is_array() && out.sizes.is_empty() => out.sizes = l.into_iter().filter(|t| sides_of(t).is_some()).collect(),
                Some(Role::Seconds) if v.is_array() && out.seconds.is_empty() => out.seconds = figures(&options),
                Some(Role::Quality) if v.is_array() && out.quality.is_empty() => out.quality = l.into_iter().filter(|t| t != "auto").collect(),
                Some(Role::Count) if end.starts_with("max") => out.count = v.as_u64().map(|n| n as u32),
                Some(Role::Photos | Role::Photo) if end.starts_with("max") => { let n = v.as_u64().unwrap_or(0) as u32; out.photos = Some((out.photos.map(|p| p.0).unwrap_or(0), n)); }
                Some(Role::Photos | Role::Photo) if end.starts_with("min") => { let n = v.as_u64().unwrap_or(0) as u32; out.photos = Some((n, out.photos.map(|p| p.1).unwrap_or(1).max(n))); }
                Some(Role::Audio) if out.audio.is_none() => out.audio = Some(v.as_bool() == Some(true) || v.is_array()),
                Some(Role::Seed) if v.is_boolean() || v.is_array() || v.is_object() => out.seed = Some(v.as_bool() != Some(false)),
                _ => {}
            }
        }
        if out.photos.is_none() { if let Some(t) = takes { out.photos = Some((0, if t { if video { 1 } else { 4 } } else { 0 })); } }
        if needs { out.photos = Some((1, out.photos.map(|p| p.1).unwrap_or(1).max(1))); }
        out
    }

    /// From the words of a request. The usual ones, that nobody told, say nothing by themselves: only what was learned counts.
    pub fn of_way(way: &Way, known: &Lessons) -> Limits {
        let mut out = Limits::default();
        let l = if way.told { way.words(&Default::default(), known) } else { known.also.clone().into_iter().chain(known.only.keys().chain(known.most.keys()).map(|at| super::way::Field { at: at.clone(), role: role_of(at, '?', known.only.get(at).map(Vec::as_slice).unwrap_or(&[]), way.video).unwrap_or_default(), options: known.only.get(at).cloned().unwrap_or_default(), min: known.least.get(at).copied(), max: known.most.get(at).copied(), ..Default::default() })).collect() };
        for f in &l {
            let t: Vec<String> = f.options.iter().map(|o| o.as_str().map(String::from).unwrap_or_else(|| o.to_string())).collect();
            match f.role {
                Role::Ratio => out.ratios = t.into_iter().filter(|t| t.contains(':') && ratio_of(t).is_some()).collect(),
                Role::Tier => out.tiers = t.into_iter().filter(|t| pixels_of(t, way.video).is_some()).collect(),
                Role::Size => out.sizes = t.into_iter().filter(|t| sides_of(t).is_some()).collect(),
                Role::Seconds => { out.seconds = figures(&f.options); if let (true, Some(b)) = (out.seconds.is_empty(), f.max) { out.seconds = (f.min.unwrap_or(1.0).max(1.0) as u32..=b.min(120.0) as u32).collect(); } }
                Role::Quality => out.quality = t.into_iter().filter(|t| t != "auto").collect(),
                Role::Count => out.count = f.max.map(|n| n as u32),
                Role::Photos => out.photos = Some((f.must.into(), f.max.map(|n| n as u32).unwrap_or(if way.video { 1 } else { 8 }))),
                Role::Photo => if out.photos.is_none() { out.photos = Some((f.must.into(), super::way::row_of(&l, f) as u32)); },
                Role::Parts => out.photos = Some((0, if way.video { 1 } else { 8 })),
                Role::Last => out.last = Some(true),
                Role::Audio => out.audio = Some(true),
                Role::Seed => out.seed = Some(true),
                _ => {}
            }
            if f.form.to_string().contains("$frame") { out.last = Some(true); }
        }
        // sides from a list: the shapes they make together
        let sides = |r: Role| l.iter().find(|f| f.role == r).map(|f| figures(&f.options)).unwrap_or_default();
        let (w, h) = (sides(Role::Width), sides(Role::Height));
        if !w.is_empty() && !h.is_empty() { out.sizes = pairs(&w, &h); }
        else if out.sizes.is_empty() && l.iter().any(|f| f.role == Role::Width && f.max.is_some_and(|m| m < 1100.0)) { out.sizes = vec!["1024x1024".into()]; }
        if way.told {
            if out.photos.is_none() { out.photos = Some((0, 0)); }
            if out.audio.is_none() { out.audio = Some(false); }
            if out.last.is_none() { out.last = Some(false); }
            if out.seed.is_none() { out.seed = Some(false); }
        }
        out
    }
}

/// The usual shapes that can be made with these sides, near one megapixel.
fn pairs(w: &[u32], h: &[u32]) -> Vec<String> {
    let mut out = vec![];
    for (a, b) in [(1, 1), (16, 9), (9, 16), (4, 3), (3, 4), (3, 2), (2, 3)] {
        let r = a as f64 / b as f64;
        let best = w.iter().flat_map(|x| h.iter().map(move |y| (*x, *y))).min_by(|p, q| { let off = |(x, y): (u32, u32)| (x as f64 / y as f64 / r).ln().abs() * 3.0 + ((x * y) as f64 / 1048576.0).ln().abs(); off(*p).total_cmp(&off(*q)) });
        if let Some((x, y)) = best.filter(|(x, y)| (*x as f64 / *y as f64 / r).ln().abs() < 0.08) { let t = format!("{x}x{y}"); if !out.contains(&t) { out.push(t); } }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::way::Field;
    use super::*;
    use serde_json::json;

    #[test]
    fn what_a_model_can_do_from_its_description() {
        // OpenRouter's two lists
        let l = Limits::of_model(&json!({ "id": "a", "architecture": { "input_modalities": ["text", "image"], "output_modalities": ["image"] }, "supported_parameters": { "resolution": { "type": "enum", "values": ["1K", "2K"] }, "aspect_ratio": { "type": "enum", "values": ["1:1", "16:9", "auto"] }, "n": { "type": "range", "min": 1, "max": 6 }, "input_references": { "type": "range", "min": 0, "max": 10 }, "quality": { "values": ["auto", "low", "high"] } } }), false);
        assert_eq!((l.ratios.len(), l.tiers.clone(), l.count, l.photos, l.quality.len()), (2, vec!["1K".to_string(), "2K".into()], Some(6), Some((0, 10)), 2));
        let l = Limits::of_model(&json!({ "id": "a", "supported_resolutions": ["720p", "1080p"], "supported_aspect_ratios": ["16:9", "9:16"], "supported_durations": [-1, 4, 6, 8], "supported_frame_images": ["first_frame", "last_frame"], "generate_audio": true, "seed": true, "pricing_skus": { "duration_seconds_720p": "0.1" }, "required_input_modalities": ["text"] }), true);
        assert_eq!((l.seconds.clone(), l.last, l.audio, l.photos, l.tiers.len(), l.seed), (vec![4, 6, 8], Some(true), Some(true), Some((0, 1)), 2, Some(true)));
        assert_eq!(Limits::of_model(&json!({ "required_input_modalities": ["image"], "supported_frame_images": ["first_frame"] }), true).photos, Some((1, 1)));
        // others
        let l = Limits::of_model(&json!({ "capabilities": { "durations": ["5s", "10s"], "ratios": ["1:1"], "resolutions": ["480p"] } }), true);
        assert_eq!((l.seconds, l.ratios.len(), l.tiers.len()), (vec![5, 10], 1, 1));
        assert_eq!(Limits::of_model(&json!({ "id": "x", "object": "model" }), true), Limits::default());
    }

    #[test]
    fn what_a_refusal_teaches_is_for_the_page_too() {
        let mut known = Lessons::default();
        known.only.insert("duration".into(), vec![json!("5"), json!("10")]);
        assert_eq!(Limits::of_way(&Way { video: true, ..Default::default() }, &known).seconds, [5, 10]);
        let side = |at: &str, r| Field { options: [768, 832, 896, 960, 1024, 1088, 1152, 1216, 1280, 1344].iter().map(|n| json!(n)).collect(), ..Field::new(at, r, 'n') };
        let l = Limits::of_way(&Way { told: true, fields: vec![side("width", Role::Width), side("height", Role::Height)], ..Default::default() }, &Lessons::default());
        assert!(l.sizes.contains(&"1024x1024".to_string()) && l.sizes.contains(&"1344x768".to_string()) && l.photos == Some((0, 0)), "{:?}", l.sizes);
    }
}
