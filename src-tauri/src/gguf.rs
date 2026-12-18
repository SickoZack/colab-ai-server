//! Reads just the header of GGUF files on Hugging Face (HTTP range requests, no download) to estimate how much
//! VRAM a model needs for a given context / cache type: layers, KV heads, and the size of every tensor.

use crate::{hub, AppController};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tauri::State;

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

type R<T> = Result<T, ()>;

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        if self.p + n > self.b.len() {
            return Err(());
        }
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u32(&mut self) -> R<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> R<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn string(&mut self) -> R<String> {
        let n = self.u64()? as usize;
        if n > 1 << 26 { return Err(()); }
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    /// Reads one value of GGUF type `t`; numbers come back as f64, everything else is skipped (Null).
    fn value(&mut self, t: u32) -> R<Value> {
        Ok(match t {
            0 | 1 | 7 => json!(self.take(1)?[0]),
            2 | 3 => { self.take(2)?; Value::Null }
            4 => json!(self.u32()?),
            5 => json!(i32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            6 => json!(f32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            8 => { self.string()?; Value::Null }
            9 => {
                let et = self.u32()?;
                let n = self.u64()? as usize;
                let mut out = Vec::new();
                for _ in 0..n {
                    let v = self.value(et)?;
                    if n <= 4096 { out.push(v); }
                }
                if n <= 4096 { Value::Array(out) } else { Value::Null }
            }
            10 => json!(self.u64()?),
            11 => json!(i64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            12 => json!(f64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            _ => return Err(()),
        })
    }
}

struct Header {
    meta: HashMap<String, Value>,
    /// (name, offset in the data section)
    tensors: Vec<(String, u64)>,
    data_start: u64,
}

fn parse(b: &[u8]) -> R<Header> {
    let mut r = Rd { b, p: 0 };
    if r.take(4)? != b"GGUF" { return Err(()); }
    let _ver = r.u32()?;
    let n_t = r.u64()? as usize;
    let n_kv = r.u64()? as usize;
    let mut meta = HashMap::new();
    for _ in 0..n_kv {
        let k = r.string()?;
        let t = r.u32()?;
        let v = r.value(t)?;
        meta.insert(k, v);
    }
    let mut tensors = Vec::with_capacity(n_t);
    for _ in 0..n_t {
        let name = r.string()?;
        let nd = r.u32()? as usize;
        for _ in 0..nd { r.u64()?; }
        r.u32()?;
        let off = r.u64()?;
        tensors.push((name, off));
    }
    let align = meta.get("general.alignment").and_then(|v| v.as_u64()).unwrap_or(32).max(1);
    let data_start = (r.p as u64 + align - 1) / align * align;
    Ok(Header { meta, tensors, data_start })
}

/// The architecture name needs the string value, so it is read with a tiny dedicated pass.
fn architecture(b: &[u8]) -> Option<String> {
    let mut r = Rd { b, p: 0 };
    r.take(4).ok()?;
    r.u32().ok()?;
    let _n_t = r.u64().ok()?;
    let n_kv = r.u64().ok()? as usize;
    for _ in 0..n_kv {
        let k = r.string().ok()?;
        let t = r.u32().ok()?;
        if t == 8 {
            let s = r.string().ok()?;
            if k == "general.architecture" { return Some(s); }
        } else {
            r.value(t).ok()?;
        }
    }
    None
}

async fn get_range(c: &reqwest::Client, url: &str, token: &str, from: usize, to: usize) -> Result<(Vec<u8>, u64), String> {
    let mut req = c.get(url).header("Range", format!("bytes={from}-{to}"));
    if !token.is_empty() { req = req.bearer_auth(token); }
    let resp = req.send().await.map_err(|_| "Hugging Face non raggiungibile.".to_string())?;
    if !resp.status().is_success() { return Err(format!("Intestazione non leggibile (HTTP {}).", resp.status().as_u16())); }
    let status_code = resp.status().as_u16();
    let cl = resp.content_length();
    let hdr_total = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()).and_then(|v| v.parse::<u64>().ok());
    let b = resp.bytes().await.map_err(|_| "Connessione lenta: lettura del modello interrotta, riprova.".to_string())?;
    let total = hdr_total
        .or_else(|| cl.map(|len| from as u64 + len))
        .unwrap_or_else(|| if from == 0 && status_code == 200 { b.len() as u64 } else { 0 });
    Ok((b.to_vec(), total))
}

fn gguf_http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        crate::http_client_builder()
            .user_agent("colab-ai-server")
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(180))
            .build()
            .unwrap_or_default()
    })
}

/// Downloads only the header (the tokenizer makes it ~11 MB on big models): 2 MB first, then the missing part in
/// parallel 2 MB pieces (about twice as fast on slow links), never downloading the same bytes twice.
async fn fetch_header(repo: &str, file: &str, token: &str) -> Result<(Header, u64, String), String> {
    const PIECE: usize = 2 << 20;
    let url = format!("https://huggingface.co/{repo}/resolve/main/{file}");
    let c = gguf_http().clone();
    let (mut buf, total) = get_range(&c, &url, token, 0, PIECE - 1).await?;
    let mut want = PIECE * 8;
    loop {
        if let Ok(h) = parse(&buf) {
            let a = architecture(&buf).unwrap_or_default();
            return Ok((h, total, a));
        }
        if (buf.len() as u64) >= total || buf.len() >= (512 << 20) {
            return Err("Intestazione GGUF non leggibile.".into());
        }
        let end = want.min(total as usize);
        let mut tasks = Vec::new();
        let mut from = buf.len();
        while from < end {
            let to = (from + PIECE).min(end) - 1;
            let (c2, u2, t2) = (c.clone(), url.clone(), token.to_string());
            tasks.push(tokio::spawn(async move { get_range(&c2, &u2, &t2, from, to).await }));
            from = to + 1;
        }
        for t in tasks {
            let (piece, _) = t.await.map_err(|e| e.to_string())??;
            buf.extend_from_slice(&piece);
        }
        want *= 2;
    }
}

static CACHE_FILE: OnceLock<std::path::PathBuf> = OnceLock::new();
static DISK_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn disk_cache_read_locked() -> HashMap<String, Value> {
    CACHE_FILE.get().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Facts already read survive restarts: opening the sheet again is instant.
fn disk_cache() -> HashMap<String, Value> {
    let _g = DISK_LOCK.get_or_init(Default::default).lock().unwrap();
    disk_cache_read_locked()
}
fn disk_cache_put(key: &str, v: &Value) {
    if let Some(p) = CACHE_FILE.get() {
        let _g = DISK_LOCK.get_or_init(Default::default).lock().unwrap();
        let mut m = disk_cache_read_locked();
        m.insert(key.to_string(), v.clone());
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_string(&m).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, p);
        }
    }
}

static CACHE: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();

fn num(h: &Header, arch: &str, k: &str) -> Option<f64> {
    match h.meta.get(&format!("{arch}.{k}"))? {
        Value::Number(n) => n.as_f64(),
        Value::Array(a) => a.iter().filter_map(|x| x.as_f64()).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |y| y.max(x)))),
        _ => None,
    }
}

/// Architecture facts + per-tensor sizes of one model version (all its files).
async fn analyse(repo: &str, files: &[String], token: &str) -> Result<Value, String> {
    let key = format!("{repo}|{}", files.join(","));
    if let Some(v) = CACHE.get_or_init(Default::default).lock().unwrap().get(&key) {
        return Ok(v.clone());
    }
    // one download at a time: concurrent requests for the same model wait and then hit the cache
    static BUSY: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _guard = BUSY.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if let Some(v) = CACHE.get_or_init(Default::default).lock().unwrap().get(&key) {
        return Ok(v.clone());
    }
    if let Some(v) = disk_cache().get(&format!("a:{key}")).filter(|v| v.get("expertCount").is_some()) {
        CACHE.get_or_init(Default::default).lock().unwrap().insert(key, v.clone());
        return Ok(v.clone());
    }
    let mut first: Option<(Header, String)> = None;
    let mut weights = 0u64;
    let mut offload = 0u64; // tensors the launcher keeps on the CPU/SSD (Engram per-layer token embeddings)
    let mut tok_embd = 0u64; // llama.cpp always keeps the input token embeddings in RAM
    let mut experts = 0u64; // MoE expert weights (the part --n-cpu-moe can move to the CPU)
    let mut moe_layers = std::collections::HashSet::new();
    for (i, f) in files.iter().enumerate() {
        let (h, total, arch) = fetch_header(repo, f, token).await?;
        weights += total;
        let mut t: Vec<(&String, u64)> = h.tensors.iter().map(|(n, o)| (n, *o)).collect();
        t.sort_by_key(|x| x.1);
        for (j, (name, off)) in t.iter().enumerate() {
            let end = t.get(j + 1).map(|n| n.1).unwrap_or_else(|| total.saturating_sub(h.data_start));
            let sz = end.saturating_sub(*off);
            if name.contains("per_layer_token_embd") {
                offload += sz;
            } else if name.as_str() == "token_embd.weight" {
                tok_embd += sz;
            } else if name.contains("_exps.") {
                experts += sz;
                if let Some(l) = name.strip_prefix("blk.").and_then(|r| r.split('.').next()) {
                    moe_layers.insert(l.to_string());
                }
            }
        }
        if i == 0 { first = Some((h, arch)); }
    }
    let (h, arch) = first.ok_or("Nessun file.")?;
    let g = |k: &str| num(&h, &arch, k);
    let n_layer = g("block_count").unwrap_or(32.0);
    let n_head = g("attention.head_count").unwrap_or(32.0).max(1.0);
    let emb = g("embedding_length").unwrap_or(4096.0);
    let k_len = g("attention.key_length").unwrap_or(emb / n_head);
    let v_len = g("attention.value_length").unwrap_or(k_len);
    let kv_per_layer = match h.meta.get(&format!("{arch}.attention.head_count_kv")) {
        Some(Value::Array(a)) => None.or(Some(a.iter().filter_map(|x| x.as_f64()).collect::<Vec<_>>())),
        _ => None,
    };
    let kv_heads = g("attention.head_count_kv").unwrap_or(n_head);
    // Hybrid models (Qwen3-Next / Qwen4 style: linear-attention or SSM layers + a full-attention layer every few):
    // only the full-attention layers keep a KV cache that grows with the context.
    let attn_layers = if let Some(Value::Array(r)) = h.meta.get(&format!("{arch}.attention.recurrent_layers")) {
        r.iter().filter(|x| x.as_f64().unwrap_or(0.0) == 0.0).count() as f64
    } else if let Some(iv) = g("full_attention_interval").filter(|v| *v > 1.0) {
        (n_layer / iv).ceil()
    } else {
        n_layer
    };
    let kv_heads_total = match &kv_per_layer {
        Some(v) => v.iter().sum::<f64>(),
        None => kv_heads * attn_layers,
    };
    // sparse-attention indexer keys (one f16 key per attention layer and token)
    let idx_bytes = g("attention.indexer.key_length").map(|k| k * attn_layers * 2.0).unwrap_or(0.0);
    let swa_share = match arch.as_str() {
        "gemma3" => 5.0 / 6.0, "gemma3n" => 0.8, "gemma2" => 0.5, "cohere2" => 0.75, "gpt-oss" => 0.5,
        "llama4" => 0.75, "exaone4" => 0.75, "smallthinker" => 0.75, "gemma-embedding" => 5.0 / 6.0, _ => 0.0,
    };
    let window = g("attention.sliding_window").unwrap_or(0.0);
    let (mut k_el, mut v_el, mut fixed_el) = (kv_heads_total * k_len, kv_heads_total * v_len, 0.0);
    if swa_share > 0.0 && window > 0.0 {
        fixed_el = (k_el + v_el) * swa_share * (window + 1024.0); // elements kept for the local layers
        k_el *= 1.0 - swa_share;
        v_el *= 1.0 - swa_share;
    }
    let expert_count = g("expert_count").unwrap_or(0.0);
    let expert_used = g("expert_used_count").unwrap_or(0.0);
    let gib = 1024f64.powi(3);
    let out = json!({
        "arch": arch, "layers": n_layer, "kElems": k_el, "vElems": v_el, "fixedElems": fixed_el,
        "trainCtx": g("context_length").unwrap_or(32768.0),
        "weightsGiB": weights as f64 / gib, "cpuGiB": offload as f64 / gib, "tokEmbdGiB": tok_embd as f64 / gib,
        "expertsGiB": experts as f64 / gib, "moeLayers": moe_layers.len(), "attnLayers": attn_layers, "idxBytes": idx_bytes,
        "expertCount": expert_count, "expertUsed": expert_used,
    });
    disk_cache_put(&format!("a:{key}"), &out);
    CACHE.get_or_init(Default::default).lock().unwrap().insert(key, out.clone());
    Ok(out)
}

/// Built-in LLMs: GGUF repo + the file the launcher picks by itself for a GPU (same tiers as remote_start.py).
fn builtin_repo(model_id: &str) -> Option<&'static str> {
    Some(match model_id {
        "qwen4" => "unsloth/Qwen4-35B-A3B-GGUF",
        _ => return None,
    })
}

fn builtin_default_file(model_id: &str, vram_mb: u64) -> &'static str {
    let t = if vram_mb >= 70000 { 3 } else if vram_mb >= 38000 { 2 } else if vram_mb >= 20000 { 1 } else { 0 };
    match model_id {
        "qwen4" => ["UD-IQ2_XS/", "UD-Q3_K_XL/", "UD-Q4_K_XL/", "UD-Q8_K_XL/"][t],
        _ => "",
    }
}

/// First (largest) configuration the launcher tries for a built-in model on that GPU: context, cache K, cache V.
fn builtin_auto(model_id: &str, vram_mb: u64) -> Option<(u64, &'static str, &'static str)> {
    let t = if vram_mb >= 70000 { 3 } else if vram_mb >= 38000 { 2 } else if vram_mb >= 20000 { 1 } else { 0 };
    let table: [(u64, &str, &str); 4] = match model_id {
        "qwen4" => [(131072, "q8_0", "q4_0"), (196608, "q8_0", "q4_0"), (524288, "q8_0", "q8_0"), (524288, "q8_0", "q8_0")],
        _ => return None,
    };
    Some(table[t])
}

/// Models whose launcher keeps the Engram per-layer embeddings off the GPU.
fn has_engram_offload(model_id: &str) -> bool {
    model_id == "qwen4"
}

static QUANTS: OnceLock<Mutex<HashMap<String, Vec<hub::Quant>>>> = OnceLock::new();

/// Repos often ship a tiny draft model next to the real one (speculative decoding): not a version of the model.
fn real_versions(q: Vec<hub::Quant>) -> Vec<hub::Quant> {
    let max = q.iter().map(|x| x.size).max().unwrap_or(0);
    q.into_iter().filter(|x| x.size * 8 >= max).collect()
}

async fn quants_for(model_id: &str, token: &str) -> Result<(String, Vec<hub::Quant>, bool), String> {
    let (r, q, b) = quants_for_raw(model_id, token).await?;
    Ok((r, real_versions(q), b))
}

async fn quants_for_raw(model_id: &str, token: &str) -> Result<(String, Vec<hub::Quant>, bool), String> {
    if let Some(m) = hub::custom_spec(model_id) {
        return Ok((m.repo, m.quants, false));
    }
    let repo = builtin_repo(model_id).ok_or("Impostazioni non disponibili per questo modello.")?;
    if let Some(q) = QUANTS.get_or_init(Default::default).lock().unwrap().get(repo) {
        return Ok((repo.to_string(), q.clone(), true));
    }
    if let Some(q) = disk_cache().get(&format!("q:{repo}")).and_then(|v| serde_json::from_value::<Vec<hub::Quant>>(v.clone()).ok()) {
        QUANTS.get_or_init(Default::default).lock().unwrap().insert(repo.to_string(), q.clone());
        return Ok((repo.to_string(), q, true));
    }
    static BUSY_Q: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _guard = BUSY_Q.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if let Some(q) = QUANTS.get_or_init(Default::default).lock().unwrap().get(repo) {
        return Ok((repo.to_string(), q.clone(), true));
    }
    let (_, quants, _) = hub::inspect(repo, token).await?;
    disk_cache_put(&format!("q:{repo}"), &json!(quants));
    QUANTS.get_or_init(Default::default).lock().unwrap().insert(repo.to_string(), quants.clone());
    Ok((repo.to_string(), quants, true))
}

/// The versions (quantizations) of a model, biggest first: name, size, files.
#[tauri::command]
pub async fn model_quants(model_id: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let _ = CACHE_FILE.set(ctrl.data_dir.join("gguf_cache.json"));
    let token = ctrl.auth.get_hf_token().await;
    let (_, mut q, builtin) = quants_for(&model_id, &token).await?;
    q.sort_by(|a, b| b.size.cmp(&a.size));
    Ok(json!({ "builtin": builtin, "quants": q }))
}

/// VRAM facts for `model_id` on a GPU with `vram_mb`. `quant` forces a version; otherwise the one the launcher
/// would pick for that GPU.
#[tauri::command]
pub async fn model_arch(model_id: String, vram_mb: u64, quant: Option<String>, use_ram: Option<bool>, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let _ = CACHE_FILE.set(ctrl.data_dir.join("gguf_cache.json"));
    let token = ctrl.auth.get_hf_token().await;
    let (repo, quants, builtin) = quants_for(&model_id, &token).await?;
    let wanted = quant.filter(|q| !q.is_empty());
    let q = match &wanted {
        Some(n) => quants.iter().find(|x| &x.name == n),
        None if builtin => {
            let pat = builtin_default_file(&model_id, vram_mb);
            quants.iter().find(|x| x.files.iter().any(|f| f.contains(pat)))
        }
        None if use_ram.unwrap_or(false) => {
            // "use the RAM too": the biggest version that fits GPU + machine RAM (host RAM of that GPU's VM)
            let vram = vram_mb as f64 / 1024.0;
            let gpu = hub::GPUS.iter().min_by(|x, y| (x.1 - vram).abs().total_cmp(&(y.1 - vram).abs())).map(|g| g.0).unwrap_or("T4");
            hub::pick_quant_ram(&quants, vram, hub::host_ram_gib(gpu))
        }
        None => hub::pick_quant(&quants, vram_mb as f64 / 1024.0),
    }
    .or_else(|| quants.iter().min_by_key(|q| q.size))
    .ok_or("Nessuna versione disponibile.")?
    .clone();
    // The structure is the same in every version: read ONE header (smallest version, cached on disk) and scale the
    // weight figures to the requested version from its file size.
    let reference = if builtin {
        let pat = builtin_default_file(&model_id, 15360);
        quants.iter().find(|x| x.files.iter().any(|f| f.contains(pat)))
    } else {
        hub::pick_quant(&quants, 15.0)
    }
    .or_else(|| quants.iter().filter(|x| x.size > 0).min_by_key(|x| x.size))
    .unwrap_or(&q)
    .clone();
    let mut v = analyse(&repo, &reference.files, &token).await?;
    let gib = 1024f64.powi(3);
    let cpu = v["cpuGiB"].as_f64().unwrap_or(0.0);
    let ref_w = v["weightsGiB"].as_f64().unwrap_or(reference.size as f64 / gib);
    let q_w = q.size as f64 / gib;
    let scale = if ref_w - cpu > 0.01 { ((q_w - cpu) / (ref_w - cpu)).max(0.05) } else { 1.0 };
    v["weightsGiB"] = json!(q_w);
    for k in ["expertsGiB", "tokEmbdGiB"] {
        let x = v[k].as_f64().unwrap_or(0.0);
        v[k] = json!(x * scale);
    }
    if !has_engram_offload(&model_id) {
        v["cpuGiB"] = json!(0.0); // the Engram offload is only set up by the built-in Qwen4 launchers
    }
    v["files"] = json!(q.files);
    if let Some((c, k, vv)) = builtin_auto(&model_id, vram_mb) {
        v["autoCtx"] = json!(c);
        v["autoK"] = json!(k);
        v["autoV"] = json!(vv);
    }
    v["engram"] = json!(has_engram_offload(&model_id));
    v["version"] = json!(q.name);
    v["builtin"] = json!(builtin);
    // Hardware-aware speed & fit estimate (inspired by llmfit / gguf-parser-go / quantprobe, MIT)
    let fit_info = estimate_speed_and_fit(&v, vram_mb);
    v["estTps"] = json!(fit_info.est_tps);
    v["gpuPct"] = json!(fit_info.gpu_pct);
    v["fitTier"] = json!(fit_info.tier);
    v["fitLabel"] = json!(fit_info.label);
    v["activeGiB"] = json!(fit_info.active_gib);
    Ok(v)
}

pub struct FitEstimate {
    pub est_tps: f64,
    pub gpu_pct: u32,
    pub tier: &'static str,
    pub label: &'static str,
    pub active_gib: f64,
}

/// Estimates decode speed (tok/s) and VRAM fit for a GGUF model on a Colab GPU (MIT-inspired by
/// `llmfit`, `gguf-parser-go` and `quantprobe`): accounts for GPU memory bandwidth, MoE active
/// parameters per token, and CPU/RAM offload bottleneck when weights exceed available VRAM.
pub fn estimate_speed_and_fit(arch: &Value, vram_mb: u64) -> FitEstimate {
    let vram_gib = (vram_mb as f64) / 1024.0;
    let total_w = arch["weightsGiB"].as_f64().unwrap_or(0.0).max(0.1);
    let cpu_engram = arch["cpuGiB"].as_f64().unwrap_or(0.0);
    let experts = arch["expertsGiB"].as_f64().unwrap_or(0.0);
    let exp_n = arch["expertCount"].as_f64().unwrap_or(0.0);
    let exp_k = arch["expertUsed"].as_f64().unwrap_or(0.0);
    let gpu_need = (total_w - cpu_engram).max(0.1);

    // Active weights touched per generated token (MoE touches only expert_used / expert_count of experts)
    let active_gib = if experts > 0.05 && exp_n > 1.0 && exp_k > 0.0 {
        let non_exp = (gpu_need - experts).max(0.2);
        non_exp + experts * (exp_k / exp_n).clamp(0.04, 1.0)
    } else if experts > 0.05 {
        // Fallback when expert counts are missing in cached header: typical 10-15% MoE active share
        let non_exp = (gpu_need - experts).max(0.2);
        non_exp + experts * 0.14
    } else {
        gpu_need
    };

    // Effective memory bandwidth of Colab GPUs (conservative ~75% of theoretical peak for real llama.cpp decode)
    let gpu_bw_gbs: f64 = if vram_mb >= 90_000 {
        1350.0 // G4 (96 GB)
    } else if vram_mb >= 70_000 {
        2200.0 // H100 (80 GB)
    } else if vram_mb >= 38_000 {
        1150.0 // A100 (40 GB)
    } else if vram_mb >= 20_000 {
        240.0 // L4 (24 GB)
    } else {
        220.0 // T4 (16 GB)
    };
    let cpu_bw_gbs = 32.0; // Colab host DDR4/DDR5 effective single-socket decode bandwidth

    let usable_vram = (vram_gib - 1.4 - 0.05 * gpu_need).max(1.0);
    let gpu_share = (usable_vram / gpu_need).clamp(0.0, 1.0);
    let gpu_pct = (gpu_share * 100.0).round() as u32;

    // Time per token = active bytes on GPU / GPU_BW + active bytes offloaded to RAM / CPU_BW
    let active_gpu = active_gib * gpu_share;
    let active_cpu = active_gib * (1.0 - gpu_share);
    let sec_per_tok = (active_gpu / gpu_bw_gbs) + (active_cpu / cpu_bw_gbs) + 0.002;
    let est_tps = ((1.0 / sec_per_tok).clamp(1.0, 280.0) * 10.0).round() / 10.0;

    let headroom = usable_vram - gpu_need;
    let (tier, label) = if gpu_share < 0.99 {
        ("cpu", "Offload CPU")
    } else if headroom >= 4.0 && est_tps >= 25.0 {
        ("great", "Ottimo")
    } else if headroom >= 1.5 {
        ("good", "Buono")
    } else {
        ("tight", "Stretto")
    };

    FitEstimate {
        est_tps,
        gpu_pct,
        tier,
        label,
        active_gib: (active_gib * 10.0).round() / 10.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_and_fit_estimates_moe_and_offload() {
        // MoE model (Qwen4-35B-A3B-like): 18 GiB total, 14 GiB experts (8 of 128 active)
        let moe = json!({
            "weightsGiB": 18.0, "cpuGiB": 0.0, "expertsGiB": 14.0,
            "expertCount": 128.0, "expertUsed": 8.0
        });
        let l4 = estimate_speed_and_fit(&moe, 23_034);
        let t4 = estimate_speed_and_fit(&moe, 15_360);
        let a100 = estimate_speed_and_fit(&moe, 40_960);
        assert_eq!(l4.gpu_pct, 100);
        assert!(l4.est_tps > 25.0, "L4 MoE should be fast: {}", l4.est_tps);
        assert!(t4.gpu_pct < 100 && t4.tier == "cpu", "T4 should detect CPU offload");
        assert!(a100.est_tps > l4.est_tps, "A100 faster than L4");
        assert_eq!(a100.tier, "great");
    }

    #[tokio::test]
    #[ignore = "network"]
    async fn auto_fits_everywhere() {
        let tok = std::fs::read_to_string(format!("{}/.cache/huggingface/token", std::env::var("HOME").unwrap())).unwrap_or_default();
        let tok = tok.trim();
        let _ = CACHE_FILE.set(std::path::PathBuf::from(format!("{}/.local/share/com.colabaiserver.rust/gguf_cache.json", std::env::var("HOME").unwrap())));
        let gib = 1024f64.powi(3);
        for id in ["qwen4"] {
            let (repo, quants, _) = quants_for(id, tok).await.unwrap();
            let refq = quants.iter().find(|x| x.files.iter().any(|f| f.contains(builtin_default_file(id, 15360)))).unwrap();
            let a = analyse(&repo, &refq.files, tok).await.unwrap();
            for (g, vram) in [("T4", 15.0f64), ("L4", 22.49), ("A100", 40.0), ("H100", 80.0), ("G4", 96.0)] {
                let mb = (vram * 1024.0) as u64;
                let q = quants.iter().find(|x| x.files.iter().any(|f| f.contains(builtin_default_file(id, mb)))).unwrap();
                let (ctx, k, v) = builtin_auto(id, mb).unwrap();
                let cpu = if has_engram_offload(id) { a["cpuGiB"].as_f64().unwrap() } else { 0.0 };
                let refw = a["weightsGiB"].as_f64().unwrap();
                let scale = (q.size as f64 / gib - cpu) / (refw - cpu);
                let w = q.size as f64 / gib - cpu - a["tokEmbdGiB"].as_f64().unwrap() * scale;
                let b = |t: &str| match t { "f16" => 2.0, "q8_0" => 1.0625, _ => 0.5625 };
                let per = (a["kElems"].as_f64().unwrap() * b(k) + a["vElems"].as_f64().unwrap() * b(v) + a["idxBytes"].as_f64().unwrap()) / gib;
                let mm = if vram >= 30.0 { 0.9 } else { 0.0 };
                let sys = 1.0 + 0.06 * w + mm;
                let used = w + sys + ctx as f64 * per;
                let fit = ((vram - w - sys) / per) as i64;
                println!("{id:12} {g:5} {:14} w={w:5.1} ctx={ctx:7} used={used:5.1}/{vram} {} fitctx={fit}", q.name, if used <= vram { "OK" } else { "NO" });
            }
        }
    }

    #[tokio::test]
    #[ignore = "network"]
    async fn auto_for_hub_models() {
        let tok = std::fs::read_to_string(format!("{}/.cache/huggingface/token", std::env::var("HOME").unwrap())).unwrap_or_default();
        let tok = tok.trim();
        let gib = 1024f64.powi(3);
        for repo in ["unsloth/gemma-3-27b-it-GGUF", "unsloth/Llama-3.1-8B-Instruct-GGUF", "unsloth/gpt-oss-20b-GGUF", "unsloth/Qwen3-30B-A3B-GGUF"] {
            let quants = match hub::inspect(repo, tok).await { Ok((_, q, _)) => real_versions(q), Err(e) => { println!("{repo}: {e}"); continue } };
            let reference = hub::pick_quant(&quants, 15.0).or_else(|| quants.iter().min_by_key(|x| x.size)).unwrap().clone();
            let t0 = std::time::Instant::now();
            let a = match analyse(repo, &reference.files, tok).await { Ok(a) => a, Err(e) => { println!("{repo}: {e}"); continue } };
            println!("{repo}: arch={} attn={} k={} v={} fixed={} train={} ({:?})", a["arch"], a["attnLayers"], a["kElems"], a["vElems"], a["fixedElems"], a["trainCtx"], t0.elapsed());
            for (g, vram) in [("T4", 15.0f64), ("L4", 22.49), ("A100", 40.0)] {
                let Some(q) = hub::pick_quant(&quants, vram) else { println!("   {g}: nessuna versione entra"); continue };
                let w = q.size as f64 / gib;
                let per = (a["kElems"].as_f64().unwrap() + a["vElems"].as_f64().unwrap()) * 1.0625 / gib;
                let sys = 1.0 + 0.06 * w + a["fixedElems"].as_f64().unwrap() * 1.0625 / gib;
                let fit = ((vram - w - sys) / per) as i64;
                let cap = (a["trainCtx"].as_f64().unwrap() as i64).min(if vram >= 70.0 { 524288 } else { 262144 });
                println!("   {g}: {} {:.1} GB -> contesto auto {}", q.name, w, fit.min(cap));
            }
        }
    }
}
