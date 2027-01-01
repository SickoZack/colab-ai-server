//! team_try <folder> <question file> <leader> [helper…]: a real answer with API models of the first provider that has them
//! (the ones saved in the app, only read), alone or with a team. Prints the steps and the result.
use colab_ai_server_lib::chat::{team::Helper, ChatOptions, LlmChatClient, WireMessage};
use colab_ai_server_lib::providers;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    // DATI=<folder with a prefs.json of its own>: nothing of the app is touched. BASE=<the provider saved there>
    providers::init(&std::env::var("DATI").map(std::path::PathBuf::from).unwrap_or_else(|_| std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust")));
    let base = std::env::var("BASE").unwrap_or_else(|_| "https://openrouter.ai/api".into());
    let team = a[3..].iter().map(|m| Helper { name: m.rsplit('/').next().unwrap().trim_end_matches(":free").into(), url: base.clone(), alias: m.clone(), about: "API, free, with limits".into(), places: 2 }).collect();
    let c = LlmChatClient::new();
    c.set_options(ChatOptions { team, subagents: true, ..Default::default() });
    let (t, mut said, mut calls) = (std::time::Instant::now(), String::new(), 0);
    c.stream_chat(&base, &a[2], vec![WireMessage::user(std::fs::read_to_string(&a[1]).unwrap())], "medium", false, true, a[0].clone().into(), None, None, "m1".into(), |ev| {
        if let Some(st) = &ev.tool_step {
            if st.done && !matches!(st.kind.as_str(), "todo" | "agent") { calls += 1; }
            if st.done || st.kind == "agent" { println!("[{:>4}s] {} {}", t.elapsed().as_secs(), st.kind, st.label.chars().take(150).collect::<String>()); }
        }
        if let Some(r) = &ev.replace_content { said = r.clone(); } else { said.push_str(&ev.content_delta); }
        if let Some(e) = &ev.error { println!("ERRORE: {e}"); }
    }).await;
    println!("--- {} s, {calls} passi\n{said}", t.elapsed().as_secs());
}
