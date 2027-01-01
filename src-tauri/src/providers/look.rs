//! Everything the app needs to know of a provider, found by itself: where it is, which models it has, how much each one holds,
//! how it reasons, what it makes, what it costs. What its list leaves out comes from the list one step up (Google keeps the
//! sizes there) and from the public catalogue.

use super::{door, facts, known};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Look {
    pub root: String,
    pub sign: String,
    /// The header for the conversation, where one is wanted
    pub session: String,
    /// Was the key accepted? None = it could not be told
    pub key: Option<bool>,
    /// The models of the chat, the newest first
    pub names: Vec<String>,
    pub ctx: Map<String, Value>,
    /// Sizes from the public catalogue: only the ones the provider does not say
    pub ctx_known: Map<String, Value>,
    pub think: Map<String, Value>,
    pub cost: Map<String, Value>,
    /// Who looks at pictures, and who does not
    pub sees: Map<String, Value>,
    pub img: Vec<String>,
    pub vid: Vec<String>,
    /// The descriptions of the ones that make pictures or films (`true`), for `makers`
    pub raw: Vec<(String, bool, Value)>,
    /// Models that say nothing of what they make
    pub unsure: Vec<String>,
    /// It has no chat: what was read of how it makes pictures and films
    pub paper: Option<std::sync::Arc<crate::makers::spec::Paper>>,
}

impl Look {
    /// Saved with the provider, so that the other devices have it too.
    pub fn save(&self, p: &mut Value) {
        for (k, v) in [("root", json!(self.root)), ("say", json!(self.sign)), ("session", json!(self.session)), ("models", json!(self.names)), ("ctx", json!(self.ctx)), ("ctxKnown", json!(self.ctx_known)), ("think", json!(self.think)), ("found", json!(super::FOUND)), ("cost", json!(self.cost)), ("sees", json!(self.sees)), ("img", json!(self.img)), ("vid", json!(self.vid))] { p[k] = v; }
    }
}

/// ".../v1beta/openai" → ".../v1beta"
fn one_step_up(root: &str) -> Option<String> {
    let (up, last) = root.trim_end_matches('/').rsplit_once('/')?;
    (up.contains("://") && !up.ends_with('/') && !last.is_empty()).then(|| up.to_string())
}

/// Models in the list that answer only inside the program of who runs the service: the others get a 403 (OpenCode's guide, read
/// on 31 Dec 2026: "Free-tier chat models are only available from within OpenCode"). Its subscription has no such limit.
fn only_for_its_own_app(root: &str, m: &Value) -> bool {
    door::host(root).as_deref() == Some("opencode.ai") && !root.contains("/go") && facts::prices_of(m) == Some((0.0, 0.0))
}

pub async fn look(http: &reqwest::Client, base: &str, key: &str) -> Result<Look, String> {
    let book = known::book(http, 24).await;
    let door = match door::knock(http, base, key, book.as_deref()).await {
        Ok(d) => d,
        // nobody to talk to: some only make pictures and films. One that is there and does not take the key is not one of them,
        // whatever its guide says, unless the key opens something else
        Err(shut) if shut.mute => return Err(shut.why),
        Err(shut) => return match crate::makers::alone(http, base, key).await {
            Some(l) if l.key == Some(true) || l.key.is_none() && (!shut.key || cfg!(test) && key.is_empty()) => Ok(l),
            Some(l) if l.key == Some(false) => Err(door::bad_key(base)),
            _ => Err(shut.why),
        },
    };
    let mut list = door.list;
    // the newest first, where the list says when they came out
    let born = |m: &Value| m["created"].as_u64().unwrap_or(0);
    list.sort_by_key(|m| std::cmp::Reverse(born(m)));
    let dated = list.first().zip(list.last()).is_some_and(|(a, b)| born(a) != born(b));
    let mut order: Vec<String> = vec![];
    let mut said: HashMap<String, Vec<Value>> = HashMap::new();
    for m in list {
        let Some(id) = facts::id_of(&m) else { continue };
        if !said.contains_key(&id) { order.push(id.clone()); }
        said.entry(id).or_default().push(m);
    }
    let sized = said.values().filter(|l| l.iter().any(|m| facts::ctx_of(m).is_some())).count();
    if sized * 2 < said.len() {
        if let Some(up) = one_step_up(&door.root) {
            if let door::Found::List(l) = door::list_at(http, &up, key).await {
                for m in l { if let Some(l) = facts::id_of(&m).and_then(|id| said.get_mut(&id)) { l.push(m); } }
            }
        }
    }
    // no list at all: the names are the ones of the catalogue
    if order.is_empty() { order = book.iter().flat_map(|b| b.shops_at(base).into_iter().take(1)).flat_map(|s| s.models.iter()).filter(|(_, k)| k.2 != "-").map(|(id, _)| id.clone()).collect(); }
    let mut out = Look { root: door.root, sign: door.sign, session: door.session, key: door.key, ..Default::default() };
    for id in &order {
        let l = said.get(id).map(Vec::as_slice).unwrap_or(&[]);
        if l.iter().any(|m| only_for_its_own_app(&out.root, m)) { continue; }
        let k = book.as_ref().and_then(|b| b.find(base, id)).unwrap_or_default();
        let makes = l.iter().map(facts::makes_of).fold(facts::Makes::default(), facts::Makes::and).settle(id, &k.2);
        // the routers ("openrouter/auto") choose a model each time: they answer, whatever they could do
        let makes = if id.starts_with("openrouter/") { facts::Makes { said: true, text: true, ..Default::default() } } else { makes };
        if (makes.image || makes.video) && l.iter().any(|m| facts::answers_elsewhere(m, &out.root)) { continue; }
        if makes.image { out.img.push(id.clone()); out.raw.extend(l.iter().map(|m| (id.clone(), false, m.clone()))); }
        if makes.video { out.vid.push(id.clone()); out.raw.extend(l.iter().map(|m| (id.clone(), true, m.clone()))); }
        if k.2.is_empty() && !l.iter().any(|m| facts::makes_of(m).said) { out.unsure.push(id.clone()); }
        if !(makes.text || makes.image) { continue; }
        out.names.push(id.clone());
        match l.iter().find_map(facts::ctx_of) { Some(n) => { out.ctx.insert(id.clone(), json!(n)); } None if k.0 > 0 => { out.ctx_known.insert(id.clone(), json!(k.0)); } None => {} }
        // its list, when it tells how and not only that it reasons; then the catalogue. What nobody tells is not written: who reads
        // it takes the guides, or the usual levels, and learns from a refusal
        let said = l.iter().filter_map(|m| super::thinking_of_model(m, id)).fold(None, |a: Option<String>, t| if a.as_deref().is_some_and(known::tells) { a } else { Some(t) });
        let how = match said.as_deref() {
            Some(t) if known::tells(t) || t.is_empty() => said,
            Some(t) => Some(k.1).filter(|c| known::tells(c) && c != "-" || c == facts::FIXED).or((t == facts::FIXED).then(|| t.to_string())),
            None => Some(k.1).filter(|c| known::tells(c) || c == facts::FIXED),
        };
        if let Some(t) = how { out.think.insert(id.clone(), json!(if t == facts::FIXED { "" } else { &t })); }
        if let Some(s) = l.iter().find_map(facts::sees_of).or(k.4) { out.sees.insert(id.clone(), json!(s)); }
        if let Some(c) = l.iter().find_map(facts::cost_of).or(Some(k.3).filter(|c| !c.is_empty())) { out.cost.insert(id.clone(), json!(c)); }
    }
    if !dated { out.names.sort_by(|a, b| super::version(b).total_cmp(&super::version(a)).then_with(|| a.cmp(b))); }
    let mut seen = HashSet::new();
    out.names.retain(|n| seen.insert(n.clone()));
    out.img.sort();
    out.vid.sort();
    Ok(out)
}
