//! One job of tests/exam done by the agent with a real model; how it went, as one line of JSON. See tests/exam/exam.py.
//!   agent_exam <base url> <model alias> <name of the model> <work folder> <file with the request> <effort> <minutes>
use colab_ai_server_lib::chat::{ChatOptions, LlmChatClient, WireMessage};
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (url, alias, name, ws) = (a[0].clone(), a[1].clone(), a[2].clone(), std::path::PathBuf::from(&a[3]));
    let request = std::fs::read_to_string(&a[4]).unwrap();
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share/com.colabaiserver.rust");
    colab_ai_server_lib::catalog::init_api_key(&home);
    // DATI=<folder with a prefs.json of its own>: the model is of the provider saved there
    if let Ok(d) = std::env::var("DATI") { colab_ai_server_lib::providers::init(std::path::Path::new(&d)); }
    let data = ws.with_extension("data");
    colab_ai_server_lib::journal::global().set_dir(data.join("journal"));
    let client = Arc::new(LlmChatClient::new());
    client.set_options(ChatOptions { data_dir: Some(data), model_name: name, goal: std::env::var("EXAM_GOAL").unwrap_or_default(), ..Default::default() });
    // EXAM_GOAL: the same job with a goal set, like /goal in the app
    // EXAM_TEMPERATURE to compare; without it the one of the model, like in the app
    let temperature: Option<f64> = std::env::var("EXAM_TEMPERATURE").ok().and_then(|t| t.parse().ok());
    let start = Instant::now();
    // requests, tokens written, what it had to read again, steps, the last event
    let seen = Arc::new(Mutex::new((0u32, 0u64, None, Vec::<String>::new(), None)));
    let s2 = seen.clone();
    let work = client.stream_chat(&url, &alias, vec![WireMessage::user(request)], &a[5], false, true, ws.clone(), None, temperature, "exam".into(), move |e| {
        let mut s = s2.lock().unwrap();
        if e.cache_use.is_some() && e.cache_use != s.2 {
            s.0 += 1;
            s.1 += e.total_tokens.unwrap_or(0);
            s.2 = e.cache_use;
        }
        if let Some(t) = e.tool_step.as_ref().filter(|t| t.done && !t.label.is_empty()) {
            let line = format!("[{:>4.0}s] {} · {}", start.elapsed().as_secs_f64(), t.kind, t.label.chars().take(140).collect::<String>());
            eprintln!("{line}");
            s.3.push(line);
        }
        if e.done { s.4 = Some(e); }
    });
    let minutes = a[6].parse::<f64>().unwrap_or(10.0);
    let late = tokio::select! {
        _ = work => false,
        _ = tokio::time::sleep(Duration::from_secs_f64(minutes * 60.0)) => true,
    };
    #[cfg(any(target_os = "linux", windows))]
    colab_ai_server_lib::shell::kill_all_now();
    let s = seen.lock().unwrap();
    let end = s.4.as_ref();
    println!("{}", json!({
        "secs": start.elapsed().as_secs(), "late": late, "requests": s.0, "written": s.1, "speed": end.and_then(|e| e.tokens_per_sec), "cache": s.2, "steps": s.3,
        "answer": end.and_then(|e| e.replace_content.clone()), "error": end.and_then(|e| e.error.clone()),
    }));
}
