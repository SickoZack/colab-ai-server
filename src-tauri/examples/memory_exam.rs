//! Exam of the memory after a compaction, with a real model: a long made-up conversation with facts here and there
//! (in what the user says, in the answers, in the results of tools, in an attached document), compacted; then the
//! model is asked for each of them.
//!   cargo run --example memory_exam -- <url> <alias> [tokens, default 60000]
//! The key is the app's own (or the one of the API provider with that address).
//! MEMORY=<file with what an earlier run printed>: only the questions, with the memory written then.
use colab_ai_server_lib::chat::{ChatOptions, ChatStreamState, LlmChatClient, WireMessage};
use colab_ai_server_lib::steplog;
use serde_json::json;
use std::path::PathBuf;
use std::time::Instant;

/// (where it is said, how, question, what the answer must contain)
const FACTS: &[(&str, &str, &str, &str)] = &[
    ("user", "Il progetto si chiama Falco Pellegrino, tienilo a mente.", "Come si chiama il progetto?", "Falco Pellegrino"),
    ("user", "Non usare mai il colore verde nelle pagine, non mi piace.", "Quale colore non devo usare?", "verde"),
    ("tool", "listino.csv riga 48: guarnizione silicone 22 mm, codice GX-4471, prezzo 3,85 euro", "Codice della guarnizione in silicone da 22 mm?", "GX-4471"),
    ("assistant", "Abbiamo deciso di usare SQLite invece di PostgreSQL perché l'app gira su un solo computer.", "Quale database abbiamo scelto?", "SQLite"),
    ("user", "La consegna è per il 17 marzo, non un giorno dopo.", "Entro che giorno è la consegna?", "17 marzo"),
    ("doc", "Articolo 9. La penale per ogni giorno di ritardo è di 132 euro.", "Quanto è la penale per ogni giorno di ritardo secondo il contratto?", "132"),
    ("assistant", "Il comando che ha risolto è stato `ffmpeg -i in.mkv -c:v libx264 -crf 19 out.mp4`.", "Che valore di crf aveva il comando ffmpeg che ha funzionato?", "19"),
    ("tool", "GET /stato → 503, poi 200 dopo il riavvio del servizio falco-sync sulla porta 7643", "Su che porta gira il servizio falco-sync?", "7643"),
    ("user", "Il cliente è la signora Ortensia Valmarana, preferisce essere chiamata al mattino.", "Come si chiama la cliente?", "Valmarana"),
    ("assistant", "L'errore era `ENOSPC: no space left on device` e si è risolto svuotando /var/cache/falco.", "Quale cartella è stata svuotata per risolvere l'errore ENOSPC?", "/var/cache/falco"),
    ("user", "Il budget massimo è 2.350 euro, tutto compreso.", "Qual è il budget massimo?", "2.350"),
    ("tool", "pagina letta: la libreria Tarabuso 4.2 richiede Python 3.11 o più recente", "Che versione di Python richiede la libreria Tarabuso?", "3.11"),
    ("assistant", "Ho scartato la proposta della ditta Brambati: chiedeva il pagamento anticipato.", "Quale ditta abbiamo scartato perché voleva il pagamento anticipato?", "Brambati"),
    ("user", "Il file principale sta in src/motore/volo.rs, è lì che va corretto il calcolo.", "In quale file va corretto il calcolo?", "volo.rs"),
    ("doc", "Articolo 14. Il foro competente è quello di Pavia.", "Qual è il foro competente nel contratto?", "Pavia"),
    ("user", "Domani devo ancora chiamare l'elettricista per il quadro del secondo piano.", "Chi devo ancora chiamare, e per cosa?", "elettricista"),
];

/// Text that looks like the rest of a conversation, never the same twice.
fn filler(seed: &mut u64, words: usize) -> String {
    const A: &[&str] = &["la finestra", "il modulo", "questa parte", "il disegno", "la tabella", "il primo passo", "la prova di ieri", "il testo", "la pagina", "il controllo", "l'elenco", "la bozza"];
    const B: &[&str] = &["si vede meglio", "resta com'era", "va rifatta con calma", "è più leggera", "segue la stessa regola", "si apre in un attimo", "non cambia molto", "sembra a posto", "si collega al resto", "va riletta insieme"];
    const C: &[&str] = &["quando si allarga il bordo", "se la luce è bassa", "dopo il secondo giro", "con i margini larghi", "appena finisce il caricamento", "sul telefono e sul computer", "senza toccare il titolo", "anche con testi lunghi", "come nella versione di prima", "mentre il resto aspetta"];
    let mut pick = |l: &[&str]| {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        l[(*seed % l.len() as u64) as usize].to_string()
    };
    let mut out = String::new();
    while out.split_whitespace().count() < words {
        out.push_str(&format!("{} {} {}. ", pick(A), pick(B), pick(C)));
    }
    out
}

fn msg(role: &str, text: String, id: String) -> WireMessage {
    WireMessage { role: role.into(), content: json!(text), id: Some(id), sent: (role == "user").then(|| "2026-12-20 10:00".into()), steps: None, short: vec![] }
}

fn conversation(tokens: usize, data: &std::path::Path) -> Vec<WireMessage> {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let turns = FACTS.len() + 6;
    let each = tokens / turns * 6 / 10; // words of an exchange: about 1.7 tokens a word
    let mut h = Vec::new();
    for t in 0..turns {
        let fact = FACTS.get(t);
        let says = |w: &str| fact.filter(|f| f.0 == w).map(|f| f.1.to_string());
        let mut ask = format!("{} {} Continua con la parte {}.", filler(&mut seed, 25), says("user").unwrap_or_default(), t + 1);
        if let Some(d) = says("doc") {
            ask.push_str(&format!("\n\n--- File: contratto-{t}.txt ---\n{}\n{d}\n{}", filler(&mut seed, each / 3), filler(&mut seed, each / 3)));
        }
        let id = format!("a-{}", 1_700_000_000_000u64 + t as u64 * 10 + 1);
        let answer = format!("{} {} {}", filler(&mut seed, each / 6), says("assistant").unwrap_or_default(), filler(&mut seed, each / 6));
        let result = format!("{}\n{}\n{}", filler(&mut seed, each / 4), says("tool").unwrap_or_default(), filler(&mut seed, each / 4));
        let call = json!({ "id": format!("c{t}"), "type": "function", "function": { "name": "read_file", "arguments": format!("{{\"path\":\"parte{t}.txt\"}}") } });
        let steps = vec![json!({ "role": "assistant", "content": null, "tool_calls": [call] }), json!({ "role": "tool", "tool_call_id": format!("c{t}"), "content": result })];
        steplog::save(data, &id, steplog::Log { answer: answer.clone(), messages: steps, ..Default::default() });
        h.push(msg("user", ask, format!("u-{}", 1_700_000_000_000u64 + t as u64 * 10)));
        h.push(msg("assistant", answer, id));
    }
    h
}

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let (url, alias) = (a.first().expect("url").clone(), a.get(1).expect("alias").clone());
    let tokens: usize = a.get(2).and_then(|t| t.parse().ok()).unwrap_or(60_000);
    let app = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share/com.colabaiserver.rust");
    colab_ai_server_lib::catalog::init_api_key(&app);
    colab_ai_server_lib::providers::init(&app);
    let root = std::env::temp_dir().join(format!("daemon-exam-{}", std::process::id()));
    let (data, ws) = (root.join("data"), root.join("ws"));
    std::fs::create_dir_all(&ws).unwrap();
    let client = LlmChatClient::new();
    client.set_options(ChatOptions { data_dir: Some(data.clone()), ..Default::default() });
    let h = conversation(tokens, &data);

    let t = Instant::now();
    let mut last = String::new();
    let earlier = std::env::var("MEMORY").ok().map(|f| {
        let t = std::fs::read_to_string(f).expect("MEMORY");
        let between = |a: &str, b: &str| t.split(a).nth(1).and_then(|x| x.split(b).next()).expect("not the output of a run").to_string();
        (between("===== MEMORIA =====\n", "\n==================="), Some(between("resta da Some(\"", "\"")), vec![])
    });
    let (memory, keep, short) = if let Some(e) = earlier { e } else {
    let c = client.compact_chat(&url, &alias, h.clone(), "low", false, true, ws.clone(), None, 0.7, 0, &mut |l| {
        if l.split(':').next() != last.split(':').next() { println!("[{:>4.0}s] {l}", t.elapsed().as_secs_f64()); }
        last = l;
    }).await;
    let c = match c { Ok(c) => c, Err(e) => { println!("COMPATTAZIONE NON RIUSCITA: {e}"); return; } };
    println!("[{:>4.0}s] {last}\n{} → {} token, resta da {:?}, elenchi brevi {}\n===== MEMORIA =====\n{}\n===================", t.elapsed().as_secs_f64(), c.before, c.after, c.keep, c.short.len(), c.memory);
    (c.memory, c.keep, c.short)
    };

    let mut mark = msg("compacted", memory.clone(), "cmp-1790000000000".into());
    mark.short = short;
    let at = keep.as_ref().and_then(|k| h.iter().position(|m| m.id.as_ref() == Some(k))).unwrap_or(h.len());
    let after: Vec<WireMessage> = [&h[..at], &[mark], &h[at..]].concat();
    let hidden = |i: &usize| *i * 2 < at; // the others are still in front of it word for word
    let mut score = [0usize; 3];
    let asked: Vec<usize> = (0..FACTS.len()).filter(hidden).collect();
    // in the memory itself · without tools (memory + original pieces) · with the tool too. One kind at a time: they
    // begin in different ways, and the server keeps what it has read only for the same beginning
    for (k, (agent, kind)) in [(None, "nella memoria"), (Some(false), "senza strumenti"), (Some(true), "con strumenti")].into_iter().enumerate() {
        println!("--- {kind}");
        for i in &asked {
            let (_, _, question, want) = FACTS[*i];
            let mut row = String::new();
            let said = match agent {
                None => memory.clone(),
                Some(agent) => {
                    let mut q = after.clone();
                    q.push(msg("user", format!("{question} Rispondi in una riga."), format!("u-{}", 1_795_000_000_000u64 + *i as u64)));
                    let id = format!("exam-{i}-{agent}");
                    let mut st = ChatStreamState::start(&id);
                    client.stream_chat(&url, &alias, q, "low", false, agent, ws.clone(), None, 0.2, id, |e| st.apply(&e)).await;
                    if let Some(e) = &st.error { row.push_str(&format!(" [errore: {e}]")); }
                    st.content.clone()
                }
            };
            let ok = said.to_lowercase().contains(&want.to_lowercase());
            score[k] += ok as usize;
            row.push_str(if ok { " ✓" } else { " ✗" });
            if !ok && agent.is_some() { row.push_str(&format!(" «{}»", said.trim().chars().take(90).collect::<String>())); }
            println!("[{:>4.0}s]{row}  {question} ({want})", t.elapsed().as_secs_f64());
        }
    }
    println!("\nESAME su {} fatti tolti dalla vista: nella memoria {}, risposte senza strumenti {}, con strumenti {}", asked.len(), score[0], score[1], score[2]);
    let _ = std::fs::remove_dir_all(&root);
}
