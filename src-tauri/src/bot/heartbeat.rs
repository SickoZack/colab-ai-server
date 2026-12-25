//! The bot writes first, when it has a good reason: a round now and then, and silence when there is nothing to say.
//!
//! Ported from moltis (https://github.com/moltis-org/moltis, crates/cron/src/heartbeat.rs), MIT License, Copyright (c) 2025
//! Fabien Penso: the word of who has nothing to say and how it is taken off, the list of the user that can be empty, the
//! events to relay, the instructions of the round. The licence is in THIRD_PARTY.md and in the app.
use super::*;
use chrono::Timelike;

/// The sentinel token an LLM returns when nothing noteworthy is happening.
pub const HEARTBEAT_OK: &str = "HEARTBEAT_OK";

/// Default heartbeat prompt sent to the LLM. (Changed from the original: what there is to look at here, and the reasons
/// not to write.)
const DEFAULT_PROMPT: &str = "\
You are performing a periodic heartbeat check: nobody has written to you now. Look at what you know (the last things said \
in this chat, your scheduled tasks and how they went, the list below if there is one) and determine if anything needs the \
user's attention right now: something they said they had to do today, a result they were waiting for, something you promised, \
an item of the list that has changed (check it with your tools).\n\n\
- If nothing requires attention, reply with exactly: HEARTBEAT_OK\n\
- If something needs attention, write it to the user concisely (under 300 characters), as one writes to a friend.\n\
- Most of the times nothing does. Never write only to greet, to ask how it goes, to offer help, or to repeat what you or the user already said.\n\
Do NOT wrap HEARTBEAT_OK in markdown formatting.";

/// Prefix prepended to the heartbeat prompt when system events are pending.
const EVENTS_PROMPT_PREFIX: &str = "Events occurred since your last check. Review them and relay anything noteworthy to the user.\n\n";

/// Strip `HEARTBEAT_OK` from `text`, handling common LLM formatting wrappers like `**HEARTBEAT_OK**` and
/// `<b>HEARTBEAT_OK</b>`. None = the reply should be suppressed (not delivered to the user).
pub fn strip_heartbeat_token(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if unwrap_bold(trimmed) == HEARTBEAT_OK {
        return None;
    }
    let mut result = trimmed.to_string();
    for pattern in [format!("**{HEARTBEAT_OK}**"), format!("<b>{HEARTBEAT_OK}</b>"), HEARTBEAT_OK.to_string()] {
        result = result.replace(&pattern, "");
    }
    let result = result.trim().to_string();
    // "HEARTBEAT_OK." and other rests of the token are nothing to say
    (result.chars().filter(|c| c.is_alphanumeric()).count() > 2).then_some(result)
}

fn unwrap_bold(s: &str) -> &str {
    if let Some(inner) = s.strip_prefix("**").and_then(|s| s.strip_suffix("**")) {
        return inner;
    }
    if let Some(inner) = s.strip_prefix("<b>").and_then(|s| s.strip_suffix("</b>")) {
        return inner;
    }
    s
}

/// Returns `true` if the list's content is effectively empty (only headers, blank lines, and empty list items). There it is a
/// file (HEARTBEAT.md) of the folder of the agent. Here it is in the settings: only the user writes it, so what a page tells
/// the agent cannot become something it does every day.
pub fn is_heartbeat_content_empty(content: &str) -> bool {
    content.lines().all(|line| {
        let trimmed = line.trim();
        trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "-" || trimmed == "*"
    })
}

/// Build a heartbeat prompt that incorporates pending system events. If `events` is empty, returns `base_prompt` unchanged.
fn build_event_enriched_prompt(events: &[String], base_prompt: &str) -> String {
    if events.is_empty() {
        return base_prompt.to_string();
    }
    let mut buf = String::with_capacity(EVENTS_PROMPT_PREFIX.len() + events.len() * 80 + base_prompt.len() + 4);
    buf.push_str(EVENTS_PROMPT_PREFIX);
    for event in events {
        buf.push_str("- ");
        buf.push_str(event);
        buf.push('\n');
    }
    buf.push('\n');
    buf.push_str(base_prompt);
    buf
}

// ---------------------------------------------------------------- when (written for Daemon)
/// How long the list can be
pub const LIST_MOST: usize = 2000;

/// Minutes between two rounds, by how much the user wants to hear from it.
fn every(wake: u8) -> Option<i64> {
    match wake { 0 => None, 1 => Some(240), _ => Some(60) }
}
/// They have just talked: it is not the moment.
const IN_TALK: i64 = 25 * 60_000;
/// After so long without a word of the user, and without a list, there is nothing to look at.
const FORGOTTEN: i64 = 3 * 86_400_000;

/// The next round, never at night. None = it does not make any, or it lives elsewhere.
pub fn next(dir: &Path, now: DateTime<Local>) -> Option<i64> {
    let s = settings(dir);
    let step = every(s.wake).filter(|_| s.on && is_home(dir))? * 60_000;
    let ms = now.timestamp_millis();
    // the first one comes a round after it was switched on
    let last = super::change(dir, |st| { if st.round == 0 || st.round > ms { st.round = ms; } st.round });
    let mut t = Local.timestamp_millis_opt((last + step).max(ms)).single()?;
    let night = Settings { quiet: true, ..s };
    for _ in 0..48 {
        if !night.hushed(t) { break; }
        t = t.with_minute(0)?.with_second(0)? + Span::hours(1);
    }
    Some(t.timestamp_millis())
}

/// Is there something to look at? Without it no model is asked.
fn worth(dir: &Path, list: &str, events: &[String], now: i64) -> bool {
    !is_heartbeat_content_empty(list) || !events.is_empty() || talk::read(dir).messages.iter().rev().any(|m| m["role"] == "user" && now - talk::at(m) < FORGOTTEN)
}

/// Something of the app that the bot tells at its next round.
pub fn event(dir: &Path, what: String) {
    super::change(dir, |s| { s.events.push(cut(&what, 300)); let n = s.events.len(); s.events.drain(..n.saturating_sub(12)); });
}

/// One round. None = nothing to tell.
pub(super) async fn round(dir: &Path, hands: &dyn Hands) -> Option<Said> {
    let now = Local::now();
    let ms = now.timestamp_millis();
    if talk::read(dir).messages.iter().rev().take(6).any(|m| m["role"] == "user" && ms - talk::at(m) < IN_TALK) {
        super::change(dir, |s| s.round += IN_TALK); // after they have finished
        return None;
    }
    let events = super::change(dir, |s| { s.round = ms; std::mem::take(&mut s.events) });
    let list = settings(dir).list;
    if hands.tired() || !worth(dir, &list, &events, ms) { return None; }
    if !another_job(dir) { return None; }
    let (b, other) = brain(dir, hands).await.ok()?; // nobody to think with: it is said when the user writes
    let l = tasks(dir);
    let st: State = crate::storage::read_json_with_backup(&dir.join(STATE)).unwrap_or_default();
    let went: Vec<String> = l.iter().filter(|t| t.on).take(20).map(|t| {
        let p = st.tasks.get(&t.id).cloned().unwrap_or_default();
        format!("- «{}», {}{}", t.title, t.when.words(), if p.failed { ", the last time it did not succeed" } else { "" })
    }).collect();
    let mut order = build_event_enriched_prompt(&events, DEFAULT_PROMPT);
    if !went.is_empty() { order.push_str(&format!("\n\nYour scheduled tasks (they start by themselves, do not do them now):\n{}", went.join("\n"))); }
    if !is_heartbeat_content_empty(&list) { order.push_str(&format!("\n\nWhat the user wants you to look at in every round:\n<list>\n{}\n</list>", cut(list.trim(), LIST_MOST))); }
    let mut history = talk::history(dir);
    history.push(WireMessage::user(format!("[App] {order}")));
    let done = think(dir, hands, b, other, Errand { chat: talk::JOB, id: new_id(), title: "Il suo giro".into(), history: talk::in_turns(history), makes: false }).await;
    if failed(&done.state).is_some() { return None; }
    let text = strip_heartbeat_token(&done.state.content)?;
    Some(tell(dir, &done, Tell { text, own: true, ..Default::default() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // the tests of moltis for the same functions
    #[test]
    fn strip_exact_bold_html_and_spaces() {
        for t in ["HEARTBEAT_OK", "**HEARTBEAT_OK**", "<b>HEARTBEAT_OK</b>", "  HEARTBEAT_OK  \n", "**HEARTBEAT_OK**\n", "HEARTBEAT_OK."] { assert_eq!(strip_heartbeat_token(t), None, "{t}"); }
    }
    #[test]
    fn strip_trim_removes_token() {
        assert_eq!(strip_heartbeat_token("HEARTBEAT_OK\nYou have a meeting at 3pm").unwrap(), "You have a meeting at 3pm");
    }
    #[test]
    fn empty_and_full_lists() {
        for t in ["", "  \n\n  ", "# Heartbeat\n## Inbox\n- \n"] { assert!(is_heartbeat_content_empty(t), "{t}"); }
        assert!(!is_heartbeat_content_empty("# Heartbeat\n- Check email from Bob"));
    }
    #[test]
    fn enriched_prompt() {
        assert_eq!(build_event_enriched_prompt(&[], "base"), "base");
        let p = build_event_enriched_prompt(&["the job failed".into()], "base");
        assert!(p.starts_with("Events occurred") && p.contains("- the job failed\n") && p.ends_with("base"));
    }
}
