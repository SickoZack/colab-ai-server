//! Deep Research: what to look for, and who looks for what. The plan is made from the whole conversation and not from the last
//! message alone: "look into it", with a typo in it, says nothing by itself, and a plan made from that sends researchers after
//! a letter of the alphabet. The steps come from ideas of local-deep-research and open_deep_research (MIT).
use super::WireMessage;
use serde_json::{json, Value};

/// Researchers at work together at most.
const MOST: usize = 3;

/// What the user really asks, and the searches that answer it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The request, whole: who has not read the chat understands it
    pub question: String,
    pub parts: Vec<String>,
    /// Nothing says what to look for: this is asked to the user
    pub ask: Option<String>,
}

pub const PLANNER: &str = "You prepare a deep research on the web. You are given the conversation and the last message of the user, which can be short, full of typos, or point to what was said before (\"look into it\", \"search about this\", \"check\").
1. Work out what the user really wants to know. When the last message has no subject of its own, its subject is the one of the conversation, and what is worth looking for is what was left open there, doubtful, or said without a source. A stray letter, a typo or a broken word is never a subject: \"loook i t up\" is \"look it up\".
2. Answer ONLY with a JSON object, in the language of the user:
{\"question\": \"the request written whole, clear for who has not read the conversation, with the names, places and dates that matter\", \"parts\": [\"…\"]}
`parts` are the searches: as few as answer the question, from 1 to 3. One when the question is one. More only for things that are really different and can be looked for at the same time. Each is a complete question with its names in it, about the subject, and does not overlap the others. Only what the user asked or the conversation left open: no matters nobody has named, however near they are (prices, laws, incentives, history). What the assistant was not sure of comes first. None is about what a word, a letter or a symbol means, unless that is what the user asks.
- Nothing to look for (thanks, a comment, something the conversation already answers): {\"question\": \"…\", \"parts\": []}
- Not even the conversation says what to look for: {\"ask\": \"one short question for the user\"}";

fn words(m: &WireMessage) -> String {
    match &m.content {
        Value::String(t) => t.clone(),
        Value::Array(a) => a.iter().filter_map(|p| p.get("text").and_then(|t| t.as_str())).collect::<Vec<_>>().join(" "),
        _ => String::new(),
    }
}

/// The beginning and the end of a long text.
fn clip(s: &str, most: usize) -> String {
    let s = s.trim();
    let n = s.chars().count();
    if n <= most { return s.to_string(); }
    let (head, tail) = (most * 2 / 3, most / 3);
    format!("{}\n[…]\n{}", s.chars().take(head).collect::<String>(), s.chars().skip(n - tail).collect::<String>())
}

/// The last message of the user, and what was said before it (the nearest things first in importance: the oldest are left out).
pub fn talk(history: &[WireMessage]) -> (String, String) {
    const ROOM: usize = 9000;
    let Some(at) = history.iter().rposition(|m| m.role == "user") else { return Default::default() };
    let (mut before, mut used) = (Vec::new(), 0);
    for m in history[..at].iter().rev().filter(|m| m.role == "user" || m.role == "assistant").take(8) {
        let t = clip(&words(m), if before.len() < 2 { 3000 } else { 900 });
        if t.is_empty() { continue; }
        used += t.chars().count();
        if used > ROOM { break; }
        before.push(format!("{}: {t}", if m.role == "user" { "User" } else { "Assistant" }));
    }
    before.reverse();
    (words(&history[at]).trim().to_string(), before.join("\n\n"))
}

/// What the one who plans reads.
pub fn request(message: &str, before: &str, today: &str) -> String {
    let before = if before.is_empty() { "(this is the first message)" } else { before };
    format!("Today: {today}\n\n<conversation>\n{before}\n</conversation>\n\n<last_message>\n{}\n</last_message>", clip(message, 6000))
}

/// The plan, from the answer of the model. None = it cannot be read.
pub fn read(text: &str) -> Option<Plan> {
    let v = serde_json::from_str::<Value>(text.get(text.find('{')?..=text.rfind('}')?)?).ok()?;
    let line = |v: &Value| v.as_str().or_else(|| v["question"].as_str()).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    let ask = Some(line(&v["ask"])).filter(|a| !a.is_empty());
    let question = line(&v["question"]);
    if question.is_empty() && ask.is_none() { return None; }
    let mut parts: Vec<String> = Vec::new();
    for p in v["parts"].as_array().into_iter().flatten().map(line).filter(|p| !p.is_empty()) {
        if !parts.iter().any(|x| x.to_lowercase() == p.to_lowercase()) { parts.push(p); }
    }
    parts.truncate(MOST);
    Some(Plan { question, parts, ask: ask.filter(|_| v["parts"].as_array().is_none_or(|p| p.is_empty())) })
}

/// Without a plan (the model did not make one): one search, by who answers, that has the conversation in front of it.
pub fn plain(message: &str) -> Plan {
    let q = clip(message, 600);
    Plan { parts: vec![q.clone()], question: q, ask: None }
}

const HOW: &str = "Begin with one web_search of two or three precise queries, with the names and the dates of the question in them. Then open the best sources with fetch_url, primary and recent ones first. Results about something else that only shares a name or a few letters are not for you: change the words, do not follow them. Stop as soon as two sources that agree have answered";

/// The job of the researcher number `k`: it sees nothing of the chat.
pub fn job(plan: &Plan, k: usize) -> String {
    let others: Vec<String> = plan.parts.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, p)| format!("- {p}")).collect();
    let others = if others.is_empty() { String::new() } else { format!("\n\nOther researchers are looking for this, leave it to them:\n{}", others.join("\n")) };
    format!("The question of the user: {}\n\nYour part: {}{others}\n\n{HOW} your part. Report the facts with figures and dates, each with the link of its source; say where the sources do not agree and what you have not found. Write in the language of the question.", plan.question, plan.parts[k])
}

/// For the model that answers: what it has to do now. `reports` is empty when it looks by itself.
pub fn go_on(plan: &Plan, reports: &str) -> String {
    if let Some(q) = &plan.ask {
        return format!("[Deep Research] It is not clear what to look for, not even from the conversation. Do not search now: ask the user, in one sentence and in their language. For example: {q}");
    }
    const END: &str = "write the report, in the language of the user: a short summary first, then the points, a table to compare if it helps, and the sources as links.";
    if reports.is_empty() {
        return format!("[Deep Research] The request, written whole: {}\n\nLook for it yourself. {HOW} it. Then {END}", plan.question);
    }
    format!("[Deep Research] The request, written whole: {}\n\n{} researchers have looked for its parts at the same time:\n\n{reports}\n\nNow: (1) compare the reports and find what is missing or does not agree; (2) only if something that matters is missing, look for that with a precise search; then {END} What is in the reports and has nothing to do with the request is left out.", plan.question, plan.parts.len())
}

/// The list the user sees.
pub fn list(plan: &Plan) -> Vec<Value> {
    let one = |c: &str, s: &str| json!({ "content": c, "status": s });
    let mut l: Vec<Value> = plan.parts.iter().map(|q| one(&format!("Ricerca: {q}"), if plan.parts.len() > 1 { "pending" } else { "in_progress" })).collect();
    if plan.parts.len() > 1 { l.push(one("Confronta le fonti e chiarisci lacune e contraddizioni", "pending")); }
    l.push(one("Scrivi il report finale con le fonti", "pending"));
    l
}

/// The list follows the researchers: who has begun, who has finished. `step` and `detail` are of a step of the team `team`.
/// True = something has changed.
pub fn follow(items: &mut [Value], team: &str, step: &str, detail: Option<&str>) -> bool {
    let mut put = |k: usize, s: &str| match items.get_mut(k) { Some(i) if i["status"] != s && i["status"] != "completed" => { i["status"] = json!(s); true } _ => false };
    if step == team {
        let card = detail.and_then(|d| serde_json::from_str::<Value>(d).ok()).unwrap_or_default();
        return card["team"].as_array().into_iter().flatten().enumerate().fold(false, |any, (k, h)| (h["secs"].is_u64() && put(k, "completed") || h["on"] == true && put(k, "in_progress")) | any);
    }
    let k = step.strip_prefix(team).and_then(|s| s.strip_prefix("-a")).and_then(|s| s.split('-').next()).and_then(|n| n.parse().ok());
    k.is_some_and(|k| put(k, "in_progress"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(role: &str, t: &str) -> WireMessage { WireMessage { role: role.into(), ..WireMessage::user(t) } }

    #[test]
    fn the_plan_is_made_from_the_whole_conversation() {
        let h = [said("user", "Is the new ferry to the island cheaper than the old one?"), said("assistant", "It seems so, but I have no source."), said("user", "loook i t up")];
        let (last, before) = talk(&h);
        assert_eq!(last, "loook i t up");
        assert!(before.starts_with("User: Is the new ferry") && before.ends_with("Assistant: It seems so, but I have no source."), "{before}");
        let r = request(&last, &before, "2026-12-27");
        assert!(r.contains("ferry") && r.contains("<last_message>\nloook i t up"));
        assert!(request("x", "", "d").contains("first message"));
        assert_eq!(talk(&[]), Default::default());
        // a long chat: the last things said are the ones that are kept
        let mut h: Vec<_> = (0..30).map(|i| said(if i % 2 == 0 { "user" } else { "assistant" }, &format!("n{i} {}", "è lunga ".repeat(900)))).collect();
        h.push(said("user", "look into it"));
        let (_, before) = talk(&h);
        assert!(before.contains("n29 ") && before.contains("n28 ") && !before.contains("n10 ") && before.chars().count() < 9200, "{}", before.chars().count());
    }

    #[test]
    fn plans_are_read() {
        let p = read("Here it is:\n```json\n{\"question\": \"How much is the ferry in 2026?\", \"parts\": [\"Price of the new ferry in 2026\", \"price of the new ferry in 2026\", {\"question\": \"Price of the old one\"}, \" \"]}\n```").unwrap();
        assert_eq!((p.question.as_str(), p.parts.len(), p.ask.is_none()), ("How much is the ferry in 2026?", 2, true), "the same search twice is one");
        assert_eq!(read("{\"question\":\"q\",\"parts\":[\"a\",\"b\",\"c\",\"d\"]}").unwrap().parts.len(), 3);
        assert_eq!(read("{\"question\":\"Thanks\",\"parts\":[]}").unwrap().parts.len(), 0);
        assert_eq!(read("{\"ask\":\"What should I look for?\"}").unwrap().ask.as_deref(), Some("What should I look for?"));
        assert!(read("{\"ask\":\"x\",\"question\":\"q\",\"parts\":[\"a\"]}").unwrap().ask.is_none(), "it knows what to look for: it does not ask");
        for bad in ["", "no", "{", "} {", "[\"a\"]", "{\"parts\":[\"a\"]}", "{\"question\":3}"] { assert!(read(bad).is_none(), "{bad}"); }
    }

    #[test]
    fn everyone_knows_the_question_and_what_the_others_do() {
        let p = Plan { question: "How much is the ferry?".into(), parts: vec!["The new one".into(), "The old one".into()], ask: None };
        let j = job(&p, 0);
        assert!(j.contains("How much is the ferry?") && j.contains("Your part: The new one") && j.contains("leave it to them:\n- The old one"));
        assert!(go_on(&p, "## Report").contains("2 researchers") && go_on(&plain("one thing"), "").contains("Look for it yourself"));
        assert!(go_on(&Plan { ask: Some("What?".into()), ..Default::default() }, "").contains("Do not search now"));
        assert!(!job(&plain("one thing"), 0).contains("Other researchers"));
    }

    #[test]
    fn the_list_follows_who_works() {
        let p = Plan { question: "q".into(), parts: vec!["a".into(), "b".into()], ask: None };
        let mut l = list(&p);
        let now = |l: &[Value]| l.iter().map(|i| i["status"].as_str().unwrap().chars().next().unwrap()).collect::<String>();
        assert_eq!(now(&l), "pppp");
        assert!(follow(&mut l, "research_2", "research_2-a1-search_1", None) && now(&l) == "pipp", "who waits for its turn is not at work");
        assert!(!follow(&mut l, "research_2", "research_2-a1-search_2", None) && !follow(&mut l, "research_2", "research_20-a0-x", None) && !follow(&mut l, "research_2", "todo", None));
        assert!(follow(&mut l, "research_2", "research_2", Some("{\"team\":[{\"role\":\"x\"},{\"role\":\"y\",\"secs\":4}]}")) && now(&l) == "pcpp");
        assert!(!follow(&mut l, "research_2", "research_2-a1-late", None), "what is finished stays so");
        assert!(follow(&mut l, "research_2", "research_2", Some("{\"team\":[{\"on\":true},{\"on\":true}]}")) && now(&l) == "icpp", "at work before its first step");
        assert_eq!(now(&list(&plain("one"))), "ip");
    }

    /// The plans a real model makes: LIVE_DIR=<folder with a prefs.json of its own> LIVE_URL=<base> LIVE_MODEL=<name>
    /// LIVE_CASES=<file: a list of conversations, each a list of [role, text]> cargo test --lib live_plans -- --ignored --nocapture
    #[ignore]
    #[tokio::test]
    async fn live_plans() {
        let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k}"));
        crate::providers::init(std::path::Path::new(&var("LIVE_DIR")));
        let cases: Vec<Vec<(String, String)>> = serde_json::from_str(&std::fs::read_to_string(var("LIVE_CASES")).unwrap()).unwrap();
        let c = super::super::LlmChatClient::new();
        for (i, case) in cases.iter().enumerate() {
            let (last, before) = talk(&case.iter().map(|(r, t)| said(r, t)).collect::<Vec<_>>());
            let t = std::time::Instant::now();
            let r = c.complete_once(&var("LIVE_URL"), &var("LIVE_MODEL"), PLANNER, &request(&last, &before, "2026-12-27 14:00"), 1500).await;
            println!("\n[{}] {last:?} · {:.1} s", i + 1, t.elapsed().as_secs_f32());
            match r {
                Ok(a) => match read(&a) { Some(p) => println!("  question: {}\n  parts: {:#?}\n  ask: {:?}", p.question, p.parts, p.ask), None => println!("  NOT READ: {a:?}") },
                Err(e) => println!("  ERROR {e}"),
            }
        }
    }
}
