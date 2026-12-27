//! What the engines of the Colab machine can start. Nothing here has to be brought up to date for a new model: FreeToken
//! publishes the kinds of model it reads, and of every model it is remembered how it went with each engine
//! (launch_hints.json, which the other devices get too). The start itself asks the engines installed there.
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

const FREETOKEN: &str = "https://raw.githubusercontent.com/FlashML-org/FreeToken/main/python/freetoken/models/gguf/config.py";
const FILE: &str = "engines.json";
const HINTS: &str = "launch_hints.json";
const DAY: i64 = 86_400_000;
/// The list the app is born with, for who has no network yet.
const AT_FIRST: &[&str] = &["flint", "deepseek4", "deepseek41", "gemma4", "gpt-oss", "glm4moe", "glm5-next", "glm5next", "llama",
    "minimax-m2", "minimax-m3", "muse-glimmer", "qwen2", "qwen3", "qwen3moe", "qwen35", "qwen35moe", "qwen3vl", "qwen3vlmoe", "qwen4exp", "ricursive"];

static NOW: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn now() -> i64 { chrono::Utc::now().timestamp_millis() }

/// Does FreeToken read this kind of model?
pub fn freetoken_reads(arch: &str) -> bool {
    let l = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if l.is_empty() { AT_FIRST.contains(&arch) } else { l.iter().any(|a| a == arch) }
}

/// The names in the table of FreeToken's own source: `GGUF_ARCH_TO_REGISTRY = {"llama": …, …}`.
fn names_in(source: &str) -> Vec<String> {
    let Some(at) = source.find("GGUF_ARCH_TO_REGISTRY") else { return vec![] };
    let Some((_, table)) = source[at..].split_once('{') else { return vec![] };
    let table = table.split("\n}").next().unwrap_or("");
    let mut l: Vec<String> = table.lines().filter_map(|x| x.trim().strip_prefix('"')?.split_once("\":").map(|p| p.0.to_string()))
        .filter(|a| !a.is_empty() && a.len() < 40 && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))).collect();
    l.sort();
    l.dedup();
    l
}

/// Brings the list up to date, when it is older than two days. Without the network the last one stays.
pub async fn refresh(dir: &Path) {
    let file = dir.join(FILE);
    let had: Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let list = |v: &Value| v["freetoken"].as_array().map(|l| l.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default();
    let (mut l, fresh) = (list(&had), now() - had["at"].as_i64().unwrap_or(0) < 2 * DAY);
    if !fresh && !cfg!(test) && std::env::var_os("COLAB_AB_SELFTEST").is_none() {
        let got = async { crate::http_client_builder().timeout(Duration::from_secs(8)).build().ok()?.get(FREETOKEN).send().await.ok()?.error_for_status().ok()?.text().await.ok() }.await;
        let new = got.map(|t| names_in(&t)).unwrap_or_default();
        // a table this short is not that table any more: the file has changed shape
        if new.len() >= 5 { l = new; }
        let _ = crate::storage::atomic_write_str(&file, &json!({ "at": now(), "freetoken": l }).to_string(), false);
    }
    if !l.is_empty() { *NOW.lock().unwrap_or_else(|e| e.into_inner()) = l; }
}

fn key(engine: &str, model: &str) -> String { format!("engine|{engine}|{model}") }

/// How it went with this model: it knows it, it does not, or nobody has tried. A no is forgotten after a while: the engines
/// learn new models every few days.
pub fn said(dir: &Path, engine: &str, model: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join(HINTS)).ok()?).ok()?;
    let h = v.get(key(engine, model))?;
    let ok = h["ok"].as_bool()?;
    (ok || now() - h["updatedAt"].as_i64().unwrap_or(0) < 7 * DAY).then_some(ok)
}

/// What a start has found out: {"strata": true, "freetoken": false}; and, for that GPU, how much Strata had to be lightened
/// to keep the model in memory ({"strata_light": 2}): the next start does not have to find it out again.
pub fn remember(gpu: &str, model: &str, said: &Value) -> Vec<(String, Value)> {
    said.as_object().into_iter().flatten().filter_map(|(e, x)| match x {
        Value::Bool(ok) => Some((key(e, model), json!({ "ok": ok }))),
        Value::Number(n) => Some((key(e, &format!("{gpu}|{model}")), json!({ "n": n }))),
        _ => None,
    }).collect()
}

/// The same, for the start of now.
pub fn hints(dir: &Path, gpu: &str, model: &str) -> Value {
    let v: Value = std::fs::read_to_string(dir.join(HINTS)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    match &v[key("strata_light", &format!("{gpu}|{model}"))]["n"] { Value::Number(n) => json!({ "strata_light": n }), _ => json!({}) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_of_freetoken_is_read() {
        let py = "X = 1\nGGUF_ARCH_TO_REGISTRY: dict[str, str] = {\n    \"llama\": \"LlamaForCausalLM\",  # and others\n    \"glm5-next\": \"Glm\",\n    # \"old\": 1,\n    \"new_arch9\": \"New\",\n}\nOTHER = {\n    \"no\": 1,\n}\n";
        assert_eq!(names_in(py), ["glm5-next", "llama", "new_arch9"]);
        assert!(names_in("nothing").is_empty() && names_in("GGUF_ARCH_TO_REGISTRY").is_empty());
        assert!(freetoken_reads("llama") && !freetoken_reads("newarch9"));
    }

    #[test]
    fn how_it_went_is_remembered() {
        let d = std::env::temp_dir().join(format!("daemon-engines-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(said(&d, "strata", "m"), None);
        let put = |ago: i64| {
            let l: serde_json::Map<String, Value> = remember("A100", "m", &json!({ "strata": true, "freetoken": false, "x": "?", "strata_light": 2 })).into_iter().map(|(k, mut v)| { v["updatedAt"] = json!(now() - ago); (k, v) }).collect();
            std::fs::write(d.join(HINTS), Value::Object(l).to_string()).unwrap();
        };
        put(0);
        assert_eq!((said(&d, "strata", "m"), said(&d, "freetoken", "m"), said(&d, "x", "m"), said(&d, "strata", "other")), (Some(true), Some(false), None, None));
        assert_eq!((hints(&d, "A100", "m"), hints(&d, "L4", "m")), (json!({ "strata_light": 2 }), json!({})));
        put(20 * DAY);
        assert_eq!((said(&d, "strata", "m"), said(&d, "freetoken", "m")), (Some(true), None), "a no does not last");
        let _ = std::fs::remove_dir_all(d);
    }
}
