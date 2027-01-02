//! How a model thinks, asked to its own server when nobody tells: not its list, not the public catalogue. It is asked with a level
//! that does not exist: a server that looks at the level refuses, and says which ones there are; one that does not know the word
//! says that too. The switch is found in the same way. Nothing is written, so nothing is spent; where a wrong word is let in, the
//! line is closed before the answer.

use super::{door, levels_in, LEVELS};
use serde_json::{json, Value};
use std::time::Duration;

/// No level is called like this.
const WRONG: &str = "zzz";

#[derive(Debug, Default, PartialEq, Clone)]
pub struct Ways {
    /// In the short form (see `thinking_from`). None = it has not said.
    pub think: Option<String>,
    /// What turns the thoughts off: "effort" (the level "none"), "thinking", "enable_thinking", "template". "" = not found.
    pub switch: &'static str,
}

/// Who is asked, and how.
pub struct Who<'a> { pub http: &'a reqwest::Client, pub root: &'a str, pub sign: &'a str, pub key: &'a str, pub session: Option<String>, pub model: &'a str }

enum Said { Yes, No(String) }

impl Who<'_> {
    /// None = it could not be told (the key, the credit, the network): another time.
    async fn say(&self, more: &Value) -> Option<Said> {
        for word in ["max_tokens", "max_completion_tokens"] {
            let mut body = json!({ "model": self.model, "messages": [{ "role": "user", "content": "ok" }], "stream": true });
            body[word] = json!(16);
            for (k, v) in more.as_object().into_iter().flatten() { body[k] = v.clone(); }
            let mut q = door::signed(self.http.post(format!("{}/chat/completions", self.root.trim_end_matches('/'))), self.sign, self.key);
            if let Some(h) = &self.session { q = q.header(h, "ses_levels"); }
            let q = q.json(&body).timeout(Duration::from_secs(12));
            // a line kept from before can be closed just then by the other side: a new one is tried, once
            let again = q.try_clone();
            let r = match (q.send().await, again) { (Ok(r), _) => r, (Err(e), Some(q)) if !e.is_timeout() => q.send().await.ok()?, _ => return None };
            if r.status().is_success() { return Some(Said::Yes); }
            if !matches!(r.status().as_u16(), 400 | 422) { return None; }
            let why = r.text().await.ok()?;
            if word == "max_tokens" && why.contains("max_completion_tokens") { continue; }
            return Some(Said::No(why));
        }
        None
    }

    pub async fn ways(&self) -> Option<Ways> {
        let (mut levels, mut foreign) = (vec![], false);
        match self.say(&json!({ "reasoning_effort": WRONG })).await? {
            Said::Yes => {}
            Said::No(why) => {
                levels = levels_in(&why);
                foreign = levels.is_empty() && not_known(&why, "reasoning_effort");
                // a refusal that speaks of something else says nothing of the level
                if levels.is_empty() && !foreign && !why.contains(WRONG) && !about(&why, "reasoning_effort") { return None; }
            }
        }
        let mut switch = if levels.contains(&"none") { "effort" } else { "" };
        if switch.is_empty() {
            for (name, more) in [("thinking", json!({ "thinking": { "type": WRONG } })), ("enable_thinking", json!({ "enable_thinking": WRONG })), ("chat_template_kwargs", json!({ "chat_template_kwargs": WRONG }))] {
                if let Said::No(why) = self.say(&more).await? {
                    if !not_known(&why, name) && (about(&why, name) || why.contains(WRONG)) { switch = if name == "chat_template_kwargs" { "template" } else { name }; break; }
                }
            }
        }
        levels.retain(|l| *l != "none");
        levels.sort_by_key(|l| LEVELS.iter().position(|x| x == l));
        let text = |l: &[&str], off: bool| l.iter().copied().chain(off.then_some("none")).collect::<Vec<_>>().join(" ");
        let mut think = match (levels.is_empty(), switch) {
            (false, s) => Some(text(&levels, !s.is_empty())),
            (true, "") => foreign.then(String::new), // neither a level nor a switch: it decides by itself
            (true, _) => Some("none".into()),
        };
        // a program of one's own shows the template of its model: that is the model itself speaking
        if levels.is_empty() && matches!(switch, "template" | "") && !foreign {
            if let Some(t) = self.template().await { think = Some(t); if switch.is_empty() { switch = "template"; } }
        }
        Some(Ways { think, switch })
    }

    async fn template(&self) -> Option<String> {
        let house = url::Url::parse(self.root).ok()?.origin().ascii_serialization();
        let r = door::signed(self.http.get(format!("{house}/props")), self.sign, self.key).timeout(Duration::from_secs(6)).send().await.ok()?.error_for_status().ok()?;
        crate::chat::thinking_in_props(&r.json::<Value>().await.ok()?)
    }
}

fn about(why: &str, name: &str) -> bool {
    let plain = |t: &str| t.to_lowercase().replace(['_', '-', ' '], "");
    plain(why).contains(&plain(name))
}

/// "Unrecognized request argument supplied: x", "Extra inputs are not permitted", "unknown field `x`": the word itself is not known.
/// "unknown variant `zzz`" is another thing: the word is known, and the value is not.
fn not_known(why: &str, name: &str) -> bool {
    use std::sync::LazyLock;
    static SAID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(
        r"(?:unrecognized|unrecognised|unknown|unexpected|unsupported|invalid|additional)\s+(?:request\s+)?(?:argument|parameter|param|field|key|propert|name|keyword|input|option\b)|extra[_ ](?:inputs?|fields?|forbidden)|not (?:permitted|a (?:valid|known) (?:param|field|arg))|(?:is|are|was) not (?:a )?(?:supported|recogni[sz]ed|allowed)|does not support").unwrap());
    let low = why.to_lowercase();
    about(why, name) && !low.contains(WRONG) && SAID.is_match(&low)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pretend::{service, Asked, Reply};

    fn no(why: &str) -> Reply { (400, json!({ "error": { "message": why } })).into() }
    async fn ask(answer: impl Fn(&Asked) -> Reply + Send + Sync + 'static) -> (Option<Ways>, usize) {
        let s = service(move |q, _| if q.line() == "POST /v1/chat/completions" || q.path == "/props" { answer(q) } else { Reply(404, "text/plain", vec![]) }).await;
        let http = crate::http_client_builder().build().unwrap();
        let w = Who { http: &http, root: &format!("{}/v1", s.url), sign: "", key: "k", session: None, model: "nova-1" }.ways().await;
        let n = s.seen.lock().unwrap().iter().filter(|q| q.method == "POST").count();
        (w, n)
    }
    fn ways(think: Option<&str>, switch: &'static str) -> Option<Ways> { Some(Ways { think: think.map(String::from), switch }) }
    fn fine() -> Reply { Reply(200, "text/event-stream", b"data: [DONE]\n\n".to_vec()) }

    /// Servers nobody has ever seen, each with its own habits.
    #[tokio::test]
    async fn a_server_tells_how_it_thinks() {
        // it lists its levels, off included: one question is enough
        let (w, n) = ask(|q| if q.json()["reasoning_effort"] == "zzz" { no("Invalid option: expected one of \"max\"|\"high\"|\"low\"|\"none\"") } else { fine() }).await;
        assert_eq!((w, n), (ways(Some("low high max none"), "effort"), 1));
        // levels, and a switch of its own
        let (w, _) = ask(|q| { let b = q.json(); if !b["reasoning_effort"].is_null() { no("unknown variant `zzz`, expected one of `low`, `medium`, `xhigh`") } else if b["thinking"]["type"] == "zzz" { no("thinking.type: unknown variant `zzz`, expected `enabled` or `disabled`") } else { fine() } }).await;
        assert_eq!(w, ways(Some("low medium xhigh none"), "thinking"));
        // only on and off, by another name; it does not look at the words it does not know
        let (w, _) = ask(|q| if q.json()["enable_thinking"] == "zzz" { (422, json!({ "detail": [{ "loc": ["body", "enable_thinking"], "msg": "Input should be a valid boolean", "input": "zzz" }] })).into() } else { fine() }).await;
        assert_eq!(w, ways(Some("none"), "enable_thinking"));
        // it refuses every word it does not know
        let (w, _) = ask(|q| { let b = q.json(); match ["reasoning_effort", "thinking", "enable_thinking", "chat_template_kwargs"].iter().find(|k| !b[**k].is_null()) { Some(k) => no(&format!("Unrecognized request argument supplied: {k}")), None => fine() } }).await;
        assert_eq!(w, ways(Some(""), ""));
        // newer words for the length of the answer
        let (w, _) = ask(|q| { let b = q.json(); if !b["max_tokens"].is_null() { no("Use 'max_completion_tokens' instead.") } else if b["reasoning_effort"] == "zzz" { no("Unsupported value: 'zzz'. Supported values are: 'none', 'low', and 'high'.") } else { fine() } }).await;
        assert_eq!(w, ways(Some("low high none"), "effort"));
        // it lets everything in: nothing is known, and nothing is made up
        assert_eq!(ask(|q| if q.path == "/props" { Reply(404, "text/plain", vec![]) } else { fine() }).await.0, ways(None, ""));
        // a program of one's own: the template of the model says it
        let (w, _) = ask(|q| if q.path == "/props" { json!({ "chat_template": "{%- if reasoning_effort in ['low', 'high'] %}<think>{% endif %}{% if enable_thinking %}" }).into() } else if q.json()["chat_template_kwargs"] == "zzz" { no("chat_template_kwargs must be an object") } else { fine() }).await;
        assert_eq!(w, ways(Some("low high none"), "template"));
        // levels told by a refusal stay, whatever else there is
        let (w, _) = ask(|q| if q.path == "/props" { json!({ "chat_template": "enable_thinking" }).into() } else { no("Supported values are: 'medium' and 'high'.") }).await;
        assert_eq!(w, ways(Some("medium high"), ""));
    }

    /// A line that falls just then is not an answer: it is asked again.
    #[tokio::test]
    async fn a_line_that_falls_is_tried_again() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}/v1", l.local_addr().unwrap());
        tokio::spawn(async move {
            for n in 0..u32::MAX {
                let (mut s, _) = l.accept().await.unwrap();
                let mut b = [0u8; 4096];
                let _ = s.read(&mut b).await;
                if n == 0 { continue; } // closed without a word
                let t = r#"{"error":"expected one of `low`, `high`, `none`"}"#;
                let _ = s.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{t}", t.len()).as_bytes()).await;
            }
        });
        let http = crate::http_client_builder().build().unwrap();
        assert_eq!(Who { http: &http, root: &root, sign: "", key: "k", session: None, model: "nova-1" }.ways().await, ways(Some("low high none"), "effort"));
    }

    /// The key, the credit, a model that is not there, a question refused for another reason: nothing is learned from those.
    #[tokio::test]
    async fn what_says_nothing_of_the_thoughts() {
        for code in [401, 402, 403, 404, 429, 500, 503] { assert_eq!(ask(move |_| (code, json!({ "error": "no" })).into()).await.0, None, "{code}"); }
        assert_eq!(ask(|_| no("messages: text content blocks must be at least 10 characters")).await.0, None);
    }

    #[test]
    fn a_word_or_its_value() {
        for (why, name, unknown) in [("Unrecognized request argument supplied: reasoning_effort", "reasoning_effort", true), ("[{'type': 'extra_forbidden', 'loc': ('body', 'thinking'), 'msg': 'Extra inputs are not permitted'}]", "thinking", true),
            ("json: unknown field \"enable_thinking\"", "enable_thinking", true), ("unknown variant `zzz`, expected one of `low`, `high`", "reasoning_effort", false), ("This model does not support reasoning_effort", "reasoning_effort", true),
            ("Invalid value for reasoning effort: zzz", "reasoning_effort", false), ("model not found", "thinking", false)] { assert_eq!(not_known(why, name), unknown, "{why}"); }
    }
}
