//! effort_try <model> <level…>: the same invented question at different levels, through the chat of the app and the provider
//! saved in it (only read). Prints what leaves and how much the model thinks. For models of OpenRouter that cost nothing, or for
//! another provider with `DATA=<copy of the data of the app> BASE=<its address> PROVIDER=<its id>`: its list is read again first.
use colab_ai_server_lib::{chat::{body_for, ChatOptions, LlmChatClient, WireMessage}, providers};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (data, base) = (std::env::var("DATA").ok(), std::env::var("BASE").unwrap_or_else(|_| "https://openrouter.ai/api".into()));
    assert!(a[0].ends_with(":free") || data.is_some(), "only free models");
    providers::init(&data.map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust")));
    let base = base.as_str();
    if let Ok(id) = std::env::var("PROVIDER") { println!("{:?}", providers::providers_models(id, Some(true)).await.map(|l| l.len())); }
    println!("asked to the server: {}", providers::ask_how_it_thinks(base, &a[0]).await);
    println!("{}: {:?}, switch {}", a[0], providers::thinking_for(base, &a[0]), providers::switch_for(base, &a[0]));
    for level in &a[1..] {
        let c = LlmChatClient::new();
        c.set_options(ChatOptions::default());
        let mut b = serde_json::json!({ "model": a[0] });
        colab_ai_server_lib::chat::apply_reasoning_params(&mut b, level);
        let out = body_for(&format!("{base}/v1/chat/completions"), &b);
        let sent = format!("{}{}{}", out["reasoning"], out["reasoning_effort"], out["thinking"]).replace("null", "");
        let (t, mut said, mut thoughts, mut tokens, mut err) = (std::time::Instant::now(), String::new(), 0, None, String::new());
        let q = "Quanti numeri interi da 1 a 300 sono divisibili per 6 oppure per 8, ma non per tutti e due? Scrivi solo il numero finale.";
        c.stream_chat(base, &a[0], vec![WireMessage::user(q)], level, false, false, std::env::temp_dir(), None, None, "m1".into(), |ev| {
            thoughts += ev.reasoning_delta.chars().count();
            tokens = ev.think_tokens.or(tokens);
            if let Some(r) = &ev.replace_content { said = r.clone(); } else { said.push_str(&ev.content_delta); }
            if let Some(e) = &ev.error { err = e.chars().take(160).collect(); }
        }).await;
        println!("  {level:8} manda {sent:22} {:>5.1}s  token pensati {tokens:?}  caratteri {thoughts}  risposta {:?} {err}", t.elapsed().as_secs_f32(), said.trim().chars().take(30).collect::<String>());
    }
}
