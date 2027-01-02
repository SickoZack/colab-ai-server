//! Live end-to-end test tool (dev only). Uses the app's saved Google login and the app's OWN
//! functions (same env vars, same remote scripts, same chat client) against a real Colab GPU.
//!   cargo run --example live_probe -- status
//!   cargo run --example live_probe -- assign L4
//!   cargo run --example live_probe -- launch <model_id> [timeout_s]
//!   cargo run --example live_probe -- discover
//!   cargo run --example live_probe -- heartbeat <model_id>
//!   cargo run --example live_probe -- exec <file.py> [timeout_s] [KEY=VAL ...]
//!   cargo run --example live_probe -- chat <tunnel_url> <alias> <prompt> [web] [agent]
//!   cargo run --example live_probe -- unassign
use colab_ai_server_lib::auth::ColabAuth;
use colab_ai_server_lib::catalog::model_by_id;
use colab_ai_server_lib::colab_api::ColabApiClient;
use colab_ai_server_lib::jupyter::ColabJupyterClient;
use colab_ai_server_lib::{heartbeat_env, remote_launch_spec, remote_scripts};
use std::collections::HashMap;
use std::sync::Arc;

fn data_dir() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    std::path::PathBuf::from(home).join(".local/share/com.colabaiserver.rust")
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("status");
    let auth = Arc::new(ColabAuth::new(data_dir()));
    colab_ai_server_lib::catalog::init_api_key(&data_dir());
    // user models for tests live apart from the app's own list
    // syncfull must merge the APP's own models (from its data copy), never the test ones
    let hub_dir = if cmd == "syncfull" || cmd == "mediacheck" {
        std::env::var("SYNC_COPY").unwrap_or_else(|_| "/tmp/colab_sync_copy".into())
    } else {
        std::env::var("PROBE_HUB_DIR").unwrap_or_else(|_| "/tmp/colab_probe_hub".into())
    };
    let _ = std::fs::create_dir_all(&hub_dir);
    colab_ai_server_lib::hub::init(std::path::Path::new(&hub_dir));
    let api_arc = Arc::new(ColabApiClient::new(Arc::clone(&auth)));
    let api = &*api_arc;
    // PROBE_GPU=A100 limits launch/exec/unassign to that accelerator (other GPUs of the user stay untouched)
    let only_gpu = std::env::var("PROBE_GPU").unwrap_or_default();
    let wanted = |accel: &str| only_gpu.is_empty() || accel.eq_ignore_ascii_case(&only_gpu);
    let first_asg = || async {
        api.list_assignments()
            .await
            .ok()
            .and_then(|l| l.into_iter().find(|a| wanted(&a.accelerator)))
    };
    let j = ColabJupyterClient::new();
    match cmd {
        "drivetest" => {
            let tok = auth.get_valid_access_token().await.expect("token");
            let r = reqwest::Client::new()
                .get("https://www.googleapis.com/drive/v3/files?pageSize=3&fields=files(id,name,size)&q=trashed%3Dfalse")
                .bearer_auth(&tok)
                .send()
                .await
                .expect("req");
            println!("DRIVE {} {}", r.status(), r.text().await.unwrap_or_default().chars().take(400).collect::<String>());
        }
        "mediacheck" => {
            // checks the APP's image/video models on a copy of its data (nothing of the app is changed)
            let copy = std::path::PathBuf::from(std::env::var("SYNC_COPY").unwrap_or_else(|_| "/tmp/colab_sync_copy".into()));
            let _ = std::fs::remove_dir_all(&copy);
            std::fs::create_dir_all(&copy).expect("mkdir");
            for e in std::fs::read_dir(data_dir()).expect("data dir").flatten() {
                if e.path().is_file() {
                    let _ = std::fs::copy(e.path(), copy.join(e.file_name()));
                }
            }
            colab_ai_server_lib::hub::init(&copy);
            let ctrl = colab_ai_server_lib::AppController::new(copy.clone());
            let n = colab_ai_server_lib::hub::check_media_models(&ctrl).await;
            println!("CHECKED {n} · LoRA classificati {}", colab_ai_server_lib::hub::classify_loras(&ctrl).await);
            for m in colab_ai_server_lib::hub::hub_list().await.unwrap_or_default() {
                if m["kind"] == "image" || m["kind"] == "video" {
                    println!("- {} [{}]\n    problem: {}\n    lora: {} {} {}", m["name"], m["kind"], m["problem"], m["loraFamily"], m["loraLabel"], m["loraUrl"]);
                }
            }
            let ids: Vec<String> = colab_ai_server_lib::hub::hub_list().await.unwrap_or_default().iter()
                .filter(|m| m["kind"] == "video").filter_map(|m| m["id"].as_str().map(String::from)).collect();
            for id in ids.iter().map(String::as_str) {
                if let Some(m) = colab_ai_server_lib::hub::custom_spec(id) {
                    let vars = m.media_spec.as_ref().and_then(|s| s.get("variants")).cloned().unwrap_or_default();
                    println!("{id} file={} ", m.file);
                    for v in vars.as_array().cloned().unwrap_or_default() {
                        println!("   {} | low={} | lowUrl={}", v["file"], v["lowNoiseFile"], v["lowNoiseCivitaiUrl"].as_str().map(|u| u.split('?').next().unwrap_or("").to_string()).unwrap_or_default());
                    }
                    println!("   perGpu: {}", m.media_spec.as_ref().and_then(|s| s.get("perGpu")).map(|p| p.as_array().map(|a| a.iter().map(|g| format!("{}={}", g["gpu"], g["variant"])).collect::<Vec<_>>().join(", ")).unwrap_or_default()).unwrap_or_default());
                }
            }
        }
        "syncfull" => {
            // the app's real sync round, run on a COPY of the app data (local app files untouched)
            let copy = std::path::PathBuf::from(std::env::var("SYNC_COPY").unwrap_or_else(|_| "/tmp/colab_sync_copy".into()));
            let _ = std::fs::remove_dir_all(&copy);
            std::fs::create_dir_all(&copy).expect("mkdir");
            for e in std::fs::read_dir(data_dir()).expect("data dir").flatten() {
                if e.path().is_file() {
                    let _ = std::fs::copy(e.path(), copy.join(e.file_name()));
                }
            }
            colab_ai_server_lib::hub::init(&copy); // re-read the copied app model list
            println!("HUB models: {}", colab_ai_server_lib::hub::sync_values().len());
            let ctrl = colab_ai_server_lib::AppController::new(copy.clone());
            let t0 = std::time::Instant::now();
            match colab_ai_server_lib::sync::sync_core(&ctrl).await {
                Ok((j, _)) => println!("SYNC OK in {:?}: {} bytes", t0.elapsed(), j.len()),
                Err(e) => println!("SYNC ERR after {:?}: {e}", t0.elapsed()),
            }
        }
        "syncread" => {
            // read-only: find + download the sync file exactly like the app (same quota project)
            let tok = auth.get_valid_access_token().await.expect("token");
            let qp = std::fs::read_to_string(data_dir().join("drive_quota_project.txt")).ok().map(|s| s.trim().to_string());
            let with = |rb: reqwest::RequestBuilder| {
                let rb = rb.bearer_auth(&tok);
                match &qp { Some(p) if !p.is_empty() => rb.header("x-goog-user-project", p), _ => rb }
            };
            let r = with(reqwest::Client::new().get("https://www.googleapis.com/drive/v3/files").query(&[
                ("q", "name='colab-ai-chats.json' and trashed=false"),
                ("spaces", "drive"),
                ("fields", "files(id,modifiedTime,size)"),
            ]))
            .send()
            .await
            .expect("req");
            let st = r.status();
            let t = r.text().await.unwrap_or_default();
            println!("LIST {st} {}", t.chars().take(400).collect::<String>());
            let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
            if let Some(id) = v["files"][0]["id"].as_str() {
                let r = with(reqwest::Client::new().get(format!("https://www.googleapis.com/drive/v3/files/{id}")).query(&[("alt", "media")]))
                    .send()
                    .await
                    .expect("req");
                let st = r.status();
                let b = r.bytes().await.unwrap_or_default();
                println!("DOWNLOAD {st} {} bytes", b.len());
                match serde_json::from_slice::<serde_json::Value>(&b) {
                    Ok(j) => {
                        println!("PARSE ok keys={:?}", j.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()));
                        if let Ok(path) = std::env::var("SYNC_DUMP") {
                            let _ = std::fs::write(&path, &b); // read-only copy for debugging, never uploaded
                        }
                        if args.get(1).map(|s| s == "rewrite").unwrap_or(false) {
                            // writes back the SAME content: tests the upload path only
                            let t0 = std::time::Instant::now();
                            let r = with(reqwest::Client::new()
                                .patch(format!("https://www.googleapis.com/upload/drive/v3/files/{id}"))
                                .query(&[("uploadType", "media")])
                                .header("Content-Type", "application/json")
                                .body(b.to_vec()))
                            .send()
                            .await;
                            match r {
                                Ok(r) => println!("UPLOAD {} in {:?} {}", r.status(), t0.elapsed(), r.text().await.unwrap_or_default().chars().take(400).collect::<String>()),
                                Err(e) => println!("UPLOAD ERR {e} after {:?}", t0.elapsed()),
                            }
                        }
                    }
                    Err(e) => println!("PARSE ERR {e} head={}", String::from_utf8_lossy(&b[..b.len().min(300)])),
                }
            }
        }
        "mediaaudit" => {
            // read-only: for each repo, what the app would pick on each GPU, then the real format of that file
            // (first bytes over HTTP Range). Nothing is downloaded or started.
            let tok = auth.get_hf_token().await;
            let list: Vec<String> = if args.len() > 1 { args[1..].to_vec() } else {
                std::fs::read_to_string(std::env::var("AUDIT_LIST").unwrap_or_default()).unwrap_or_default()
                    .lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect()
            };
            let (mut ok, mut bad, mut none) = (0, 0, 0);
            for line in list {
                let (repo, kind) = match line.split_once(' ') { Some((r, k)) => (r.to_string(), Some(k.trim().to_string())), None => (line.clone(), None) };
                let d = match colab_ai_server_lib::hub::inspect_hf_media(&repo, kind, &tok).await {
                    Ok(d) => d,
                    Err(e) => { println!("{repo}: ERRORE ISPEZIONE {e}"); none += 1; continue; }
                };
                let arch = d["arch"].as_str().unwrap_or("").to_string();
                let backend = d["backend"].as_str().unwrap_or("");
                println!("== {repo} [{} · {arch} · {backend}] default={} reason={}", d["kind"].as_str().unwrap_or(""), d["defaultFile"].as_str().unwrap_or(""), d["reason"].as_str().unwrap_or("-").chars().take(60).collect::<String>());
                if backend == "diffusers" { println!("   diffusers: {}", d["reason"]); continue; }
                let fams: std::collections::BTreeSet<String> = d["perGpu"].as_array().cloned().unwrap_or_default().iter()
                    .filter_map(|g| g["file"].as_str().map(colab_ai_server_lib::media_meta::family_key)).collect();
                if fams.len() > 1 { println!("   FAIL famiglie diverse tra le GPU: {fams:?}"); bad += 1; }
                for g in d["perGpu"].as_array().cloned().unwrap_or_default() {
                    let gpu = g["gpu"].as_str().unwrap_or("");
                    let Some(f) = g["file"].as_str().filter(|_| g["fits"].as_bool() == Some(true)) else { println!("   {gpu}: non entra"); none += 1; continue };
                    let url = format!("https://huggingface.co/{repo}/resolve/main/{f}");
                    let verdict = if f.to_ascii_lowercase().ends_with(".gguf") {
                        let r = colab_ai_server_lib::hub::http().get(&url).header("Range", "bytes=0-3")
                            .bearer_auth(&tok).send().await;
                        match r { Ok(r) => { let b = r.bytes().await.unwrap_or_default(); if &b[..b.len().min(4)] == b"GGUF" { "OK gguf".to_string() } else { format!("FAIL non GGUF {:?}", &b[..b.len().min(4)]) } }, Err(e) => format!("? {e}") }
                    } else if let Some(w) = colab_ai_server_lib::media_meta::unloadable_format(f) {
                        format!("FAIL {w}")
                    } else {
                        match colab_ai_server_lib::media_meta::fetch_model_header(colab_ai_server_lib::hub::http(), &url, &tok).await {
                            Ok(h) => match colab_ai_server_lib::media_meta::header_unloadable(&h).map(String::from)
                                .or_else(|| colab_ai_server_lib::media_meta::weight_problem(&h).map(|_| "LoRA/MLX".to_string())) {
                                Some(w) => format!("FAIL {w}"),
                                None => "OK safetensors".to_string(),
                            },
                            Err(e) => format!("? header: {e}"),
                        }
                    };
                    if verdict.starts_with("OK") { ok += 1 } else if verdict.starts_with("FAIL") { bad += 1 }
                    println!("   {gpu}: {f} -> {verdict}");
                }
            }
            println!("TOTALE ok={ok} fail={bad} senza_file={none}");
        }
        // whatis <image|video> [words]: what the search takes for a model and what for an addition
        "whatis" => {
            let u = format!("https://huggingface.co/api/models?pipeline_tag={}&sort=trendingScore&limit=100&expand[]=tags&expand[]=siblings&search={}", args.get(1).map(String::as_str).unwrap_or("text-to-image"), args.get(2).map(String::as_str).unwrap_or(""));
            let l: Vec<serde_json::Value> = colab_ai_server_lib::hub::http().get(u).send().await.expect("net").json().await.expect("json");
            for m in l {
                let s = |k: &str, f: &dyn Fn(&serde_json::Value) -> Option<String>| m[k].as_array().into_iter().flatten().filter_map(f).collect::<Vec<_>>();
                let (t, f) = (s("tags", &|x| x.as_str().map(String::from)), s("siblings", &|x| x["rfilename"].as_str().map(String::from)));
                let id = m["id"].as_str().unwrap_or("");
                println!("{:<11}{id}  {:?}", colab_ai_server_lib::hub::add_on(id, &t.iter().map(String::as_str).collect::<Vec<_>>(), &f.iter().map(String::as_str).collect::<Vec<_>>()), f.iter().filter(|x| x.ends_with(".safetensors") || x.ends_with(".gguf")).take(3).collect::<Vec<_>>());
            }
        }
        // loraaudit <file with a link and the family it should be, one a line>: what the app understands of a LoRA. Nothing is downloaded.
        "loraaudit" => {
            let hf = auth.get_hf_token().await;
            for l in std::fs::read_to_string(args.get(1).expect("list")).expect("read").lines().filter(|l| !l.trim().is_empty()) {
                let (u, want) = l.split_once(' ').unwrap_or((l, ""));
                match colab_ai_server_lib::hub::lora_look(u, "", &hf).await {
                    Some(k) => println!("{} {u} -> {} (wanted {want}) lora={:?} n={} {} words={:?}", if want.is_empty() || k.base == want { "ok" } else { "NO" }, k.base, k.is_lora, k.files.len(), k.url, k.words),
                    None => println!("?? {u}: nothing understood"),
                }
            }
        }
        "status" => {
            match api.get_usage().await {
                Ok(u) => println!("USAGE: {} eligible={:?}", u.summary_text(), u.eligible_gpus),
                Err(e) => println!("USAGE ERR: {e}"),
            }
            match api.list_assignments().await {
                Ok(l) => {
                    println!("ASSIGNMENTS: {}", l.len());
                    for a in l {
                        println!("  {} {} {}", a.accelerator, a.shape, a.endpoint);
                    }
                }
                Err(e) => println!("ASSIGN ERR: {e}"),
            }
        }
        "assign" => {
            let gpu = args.get(1).cloned().unwrap_or_else(|| "L4".into());
            println!("public API: {}", api.open_public(true).await);
            match api.assign_gpu(&gpu, true, std::future::pending()).await {
                Ok(a) => println!("ASSIGNED {} {} {}", a.accelerator, a.shape, a.endpoint),
                Err(e) => println!("ASSIGN FAIL [{}]: {e}", e.code),
            }
        }
        // together G4,A100,L4: "Auto parallelo" for real; what Colab gives is released at once
        "together" => {
            if !api.list_assignments().await.unwrap_or_default().is_empty() {
                println!("a GPU is already on: not asking for others");
                return;
            }
            let gpus: Vec<String> = args.get(1).expect("gpus").split(',').map(String::from).collect();
            let t0 = std::time::Instant::now();
            let (_tx, stop) = tokio::sync::watch::channel(false);
            let got = colab_ai_server_lib::gpu_pick::ask_together(&gpus, &Account { api: Arc::clone(&api_arc), t0 }, &stop).await;
            println!("KEPT {:?} after {:.1}s", got.best.as_ref().map(|b| &b.accelerator), t0.elapsed().as_secs_f64());
            if let Some(b) = got.best {
                println!("released {} {:?}", b.accelerator, api.unassign(&b.endpoint).await.is_ok());
            }
            tokio::time::sleep(std::time::Duration::from_secs(40)).await; // what comes late is released too
            println!("STILL ON: {}", api.list_assignments().await.map(|l| l.len().to_string()).unwrap_or_else(|e| e.to_string()));
        }
        // the public API of Colab, only reading: publicapi · with "enable" it is switched on for the project used for Drive
        "publicapi" => {
            let tok = auth.get_valid_access_token().await.expect("token");
            let project = std::fs::read_to_string(data_dir().join("drive_quota_project.txt")).unwrap_or_default().trim().to_string();
            println!("project: {}", if project.is_empty() { "none".into() } else { format!("{}…", project.chars().take(4).collect::<String>()) });
            let http = reqwest::Client::new();
            let hide = |t: String| if project.is_empty() { t } else { t.replace(&project, "PROJECT") };
            if args.get(1).is_some_and(|a| a == "enable") {
                let u = format!("https://serviceusage.googleapis.com/v1/projects/{project}/services/colaboratory.googleapis.com:enable");
                let r = http.post(u).bearer_auth(&tok).header("x-goog-user-project", &project).header("content-length", "0").body("").send().await.expect("req");
                println!("enable: {} {}", r.status(), hide(r.text().await.unwrap_or_default()).chars().take(400).collect::<String>().replace('\n', " "));
            }
            for path in ["runtimes", "runtimespecs", "subscription"] {
                let r = http.get(format!("https://colaboratory.googleapis.com/v1beta/{path}")).bearer_auth(&tok).header("x-goog-user-project", &project).send().await.expect("req");
                let (code, text) = (r.status(), hide(r.text().await.unwrap_or_default()));
                println!("{path}: {code} {}", text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(1500).collect::<String>());
            }
        }
        // the bot of a phone with the app closed, with a real model, in a folder of its own (PROBE_BOT_DIR, with a prefs.json that has
        // the services): bot <service|model> <job> · PROBE_REPLY = then this is answered on the notification
        "bot" => {
            use colab_ai_server_lib::bot::{self, phone::order};
            use serde_json::json;
            let dir = std::path::PathBuf::from(std::env::var("PROBE_BOT_DIR").expect("PROBE_BOT_DIR"));
            bot::save_settings(&dir, &bot::Settings { on: true, brain: args[1].clone(), quiet: false, ..Default::default() }).expect("settings");
            let at = chrono::Utc::now().timestamp_millis() + 1200;
            bot::save(&dir, bot::Task { title: "Prova".into(), what: args[2..].join(" "), on: true, when: bot::When { at: Some(at), ..Default::default() }, ..Default::default() }).expect("task");
            tokio::time::sleep(std::time::Duration::from_millis(1400)).await;
            let show = |what: &str, t: std::time::Instant, r: &serde_json::Value| println!("=== {what} in {:.0}s · on {} · next {}\n{}", t.elapsed().as_secs_f32(), r["on"], r["next"], r["said"].as_array().into_iter().flatten().map(|s| format!("[{}] {}\n--\n{}", s["title"].as_str().unwrap_or(""), s["line"].as_str().unwrap_or(""), s["text"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n"));
            let t = std::time::Instant::now();
            let r = order(&dir, &json!({ "do": "due", "battery": 80, "charging": true, "page": false })).await;
            show("job", t, &r);
            if let Ok(words) = std::env::var("PROBE_REPLY") {
                let t = std::time::Instant::now();
                let r = order(&dir, &json!({ "do": "reply", "text": words, "page": false })).await;
                show("reply", t, &r);
            }
            for m in bot::talk::read(&dir).messages {
                for s in m.pointer("/toolSteps").and_then(|v| v.as_array()).into_iter().flatten() { println!("  · {} | {}", s["kind"].as_str().unwrap_or(""), s["label"].as_str().unwrap_or("").chars().take(150).collect::<String>()); }
                println!("  = {} tokens of context", m.pointer("/promptTokens").cloned().unwrap_or_default());
            }
            for t in bot::tasks(&dir) { println!("task: {} on={} remind={} {:?}", t.title, t.on, t.remind, t.when); }
            println!("next: {:?} · {:?}", bot::next_at(&dir), bot::plan(&dir, chrono::Local::now()).1.tasks.values().map(|p| p.trouble.clone()).collect::<Vec<_>>());
        }
        // the computer of the bot (no GPU): some commands, its files, and off
        "machine" => {
            use colab_ai_server_lib::bot::machine;
            let dir = std::env::temp_dir().join("daemon-prova-macchina");
            let ws = dir.join("ws");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&ws).expect("folder");
            std::fs::write(ws.join("prezzi.csv"), "giorno,prezzo\nlun,329\nmar,319\nmer,299\n").expect("file");
            println!("on before: {}", api.list_machines().await.map(|l| l.iter().map(|a| a.accelerator.clone()).collect::<Vec<_>>().join(", ")).unwrap_or_else(|e| e.to_string()));
            let t0 = std::time::Instant::now();
            for cmd in [
                "echo $(nproc) CPU, $(free -g | awk 'NR==2{print $2}') GB; python3 --version; node --version; git --version; ffmpeg -version | head -1",
                "python3 - <<'P'\nimport csv, matplotlib; matplotlib.use('Agg')\nimport matplotlib.pyplot as p\nr = list(csv.DictReader(open('prezzi.csv')))\np.plot([x['giorno'] for x in r], [int(x['prezzo']) for x in r]); p.savefig('grafico.png'); print('minimo', min(int(x['prezzo']) for x in r))\nP\nls -la",
            ] {
                let t = std::time::Instant::now();
                let r = machine::run(&dir, &api_arc, &ws, cmd, 120, &mut |l| println!("  [{:>5.1}s] {l}", t0.elapsed().as_secs_f32())).await;
                println!("[{:>5.1}s] command in {:.1}s: {}", t0.elapsed().as_secs_f32(), t.elapsed().as_secs_f32(), if r.is_ok() { "ok".into() } else { format!("{r:?}") });
            }
            println!("picture here: {:?} bytes", std::fs::metadata(ws.join("grafico.png")).map(|m| m.len()).ok());
            let t = std::time::Instant::now();
            machine::off(&dir, api).await;
            println!("off in {:.1}s, still on: {:?}", t.elapsed().as_secs_f32(), api.list_machines().await.map(|l| l.len()).ok());
            println!("USAGE: {}", api.get_usage().await.map(|u| format!("{u:?}")).unwrap_or_default().chars().take(160).collect::<String>());
        }
        // one GPU with the public API, released at once: publicask L4 [seconds to wait]
        "publicask" => {
            let (gpu, secs) = (args.get(1).cloned().unwrap_or_else(|| "L4".into()), args.get(2).and_then(|a| a.parse::<u64>().ok()).unwrap_or(150));
            if !api.list_assignments().await.unwrap_or_default().is_empty() {
                println!("a GPU is already on: not asking for others");
                return;
            }
            let tok = auth.get_valid_access_token().await.expect("token");
            let project = std::fs::read_to_string(data_dir().join("drive_quota_project.txt")).unwrap_or_default().trim().to_string();
            let http = reqwest::Client::new();
            let host = "https://colaboratory.googleapis.com";
            let id = format!("r-{}", uuid::Uuid::new_v4());
            let show = |v: &serde_json::Value| {
                let mut v = v.clone();
                if let Some(c) = v.pointer_mut("/response/connectionInfo/token") { *c = "…".into(); }
                v.to_string().replace(&project, "PROJECT").chars().take(1400).collect::<String>()
            };
            let t0 = std::time::Instant::now();
            let body = serde_json::json!({ "runtimeSpec": { "variant": "VARIANT_GPU", "accelerator": gpu, "shape": "SHAPE_STANDARD" } });
            let r = http.post(format!("{host}/v1beta/runtimes")).query(&[("runtimeId", id.as_str()), ("requestId", &uuid::Uuid::new_v4().to_string())])
                .bearer_auth(&tok).header("x-goog-user-project", &project).json(&body).send().await.expect("req");
            let code = r.status();
            let mut op: serde_json::Value = r.json().await.unwrap_or_default();
            println!("[{:>5.1}s] create {gpu}: {code} {}", t0.elapsed().as_secs_f32(), show(&op));
            while code.is_success() && op["done"] != true && t0.elapsed().as_secs() < secs {
                let name = op["name"].as_str().unwrap_or("").to_string();
                let r = http.get(format!("{host}/v1/{name}:wait")).query(&[("timeout", "25s")]).bearer_auth(&tok).header("x-goog-user-project", &project).send().await;
                let Ok(r) = r else { println!("[{:>5.1}s] wait: {:?}", t0.elapsed().as_secs_f32(), r.err()); continue };
                let code = r.status();
                op = r.json().await.unwrap_or_default();
                println!("[{:>5.1}s] wait: {code} {}", t0.elapsed().as_secs_f32(), show(&op));
                if !code.is_success() { break; }
            }
            if let Ok(l) = api.list_assignments().await {
                for a in &l { println!("[{:>5.1}s] in the old list: {} {} {} · same address: {}", t0.elapsed().as_secs_f32(), a.accelerator, a.shape, a.endpoint, op.pointer("/response/connectionInfo/url").and_then(|u| u.as_str()) == Some(a.proxy_url.as_str())); }
            }
            let r = http.delete(format!("{host}/v1beta/runtimes/{id}")).query(&[("allowMissing", "true")]).bearer_auth(&tok).header("x-goog-user-project", &project).send().await.expect("delete");
            println!("[{:>5.1}s] delete: {} {}", t0.elapsed().as_secs_f32(), r.status(), r.text().await.unwrap_or_default().split_whitespace().collect::<String>().chars().take(200).collect::<String>());
            tokio::time::sleep(std::time::Duration::from_secs(4)).await;
            println!("STILL ON: {}", api.list_assignments().await.map(|l| l.len().to_string()).unwrap_or_else(|e| e.to_string()));
        }
        "unassign" => {
            let all = api.list_assignments().await.unwrap_or_default();
            if all.len() > 1 && only_gpu.is_empty() {
                println!("More than one GPU is active: set PROBE_GPU to choose which one to release");
                return;
            }
            for a in all.into_iter().filter(|a| wanted(&a.accelerator)) {
                println!("UNASSIGN {} -> {:?}", a.endpoint, api.unassign(&a.endpoint).await.map_err(|e| e.to_string()));
            }
        }
        "hubadd" => {
            let hf = std::env::var("HOME")
                .ok()
                .and_then(|h| std::fs::read_to_string(format!("{h}/.cache/huggingface/token")).ok())
                .unwrap_or_default();
            match colab_ai_server_lib::hub::add_repo(args.get(1).expect("repo"), hf.trim()).await {
                Ok(m) => {
                    println!("ADDED {} ({} versioni, vision={})", m.id, m.quants.len(), m.mmproj.is_some());
                    for g in colab_ai_server_lib::hub::per_gpu(&m.quants) {
                        println!("  {g}");
                    }
                }
                Err(e) => println!("ERR {e}"),
            }
        }
        // mediaadd <repo> [file]: an image or video model, read and added as the app does
        "mediaadd" => {
            let hf = std::env::var("HOME")
                .ok()
                .and_then(|h| std::fs::read_to_string(format!("{h}/.cache/huggingface/token")).ok())
                .unwrap_or_default();
            let mut spec = colab_ai_server_lib::hub::inspect_hf_media(args.get(1).expect("repo"), None, hf.trim()).await.expect("inspect");
            if let Some(f) = args.get(2) {
                spec["file"] = serde_json::json!(f);
            } else {
                spec["file"] = spec["defaultFile"].clone(); // as the page does
            }
            match colab_ai_server_lib::hub::add_media(spec, hf.trim()).await {
                Ok(m) => println!("ADDED {} {} {} {}\n{}", m.id, m.kind, m.arch, m.file, serde_json::to_string(&m.media_spec).unwrap_or_default().chars().take(1500).collect::<String>()),
                Err(e) => println!("ERR {e}"),
            }
        }
        "launch" | "discover" | "heartbeat" | "exec" | "sexec" => {
            let Some(a) = first_asg().await else {
                println!("NO GPU ASSIGNED");
                return;
            };
            let (script, env, timeout): (String, HashMap<String, String>, u64) = match cmd {
                "launch" => {
                    let m = model_by_id(args.get(1).expect("model id"));
                    let hf = std::env::var("HOME")
                        .ok()
                        .and_then(|h| std::fs::read_to_string(format!("{h}/.cache/huggingface/token")).ok())
                        .unwrap_or_default();
                    let civ = auth.get_civitai_token().await;
                    let (mut env, script) = remote_launch_spec(&m, civ.trim(), hf.trim());
                    // PROBE_MS='{"useRam":true}': the model settings the app would send (MODEL_SETTINGS)
                    if let Ok(ms) = std::env::var("PROBE_MS") {
                        env.insert("MODEL_SETTINGS".into(), ms);
                    }
                    // like the app's start: architecture, Engram of each version and the engine of "Automatico" for this GPU
                    if m.id.starts_with("custom_") {
                        let gpu = std::env::var("PROBE_GPU").unwrap_or_else(|_| "T4".into());
                        if let Some(f) = colab_ai_server_lib::gguf::start_facts(&data_dir(), &m.id, &gpu, hf.trim()).await {
                            if let Ok(mut spec) = serde_json::from_str::<serde_json::Value>(env.get("CUSTOM_LLM").map(|s| s.as_str()).unwrap_or("")) {
                                spec["engram"] = serde_json::json!(f.engram);
                                spec["arch"] = serde_json::json!(f.arch);
                                env.insert("CUSTOM_LLM".into(), spec.to_string());
                            }
                            if std::env::var("PROBE_MS").is_err() {
                                println!("Motore automatico su {gpu}: {}", f.auto_engine);
                                env.insert("AUTO_ENGINE".into(), f.auto_engine.into());
                            }
                        }
                    }
                    println!("LAUNCH {} env={:?}", m.id, env.iter().filter(|(k, _)| !k.contains("KEY") && !k.contains("TOKEN")).collect::<Vec<_>>());
                    let t = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(m.timeout_sec);
                    (script.to_string(), env, t)
                }
                // with the server's key, as the app does: some engines want it to say which model is running
                "discover" => (remote_scripts().0.to_string(), heartbeat_env(&model_by_id("qwen4")), 30),
                "heartbeat" => {
                    let m = model_by_id(args.get(1).expect("model id"));
                    (remote_scripts().1.to_string(), heartbeat_env(&m), 60)
                }
                _ => {
                    let mut env = HashMap::new();
                    for kv in args.iter().skip(3) {
                        if let Some((k, v)) = kv.split_once('=') {
                            env.insert(k.to_string(), v.to_string());
                        }
                    }
                    (
                        std::fs::read_to_string(args.get(1).expect("script path")).expect("read script"),
                        env,
                        args.get(2).and_then(|s| s.parse().ok()).unwrap_or(60),
                    )
                }
            };
            // PROBE_TS=1: Tailscale on, like the app's switch (no key: the approval page opens in the browser)
            let mut env = env;
            if std::env::var("PROBE_TS").map(|v| v == "1").unwrap_or(false) {
                env.insert("TS_ENABLED".into(), "1".into());
                env.insert("TS_HOSTNAME".into(), "colab-t4-test".into());
            }
            let t0 = std::time::Instant::now();
            let opened = std::sync::Mutex::new(Vec::<String>::new());
            let print = |l: String| {
                if let Some(u) = l.trim().strip_prefix("TS_LOGIN_URL=") {
                    let u = u.trim().to_string();
                    let mut o = opened.lock().unwrap();
                    if u.starts_with("https://login.tailscale.com/") && !o.contains(&u) {
                        let _ = std::process::Command::new("xdg-open").arg(&u).spawn();
                        o.push(u);
                    }
                }
                if !l.starts_with("METRICS_JSON=") {
                    println!("[{:>5.0}s] {l}", t0.elapsed().as_secs_f64());
                }
            };
            let res = if matches!(cmd, "discover" | "heartbeat" | "sexec") {
                j.execute_python_side(&a.proxy_url, &a.proxy_token, &script, &env, timeout, print).await
            } else {
                j.execute_python(&a.proxy_url, &a.proxy_token, &script, &env, timeout, print).await
            };
            println!("EXEC RESULT: {res:?} after {:.0}s", t0.elapsed().as_secs_f64());
        }
        "chat" => {
            let url = args.get(1).expect("url").clone();
            let alias = args.get(2).expect("alias").clone();
            let prompt = args.get(3).expect("prompt").clone();
            let web = args.iter().any(|a| a == "web");
            let agent = args.iter().any(|a| a == "agent");
            let ws = std::env::temp_dir().join("live_probe_ws");
            let _ = std::fs::create_dir_all(&ws);
            let client = colab_ai_server_lib::chat::LlmChatClient::new();
            let t0 = std::time::Instant::now();
            let mut last_done = None;
            client
                .stream_chat(
                    &url,
                    &alias,
                    vec![colab_ai_server_lib::chat::WireMessage::user(prompt.to_string())],
                    "low",
                    web,
                    agent,
                    ws.clone(),
                    None,
                    0.7,
                    "m1".into(),
                    |ev| {
                        if let Some(st) = &ev.tool_step {
                            println!("[{:>4.0}s] TOOL {} {} done={}", t0.elapsed().as_secs_f64(), st.kind, st.label, st.done);
                        }
                        if ev.done {
                            last_done = Some(ev);
                        }
                    },
                )
                .await;
            match last_done {
                Some(ev) => {
                    println!("DONE after {:.0}s tps={:?} tokens={:?} error={:?}", t0.elapsed().as_secs_f64(), ev.tokens_per_sec, ev.total_tokens, ev.error);
                    println!("FILES: {:?}", ev.created_files.map(|v| v.into_iter().map(|f| f.path).collect::<Vec<_>>()));
                    println!("ANSWER:\n{}", ev.replace_content.unwrap_or_default().chars().take(1500).collect::<String>());
                }
                None => println!("NO FINAL EVENT"),
            }
        }
        // levels <url> <alias>: the thinking levels the chat offers for that server
        "levels" => {
            let c = colab_ai_server_lib::chat::LlmChatClient::new();
            println!("LEVELS {:?}", c.choices(args.get(1).expect("url"), args.get(2).expect("alias")).await);
        }
        "precheck" => {
            for acc in ["T4", "L4", "A100"] {
                let t = std::time::Instant::now();
                let r = api.assign_preflight(acc, acc != "T4").await;
                println!("{acc}: {:?} in {:.1}s", r.map_err(|e| format!("{} {}", e.code, e.message.chars().take(120).collect::<String>())), t.elapsed().as_secs_f64());
            }
        }
        other => println!("unknown command {other}"),
    }
}

/// The real account, telling what it is asked and what it answers.
#[derive(Clone)]
struct Account {
    api: Arc<ColabApiClient>,
    t0: std::time::Instant,
}

impl colab_ai_server_lib::gpu_pick::Colab for Account {
    async fn ask(&self, gpu: String, high_mem: bool) -> Result<colab_ai_server_lib::catalog::ColabAssignment, colab_ai_server_lib::colab_api::ColabError> {
        let from = self.t0.elapsed().as_secs_f64();
        let r = self.api.assign_gpu(&gpu, high_mem, std::future::pending()).await;
        let said = r.as_ref().map(|x| format!("GIVEN {} {}", x.accelerator, x.endpoint)).unwrap_or_else(|e| e.to_string());
        println!("[{from:>4.1}s → {:>5.1}s] {gpu}{}: {said}", self.t0.elapsed().as_secs_f64(), if high_mem { " (high-RAM)" } else { "" });
        r
    }
    async fn release(&self, gpu: colab_ai_server_lib::catalog::ColabAssignment) {
        println!("released {} {:?}", gpu.accelerator, self.api.unassign(&gpu.endpoint).await.is_ok());
    }
}
