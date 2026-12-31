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
        let end = self.p.checked_add(n).ok_or(())?;
        if end > self.b.len() {
            return Err(());
        }
        let s = &self.b[self.p..end];
        self.p = end;
        Ok(s)
    }
    fn u32(&mut self) -> R<u32> { Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn u64(&mut self) -> R<u64> { Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap())) }
    fn string(&mut self) -> R<String> {
        let n = usize::try_from(self.u64()?).map_err(|_| ())?;
        if n > 1 << 26 { return Err(()); }
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    /// Reads one value of GGUF type `t`; numbers come back as f64, everything else is skipped (Null).
    fn value(&mut self, t: u32, depth: u8) -> R<Value> {
        if depth > 8 { return Err(()); }
        Ok(match t {
            0 | 1 | 7 => json!(self.take(1)?[0]),
            2 | 3 => { self.take(2)?; Value::Null }
            4 => json!(self.u32()?),
            5 => json!(i32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            6 => json!(f32::from_le_bytes(self.take(4)?.try_into().unwrap())),
            8 => { self.string()?; Value::Null }
            9 => {
                let et = self.u32()?;
                let n = usize::try_from(self.u64()?).map_err(|_| ())?;
                if n > self.b.len().saturating_sub(self.p) { return Err(()); }
                let mut out = Vec::new();
                for _ in 0..n {
                    let v = self.value(et, depth + 1)?;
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
    let n_t = usize::try_from(r.u64()?).map_err(|_| ())?;
    let n_kv = usize::try_from(r.u64()?).map_err(|_| ())?;
    let max_entries = b.len() / 8;
    if n_kv > max_entries || n_t > max_entries { return Err(()); }
    let mut meta = HashMap::new();
    for _ in 0..n_kv {
        let k = r.string()?;
        let t = r.u32()?;
        // of the texts, only the ones kv_shape needs (same list as read_gguf_meta in remote_start.py)
        let v = if t == 8 && (k.ends_with(".layer_pattern") || k.ends_with(".recurrent_kv_cache_mode")) { json!(r.string()?) } else { r.value(t, 0)? };
        meta.insert(k, v);
    }
    let cap = n_t.min(b.len().saturating_sub(r.p) / 16);
    let mut tensors = Vec::with_capacity(cap);
    for _ in 0..n_t {
        let name = r.string()?;
        let nd = r.u32()? as usize;
        if nd > 16 { return Err(()); }
        for _ in 0..nd { r.u64()?; }
        r.u32()?;
        let off = r.u64()?;
        tensors.push((name, off));
    }
    let align = meta.get("general.alignment").and_then(|v| v.as_u64()).unwrap_or(32).max(1);
    let data_start = (r.p as u64).div_ceil(align) * align;
    Ok(Header { meta, tensors, data_start })
}

/// The architecture name needs the string value, so it is read with a tiny dedicated pass.
fn architecture(b: &[u8]) -> Option<String> {
    let mut r = Rd { b, p: 0 };
    r.take(4).ok()?;
    r.u32().ok()?;
    let _n_t = r.u64().ok()?;
    let n_kv = usize::try_from(r.u64().ok()?).ok()?;
    if n_kv > b.len() / 8 { return None; }
    for _ in 0..n_kv {
        let k = r.string().ok()?;
        let t = r.u32().ok()?;
        if t == 8 {
            let s = r.string().ok()?;
            if k == "general.architecture" { return Some(s); }
        } else {
            r.value(t, 0).ok()?;
        }
    }
    None
}

async fn get_range(c: &reqwest::Client, url: &str, token: &str, from: usize, to: usize) -> Result<(Vec<u8>, u64), String> {
    use futures_util::StreamExt;
    let mut req = c.get(url).header("Range", format!("bytes={from}-{to}"));
    if !token.is_empty() { req = req.bearer_auth(token); }
    let resp = req.send().await.map_err(|_| "Hugging Face non raggiungibile.".to_string())?;
    if !resp.status().is_success() { return Err(format!("Intestazione non leggibile (HTTP {}).", resp.status().as_u16())); }
    let status_code = resp.status().as_u16();
    let cl = resp.content_length();
    let hdr_total = resp.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit('/').next()).and_then(|v| v.parse::<u64>().ok());
    let limit = to.saturating_sub(from).saturating_add(1).max(65_536);
    let mut out = Vec::with_capacity(limit.min(2 << 20));
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| "Connessione lenta: lettura del modello interrotta, riprova.".to_string())?;
        let need = limit.saturating_sub(out.len());
        if need == 0 { break; }
        let take = chunk.len().min(need);
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= limit { break; }
    }
    let total = hdr_total
        .or_else(|| cl.map(|len| if status_code == 200 { len } else { from as u64 + len }))
        .unwrap_or(if from == 0 && status_code == 200 { out.len() as u64 } else { 0 });
    Ok((out, total))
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

/// What `analyse` found, in gguf_cache.json. Another name when the sums change: "a:" counted the indexer of
/// NemoChonk on every layer, twice the cache it needs.
const FACTS: &str = "a2:";

/// Facts already read survive restarts: opening the sheet again is instant.
fn disk_cache() -> HashMap<String, Value> {
    let _g = DISK_LOCK.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    disk_cache_read_locked()
}
fn disk_cache_put(key: &str, v: &Value) {
    if let Some(p) = CACHE_FILE.get() {
        let _g = DISK_LOCK.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
        let mut m = disk_cache_read_locked();
        m.retain(|k, _| !k.starts_with("a:"));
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

/// What the conversation cache of a model needs: elements per token of context (K and V of the layers that see all
/// of it) and of the layers that only see a window (`swa`, elements per cell of that window).
#[derive(Debug, Default, Clone, PartialEq)]
struct KvShape {
    k: f64,
    v: f64,
    swa: f64,
    window: f64,
    attn_layers: f64,
}

/// Every how many layers one sees the whole context, for the architectures whose file does not say it
/// (llama.cpp b13045, load_swa_pattern in src/models). Same table as remote_start.py.
const SWA_EVERY: &[(&str, usize)] = &[
    ("afmoe", 4), ("cohere2", 4), ("cohere2moe", 4), ("ergo", 4), ("exaone-moe", 4), ("exaone4", 4), ("gemma-embedding", 6),
    ("gemma-embedding2", 6), ("gemma2", 2), ("gemma3", 6), ("gemma3n", 5), ("gpt-oss", 2), ("laguna", 4), ("limite", 4), ("llama4", 4),
    ("mellum", 4), ("muse-glimmer", 4), ("olmo2", 4), ("plamo3", 8), ("quark", 4), ("ricursive", 5), ("smallthinker", 4),
];

/// Architectures where the full layer opens each group instead of closing it.
const SWA_DENSE_FIRST: &[&str] = &["cohere2moe", "laguna", "smallthinker"];

/// Layer by layer, as llama.cpp allocates it: layers without attention or that reuse another layer's cache need
/// nothing, sliding-window layers only the window, looped layers one cache per pass. Same rule as `kv_shape` in
/// remote_start.py (tests/test_auto_config.py checks both on the same models).
fn kv_shape(meta: &HashMap<String, Value>, arch: &str) -> KvShape {
    let raw = |k: &str| meta.get(&format!("{arch}.{k}"));
    let max = |k: &str| match raw(k)? {
        Value::Number(n) => n.as_f64(),
        Value::Array(a) => a.iter().filter_map(|x| x.as_f64()).reduce(f64::max),
        _ => None,
    };
    let list = |k: &str| raw(k).and_then(|v| v.as_array()).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect::<Vec<_>>());
    let n = max("block_count").unwrap_or(32.0) as usize;
    let heads = max("attention.head_count").unwrap_or(32.0).max(1.0);
    let k_len = max("attention.key_length").filter(|x| *x > 0.0).unwrap_or(max("embedding_length").unwrap_or(4096.0) / heads);
    let v_len = max("attention.value_length").filter(|x| *x > 0.0).unwrap_or(k_len);
    let swa_len = max("attention.key_length_swa").unwrap_or(k_len) + max("attention.value_length_swa").unwrap_or(v_len);
    // hybrid models: only some layers have attention
    let recurrent = list("attention.recurrent_layers");
    let every = max("full_attention_interval").filter(|x| *x > 1.0).map(|x| x as usize);
    let marks = raw("layer_pattern").and_then(|v| v.as_str()); // Dory 2.0: one letter per layer, "*" = attention
    let attention = |i: usize| match (&recurrent, every) {
        _ if marks.is_some() => marks.and_then(|m| m.as_bytes().get(i)) == Some(&b'*'),
        (Some(r), _) => r.get(i).is_some_and(|x| *x == 0.0),
        (None, Some(e)) => (i + 1).is_multiple_of(e) || (i + 1 == n && !n.is_multiple_of(e)),
        _ => true,
    };
    let kv_heads = list("attention.head_count_kv");
    let one = max("attention.head_count_kv").unwrap_or(heads);
    let heads_of = |i: usize| match &kv_heads {
        Some(l) => l.get(i).copied().unwrap_or(0.0),
        None => if attention(i) { one } else { 0.0 },
    };
    let own = match arch {
        "gemma3n" => 20, // the other layers read the cache of these
        _ => n.saturating_sub(max("attention.shared_kv_layers").unwrap_or(0.0) as usize),
    };
    let window = max("attention.sliding_window").unwrap_or(match arch { "gemma2" => 4096.0, "llama4" => 8192.0, _ => 0.0 });
    let pattern = list("attention.sliding_window_pattern");
    let period = max("attention.sliding_window_pattern").map(|x| x as usize).or_else(|| SWA_EVERY.iter().find(|a| a.0 == arch).map(|a| a.1)).unwrap_or(1);
    let local = |i: usize| window > 0.0 && arch != "phi3" && match &pattern {
        Some(p) => p.get(i).is_some_and(|x| *x != 0.0),
        None => period > 1 && i % period != if SWA_DENSE_FIRST.contains(&arch) { 0 } else { period - 1 },
    };
    // a looped part of the network is run more times, each with its own cache
    let (mut from, mut to, mut passes) = (max("loop.start").unwrap_or(0.0) as usize, max("loop.end").unwrap_or(0.0) as usize, max("loop.count").unwrap_or(1.0).max(1.0));
    if let Some(n) = max("num_loops") {
        from = max("input_layer_count").unwrap_or(0.0) as usize;
        to = from + max("recurrent_layer_count").unwrap_or(0.0) as usize;
        passes = if raw("recurrent_kv_cache_mode").and_then(|v| v.as_str()) == Some("last_loop") { 1.0 } else { n };
    }
    let mut out = KvShape { window, attn_layers: (0..n).filter(|i| heads_of(*i) > 0.0).count() as f64, ..Default::default() };
    for i in 0..n.min(own) {
        let h = heads_of(i) * if (from..to).contains(&i) { passes } else { 1.0 };
        if local(i) {
            out.swa += h * swa_len;
        } else {
            out.k += h * k_len;
            out.v += h * v_len;
        }
    }
    out
}

/// Conversations at the same time on a GPU: same tiers as `parallel_slots_for` in remote_start.py.
fn slots_for(vram_mb: u64) -> f64 {
    if vram_mb < 20_000 { 2.0 } else if vram_mb < 30_000 { 3.0 } else { 4.0 }
}

/// Elements the window layers keep: llama.cpp gives each conversation its window, plus one batch.
fn window_elems(v: &Value, vram_mb: u64) -> f64 {
    let w = v["window"].as_f64().unwrap_or(0.0);
    v["swaElems"].as_f64().unwrap_or(0.0) * ((w * slots_for(vram_mb) + 512.0) / 256.0).ceil() * 256.0
}

/// Architecture facts + per-tensor sizes of one model version (all its files).
async fn analyse(repo: &str, files: &[String], token: &str) -> Result<Value, String> {
    let key = format!("{repo}|{}", files.join(","));
    if let Some(v) = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(v.clone());
    }
    // one download at a time: concurrent requests for the same model wait and then hit the cache
    static BUSY: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _guard = BUSY.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if let Some(v) = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(v.clone());
    }
    if let Some(v) = disk_cache().get(&format!("{FACTS}{key}")).filter(|v| v.get("tensorCount").is_some() && v.get("loops").is_some()) {
        CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(key, v.clone());
        return Ok(v.clone());
    }
    let mut first: Option<(Header, String)> = None;
    let mut weights = 0u64;
    let mut offload = 0u64; // tensors the launcher keeps on the CPU/SSD (Engram per-layer token embeddings)
    let mut tok_embd = 0u64; // llama.cpp always keeps the input token embeddings in RAM
    let mut experts = 0u64; // MoE expert weights (the part --n-cpu-moe can move to the CPU)
    let mut moe_layers = std::collections::HashSet::new();
    let mut tensor_count = 0usize;
    for (i, f) in files.iter().enumerate() {
        let (h, total, arch) = fetch_header(repo, f, token).await?;
        weights += total;
        tensor_count += h.tensors.len();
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
    let kv = kv_shape(&h.meta, &arch);
    // models that repeat their middle part: how many times, the most allowed, and the cache of one repetition
    let loops = g("num_loops").unwrap_or(0.0);
    let one_less = |n: f64| {
        let mut m = h.meta.clone();
        m.insert(format!("{arch}.num_loops"), json!(n));
        let s = kv_shape(&m, &arch);
        s.k + s.v
    };
    let loop_elems = if loops > 0.0 { one_less(2.0) - one_less(1.0) } else { 0.0 };
    // sparse-attention indexer keys (one f16 key per attention layer and token)
    let idx_bytes = g("attention.indexer.key_length").map(|k| k * kv.attn_layers * 2.0).unwrap_or(0.0);
    let expert_count = g("expert_count").unwrap_or(0.0);
    let expert_used = g("expert_used_count").unwrap_or(0.0);
    let gib = 1024f64.powi(3);
    let out = json!({
        "arch": arch, "layers": n_layer, "kElems": kv.k, "vElems": kv.v, "swaElems": kv.swa, "window": kv.window,
        "trainCtx": g("context_length").unwrap_or(32768.0),
        "weightsGiB": weights as f64 / gib, "cpuGiB": offload as f64 / gib, "tokEmbdGiB": tok_embd as f64 / gib,
        "expertsGiB": experts as f64 / gib, "moeLayers": moe_layers.len(), "attnLayers": kv.attn_layers, "idxBytes": idx_bytes,
        "loops": loops, "maxLoops": g("loop_conditioning.max_loops").unwrap_or(loops), "loopElems": loop_elems,
        "expertCount": expert_count, "expertUsed": expert_used, "tensorCount": tensor_count,
    });
    disk_cache_put(&format!("{FACTS}{key}"), &out);
    CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(key, out.clone());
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
    if let Some(q) = QUANTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).get(repo) {
        return Ok((repo.to_string(), q.clone(), true));
    }
    if let Some(q) = disk_cache().get(&format!("q:{repo}")).and_then(|v| serde_json::from_value::<Vec<hub::Quant>>(v.clone()).ok()) {
        QUANTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(repo.to_string(), q.clone());
        return Ok((repo.to_string(), q, true));
    }
    static BUSY_Q: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    let _guard = BUSY_Q.get_or_init(|| tokio::sync::Mutex::new(())).lock().await;
    if let Some(q) = QUANTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).get(repo) {
        return Ok((repo.to_string(), q.clone(), true));
    }
    let (_, quants, _) = hub::inspect(repo, token).await?;
    disk_cache_put(&format!("q:{repo}"), &json!(quants));
    QUANTS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()).insert(repo.to_string(), quants.clone());
    Ok((repo.to_string(), quants, true))
}

/// The versions (quantizations) of a model, biggest first: name, size, files.
#[tauri::command]
pub async fn model_quants(model_id: String, ctrl: State<'_, Arc<AppController>>) -> Result<Value, String> {
    let _ = CACHE_FILE.set(ctrl.data_dir.join("gguf_cache.json"));
    crate::engines::refresh(&ctrl.data_dir).await;
    let token = ctrl.auth.get_hf_token().await;
    let (_, mut q, builtin) = quants_for(&model_id, &token).await?;
    q.sort_by_key(|x| std::cmp::Reverse(x.size));
    Ok(json!({ "builtin": builtin, "quants": q }))
}

/// VRAM facts for `model_id` on a GPU with `vram_mb`. `quant` forces a version; otherwise the one the launcher
/// would pick for that GPU.
/// Engram (Qwen4's per-layer token embeddings, `per_layer_token_embd`): llama.cpp keeps it in the machine RAM
/// (`-ot per_layer_token_embd=CPU`), so it does not count on the GPU. Measured on one version (`reference`),
/// estimated for the others: it does not grow as fast as the file (measured on Qwen4-35B-A3B Uncensored:
/// 10.7 GB in IQ2_XXS and IQ3_S, 13.1 in Q4_K_M, 20.3 in Q6_K), so the estimate stays on the low side
/// (more on the GPU than real, never an out-of-memory).
pub fn engram_estimates(quants: &[hub::Quant], reference: &hub::Quant, ref_engram_gib: f64) -> HashMap<String, f64> {
    let gib = 1024f64.powi(3);
    let ref_size = reference.size.max(1) as f64 / gib;
    let frac = (ref_engram_gib / ref_size).min(0.9) * 0.72;
    quants
        .iter()
        .map(|q| {
            let size = q.size as f64 / gib;
            let e = if q.name == reference.name {
                ref_engram_gib
            } else if size <= ref_size {
                ref_engram_gib * size / ref_size
            } else {
                ref_engram_gib.max(size * frac)
            };
            (q.name.clone(), e.min(size * 0.9))
        })
        .collect()
}

/// The versions with what stays on the GPU: file size minus the Engram that goes to the RAM.
pub fn engram_less(quants: &[hub::Quant], engram: &HashMap<String, f64>) -> Vec<hub::Quant> {
    let gib = 1024f64.powi(3);
    quants
        .iter()
        .map(|q| hub::Quant { size: q.size.saturating_sub((engram.get(&q.name).copied().unwrap_or(0.0) * gib) as u64), ..q.clone() })
        .collect()
}

/// What the start needs to know about a downloaded model on `gpu`: the engine of "Automatico" and the Engram of
/// each version (empty when the model has none). None for the built-in models or when the model can't be read.
pub struct StartFacts {
    pub auto_engine: &'static str,
    pub arch: String,
    pub engram: HashMap<String, f64>,
    pub gpu_quants: Vec<hub::Quant>,
}

pub async fn start_facts(data_dir: &std::path::Path, model_id: &str, gpu: &str, token: &str) -> Option<StartFacts> {
    let _ = CACHE_FILE.set(data_dir.join("gguf_cache.json"));
    crate::engines::refresh(data_dir).await;
    let (repo, quants, builtin) = quants_for(model_id, token).await.ok()?;
    if builtin {
        return None;
    }
    let reference = hub::pick_quant(&quants, 15.0).or_else(|| quants.iter().filter(|x| x.size > 0).min_by_key(|x| x.size))?.clone();
    let v = analyse(&repo, &reference.files, token).await.ok()?;
    let moe = v["expertCount"].as_f64().unwrap_or(0.0) > 0.0 && v["moeLayers"].as_u64().unwrap_or(0) > 0;
    let cpu = v["cpuGiB"].as_f64().unwrap_or(0.0);
    let engram = if cpu > 0.05 { engram_estimates(&quants, &reference, cpu) } else { HashMap::new() };
    let gpu_quants = engram_less(&quants, &engram);
    let vram = hub::GPUS.iter().find(|g| g.0.eq_ignore_ascii_case(gpu)).map(|g| g.1).unwrap_or(15.0);
    let arch = v["arch"].as_str().unwrap_or("").to_string();
    let auto_engine = hub::auto_engine(&quants, &gpu_quants, vram, hub::host_ram_gib(gpu), moe, &arch);
    Some(StartFacts { auto_engine, arch, engram, gpu_quants })
}

/// The engine "Automatico" uses at the start of a downloaded model on `gpu` ("gpu" | "ram" | "freetoken"; None for
/// the built-in models, which keep their tuned start, or when the model can't be read).
pub async fn auto_engine_for(data_dir: &std::path::Path, model_id: &str, gpu: &str, token: &str) -> Option<&'static str> {
    start_facts(data_dir, model_id, gpu, token).await.map(|f| f.auto_engine)
}

#[tauri::command]
pub async fn model_arch(
    model_id: String,
    vram_mb: u64,
    quant: Option<String>,
    use_ram: Option<bool>,
    freetoken: Option<bool>,
    engine: Option<String>,
    ctrl: State<'_, Arc<AppController>>,
) -> Result<Value, String> {
    let _ = CACHE_FILE.set(ctrl.data_dir.join("gguf_cache.json"));
    let token = ctrl.auth.get_hf_token().await;
    // "gpu" | "ram" | "freetoken" | "strata" chosen in the settings; "" / "auto" = Automatico (older apps send the two flags)
    let asked = match engine.as_deref().unwrap_or("") {
        "gpu" => "gpu",
        "ram" => "ram",
        "freetoken" => "freetoken",
        "strata" => "strata",
        _ if freetoken.unwrap_or(false) => "freetoken",
        _ if use_ram.unwrap_or(false) => "ram",
        _ => "",
    };
    let vram = vram_mb as f64 / 1024.0;
    let gpu = hub::GPUS.iter().min_by(|x, y| (x.1 - vram).abs().total_cmp(&(y.1 - vram).abs())).map(|g| g.0).unwrap_or("T4");
    let mut tries = 0;
    let (q, mut v, reference, builtin, eng) = loop {
        let (repo, quants, builtin) = quants_for(&model_id, &token).await?;
        let wanted = quant.clone().filter(|q| !q.is_empty());
        // The structure is the same in every version: read ONE header (smallest version, cached on disk) and scale the
        // weight figures to the requested version from its file size.
        let reference = if builtin {
            let pat = builtin_default_file(&model_id, 15360);
            quants.iter().find(|x| x.files.iter().any(|f| f.contains(pat)))
        } else {
            hub::pick_quant(&quants, 15.0)
        }
        .or_else(|| quants.iter().filter(|x| x.size > 0).min_by_key(|x| x.size))
        .ok_or("Nessuna versione disponibile.")?
        .clone();
        let v = analyse(&repo, &reference.files, &token).await?;
        // Automatico: the built-in models keep their tuned start; a downloaded one gets the fastest engine that fits
        let moe = v["expertCount"].as_f64().unwrap_or(0.0) > 0.0 && v["moeLayers"].as_u64().unwrap_or(0) > 0;
        // a downloaded model with Engram gets it in RAM like the built-in Qwen4: only the rest counts on the GPU
        let ref_engram = if builtin { 0.0 } else { v["cpuGiB"].as_f64().unwrap_or(0.0) };
        let engram = if ref_engram > 0.05 { engram_estimates(&quants, &reference, ref_engram) } else { HashMap::new() };
        let gpu_quants = engram_less(&quants, &engram);
        let by_name = |x: &hub::Quant| quants.iter().find(|o| o.name == x.name);
        let eng = if !asked.is_empty() {
            asked
        } else if builtin {
            "gpu"
        } else {
            hub::auto_engine(&quants, &gpu_quants, vram, hub::host_ram_gib(gpu), moe, v["arch"].as_str().unwrap_or(""))
        };
        let q = match &wanted {
            Some(n) => quants.iter().find(|x| &x.name == n),
            None if builtin => {
                let pat = builtin_default_file(&model_id, vram_mb);
                quants.iter().find(|x| x.files.iter().any(|f| f.contains(pat)))
            }
            // FreeToken: every expert must fit the machine RAM (host RAM of that GPU's VM); none fits → llama.cpp + RAM
            None if eng == "freetoken" => hub::pick_quant_freetoken(&quants, vram, hub::host_ram_gib(gpu))
                .or_else(|| hub::pick_quant_ram(&quants, vram, hub::host_ram_gib(gpu))),
            // "GPU + RAM" and Strata: the biggest version that fits GPU + machine RAM
            None if eng == "ram" || eng == "strata" => hub::pick_quant_ram(&quants, vram, hub::host_ram_gib(gpu)),
            None => hub::pick_quant(&gpu_quants, vram).and_then(by_name),
        }
        .or_else(|| quants.iter().min_by_key(|q| q.size))
        .ok_or("Nessuna versione disponibile.")?
        .clone();
        // A version that is not a whole model (a patch, a piece of a file, partial weights): no architecture in the
        // header or far too few tensors. A downloaded model loses that version (so neither this sheet nor the start
        // picks it) and the pick is done again; saying so beats a made-up 32k context and a wrong fit estimate.
        let mut bad = incomplete_reason(&v).map(|w| (reference.name.clone(), w));
        let mut q_engram = ref_engram;
        if bad.is_none() && !builtin && q.name != reference.name {
            let vq = analyse(&repo, &q.files, &token).await?;
            bad = incomplete_reason(&vq).map(|w| (q.name.clone(), w));
            q_engram = vq["cpuGiB"].as_f64().unwrap_or(0.0);
        }
        if let Some((name, why)) = bad {
            if !builtin && wanted.is_none() && tries < 8 && hub::drop_quant(&model_id, &name) {
                tries += 1;
                continue;
            }
            return Err(format!("la versione {name} non contiene un modello completo ({why}). Scegli un'altra versione o un altro repository."));
        }
        break (q, v, reference, builtin, (eng, q_engram));
    };
    let (eng, q_engram) = eng;
    v["engine"] = json!(eng);
    // which other engines can start it: what is known of its kind, and how it went the last time with this very model
    let arch = v["arch"].as_str().unwrap_or("").to_string();
    v["freetoken"] = json!(crate::engines::said(&ctrl.data_dir, "freetoken", &model_id).or(crate::engines::freetoken_reads(&arch).then_some(true)));
    v["strata"] = json!(crate::engines::said(&ctrl.data_dir, "strata", &model_id));
    if eng == "strata" && v["arch"] == "nemochonk" {
        v["stNemo"] = json!(hub::strata_nemo(vram, hub::host_ram_gib(gpu)).map(|(name, gib)| json!({ "name": name, "gib": gib })));
    }
    v["fixedElems"] = json!(window_elems(&v, vram_mb));
    let gib = 1024f64.powi(3);
    let cpu = v["cpuGiB"].as_f64().unwrap_or(0.0);
    let engram_model = has_engram_offload(&model_id) || (!builtin && cpu > 0.05);
    let q_cpu = if builtin { cpu } else { q_engram };
    let ref_w = v["weightsGiB"].as_f64().unwrap_or(reference.size as f64 / gib);
    let q_w = q.size as f64 / gib;
    let scale = if ref_w - cpu > 0.01 { ((q_w - q_cpu) / (ref_w - cpu)).max(0.05) } else { 1.0 };
    v["weightsGiB"] = json!(q_w);
    for k in ["expertsGiB", "tokEmbdGiB"] {
        let x = v[k].as_f64().unwrap_or(0.0);
        v[k] = json!(x * scale);
    }
    // the Engram offload is set up for the built-in Qwen4 and for the downloaded models that have Engram
    v["cpuGiB"] = json!(if engram_model { q_cpu } else { 0.0 });
    v["files"] = json!(q.files);
    if let Some((c, k, vv)) = builtin_auto(&model_id, vram_mb) {
        v["autoCtx"] = json!(c);
        v["autoK"] = json!(k);
        v["autoV"] = json!(vv);
    }
    v["engram"] = json!(engram_model);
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

/// Why a version is not a whole model, if it isn't (no architecture, or far fewer tensors than its layers need).
fn incomplete_reason(v: &Value) -> Option<String> {
    if v["arch"].as_str().unwrap_or("").is_empty() {
        return Some("l'architettura non si legge: forse è una patch o un pezzo di file".into());
    }
    let layers = v["layers"].as_f64().unwrap_or(0.0);
    let tensors = v["tensorCount"].as_f64().unwrap_or(f64::MAX);
    if layers > 0.0 && tensors < layers * 4.0 {
        return Some(format!("ha solo {} parti su almeno {}: sono pesi parziali da completare a mano", tensors as u64, (layers * 4.0) as u64));
    }
    None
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

/// Everything here that reads text from outside, for the tests with broken data (fuzz.rs).
#[cfg(test)]
pub(crate) fn fuzz_targets() -> Vec<crate::fuzz::Target> {
    vec![
        ("gguf::header", |s| { for n in [3u32, 2] { let mut g = b"GGUF".to_vec(); g.extend(n.to_le_bytes()); g.extend(s.as_bytes()); let _ = parse(&g); architecture(&g); } }),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same models as tests/test_auto_config.py: the app and the VM must compute the same cache.
    #[test]
    fn cache_of_every_kind_of_model() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../../tests/kv_cases.json")).unwrap();
        assert!(cases.len() >= 8);
        for c in cases {
            let arch = c["arch"].as_str().unwrap();
            let meta = c["meta"].as_object().unwrap().iter().map(|(k, v)| (format!("{arch}.{k}"), v.clone())).collect();
            let s = kv_shape(&meta, arch);
            let e = c["expect"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect::<Vec<_>>();
            assert_eq!(vec![s.k + s.v, s.swa, s.window, s.attn_layers], e, "{}", c["name"]);
        }
        assert_eq!(window_elems(&json!({ "window": 1024.0, "swaElems": 10.0 }), 15_360), 10.0 * 2560.0);
    }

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

    /// Automatic configuration on many real models, only their headers are read:
    /// `AUTO_LIST=repos.txt AUTO_SHARD=0/4 AUTO_OUT=out.jsonl cargo test --lib live_auto_many -- --ignored --nocapture`
    /// Each line of the output has the facts, the metadata the VM reads and the choice for every GPU
    /// (tests/auto_config.py compares it with remote_start.py).
    #[tokio::test]
    #[ignore = "network"]
    async fn live_auto_many() {
        let list = std::fs::read_to_string(std::env::var("AUTO_LIST").expect("AUTO_LIST")).unwrap();
        let shard = std::env::var("AUTO_SHARD").unwrap_or("0/1".into());
        let (i, n) = shard.split_once('/').map(|(a, b)| (a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap())).unwrap();
        let mut out = std::fs::File::create(std::env::var("AUTO_OUT").expect("AUTO_OUT")).unwrap();
        for repo in list.lines().map(str::trim).filter(|l| !l.is_empty()).enumerate().filter(|(k, _)| k % n == i).map(|(_, r)| r) {
            let line = match tokio::time::timeout(std::time::Duration::from_secs(60), auto_facts(repo)).await {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => json!({ "repo": repo, "error": e }),
                Err(_) => json!({ "repo": repo, "error": "tempo scaduto" }),
            };
            std::io::Write::write_all(&mut out, format!("{line}\n").as_bytes()).unwrap();
        }
    }

    async fn auto_facts(repo: &str) -> Result<Value, String> {
        let (_, quants, mmproj) = hub::inspect(repo, "").await?;
        let quants = real_versions(quants);
        let reference = hub::pick_quant(&quants, 15.0).or_else(|| quants.iter().filter(|x| x.size > 0).min_by_key(|x| x.size)).ok_or("nessuna versione")?.clone();
        let check = hub::llm_file_check(repo, &quants, "").await;
        if std::env::var("AUTO_LIGHT").is_ok() {
            return Ok(json!({ "repo": repo, "check": format!("{check:?}") })); // what "Aggiungi" would say, 64 KB per model
        }
        let v = analyse(repo, &reference.files, "").await?;
        let (h, _, arch) = fetch_header(repo, &reference.files[0], "").await?;
        let meta: HashMap<&String, &Value> = h.meta.iter().filter(|(k, _)| k.starts_with(&format!("{arch}."))).collect();
        let moe = v["expertCount"].as_f64().unwrap_or(0.0) > 0.0 && v["moeLayers"].as_u64().unwrap_or(0) > 0;
        let cpu = v["cpuGiB"].as_f64().unwrap_or(0.0);
        let engram = if cpu > 0.05 { engram_estimates(&quants, &reference, cpu) } else { HashMap::new() };
        let less = engram_less(&quants, &engram);
        let gpus: Vec<Value> = hub::GPUS
            .iter()
            .map(|(g, vram)| {
                let ram = hub::host_ram_gib(g);
                let eng = hub::auto_engine(&quants, &less, *vram, ram, moe, &arch);
                let q = match eng {
                    "freetoken" => hub::pick_quant_freetoken(&quants, *vram, ram),
                    "ram" => hub::pick_quant_ram(&quants, *vram, ram),
                    _ => hub::pick_quant(&less, *vram),
                };
                json!({ "gpu": g, "vram": vram, "ram": ram, "engine": eng, "version": q.map(|q| q.name.clone()), "sizeGiB": q.map(|q| q.size as f64 / 1024f64.powi(3)) })
            })
            .collect();
        Ok(json!({
            "repo": repo, "arch": arch, "facts": v, "meta": meta, "moe": moe, "mmproj": mmproj, "incomplete": incomplete_reason(&v),
            "check": match check { Ok(None) => Value::Null, Ok(Some(m)) => json!(m), Err(e) => json!(format!("errore: {e}")) },
            "versions": quants.iter().map(|q| json!({ "name": q.name, "size": q.size, "files": q.files.len() })).collect::<Vec<_>>(),
            "engram": engram, "gpus": gpus,
        }))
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
            println!("{repo}: arch={} attn={} k={} v={} swa={} train={} ({:?})", a["arch"], a["attnLayers"], a["kElems"], a["vElems"], a["swaElems"], a["trainCtx"], t0.elapsed());
            for (g, vram) in [("T4", 15.0f64), ("L4", 22.49), ("A100", 40.0)] {
                let Some(q) = hub::pick_quant(&quants, vram) else { println!("   {g}: nessuna versione entra"); continue };
                let w = q.size as f64 / gib;
                let per = (a["kElems"].as_f64().unwrap() + a["vElems"].as_f64().unwrap()) * 1.0625 / gib;
                let sys = 1.0 + 0.06 * w + window_elems(&a, (vram * 1024.0) as u64) * 1.0625 / gib;
                let fit = ((vram - w - sys) / per) as i64;
                let cap = (a["trainCtx"].as_f64().unwrap() as i64).min(if vram >= 70.0 { 524288 } else { 262144 });
                println!("   {g}: {} {:.1} GB -> contesto auto {}", q.name, w, fit.min(cap));
            }
        }
    }

#[cfg(test)]
mod patch_live {
    /// Rete: cargo test huihui_patch_repo -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn huihui_patch_repo() {
        let repo = "huihui-ai/Huihui-DeepSeek-V4.1-Flash-1017-abliterated-GGUF";
        let (_, quants, _) = crate::hub::inspect(repo, "").await.unwrap();
        for q in &quants {
            let v = super::analyse(repo, &q.files, "").await.unwrap();
            println!("{:<14} {:>7.1} GB  parti={:<5} -> {:?}", q.name, q.size as f64 / 1073741824.0, v["tensorCount"], super::incomplete_reason(&v));
        }
    }

    /// cargo test facts_for_user_model -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn facts_for_user_model() {
        let dir = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust");
        crate::hub::init(&dir);
        let id = "custom_atomicchat_qwen4_35b_a3b_uncensored_gguf";
        let (repo, quants, _) = super::quants_for(id, "").await.unwrap();
        for q in &quants { println!("versione {} {:.1} GB", q.name, q.size as f64 / 1073741824.0); }
        let r = crate::hub::pick_quant(&quants, 15.0).or_else(|| quants.iter().min_by_key(|x| x.size)).unwrap();
        let v = super::analyse(&repo, &r.files, "").await.unwrap();
        let moe = v["expertCount"].as_f64().unwrap_or(0.0) > 0.0 && v["moeLayers"].as_u64().unwrap_or(0) > 0;
        println!("riferimento {}: pesi {:.1} GB, cpuGiB(Engram) {:.2}, tokEmbd {:.2}, esperti {:.1}", r.name, v["weightsGiB"].as_f64().unwrap_or(0.0), v["cpuGiB"].as_f64().unwrap_or(0.0), v["tokEmbdGiB"].as_f64().unwrap_or(0.0), v["expertsGiB"].as_f64().unwrap_or(0.0));
        for name in ["IQ3_S", "Q4_K_M", "Q6_K"] {
            if let Some(x) = quants.iter().find(|q| q.name == name) {
                let a = super::analyse(&repo, &x.files, "").await.unwrap();
                println!("{name}: file {:.1} GB, Engram {:.2} GB", x.size as f64 / 1073741824.0, a["cpuGiB"].as_f64().unwrap_or(0.0));
            }
        }
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/share/com.colabaiserver.rust");
        for g in ["T4", "L4", "A100"] {
            let f = super::start_facts(&home, id, g, "").await.unwrap();
            let gq = crate::hub::pick_quant(&f.gpu_quants, crate::hub::GPUS.iter().find(|x| x.0 == g).unwrap().1).map(|q| q.name.clone());
            println!("avvio su {g}: motore {} · versione solo GPU {:?} · Engram stimato {:?}", f.auto_engine, gq, gq.as_ref().and_then(|n| f.engram.get(n)));
        }
        for (g, vr) in crate::hub::GPUS {
            println!("Automatico su {g}: {} (arch {}, MoE {moe})", crate::hub::auto_engine(&quants, &quants, *vr, crate::hub::host_ram_gib(g), moe, v["arch"].as_str().unwrap_or("")), v["arch"]);
        }
    }

    #[tokio::test]
    #[ignore]
    async fn normal_models_stay() {
        for repo in ["unsloth/Qwen3-0.6B-GGUF", "unsloth/gpt-oss-20b-GGUF"] {
            let (_, quants, _) = crate::hub::inspect(repo, "").await.unwrap();
            let q = quants.iter().min_by_key(|q| q.size).unwrap();
            let v = super::analyse(repo, &q.files, "").await.unwrap();
            println!("{repo} {} parti={} -> {:?}", q.name, v["tensorCount"], super::incomplete_reason(&v));
            assert!(super::incomplete_reason(&v).is_none());
        }
    }
}

}
