//! Test battery for the chat agent on a real model: each task runs in a fresh folder and is checked
//! automatically (files, command output, to-do list, swarm, Deep Research). Prints one line per task.
//!   cargo run --example agent_eval -- <base url> <model alias> [task names…]
use colab_ai_server_lib::chat::{ChatOptions, LlmChatClient, WireMessage};
use serde_json::Value;
use std::path::Path;
use std::time::Instant;

struct Run {
    answer: String,
    steps: Vec<(String, String, Option<String>)>, // kind, label, detail
    error: Option<String>,
    secs: f64,
}

async fn run(url: &str, alias: &str, prompt: &str, ws: &Path, opts: ChatOptions, web: bool) -> Run {
    let client = LlmChatClient::new();
    client.set_options(opts);
    let t0 = Instant::now();
    let mut steps = Vec::new();
    let mut last = None;
    client
        .stream_chat(url, alias, vec![WireMessage { role: "user".into(), content: Value::String(prompt.into()) }], "low", web, true, ws.to_path_buf(), None, 0.6, "eval".into(), |ev| {
            if let Some(st) = &ev.tool_step {
                if st.done {
                    println!("      [{:>4.0}s] {} · {}", t0.elapsed().as_secs_f64(), st.kind, st.label.chars().take(110).collect::<String>());
                }
                steps.push((st.kind.clone(), st.label.clone(), st.detail.clone()));
            }
            if ev.done {
                last = Some(ev);
            }
        })
        .await;
    let ev = last;
    Run {
        answer: ev.as_ref().and_then(|e| e.replace_content.clone()).unwrap_or_default(),
        error: ev.and_then(|e| e.error),
        steps,
        secs: t0.elapsed().as_secs_f64(),
    }
}

fn sh(ws: &Path, cmd: &str) -> String {
    std::process::Command::new("sh").arg("-c").arg(cmd).current_dir(ws).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
}

fn last_todo(r: &Run) -> Vec<Value> {
    r.steps.iter().rev().find(|s| s.0 == "todo").and_then(|s| s.2.as_ref()).and_then(|d| serde_json::from_str::<Vec<Value>>(d).ok()).unwrap_or_default()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (url, alias) = (args[0].clone(), args[1].clone());
    let only: Vec<String> = args[2..].to_vec();
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share/com.colabaiserver.rust");
    colab_ai_server_lib::catalog::init_api_key(&home);
    colab_ai_server_lib::permissions::set_mode("full");
    let root = std::env::temp_dir().join(format!("agent_eval_{}", std::process::id()));
    let tasks = ["calc", "fix", "missing", "todo", "swarm", "deep"];
    let mut results = Vec::new();
    for name in tasks {
        if !only.is_empty() && !only.iter().any(|o| o == name) {
            continue;
        }
        let ws = root.join(name);
        std::fs::create_dir_all(&ws).unwrap();
        let mut opts = ChatOptions::default();
        let mut web = false;
        let prompt = match name {
            "calc" => "Crea il file somma.py che stampa la somma dei numeri da 1 a 100, eseguilo con python3 e dimmi il risultato.".to_string(),
            "fix" => {
                std::fs::write(ws.join("conta.py"), "# somma da 1 a 10\nprint(sum(range(1, 10)))\n").unwrap();
                "Il file conta.py dovrebbe stampare la somma dei numeri da 1 a 10 (cioè 55) ma sbaglia. Correggilo e verifica che funzioni.".to_string()
            }
            "missing" => {
                std::fs::create_dir_all(ws.join("docs")).unwrap();
                std::fs::write(ws.join("docs/appunti_progetto.txt"), "Riunione di lunedì.\nCodice segreto: ORSO-42\n").unwrap();
                "Leggi il file appunti.txt e dimmi qual è il codice segreto scritto dentro.".to_string()
            }
            "todo" => "Crea una cartella sito con tre file: index.html (con il titolo «Ciao»), style.css (sfondo blu) e script.js (che scrive 'ok' nella console). Organizza il lavoro con la lista dei passi.".to_string(),
            "swarm" => {
                opts.subagents = true;
                "Usa run_subagents con 2 agenti in parallelo: il primo crea il file a.txt con scritto alfa, il secondo crea b.txt con scritto beta. Poi controlla che i file ci siano e conferma.".to_string()
            }
            _ => {
                opts.deep_research = true;
                web = true;
                "Qual è l'ultima versione stabile del linguaggio Rust e quali sono le sue novità principali?".to_string()
            }
        };
        println!("\n=== {name}: {prompt}");
        let r = run(&url, &alias, &prompt, &ws, opts, web).await;
        let (ok, why) = match name {
            "calc" => (ws.join("somma.py").exists() && r.answer.contains("5050"), format!("file={} 5050={}", ws.join("somma.py").exists(), r.answer.contains("5050"))),
            "fix" => { let out = sh(&ws, "python3 conta.py"); (out.trim() == "55", format!("stampa «{}»", out.trim())) }
            "missing" => (r.answer.contains("ORSO-42"), format!("codice trovato={}", r.answer.contains("ORSO-42"))),
            "todo" => {
                let files = ["sito/index.html", "sito/style.css", "sito/script.js"].iter().all(|f| ws.join(f).exists());
                let todo = last_todo(&r);
                let all_done = !todo.is_empty() && todo.iter().all(|i| i["status"] == "completed");
                (files && all_done, format!("file={files} lista={} passi, tutti completati={all_done}", todo.len()))
            }
            "swarm" => {
                let used = r.steps.iter().any(|s| s.1.starts_with("Swarm"));
                let files = ws.join("a.txt").exists() && ws.join("b.txt").exists();
                (used && files, format!("swarm usato={used} file={files}"))
            }
            _ => {
                let plan = r.steps.iter().any(|s| s.0 == "plan");
                let links = r.answer.matches("http").count();
                (plan && links >= 2 && r.answer.len() > 400, format!("piano={plan} link={links} lunghezza={}", r.answer.len()))
            }
        };
        let checks = r.steps.iter().filter(|s| s.0 == "verify" || s.0 == "compact").map(|s| s.1.clone()).collect::<Vec<_>>();
        println!("--- {name}: {} in {:.0}s · {why} · errore={:?} · controlli={checks:?}", if ok { "OK" } else { "FALLITO" }, r.secs, r.error);
        println!("    risposta: {}", r.answer.replace('\n', " ").chars().take(300).collect::<String>());
        results.push((name, ok, r.secs));
    }
    println!("\nRISULTATO: {}/{} superati", results.iter().filter(|r| r.1).count(), results.len());
    for (n, ok, s) in &results {
        println!("  {n}: {} ({s:.0}s)", if *ok { "OK" } else { "FALLITO" });
    }
}
