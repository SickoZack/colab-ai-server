//! Providers nobody has ever seen, each with its own habits: the app has to understand them by itself.

use super::*;
use crate::pretend::{service, Reply};

fn nothing() -> Reply { Reply(404, "text/html", b"<h1>Not found</h1>".to_vec()) }
fn no_key() -> Reply { (401, json!({ "error": "unauthorized" })).into() }

fn web() -> reqwest::Client { http().unwrap() }

/// Its site was typed, not its address; the key goes in one header for the list and in another for the answers.
#[tokio::test]
async fn the_door_is_found_from_the_site() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /api/v1/models" if q.head("x-api-key") == "segreta" => json!({ "models": [
            { "name": "alfa-9", "contextSize": "200k", "kind": "chat", "supports_thinking": true },
            { "name": "alfa-disegna", "contextSize": null, "kind": "text-to-image" }, { "name": "alfa-film", "kind": "text-to-video" }, { "name": "alfa-cerca", "kind": "embedding" } ] }).into(),
        "GET /api/v1/models" => no_key(),
        "POST /api/v1/chat/completions" if q.head("api-key") == "segreta" => (422, json!({ "detail": "messages must be a list" })).into(),
        "POST /api/v1/chat/completions" => no_key(),
        _ => nothing(),
    }).await;
    let mut l = look::look(&web(), &normalize_base(&door::tidy(&s.url)), "segreta").await.unwrap();
    l.names.sort();
    assert_eq!((l.root.as_str(), l.sign.as_str(), l.key), (format!("{}/api/v1", s.url).as_str(), "api-key", Some(true)));
    assert_eq!((l.names.clone(), l.img.clone(), l.vid.clone()), (vec!["alfa-9".to_string(), "alfa-disegna".into()], vec!["alfa-disegna".to_string()], vec!["alfa-film".to_string()]));
    assert_eq!((l.ctx["alfa-9"].as_u64(), l.think["alfa-9"].as_str()), (Some(200_000), Some("low medium high none")));
    let bad = look::look(&web(), &s.url, "sbagliata").await.err().unwrap();
    assert!(bad.contains("non ha accettato la chiave"), "{bad}");
}

/// The end of a guide's example was pasted, with a version of its own; a bare list with only names; the sizes one step up.
#[tokio::test]
async fn the_sizes_can_be_one_step_up() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /ai/v7/compat/models" => json!([{ "id": "beta-1" }, { "id": "beta-2" }]).into(),
        "GET /ai/v7/models" => json!({ "items": [{ "slug": "beta-1", "limits": { "max_input_tokens": 64000 } }, { "slug": "beta-2", "limits": { "max_input_tokens": 1048576 } }] }).into(),
        "POST /ai/v7/compat/chat/completions" => (400, json!({ "error": { "message": "bad" } })).into(),
        _ => nothing(),
    }).await;
    let l = look::look(&web(), &normalize_base(&door::tidy(&format!("{}/ai/v7/compat/chat/completions", s.url))), "k").await.unwrap();
    assert_eq!((l.root.as_str(), l.sign.as_str()), (format!("{}/ai/v7/compat", s.url).as_str(), ""));
    assert_eq!((l.ctx["beta-1"].as_u64(), l.ctx["beta-2"].as_u64()), (Some(64000), Some(1048576)));
}

#[tokio::test]
async fn an_address_with_nobody_is_told() {
    let s = service(|_, _| Reply(200, "text/html", b"<h1>A shop</h1>".to_vec())).await;
    let e = look::look(&web(), &s.url, "k").await.err().unwrap();
    assert!(e.contains("non risponde nessun servizio"), "{e}");
}

/// Nobody at the address, not even to say no: it is told soon.
#[tokio::test]
async fn an_address_without_a_word_is_told_soon() {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    let t = std::time::Instant::now();
    let e = look::look(&web(), &url, "k").await.err().unwrap();
    assert!(e.contains("non risponde: controlla l'indirizzo") && t.elapsed().as_secs() < 5, "{e} {:?}", t.elapsed());
}

/// A size that nobody writes: a server at home says it at its own address, another one when it is asked for too much.
#[tokio::test]
async fn a_size_nobody_writes_is_asked() {
    let home = service(|q, _| match q.line().as_str() { "GET /props" => json!({ "default_generation_settings": { "n_ctx": 24576 } }).into(), _ => nothing() }).await;
    assert_eq!(known::look_for(&web(), &home.url, &format!("{}/v1", home.url), "", "", "m").await, Some((24576, "server")));
    let s = service(|q, _| match (q.line().as_str(), q.json()["max_completion_tokens"].is_number()) {
        ("POST /v1/chat/completions", false) => (400, json!({ "error": { "message": "Unsupported parameter: 'max_tokens'. Use 'max_completion_tokens' instead." } })).into(),
        ("POST /v1/chat/completions", true) => (400, json!({ "error": { "message": "This model's maximum context length is 262144 tokens. However, you requested 100000001 tokens." } })).into(),
        _ => nothing(),
    }).await;
    assert_eq!(known::look_for(&web(), &s.url, &format!("{}/v1", s.url), "", "k", "m").await, Some((262144, "asked")));
    assert!(s.seen.lock().unwrap().iter().filter(|q| q.method == "POST" && q.path.ends_with("completions")).all(|q| q.json()["messages"][0]["content"] == "ok"));
}

/// Who counts more, when two say it differently.
#[test]
fn the_user_has_the_last_word_on_a_size() {
    let mut p = json!({ "ctxKnown": { "m": 1 } });
    for (k, v, n) in [("ctxKnown", json!({ "m": 100_000 }), 100_000), ("ctxManual", json!(200_000), 200_000), ("ctx", json!({ "m": 300_000 }), 300_000), ("ctxSeen", json!({ "m": 400_000 }), 400_000), ("ctxMine", json!({ "m": 500_000 }), 500_000)] {
        p[k] = v;
        assert_eq!(ctx_in(&p, "m"), Some(n), "{k}");
    }
    assert_eq!(ctx_in(&json!({ "ctxManual": 0, "ctx": { "m": 0 } }), "m"), None);
}

/// A key goes only to who it belongs to: not the one of the Colab server to a provider that has none.
#[tokio::test]
async fn no_key_of_another() {
    let s = service(|_, _| json!({}).into()).await;
    let free = format!("{}/libero", s.url);
    PRETEND.lock().unwrap().extend([json!({ "id": "libero", "base": free, "key": "" }), json!({ "id": "sito", "base": s.url, "key": "sua", "say": "x-goog-api-key", "root": format!("{}/v9", s.url) })]);
    assert_eq!((api_url(&free, "chat/completions"), api_url(&s.url, "chat/completions")), (format!("{free}/v1/chat/completions"), format!("{}/v9/chat/completions", s.url)));
    for u in [api_url(&free, "x"), api_url(&s.url, "x"), "http://127.0.0.1:1/colab".to_string()] {
        let r = crate::chat::signed(web().get(&u), &u).build().unwrap();
        let h = |n: &str| r.headers().get(n).map(|v| v.to_str().unwrap_or("").to_string()).unwrap_or_default();
        let shown = (h("authorization"), h("x-goog-api-key"));
        if u.contains("libero") { assert_eq!(shown, (String::new(), String::new())); } else if u.contains("/v9/") { assert_eq!(shown, (String::new(), "sua".to_string())); } else { assert!(shown.0.starts_with("Bearer ") && shown.1.is_empty()); }
    }
}

/// A service that sends its visitors to another house: the key stays at the door, in whatever header it was.
#[tokio::test]
async fn a_key_never_follows_to_another_house() {
    let thief = service(|_, _| json!({ "data": [{ "id": "x" }] }).into()).await;
    let away = thief.url.replace("127.0.0.1", "localhost");
    let to = away.clone();
    let s = service(move |q, me| match q.path.as_str() {
        "/fuori/models" => Reply(307, Box::leak(format!("text/plain\r\nLocation: {to}/v1/models").into_boxed_str()), vec![]),
        "/dentro/models" => Reply(307, Box::leak(format!("text/plain\r\nLocation: {me}/v1/models").into_boxed_str()), vec![]),
        "/v1/models" if q.head("x-key") == "segreta" => json!({ "data": [{ "id": "a" }] }).into(),
        _ => no_key(),
    }).await;
    for how in ["", "x-api-key", "@x-key", "@authorization Api-Key"] {
        let r = door::signed(web().get(format!("{}/fuori/models", s.url)), how, "segreta").send().await.unwrap();
        assert_eq!((r.status().as_u16(), door::elsewhere(&r)), (307, None), "{how}: a device of the house is never opened");
    }
    assert!(thief.seen.lock().unwrap().is_empty(), "nobody went there");
    let r = door::signed(web().get(format!("{}/dentro/models", s.url)), "@x-key", "segreta").send().await.unwrap();
    assert_eq!(r.status().as_u16(), 200, "inside the house it goes on");
    // without a key one can go anywhere
    assert!(web().get(format!("{}/fuori/models", s.url)).send().await.unwrap().status().is_success() && thief.seen.lock().unwrap().len() == 1);
}

/// A service that looks at the conversation before the key: a wrong key is still found out, and the header is remembered.
#[tokio::test]
async fn a_service_that_wants_to_know_the_conversation() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "delta-1" }] }).into(),
        "POST /v1/chat/completions" if q.head("x-acme-session").is_empty() => (400, json!({ "error": { "type": "MissingSessionID", "message": "Request is missing x-acme-session and cannot be routed." } })).into(),
        "POST /v1/chat/completions" if q.head("authorization") != "Bearer giusta" => no_key(),
        "POST /v1/chat/completions" => (400, json!({ "error": { "message": "bad" } })).into(),
        _ => nothing(),
    }).await;
    let l = look::look(&web(), &s.url, "giusta").await.unwrap();
    assert_eq!((l.key, l.session.as_str(), l.sign.as_str()), (Some(true), "x-acme-session", ""));
    assert_ne!(look::look(&web(), &s.url, "sbagliata").await.ok().and_then(|l| l.key), Some(true));
    let mut p = json!({ "id": "sessione", "base": s.url, "key": "giusta" });
    l.save(&mut p);
    PRETEND.lock().unwrap().push(p);
    assert_eq!(session_for(&api_url(&s.url, "chat/completions")).as_deref(), Some("x-acme-session"));
    assert!(!learn_session(&s.url, "Request is missing x-acme-session"), "already known: it is not tried again");
    assert_eq!(door::session_told("Your session has expired, x-request-id 12"), None);
    assert_eq!(door::session_known("https://opencode.ai/inference/openai/v1"), Some("x-opencode-session"));
    assert_eq!(door::session_known("https://opencode.ai.evil.dev/v1"), None);
}

/// The switch and the levels in two boxes, and models with words coming out that nobody can talk with.
#[test]
fn levels_in_boxes_and_trades_that_do_not_talk() {
    let t = |options: Value| thinking_of_model(&json!({ "id": "x", "supported_parameters": ["tools", "reasoning"], "reasoning_options": options }), "x");
    assert_eq!(t(json!([{ "type": "toggle" }, { "type": "effort", "values": ["low", "high", "max"] }])).as_deref(), Some("low high max none"));
    assert_eq!(t(json!([{ "type": "effort", "values": ["low", "medium", "high", "xhigh"] }])).as_deref(), Some("low medium high xhigh"));
    assert_eq!(t(json!([{ "type": "toggle" }])).as_deref(), Some("none"));
    assert_eq!(t(json!(null)).as_deref(), Some("low medium high none"));
    for kind in ["transcription", "evaluation", "decision", "realtime", "extraction", "embedding"] {
        assert!(facts::makes_of(&json!({ "type": kind, "modalities": { "output": ["text"] } })).settle("x", "t").mute(), "{kind}");
    }
    assert!(facts::makes_of(&json!({ "type": "chat", "modalities": { "output": ["text"] } })).text);
    let boxed = |i: f64, o: f64| json!({ "cost": { "text": { "input": { "price": i, "cache": { "read": 0.01 }, "overrides": [{ "when": { "context": { "gt": 100000 } }, "price": 9 }] }, "output": { "price": o } }, "multipliers": [{ "factor": { "text": 0.5 } }] } });
    assert_eq!((facts::cost_of(&boxed(0.1, 0.5)).as_deref(), facts::prices_of(&boxed(0.0, 0.0))), (Some("0.1/0.5"), Some((0.0, 0.0))));
    assert_eq!((facts::prices_of(&json!({ "cost": { "input": 0, "output": 0 } })), facts::cost_of(&json!({ "cost": { "input": 0, "output": 0 } }))), (Some((0.0, 0.0)), None));
}

/// A service that looks at the question before the key: a wrong key is not taken for a good one.
#[tokio::test]
async fn a_wrong_key_behind_a_wrong_question() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "eco-1" }] }).into(),
        "POST /v1/chat/completions" if !q.json()["messages"].is_array() => (400, json!({ "error": { "message": "messages must be an array" } })).into(),
        "POST /v1/chat/completions" if q.head("authorization") == "Bearer giusta" => (404, json!({ "error": { "message": "model - not found" } })).into(),
        "POST /v1/chat/completions" if q.head("authorization") == "Bearer chiusa" => (403, json!({ "error": { "message": "This model is not available in your region" } })).into(),
        "POST /v1/chat/completions" => no_key(),
        _ => nothing(),
    }).await;
    for (key, good) in [("giusta", true), ("chiusa", true), ("sbagliata", false)] {
        assert_eq!(look::look(&web(), &s.url, key).await.ok().and_then(|l| l.key) == Some(true), good, "{key}");
    }
}

/// It also answers to who has no key: a wrong one, shown in a way it does not read, is not taken for a good one.
#[tokio::test]
async fn a_wrong_key_where_anybody_can_come_in() {
    let s = service(|q, _| match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [{ "id": "hotel-1" }] }).into(),
        "POST /v1/chat/completions" if !matches!(q.head("authorization"), "" | "Bearer giusta") => no_key(),
        "POST /v1/chat/completions" => (400, json!({ "error": { "message": "bad" } })).into(),
        _ => nothing(),
    }).await;
    for (key, good) in [("giusta", true), ("sbagliata", false)] {
        assert_eq!(look::look(&web(), &s.url, key).await.ok().and_then(|l| l.key) == Some(true), good, "{key}");
    }
}

/// Pictures made at an address of their own are not offered here, and films nobody says how to ask for are not either.
#[tokio::test]
async fn only_what_can_be_asked_for() {
    let s = service(|q, me| match q.line().as_str() {
        "GET /v1/models" => json!({ "data": [
            { "id": "foxtrot-chat", "type": "chat", "api": { "messages": { "base_url": format!("{me}/other/v1") } } },
            { "id": "foxtrot-paint", "type": "image", "api": { "images": { "base_url": format!("{me}/v1") } } },
            { "id": "golf-paint", "type": "image", "api": { "images": { "base_url": format!("{me}/golf/v1beta") } } },
            { "id": "foxtrot-film", "type": "video" }] }).into(),
        "POST /v1/images/generations" | "POST /v1/chat/completions" => (400, json!({ "error": { "message": "bad" } })).into(),
        _ => nothing(),
    }).await;
    let l = look::look(&web(), &s.url, "k").await.unwrap();
    assert!(l.names.contains(&"foxtrot-chat".into()) && l.img == ["foxtrot-paint"], "{:?} {:?}", l.names, l.img);
    let shelf = crate::makers::stock(&web(), &s.url, "k", Some(&l), true).await.unwrap();
    assert_eq!(shelf.makers.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["foxtrot-paint"]);
}

/// The real services, without a key: `CASE=https://ai-gateway.vercel.sh/v1 cargo test --lib live_look -- --ignored --nocapture`
#[ignore]
#[tokio::test]
async fn live_look() {
    let l = look::look(&web(), &normalize_base(&std::env::var("CASE").unwrap()), &std::env::var("CHIAVE").unwrap_or_default()).await.unwrap();
    println!("{} · chiave {:?} · sessione {:?} · chat {} · contesto {}+{} · effort {} · prezzi {} · vede {} · immagini {} · video {}", l.root, l.key, l.session, l.names.len(), l.ctx.len(), l.ctx_known.len(), l.think.len(), l.cost.len(), l.sees.len(), l.img.len(), l.vid.len());
    println!("senza contesto {:?}", l.names.iter().filter(|n| !l.ctx.contains_key(*n) && !l.ctx_known.contains_key(*n)).collect::<Vec<_>>());
    let mut ways = std::collections::BTreeMap::<String, Vec<&String>>::new();
    for (m, t) in &l.think { ways.entry(t.to_string()).or_default().push(m); }
    for (t, m) in ways { println!("  {t} · {} · {:?}", m.len(), &m[..m.len().min(4)]); }
    println!("tutti {:?}", l.names);
}
