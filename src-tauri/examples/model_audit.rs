//! Read-only audit of real models (dev only): for each repo, what the app would download on every GPU,
//! then the real format of those files (first bytes over HTTP Range). Nothing is downloaded or started.
//!   cargo run --example model_audit -- llm|image|video <file with one repo per line>
//! One JSON line per repo on stdout.
use colab_ai_server_lib::{auth::ColabAuth, hub, media_meta};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const GPUS: &[(&str, f64)] = &[("T4", 15.0), ("L4", 22.5), ("A100", 40.0), ("H100", 80.0), ("G4", 96.0)];

/// First bytes of a file, or the HTTP error the GPU machine would get.
async fn head(repo: &str, file: &str, tok: &str, n: usize) -> Result<Vec<u8>, String> {
    let mut url = reqwest::Url::parse(&format!("https://huggingface.co/{repo}/resolve/main/")).unwrap();
    url.path_segments_mut().unwrap().pop_if_empty().extend(file.split('/'));
    let mut last = String::new();
    for wait in [0u64, 2, 6] {
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        let mut rq = hub::http().get(url.clone()).header("Range", format!("bytes=0-{}", n - 1));
        if !tok.is_empty() {
            rq = rq.bearer_auth(tok);
        }
        match rq.send().await {
            Ok(r) if r.status().is_success() => match r.bytes().await {
                Ok(b) => return Ok(b.to_vec()),
                Err(e) => last = e.without_url().to_string(),
            },
            Ok(r) => {
                last = format!("HTTP {}", r.status().as_u16());
                if r.status().as_u16() != 429 && !r.status().is_server_error() {
                    break;
                }
            }
            Err(e) => last = e.without_url().to_string(),
        }
    }
    Err(last)
}

async fn check(repo: &str, file: &str, tok: &str) -> Option<String> {
    let b = match head(repo, file, tok, 16).await {
        Ok(b) => b,
        Err(e) => return Some(format!("{repo}/{file}: {e}")),
    };
    let low = file.to_ascii_lowercase();
    if low.ends_with(".gguf") {
        return (!b.starts_with(b"GGUF")).then(|| format!("{repo}/{file}: non GGUF"));
    }
    if low.ends_with(".safetensors") {
        let ok = b.len() > 8 && b[8] == b'{';
        return (!ok).then(|| format!("{repo}/{file}: non safetensors"));
    }
    None
}

/// "name-00001-of-00003.gguf" -> Some(3)
fn parts_total(f: &str) -> Option<usize> {
    let s = f.to_ascii_lowercase();
    let s = s.strip_suffix(".gguf")?;
    let (l, r) = s.rsplit_once("-of-")?;
    let n = r.parse().ok()?;
    l.rsplit('-').next()?.parse::<usize>().ok()?;
    Some(n)
}

async fn llm(repo: String, tok: String) -> Value {
    let (info, quants, mmproj) = match hub::inspect(&repo, &tok).await {
        Ok(x) => x,
        Err(e) => return json!({"repo": repo, "stato": "errore", "motivo": e}),
    };
    if quants.is_empty() {
        return json!({"repo": repo, "stato": "nessun_gguf"});
    }
    let mut problems: Vec<String> = vec![];
    let mut archs = BTreeSet::new();
    let mut picks = serde_json::Map::new();
    let mut used: Vec<&hub::Quant> = vec![];
    for (g, v) in GPUS {
        let q = hub::pick_quant(&quants, *v).or_else(|| hub::pick_quant_ram(&quants, *v, hub::host_ram_gib(g)));
        picks.insert(g.to_string(), json!(q.map(|q| q.name.clone())));
        if let Some(q) = q {
            if !used.iter().any(|u| u.name == q.name) {
                used.push(q);
            }
        }
    }
    for q in &used {
        if let Some(n) = q.files.iter().find_map(|f| parts_total(f)) {
            if q.files.len() != n || !(q.files[n - 1].contains(&format!("-{n:05}-of-")) || q.files[n - 1].contains("ngram")) {
                problems.push(format!("{}: {} parti su {n}", q.name, q.files.len()));
            }
        } else if q.files.len() > 1 {
            problems.push(format!("{}: {} file uniti per errore: {:?}", q.name, q.files.len(), q.files));
        }
        match head(&repo, &q.files[0], &tok, 65536).await {
            Ok(b) if b.starts_with(b"GGUF") => {
                archs.insert(media_meta::parse_gguf_arch_bytes(&b).unwrap_or_else(|| "?".into()));
            }
            Ok(_) => problems.push(format!("{}: non GGUF", q.files[0])),
            Err(e) => problems.push(format!("{}: {e}", q.files[0])),
        }
    }
    if let Some(m) = &mmproj {
        problems.extend(check(&repo, m, &tok).await);
    }
    let verdict = hub::llm_file_check(&repo, &quants, &tok).await;
    if let Err(e) = &verdict {
        return json!({"repo": repo, "stato": "non_supportato", "motivo": e, "archs": archs});
    }
    let stato = if used.is_empty() { "troppo_grande" } else if problems.is_empty() { "ok" } else { "problema" };
    json!({"repo": repo, "stato": stato, "archs": archs, "avviso": verdict.unwrap(), "picks": picks, "mmproj": mmproj, "problemi": problems,
           "versioni": quants.iter().map(|q| q.name.clone()).collect::<Vec<_>>(), "tag": info["pipeline_tag"],
           "minGiB": quants.iter().map(|q| q.size).min().unwrap_or(0) as f64 / 1024f64.powi(3)})
}

async fn media(repo: String, kind: String, tok: String) -> Value {
    let d = match hub::inspect_hf_media(&repo, Some(kind), &tok).await {
        Ok(d) => d,
        Err(e) => return json!({"repo": repo, "stato": "errore", "motivo": e}),
    };
    let src = d["weightsRepo"].as_str().unwrap_or(&repo).to_string();
    let mut problems: Vec<String> = vec![];
    let mut files: BTreeSet<(String, String)> = BTreeSet::new();
    let mut picks = serde_json::Map::new();
    if d["backend"] != "diffusers" {
        for g in d["perGpu"].as_array().cloned().unwrap_or_default() {
            let f = g["file"].as_str().filter(|_| g["fits"] == true);
            picks.insert(g["gpu"].as_str().unwrap_or("").into(), json!(f));
            if let Some(f) = f {
                files.insert((src.clone(), f.to_string()));
            }
        }
        for k in ["companions", "companionsT4"] {
            for c in d[k].as_array().cloned().unwrap_or_default() {
                files.insert((c["repo"].as_str().unwrap_or("").into(), c["file"].as_str().unwrap_or("").into()));
            }
        }
        for (r, f) in &files {
            problems.extend(check(r, f, &tok).await);
        }
    }
    let comp: Vec<String> = d["companions"].as_array().cloned().unwrap_or_default().iter()
        .map(|c| format!("{}={}", c["role"].as_str().unwrap_or(""), c["file"].as_str().unwrap_or(""))).collect();
    let runnable = d["supported"] == true && !d["arch"].as_str().unwrap_or("").is_empty();
    let stato = if !runnable { "non_supportato" } else if !problems.is_empty() { "problema" }
        else if d["backend"] != "diffusers" && !picks.values().any(|v| v.is_string()) { "troppo_grande" } else { "ok" };
    json!({"repo": repo, "stato": stato, "arch": d["arch"], "backend": d["backend"], "pkg": d["packaging"], "conf": d["confidence"],
           "classe": d["diffusersClass"], "motivo": d["reason"], "problemi": problems, "picks": picks, "supporto": comp,
           "base": d["baseModel"], "default": d["defaultFile"], "nvar": d["variants"].as_array().map(|a| a.len())})
}

/// One file ("repo<TAB>file"): what the app says it is, from its header.
async fn one_file(line: String, tok: String) -> Value {
    let mut it = line.split('\t');
    let (repo, file) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    match media_meta::fetch_model_header(hub::http(), &format!("https://huggingface.co/{repo}/resolve/main/{file}"), &tok).await {
        Ok(h) => {
            let fp = media_meta::fingerprint_safetensors(&h, &format!("{repo} {file}"));
            json!({"repo": repo, "file": file, "arch": fp.arch, "pkg": fp.packaging, "dtype": fp.dtype, "perche": fp.problem, "int8": fp.incompatible_quant,
                   "formato": media_meta::header_unloadable(&h), "lora": media_meta::weight_problem(&h).is_some()})
        }
        Err(e) => json!({"repo": repo, "file": file, "errore": e}),
    }
}

/// Every family with its encoders, VAE and defaults, for the ComfyUI graph check.
fn cases() -> Value {
    let mut out = vec![];
    for a in ["sd15", "sd20", "sdxl", "sdxl_vpred", "flux_dev", "flux_schnell", "flux2_klein4b", "flux2_klein9b", "flux2_dev", "flux3", "chroma", "chroma_radiance",
        "sd3", "qwen_image", "qwen_image21", "z_image", "lumina2", "krea2", "anima", "moss_image", "ideogram46", "ernie_image", "longcat_image", "minimax_h3_image",
        "wan_t2v", "wan_i2v", "wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15"] {
        for pkg in ["gguf", "unet", "checkpoint"] {
            if pkg == "checkpoint" && !["sd15", "sd20", "sdxl", "sdxl_vpred", "flux_dev", "sd3", "ltxv", "ltx2"].contains(&a) || pkg != "checkpoint" && a == "sd20" {
                continue;
            }
            for vram in [15.0, 22.5] {
                for name in ["modello", "modello-turbo"] {
                    let mut c = json!({"arch": a, "pkg": pkg, "vram": vram, "companions": media_meta::companions_for(a, pkg, vram, "x/y", &[]),
                        "defaults": media_meta::default_params_for(a, name, vec![])});
                    if a == "hunyuan_video15" && name == "modello-turbo" {
                        c["main"] = json!(if pkg == "gguf" { "hv15_i2v.gguf" } else { "hv15_i2v.safetensors" });
                    }
                    if ["wan_t2v", "wan_i2v"].contains(&a) && name == "modello-turbo" {
                        c["low"] = json!(true);
                    }
                    out.push(c);
                }
            }
        }
    }
    json!(out)
}

#[tokio::main]
async fn main() {
    if std::env::args().nth(1).as_deref() == Some("cases") {
        println!("{}", cases());
        return;
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "saved" {
        // a folder with only a COPY of custom_models.json: how the app corrects the models already added
        let ctrl = colab_ai_server_lib::AppController::new(std::path::PathBuf::from(&args[1]));
        println!("corretti: {}", hub::check_media_models(&ctrl).await);
        return;
    }
    let (kind, list) = (args[0].clone(), std::fs::read_to_string(&args[1]).expect("list"));
    let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share/com.colabaiserver.rust");
    let tok = ColabAuth::new(dir).get_hf_token().await;
    let repos: Vec<String> = list.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    let mut st = futures_util::stream::iter(repos.into_iter().map(|r| {
        let (kind, tok) = (kind.clone(), tok.clone());
        async move { if kind == "files" { one_file(r, tok).await } else if kind == "llm" { llm(r, tok).await } else { media(r, kind, tok).await } }
    }))
    .buffer_unordered(6);
    while let Some(v) = st.next().await {
        println!("{v}");
    }
}
