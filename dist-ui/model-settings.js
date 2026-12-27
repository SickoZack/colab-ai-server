// Manual launch settings per model (LLMs + Image + Video): saved in the app, synced through Drive,
// sent to the GPU at launch in MODEL_SETTINGS. Computes real VRAM per GPU from GGUF/Safetensors headers.
(() => {
  const el = (id) => document.getElementById(id);
  const GIB = 1024 ** 3;
  const GPUS = [["T4", 15], ["L4", 22.49], ["A100", 40], ["A100 80", 80], ["H100", 80], ["G4", 96]];
  const BYTES = { f16: 2, q8_0: 1.0625, q4_0: 0.5625 };
  const KEYS = ["kvK", "kvV", "slots", "vision", "spec", "batch", "ubatch", "engram", "engine", "loops"];
  const NUM_KEYS = ["slots", "batch", "ubatch", "loops"];
  const MEDIA_SEG_KEYS = ["backend", "precision", "cpuOffload", "vaeTiling", "cacheNone"];
  const VIDEO_ARCHS = new Set(["wan_t2v", "wan_i2v", "wan22_5b", "ltxv", "ltx2", "minimax_h3", "hunyuan_video", "hunyuan_video15", "diffusers_video"]);

  let saved = [];
  let st = {};
  let plan = "L4";         // GPU the estimate is computed for
  let quants = [];         // LLM quantizations: {name, size, files}
  let isBuiltin = false;
  let mediaProf = null;    // media_model_profile result for image/video models
  const arch = new Map();  // "model|quant|gpu" -> promise of LLM facts
  let seq = 0;

  const fmt = (g) => (g >= 10 ? g.toFixed(0) : g.toFixed(1)).replace(".", ",");
  const kfmt = (n) => (n >= 1048576 ? `${(n / 1048576).toFixed(n % 1048576 ? 1 : 0).replace(".", ",")}M` : `${Math.round(n / 1024)}k`);
  const modelId = () => el("selectModel")?.value || "";
  const model = () => (catalog?.models || []).find((m) => m.id === modelId());
  const isLlm = () => model()?.category === "llm";
  const isMedia = () => { const c = model()?.category; return c === "image" || c === "video"; };
  const current = () => saved.find((e) => e.id === modelId());
  const vramOf = (g) => (GPUS.find((x) => x[0] === g) || GPUS[1])[1];
  const gpuOf = (vram) => (GPUS.find((x) => x[1] === vram) || GPUS[1])[0];
  // Machine RAM of the Colab VM of each GPU (High-RAM, conservative; same table as hub.rs) and the part of it
  // that can hold MoE experts with "use the RAM too" (same formula as hub.rs / remote_start.py).
  const HOST_RAM = { T4: 51, L4: 53, A100: 83, "A100 80": 83, H100: 83, G4: 83 };
  // GGUF architectures FreeToken can serve (freetoken/models/gguf/config.py, GGUF_ARCH_TO_REGISTRY, 0.2.5 nightly).
  // The VM checks the installed FreeToken itself, so a newer FreeToken is still used even before this list is updated.
  const FT_ARCHS = new Set(["flint", "deepseek4", "deepseek41", "gemma4", "gpt-oss", "glm4moe", "glm5-next", "glm5next", "llama",
    "minimax-m2", "minimax-m3", "muse-glimmer", "qwen2", "qwen3", "qwen3moe", "qwen35", "qwen35moe", "qwen3vl", "qwen3vlmoe", "qwen4exp", "ricursive"]);
  // GGUF architectures Strata can start; same list as hub.rs and remote_start.py
  const ST_ARCHS = ["nemochonk", "qwen4exp", "qwen35moe", "inkling2", "inkling2_loop"];
  const ftCompat = (a) => (a && a.arch ? FT_ARCHS.has(String(a.arch)) : null); // null = architecture unknown
  const stCompat = (a) => (a && a.arch ? ST_ARCHS.includes(String(a.arch)) : null);
  const ENGINE = { gpu: "Solo GPU", ram: "GPU + RAM", freetoken: "FreeToken", strata: "Strata" };
  const ramBudget = (g) => Math.max(0, (HOST_RAM[g] || 12.7) - 7); // same formula as hub.rs / remote_start.py

  // ------------------------------------------------------------------ storage + Server tab label
  async function reload() {
    try { saved = await invoke("model_settings_get"); } catch (_) { saved = []; }
    updateState();
  }
  function summary(s) {
    const p = [];
    if (s.quant) p.push(s.quant);
    if (s.file) p.push(s.file.split("/").pop().replace(/\.(safetensors|gguf)$/i, ""));
    if (s.ctx) p.push(`contesto ${kfmt(s.ctx)}`);
    if (s.engine === "freetoken" || s.engine === "strata") p.push(ENGINE[s.engine]);
    else if (s.engine === "gpu") p.push("solo GPU");
    else if (s.cpuMoe) p.push(`${s.cpuMoe} esperti su CPU`);
    else if (s.engine === "ram" || s.useRam) p.push("GPU + RAM");
    if (s.kvK || s.kvV) p.push(`cache ${s.kvK || "auto"}/${s.kvV || "auto"}`);
    if (s.slots) p.push(`${s.slots} chat`);
    if (s.loops) p.push(`cicli: ${s.loops}`);
    if (s.arch) p.push(s.arch);
    if (s.backend) p.push(s.backend);
    if (s.precision) p.push(s.precision.toUpperCase());
    if (s.cpuOffload) p.push(s.cpuOffload === "cpu" ? "offload CPU" : "encoder GPU");
    if (s.vaeTiling !== undefined) p.push(s.vaeTiling ? "VAE tiling ON" : "VAE tiling OFF");
    if (s.defaultSteps) p.push(`${s.defaultSteps} step`);
    if (s.defaultCfg) p.push(`CFG ${s.defaultCfg}`);
    return p.join(" · ") || "personalizzate";
  }
  const prefetched = new Set();
  function prefetch() {
    const id = modelId();
    if (!isLlm() || prefetched.has(id)) return;
    prefetched.add(id);
    invoke("model_quants", { modelId: id }).then(() => factsFor("T4", null)).catch(() => {});
  }
  function updateState() {
    prefetch();
    const b = el("btnModelSettings");
    if (!b) return;
    const ok = isLlm() || isMedia();
    // written only when it changes: this runs every 2 s and every write wakes the page watchers
    if (b.hidden !== !ok) b.hidden = !ok;
    if (el("msetState").hidden !== !ok) el("msetState").hidden = !ok;
    const s = current();
    const txt = s ? `Tue impostazioni: ${summary(s)}` : "Automatiche";
    if (el("msetState").textContent !== txt) el("msetState").textContent = txt;
    el("msetState").classList.toggle("on", !!s);
  }

  // ------------------------------------------------------------------ LLM model facts
  // Motore: "gpu" | "ram" | "freetoken" | "strata"; "" = Automatico (the app picks for each GPU: `a.engine`)
  function factsFor(gpu, quant) {
    const engine = st.engine || "";
    const key = `${modelId()}|${quant || ""}|${gpu}|${engine}`;
    if (!arch.has(key)) {
      arch.set(key, invoke("model_arch", {
        modelId: modelId(), vramMb: Math.round(vramOf(gpu) * 1024), quant: quant || null,
        engine: engine || "auto", useRam: engine === "ram", freetoken: engine === "freetoken",
      })
        .then((a) => a || { error: "nessun dato sul modello" })
        .catch((e) => ({ error: errText(e) })));
    }
    return arch.get(key);
  }

  /** LLM Memory on the GPU for settings `s` (GiB): model weights, context cache, system. */
  function estimate(a, vram, s) {
    const kK = s.kvK || a.autoK || "q8_0", kV = s.kvV || a.autoV || "q8_0";
    const bK = BYTES[kK], bV = BYTES[kV];
    const moeOff = a.moeLayers ? Math.min(s.cpuMoe || 0, a.moeLayers) / a.moeLayers * a.expertsGiB : 0;
    const weights = Math.max(0.1, a.weightsGiB - a.cpuGiB - a.tokEmbdGiB - moeOff);
    const vis = s.vision || "auto";
    const mm = vis === "gpu" || (vis === "auto" && vram >= 30) ? 0.9 : 0;
    const system = 1 + 0.06 * weights + mm + (a.fixedElems * 1.0625) / GIB;
    // models that repeat their middle part keep one cache per repetition (half keys, half values)
    const loops = a.loops && s.loops ? (Math.min(s.loops, a.maxLoops) - a.loops) * a.loopElems / 2 : 0;
    const perTok = ((a.kElems + loops) * bK + (a.vElems + loops) * bV + (a.idxBytes || 0)) / GIB;
    const fit = perTok > 0 ? Math.max(0, Math.floor((vram - weights - system) / perTok / 1024) * 1024) : 0;
    const cap = Math.min(a.trainCtx, vram >= 70 ? 524288 : 262144);
    const autoCtx = a.autoCtx ? (a.autoCtx <= fit ? a.autoCtx : Math.max(4096, fit)) : Math.max(4096, Math.min(cap, fit));
    const ctx = s.ctx || autoCtx;
    const context = ctx * perTok;
    return { kK, kV, weights, context, system, used: weights + context + system, ctx, fit: Math.min(a.trainCtx, fit), ram: a.cpuGiB + a.tokEmbdGiB + moeOff, moeOff };
  }

  /** Like `estimate`, plus "use the RAM too": the fewest expert layers moved to the machine RAM so that the
   *  model and the wanted context (yours, or 32k when automatic) fit the GPU. A manual "Esperti sulla CPU" wins. */
  function full(a, vram, s) {
    const eng = s.engine || a.engine || "gpu"; // Automatico: what the app picked for this GPU
    if (eng === "strata") {
      if (stCompat(a) === false) return { ...full(a, vram, { ...s, engine: "ram" }), stNoArch: true };
      // Strata divides the experts between GPU and RAM by itself; NemoChonk has files of its own, of another size
      const k = a.stNemo ? a.stNemo.gib / a.weightsGiB : 1;
      const own = { ...a, weightsGiB: a.weightsGiB * k, expertsGiB: a.expertsGiB * k, tokEmbdGiB: a.tokEmbdGiB * k };
      const cache = a.arch === "nemochonk" ? "f16" : "q8_0";
      const mine = { ...s, engine: "ram", cpuMoe: 0, kvK: cache, kvV: cache };
      // the longest context comes first, and the experts that no longer fit the GPU go to the RAM
      const top = Math.min(a.trainCtx, estimate(own, vram, { ...mine, cpuMoe: a.moeLayers }).fit);
      const ctx = s.ctx || Math.max(MIN_CTX, Math.min(top, vram >= 70 ? 524288 : 262144));
      let e = full(own, vram, { ...mine, ctx });
      if (a.stNemo) {
        // NemoChonk: all the experts are kept in the RAM, and what is left of the GPU is a cache of the most used ones
        e = estimate(own, vram, { ...mine, ctx, cpuMoe: a.moeLayers });
        e.autoMoe = 0;
        e.ramMax = ramBudget(gpuOf(vram));
        e.ramOk = e.moeOff <= e.ramMax;
        e.fits = e.used <= vram && e.ramOk;
      }
      return { ...e, fit: Math.max(top, e.fit), st: true };
    }
    if (eng === "freetoken" && ftCompat(a) === false) {
      // FreeToken can't read this architecture: the start uses llama.cpp + RAM
      return { ...full(a, vram, { ...s, engine: "ram" }), ftNoArch: true };
    }
    if (eng === "freetoken" && a.moeLayers) {
      // FreeToken: every expert lives in the machine RAM; the GPU holds the rest of the model, the context and,
      // in what is left, a cache of the most used experts
      // FreeToken keeps the KV cache in the compute dtype (16 bit) by default
      const e = estimate(a, vram, { ...s, cpuMoe: a.moeLayers, kvK: "f16", kvV: "f16" });
      e.ft = true;
      e.autoMoe = 0;
      e.ramMax = ramBudget(gpuOf(vram));
      e.ramOk = e.moeOff <= e.ramMax;
      e.fits = e.used <= vram && e.ramOk;
      if (e.ramOk) return e;
      // the experts don't all fit the RAM: the start uses llama.cpp + RAM instead (see remote_start.py)
      const f = full(a, vram, { ...s, engine: "ram" });
      return { ...f, ftNoRam: true, ftNeed: e.moeOff, ftHave: e.ramMax };
    }
    const ram = eng === "ram";
    let moe = s.cpuMoe || 0, auto = 0;
    if (ram && !s.cpuMoe && a.moeLayers) {
      const want = s.ctx || Math.min(a.trainCtx, 32768);
      moe = a.moeLayers;
      for (let n = 0; n <= a.moeLayers; n++) {
        if (estimate(a, vram, { ...s, cpuMoe: n }).fit >= want) { moe = n; break; }
      }
      auto = moe;
    }
    const e = estimate(a, vram, { ...s, cpuMoe: moe });
    e.autoMoe = auto;
    e.ramMax = ramBudget(gpuOf(vram));
    e.ramOk = !ram || e.moeOff <= e.ramMax;
    e.fits = e.used <= vram && e.ramOk;
    // the longest context is the one with as many experts out of the GPU as the RAM takes, not with those of this choice
    for (let n = a.moeLayers; auto && n >= 0; n--) {
      const x = estimate(a, vram, { ...s, cpuMoe: n });
      if (x.moeOff <= e.ramMax) { e.fit = x.fit; break; }
    }
    return e;
  }

  // ------------------------------------------------------------------ Media VRAM estimator (matches media_meta.rs)
  function estimateMedia(prof, vram, s) {
    const effArch = s.arch || prof.arch || "sdxl";
    const isVid = VIDEO_ARCHS.has(effArch) || prof.kind === "video";
    const vars = prof.variants || [];
    let chosen = null;
    if (s.file && vars.length) chosen = vars.find((v) => v.file === s.file);
    if (!chosen && vars.length) {
      const pg = (prof.perGpu || []).find((g) => g.gpu === GPUS.find((x) => x[1] === vram)?.[0]);
      if (pg?.variant) chosen = vars.find((v) => v.name === pg.variant);
      if (!chosen) chosen = vars.find((v) => !v.incompatibleQuant) || vars[0];
    }
    const sizeBytes = chosen?.size || prof.sizeBytes || 0;
    const dtype = chosen?.dtype || prof.dtype || "fp16";
    const pkg = chosen?.packaging || prof.packaging || "checkpoint";
    const rawGiB = sizeBytes > 0 ? sizeBytes / GIB : (isVid ? 14.0 : 8.0);
    const canFp8 = pkg !== "gguf" && ["bf16", "fp16", "fp32", "unknown"].includes(dtype);
    const actBase = isVid ? (vram < 18 ? 2.6 : 3.8) : (effArch === "sd15" ? 1.1 : (vram < 18 ? 1.6 : 2.2));
    const autoFp8 = canFp8 && (rawGiB + actBase + 1.8 > vram * 0.90);
    const useFp8 = s.precision === "fp8" ? canFp8 : (s.precision === "bf16" ? false : autoFp8);
    const denoiser = useFp8 ? Math.max(1.2, rawGiB * 0.52) : rawGiB;
    const encMap = { sd15: 0.5, sdxl: 1.6, sdxl_vpred: 1.6, flux_dev: vram < 18 ? 3.6 : 5.2, flux_schnell: vram < 18 ? 3.6 : 5.2, chroma: vram < 18 ? 3.6 : 5.2, sd3: 6.5, qwen_image: 8.8, lumina2: 5.2, wan_t2v: vram < 18 ? 4.3 : 6.5, wan_i2v: vram < 18 ? 4.3 : 6.5, ltxv: vram < 18 ? 3.6 : 5.0, ltx2: 4.0, minimax_h3: 4.0, minimax_h3_image: 4.0, hunyuan_video: 9.2, hunyuan_video15: 9.2, wan22_5b: vram < 18 ? 4.3 : 6.5, chroma_radiance: vram < 18 ? 3.6 : 5.2, sd20: 1.0, anima: 1.2, krea2: 4.6, flux3: 4.6, z_image: vram < 18 ? 5.4 : 7.6, flux2_klein4b: vram < 18 ? 5.4 : 7.6, qwen_image21: vram < 18 ? 6.0 : 8.8, ideogram46: vram < 18 ? 6.0 : 8.8, moss_image: vram < 18 ? 7.0 : 9.2, ernie_image: 7.3, flux2_klein9b: 8.2, longcat_image: 8.8, flux2_dev: 16.9 };
    const fullEnc = encMap[effArch] ?? 3.5;
    const autoOff = denoiser + fullEnc + actBase + 1.2 > vram * 0.92;
    const cpuOff = s.cpuOffload === "cpu" ? true : (s.cpuOffload === "gpu" ? false : autoOff);
    const aux = cpuOff ? (isVid ? 0.9 : 0.6) : (fullEnc + 0.4);
    const autoTile = isVid || vram < 20 || (denoiser + aux + actBase > vram * 0.85);
    const tiling = s.vaeTiling !== undefined ? !!s.vaeTiling : autoTile;
    const act = (tiling ? actBase * 0.78 : actBase) + 1.0 + 0.04 * denoiser;
    const used = denoiser + aux + act;
    const builtinBlock = false;
    const fits = !builtinBlock && used <= vram * 0.98;
    const ram = cpuOff ? fullEnc + 2.5 : 2.5;
    return {
      denoiser, aux, act, used, fits, ram,
      autoFp8, useFp8, autoOff, cpuOff, autoTile, tiling,
      variantName: chosen?.name || prof.archLabel || effArch,
      variantFile: chosen?.file || "",
      backend: s.backend || (effArch.startsWith("diffusers_") ? "diffusers" : prof.backend || "comfyui"),
    };
  }

  /** What fills the memory of the GPU: in its box, and in the strip that stays in sight when the box is scrolled away. */
  function drawMemory(parts, used, vram, fits) {
    const total = Math.max(vram, used);
    for (const id of ["msMem", "msTop"]) {
      const bar = el(`${id}Bar`);
      parts.forEach(([, gb], k) => { bar.children[k].style.width = `${(gb / total) * 100}%`; });
      bar.style.setProperty("--limit", `${(vram / total) * 100}%`);
    }
    const tot = `<span class="tot">${fmt(used)} di ${fmt(vram)} GB</span>`;
    el("msMemLegend").innerHTML = parts.map(([name, gb], k) => `<span><i class="${"wcs"[k]}"></i>${name} ${fmt(gb)} GB</span>`).join("") + tot;
    // on one line: on a small screen the last one is left out, never cut
    el("msTopLegend").innerHTML = `<div>${parts.map(([name, gb], k) => `<span><i class="${"wcs"[k]}"></i><b>${name}</b> ${fmt(gb)}</span>`).join("")}</div>${tot}`;
    el("msTop").classList.toggle("no", !fits);
  }
  /** A slider full up to its handle; after `fits` (0-1) the choice does not fit in the memory. */
  function paintSlide(x, fits = 1) {
    x.style.setProperty("--v", String((x.value - x.min) / Math.max(1, x.max - x.min)));
    x.style.setProperty("--fits", String(fits < 1 ? fits : 2)); // 2 = past the end: no stripes at all
  }

  // ------------------------------------------------------------------ rendering (LLM)
  let ctxMax = 1048576;
  const MIN_CTX = 4096;
  function buildSteps(train) {
    ctxMax = Math.max(8192, Math.floor(train || 1048576));
    el("msCtxMax").textContent = kfmt(ctxMax);
    el("msCtxNum").max = String(Math.floor(ctxMax / 1024));
  }
  const toSlider = (ctx) => Math.round((Math.log(Math.max(MIN_CTX, ctx) / MIN_CTX) / Math.log(ctxMax / MIN_CTX)) * 1000);
  const fromSlider = (v) => Math.min(ctxMax, Math.max(MIN_CTX, Math.round((MIN_CTX * Math.pow(ctxMax / MIN_CTX, v / 1000)) / 1024) * 1024));
  const floorK = (n) => Math.max(MIN_CTX, Math.floor(n / 1024) * 1024);
  const exact = (n) => n.toLocaleString(I18N.locale);

  function paintControls() {
    el("msetGpu").querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.v === plan));
    if (isMedia()) {
      for (const k of MEDIA_SEG_KEYS) {
        const g = document.querySelector(`#msetMediaBody .seg[data-mkey="${k}"]`);
        const raw = st[k];
        const v = raw === undefined ? "" : String(raw);
        g?.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.v === v));
      }
      if (el("msMediaArch")) el("msMediaArch").value = st.arch || "";
      el("msMediaVarVal").textContent = st.file ? st.file.split("/").pop() : "Auto";
      document.querySelectorAll("#msMediaVars .mset-chip").forEach((c) => c.classList.toggle("on", (c.dataset.v || "") === (st.file || "")));
      return;
    }
    for (const k of KEYS) {
      const g = document.querySelector(`#msetSheet .seg[data-key="${k}"]`);
      const v = String(st[k] ?? (k === "vision" ? "auto" : ""));
      g?.querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.v === v));
    }
    const auto = !st.ctx;
    el("msCtxAuto").classList.toggle("on", auto);
    if (!auto) {
      el("msCtx").value = String(toSlider(st.ctx));
      if (document.activeElement !== el("msCtxNum")) el("msCtxNum").value = String(Math.round(st.ctx / 1024));
    }
    el("msQuantVal").textContent = st.quant || "Auto";
    document.querySelectorAll("#msQuant .mset-chip").forEach((c) => c.classList.toggle("on", (c.dataset.v || "") === (st.quant || "")));
    el("msMoe").value = String(st.cpuMoe || 0);
    el("msFallback").checked = !!st.fallback;
  }

  function renderMedia() {
    paintControls();
    if (!mediaProf) return;
    const vram = vramOf(plan);
    const e = estimateMedia(mediaProf, vram, st);
    const effArch = st.arch || mediaProf.arch;
    el("msetVersion").textContent = `${mediaProf.archLabel || effArch}${mediaProf.builtin ? " · integrato" : " · dalla scheda Modelli"} · motore ${e.backend.toUpperCase()}`;

    // Highlight auto-picked buttons in orange
    const pick = {
      backend: e.backend,
      precision: e.autoFp8 ? "fp8" : "bf16",
      cpuOffload: e.autoOff ? "cpu" : "gpu",
      vaeTiling: e.autoTile ? "true" : "false",
      cacheNone: vram < 20 ? "true" : "",
    };
    for (const k of MEDIA_SEG_KEYS) {
      const g = document.querySelector(`#msetMediaBody .seg[data-mkey="${k}"]`);
      g?.querySelectorAll("button").forEach((b) => b.classList.toggle("auto-pick", st[k] === undefined && b.dataset.v !== "" && b.dataset.v === pick[k]));
    }
    document.querySelectorAll("#msMediaVars .mset-chip").forEach((c) => c.classList.toggle("auto-pick", !st.file && c.dataset.v === e.variantFile));

    const used = [
      e.variantName,
      e.useFp8 ? "FP8" : "BF16/FP16",
      e.cpuOff ? "encoder su CPU" : "tutto in GPU",
      e.tiling ? "VAE tiling ON" : "VAE diretto",
    ];
    el("msAutoLine").innerHTML = `<b>${Object.keys(st).some((k) => st[k] !== undefined) ? "Configurazione" : "Auto usa"}:</b> ${used.join(" · ")}`;

    drawMemory([["Modello", e.denoiser], ["Encoder/VAE", e.aux], ["Buffer", e.act]], e.used, vram, e.fits);

    const free = vram - e.used;
    let msg;
    if (e.fits) {
      msg = `✓ Entra su ${plan}: restano ${fmt(Math.max(0, free))} GB liberi.`;
    } else {
      const tips = [];
      if (!e.useFp8) tips.push("precisione FP8");
      if (!e.cpuOff) tips.push("Offload CPU");
      if (!e.tiling) tips.push("VAE Tiling attivo");
      msg = `✗ Non entra su ${plan}: servono ~${fmt(e.used)} GB su ${fmt(vram)} GB.${tips.length ? ` Prova: ${tips.join(", ")}, oppure una GPU più grande.` : " Usa una GPU con più VRAM (A100 / H100 / G4)."}`;
    }
    if (e.ram > 3.0) msg += ` In RAM host: ~${fmt(e.ram)} GB.`;
    el("msMemStatus").textContent = msg;
    el("msMemStatus").className = `mset-mem-status ${e.fits ? "ok" : "no"}`;

    el("msMemOther").innerHTML = "Con queste impostazioni: " + GPUS.map(([g, v]) => {
      const x = estimateMedia(mediaProf, v, st);
      return `<button class="fit-chip ${x.fits ? "ok" : "no"}${g === plan ? " sel" : ""}" data-gpu="${g}" title="~${fmt(x.used)} di ${fmt(v)} GB">${g} ${x.fits ? "✓" : "✗"}</button>`;
    }).join("");
    el("msMemOther").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => { plan = b.dataset.gpu; renderMedia(); }));
  }

  async function render() {
    if (isMedia()) { renderMedia(); return; }
    paintControls();
    const my = ++seq;
    const vram = vramOf(plan);
    const a = await factsFor(plan, st.quant);
    if (my !== seq) return;
    if (a.error) {
      el("msMemStatus").textContent = `Calcolo non disponibile: ${a.error}`;
      el("msMemStatus").className = "mset-mem-status";
      return;
    }
    if (ctxMax !== Math.floor(a.trainCtx)) buildSteps(a.trainCtx);
    const moeTxt = a.expertCount > 0 ? ` · MoE ${a.expertUsed || "?"}/${a.expertCount} esperti attivi` : "";
    el("msetVersion").textContent = `Versione ${a.version}${a.builtin ? "" : " · dalla scheda Modelli"} · contesto massimo ${kfmt(a.trainCtx)}${moeTxt}`;
    const eng = st.engine || a.engine || "gpu";
    const compat = ftCompat(a), stOk = stCompat(a);
    const ft = eng === "freetoken" && compat !== false; // not compatible: llama.cpp runs, its settings stay
    const st1 = eng === "strata" && stOk !== false;
    const nemo = st1 && a.arch === "nemochonk"; // files of its own, one conversation at a time
    el("msMoeSec").hidden = !a.moeLayers || eng === "freetoken" || st1;
    el("msMoe").max = String(a.moeLayers || 0);
    el("msMoeMax").textContent = String(a.moeLayers || 0);
    el("msEngramSec").hidden = !a.engram || st1;
    el("msLoopsSec").hidden = !a.loops || st1;
    document.querySelectorAll('#msLoopsSec .seg button').forEach((b) => { b.hidden = Number(b.dataset.v) > a.maxLoops; });
    el("msKvSec").hidden = el("msBatchSec").hidden = ft || st1;
    el("msSpecSec").hidden = ft;
    el("msSlotsSec").hidden = nemo;
    el("msFtVal").replaceChildren(...[["FreeToken", compat], ["Strata", stOk]].filter((x) => x[1] !== null).map(([name, ok]) => {
      const x = document.createElement("span");
      x.className = ok ? "ok" : "no";
      x.title = ok ? "compatibile" : "non compatibile";
      x.textContent = `${name} ${ok ? "✓" : "✗"}`;
      return x;
    }));
    const why = {
      gpu: a.moeLayers ? "il modello entra tutto nella GPU, la scelta più veloce." : "il modello non è MoE: nella RAM andrebbe a circa 1 token al secondo.",
      ram: "il modello non entra nella GPU: gli esperti che avanzano vanno nella RAM.",
      freetoken: "il modello non entra nella GPU: esperti nella RAM, i più usati in cache sulla GPU.",
    };
    const notes = [];
    if (!st.engine) notes.push(`Automatico su ${plan}: ${ENGINE[eng] || eng}, perché ${why[eng] || ""}`);
    if (eng === "freetoken" && compat === false) notes.push(`FreeToken non supporta ancora l'architettura «${a.arch}» di questo modello: partirà llama.cpp con GPU + RAM.`);
    else if (eng === "freetoken" && a.moeLayers) {
      notes.push(`Su ${plan}: esperti nella RAM (fino a ~${fmt(ramBudget(plan))} GB), i più usati in cache sulla GPU.`);
      if (plan === "T4") notes.push("Sulla T4 non è garantito: se non parte, torna a llama.cpp.");
    } else if (eng === "freetoken") notes.push("Questo modello non è MoE: FreeToken lo tiene tutto sulla GPU, come llama.cpp.");
    if (eng === "strata") {
      if (stOk === false) notes.push(`Strata non supporta ancora l'architettura «${a.arch}» di questo modello: partirà llama.cpp con GPU + RAM.`);
      else if (nemo) {
        if (a.stNemo) notes.push(`Strata usa una versione di NemoChonk preparata dai suoi autori (${a.stNemo.name}, ${fmt(a.stNemo.gib)} GB), non i file GGUF della lista.`);
        notes.push("Una conversazione alla volta.");
      } else notes.push("Il primo avvio prepara i file del modello: qualche minuto in più e altrettanto spazio sul disco.");
      if (stOk !== false) notes.push("Se non parte, torna a llama.cpp.");
    }
    if (eng === "ram" && !a.moeLayers) notes.push("Solo per modelli MoE: un modello normale nella RAM andrebbe a circa 1 token al secondo.");
    else if (eng === "ram") notes.push(`Su ${plan}: fino a ~${fmt(ramBudget(plan))} GB di esperti nella RAM della macchina.`);
    el("msFtNote").replaceChildren(...notes.flatMap((t, k) => { const x = document.createElement("span"); x.textContent = t; return k ? [" ", x] : [x]; }));
    const e = full(a, vram, st);
    if (e.autoMoe && !st.cpuMoe) el("msMoe").value = String(e.autoMoe);
    paintSlide(el("msMoe"));

    el("msCtx").classList.toggle("is-auto", !st.ctx);
    if (!st.ctx) {
      el("msCtx").value = String(toSlider(e.ctx));
      if (document.activeElement !== el("msCtxNum")) el("msCtxNum").value = String(Math.round(e.ctx / 1024));
    }
    paintSlide(el("msCtx"), e.fit >= MIN_CTX ? Math.min(1, toSlider(e.fit) / 1000) : 0);
    // nothing fits (e.g. "Solo GPU" with a model bigger than the GPU): no context to pick, say what to do instead
    const none = e.fit < MIN_CTX;
    el("msCtx").closest(".mset-slide").classList.toggle("none", none);
    el("msCtx").disabled = none;
    el("msCtxNum").disabled = none;
    if (none && !st.ctx) el("msCtxNum").value = "";
    el("msCtxVal").textContent = none ? "non entra" : st.ctx ? `${exact(st.ctx)} token` : `Auto · ${exact(e.ctx)} token`;
    el("msCtxFit").textContent = !none ? `su ${plan} entra fino a ${exact(floorK(e.fit))} token`
      : a.moeLayers && eng === "gpu" ? `con Solo GPU il modello non entra su ${plan}: scegli Automatico, GPU + RAM, FreeToken o Strata`
      : `su ${plan} non resta spazio per il contesto: scegli una versione più piccola o una GPU più grande`;
    const slotsAuto = vram < 19.5 ? 2 : vram < 29.3 ? 3 : 4;
    const pick = {
      kvK: e.kK, kvV: e.kV, slots: st1 ? "" : String(slotsAuto), // Strata finds the number right for the GPU
      vision: st1 ? "" : vram >= 30 ? "gpu" : "cpu", spec: "", batch: vram >= 37 ? "2048" : "1024", ubatch: "512",
      engram: vram < 20 ? "disk" : "ram",
      engine: eng, loops: String(a.loops || ""),
    };
    for (const k of KEYS) {
      const g = document.querySelector(`#msetSheet .seg[data-key="${k}"]`);
      g?.querySelectorAll("button").forEach((b) => b.classList.toggle("auto-pick", st[k] === undefined && b.dataset.v !== "" && b.dataset.v !== "auto" && b.dataset.v === pick[k]));
    }
    document.querySelectorAll("#msQuant .mset-chip").forEach((c) => c.classList.toggle("auto-pick", !st.quant && c.dataset.v === a.version));
    const used = [
      `motore ${ENGINE[eng] || eng}`,
      `versione ${nemo && a.stNemo ? a.stNemo.name : st.quant || a.version}`, `contesto ${kfmt(e.ctx)}`,
      ...(st1 ? [] : [`cache ${e.kK}/${e.kV}`]),
      ...(st1 && (nemo || !st.slots) ? [] : [`${st.slots || slotsAuto} chat`]),
      ...(st1 && !st.vision ? [] : [`immagini su ${(st.vision || pick.vision) === "off" ? "—" : (st.vision || pick.vision).toUpperCase()}`]),
    ];
    if (a.loops && !st1) used.push(`cicli: ${st.loops || a.loops}`);
    if (a.engram && !st1) used.push(`Engram in ${(st.engram || pick.engram) === "disk" ? "disco" : "RAM"}`);
    el("msAutoLine").innerHTML = `<b>${Object.keys(st).some((k) => st[k] !== undefined) ? "Configurazione" : "Auto usa"}:</b> ${used.join(" · ")}`;
    el("msMoeVal").textContent = st.cpuMoe ? `${st.cpuMoe} di ${a.moeLayers} strati · libera ${fmt(e.moeOff)} GB`
      : e.autoMoe ? `Auto (RAM): ${e.autoMoe} di ${a.moeLayers} strati · ${fmt(e.moeOff)} GB in RAM` : "nessuno (tutto in GPU)";

    drawMemory([["Modello", e.weights], ["Contesto", e.context], ["Sistema", e.system]], e.used, vram, e.fits);
    const free = vram - e.used;
    const ok = e.fits;
    // one sentence per piece: each is translated on its own (i18n.js)
    const parts = [];
    if (e.ftNoRam) {
      parts.push(`FreeToken su ${plan}: gli esperti (${fmt(e.ftNeed)} GB) non entrano nella RAM (~${fmt(e.ftHave)} GB liberi), quindi partirà llama.cpp con la RAM.`);
    }
    if (e.ft && e.ramOk && ok) {
      parts.push(`✓ Con FreeToken entra su ${plan}: esperti nella RAM (${fmt(e.moeOff)} GB), la VRAM libera fa da cache degli esperti più usati.`);
    } else if (e.st && ok && a.stNemo) {
      parts.push(`✓ Con Strata entra su ${plan}: esperti nella RAM (${fmt(e.moeOff)} GB), la VRAM libera fa da cache degli esperti più usati.`);
    } else if (e.st && ok && e.autoMoe) {
      parts.push(`✓ Con Strata entra su ${plan}: circa ${fmt(e.moeOff)} GB di esperti nella RAM, il resto sulla GPU.`);
    } else if (!e.ramOk) {
      parts.push(`✗ Su ${plan} non basta la RAM della macchina: servono ${fmt(e.moeOff)} GB di esperti in RAM, disponibili circa ${fmt(e.ramMax)} GB.`,
        "Prova una versione più piccola o una GPU più grande.");
    } else if (ok && e.autoMoe) {
      parts.push(`✓ Entra su ${plan} usando anche la RAM: ${e.autoMoe} di ${a.moeLayers} strati di esperti in RAM (${fmt(e.moeOff)} GB).`, "Più lento che tutto in GPU.");
    } else if (ok) {
      parts.push(`✓ Entra su ${plan}: restano ${fmt(free)} GB liberi.`);
    } else {
      parts.push(`✗ Non entra su ${plan}: mancano ${fmt(-free)} GB.`);
      const tips = [];
      if (e.fit >= MIN_CTX) tips.push(`contesto ${kfmt(floorK(e.fit))}`);
      if (e.kV !== "q4_0") tips.push("valori (V) in q4_0");
      const smaller = quants.find((q) => q.size < a.weightsGiB * GIB * 0.9);
      if (smaller) tips.push(`versione ${smaller.name}`);
      if (a.moeLayers && eng === "gpu" && !st.cpuMoe) tips.push("Motore «GPU + RAM», «FreeToken» o «Strata»");
      else if (a.moeLayers && eng === "gpu" && (st.cpuMoe || 0) < a.moeLayers) tips.push("qualche esperto sulla CPU");
      if (tips.length) parts.push(["Prova:", ...tips.flatMap((t, k) => (k ? [", oppure", t] : [t])), "."]);
    }
    if (e.ram > 0.5 && (!(e.autoMoe || e.ft || e.st) || e.ram - e.moeOff > 1)) parts.push(`In RAM della macchina: ${fmt(e.ram)} GB${a.engram ? " (memoria Engram)" : ""}.`);
    if (a.estTps > 0 && a.fitLabel && !e.st) {
      const gpuNote = a.gpuPct != null && a.gpuPct < 100 ? ` · ${a.gpuPct}% GPU` : "";
      const label = gpuNote ? `${a.fitLabel}${gpuNote}` : a.fitLabel;
      parts.push(`· Stima ~${a.estTps} tok/s (${label}).`);
    }
    const span = (t) => { const x = document.createElement("span"); x.textContent = t; return x; };
    el("msMemStatus").replaceChildren(...parts.flatMap((p, k) => [
      ...(k ? [" "] : []),
      ...(Array.isArray(p) ? p.flatMap((t, m) => (m && t !== "." && t !== ", oppure" ? [" ", span(t)] : [span(t)])) : [span(p)]),
    ]));
    el("msMemStatus").className = `mset-mem-status ${ok ? "ok" : "no"}`;

    document.querySelectorAll("#msQuant .mset-chip").forEach((c) => {
      const q = quants.find((x) => x.name === c.dataset.v);
      let onGpu = q ? q.size / GIB - a.cpuGiB - a.tokEmbdGiB : 0;
      if (q && eng !== "gpu" && a.moeLayers && a.weightsGiB > 0) {
        // experts of this version (scaled from the analysed one) may go to RAM, up to the machine's budget
        onGpu -= Math.min(a.expertsGiB * (q.size / GIB) / a.weightsGiB, ramBudget(plan));
      }
      c.classList.toggle("big", !!q && onGpu > vram * 0.92);
    });

    const others = await Promise.all(GPUS.map(async ([g, v]) => [g, v, await factsFor(g, st.quant)]));
    if (my !== seq) return;
    el("msMemOther").innerHTML = "Con queste impostazioni: " + others.map(([g, v, f]) => {
      if (f.error) return "";
      const x = full(f, v, st);
      const fits = x.fits;
      const inRam = x.autoMoe || x.ft || (x.st && x.moeOff > 0);
      const tip = `${fmt(x.used)} di ${fmt(v)} GB${inRam ? ` + ${fmt(x.moeOff)} GB in RAM` : ""}`;
      return `<button class="fit-chip ${fits ? "ok" : "no"}${g === plan ? " sel" : ""}" data-gpu="${g}" title="${tip}">${g} ${fits ? (inRam ? "✓ RAM" : "✓") : "✗"}</button>`;
    }).join("");
    el("msMemOther").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => { plan = b.dataset.gpu; render(); }));
  }

  function buildQuants() {
    const box = el("msQuant");
    box.innerHTML = "";
    const add = (v, label, sub) => {
      const b = document.createElement("button");
      b.className = "mset-chip";
      b.dataset.v = v;
      b.innerHTML = `${label}${sub ? `<small>${sub}</small>` : ""}`;
      b.addEventListener("click", () => { st.quant = v || undefined; render(); });
      box.appendChild(b);
    };
    add("", "Auto", "la migliore per la GPU");
    for (const q of quants) add(q.name, q.name, `${fmt(q.size / GIB)} GB`);
  }

  function buildMediaVars() {
    const box = el("msMediaVars");
    const vars = mediaProf?.variants || [];
    el("msMediaVarSec").hidden = vars.length <= 1;
    box.innerHTML = "";
    if (vars.length <= 1) return;
    const add = (v, label, sub) => {
      const b = document.createElement("button");
      b.className = "mset-chip";
      b.dataset.v = v;
      b.innerHTML = `${label}${sub ? `<small>${sub}</small>` : ""}`;
      b.addEventListener("click", () => { st.file = v || undefined; renderMedia(); });
      box.appendChild(b);
    };
    add("", "Auto", "migliore per GPU");
    for (const v of vars) add(v.file, v.name, `${fmt(v.size / GIB)} GB${v.incompatibleQuant ? " ⚠" : ""}`);
  }

  async function open() {
    st = { ...(current() || {}) };
    if (st.useRam && !st.engine) st.engine = "ram"; // settings saved by older versions
    delete st.useRam;
    for (const k of ["id", "updatedAt", "deleted", "quantFiles"]) delete st[k];
    const wanted = acceptedGpus(gpuOption());
    const hw = (snap?.activeHardware || "").toUpperCase();
    plan = (wanted.length === 1 && GPUS.find(([n]) => n === wanted[0].toUpperCase())?.[0])
      || GPUS.find(([n]) => hw.includes(n))?.[0]
      || "L4";
    el("msetGpu").innerHTML = GPUS.map(([n, v]) => `<button data-v="${n}">${n}<small> ${Math.round(v)} GB</small></button>`).join("");
    el("msetGpu").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => { plan = b.dataset.v; render(); }));
    el("msetName").textContent = (model()?.label || modelId()).replace(/^(LLM|Immagini|Video) · /, "");
    el("msetVersion").textContent = "";
    el("msMemOther").innerHTML = "";
    document.querySelectorAll("#msetSheet .mset-help").forEach((h) => (h.hidden = true));
    document.querySelectorAll("#msetSheet .mset-q").forEach((q) => q.classList.remove("on"));
    document.querySelectorAll("#msPresets .btn-chip, #msMediaPresets .btn-chip").forEach((b) => b.classList.remove("on"));

    const mediaMode = isMedia();
    el("msetLlmBody").hidden = mediaMode;
    el("msetMediaBody").hidden = !mediaMode;
    el("msetSheet").hidden = false;
    el("msetScroll").scrollTop = 0;

    if (mediaMode) {
      mediaProf = null;
      el("msMemStatus").textContent = "Carico il profilo memoria del modello…";
      el("msMemStatus").className = "mset-mem-status";
      try {
        mediaProf = await invoke("media_model_profile", { modelId: modelId() });
        isBuiltin = !!mediaProf.builtin;
        el("msMediaArchSec").hidden = isBuiltin;
        el("msMediaCompSec").hidden = isBuiltin;
        if (!isBuiltin) {
          const sel = el("msMediaArch");
          sel.innerHTML = `<option value="">Auto (${mediaProf.archLabel || mediaProf.arch})</option>` +
            (mediaProf.supportedArchs || []).map((a) => `<option value="${a.id}">${a.label} (${a.kind === "video" ? "Video" : "Immagini"})</option>`).join("");
          sel.value = st.arch || "";
          const comps = (mediaProf.companions || []).map((c) => `${c.role.toUpperCase()}: ${c.file.split("/").pop()}`).join(" · ");
          el("msMediaCompInfo").textContent = comps ? `Abbinati in automatico: ${comps}` : "Nessun componente esterno obbligatorio (checkpoint completo o Diffusers).";
          el("msMediaEnc").value = st.customEncoder || "";
          el("msMediaVae").value = st.customVae || "";
        }
        el("msDefSteps").value = st.defaultSteps ?? "";
        el("msDefCfg").value = st.defaultCfg ?? "";
        el("msDefSampler").value = st.defaultSampler || "";
        el("msDefSched").value = st.defaultScheduler || "";
        el("msDefShift").value = st.defaultShift ?? "";
        el("msDefFps").value = st.defaultFps ?? "";
        el("msDefFpsWrap").hidden = mediaProf.kind !== "video";
        el("msDefTriggers").value = Array.isArray(st.triggerWords) ? st.triggerWords.join(", ") : (st.triggerWords || "");
        buildMediaVars();
        renderMedia();
      } catch (e) {
        el("msMemStatus").textContent = `Profilo non disponibile: ${errText(e)}`;
      }
      return;
    }

    if (el("msVisSec")) el("msVisSec").hidden = !model()?.supportsVision;
    el("msMemStatus").textContent = "Leggo la struttura del modello da Hugging Face… la prima volta può volerci fino a un minuto, poi è immediato.";
    el("msMemStatus").className = "mset-mem-status";
    buildSteps(1048576);
    el("msCtxNum").value = "";
    quants = [];
    buildQuants();
    paintControls();
    try {
      const r = await invoke("model_quants", { modelId: modelId() });
      quants = r.quants || [];
      isBuiltin = !!r.builtin;
      buildQuants();
    } catch (e) {
      el("msMemStatus").textContent = `Calcolo non disponibile: ${errText(e)}`;
    }
    render();
  }
  const close = () => { el("msetSheet").hidden = true; };

  async function applyPreset(p) {
    document.querySelectorAll("#msPresets .btn-chip").forEach((b) => b.classList.toggle("on", b.dataset.preset === p));
    const keep = { quant: st.quant, engram: st.engram, cpuMoe: st.cpuMoe, engine: st.engine, loops: st.loops };
    if (p === "auto") st = st.engine ? { engine: st.engine } : {};
    else if (p === "fast") st = { ...keep, slots: 1, ctx: 32768 };
    else {
      st = p === "ctx" ? { ...keep, kvK: "q8_0", kvV: "q4_0", slots: 1 } : { ...keep, kvK: "f16", kvV: "f16", slots: 1 };
      const a = await factsFor(plan, st.quant);
      if (!a.error) {
        const e = full(a, vramOf(plan), { ...st, ctx: 0 });
        st.ctx = floorK(e.fit);
      }
    }
    await render();
  }

  function applyMediaPreset(p) {
    document.querySelectorAll("#msMediaPresets .btn-chip").forEach((b) => b.classList.toggle("on", b.dataset.mpreset === p));
    if (p === "auto") st = {};
    else if (p === "quality") st = { ...st, precision: "bf16", cpuOffload: "gpu", vaeTiling: false, cacheNone: undefined };
    else if (p === "vram") st = { ...st, precision: "fp8", cpuOffload: "cpu", vaeTiling: true };
    else if (p === "safe") st = { ...st, precision: "fp8", cpuOffload: "cpu", vaeTiling: true, cacheNone: true };
    renderMedia();
  }

  async function put(entry) {
    await invoke("model_settings_put", { entry });
    await reload();
    try { scheduleSync(800); } catch (_) {}
  }
  async function save() {
    let e;
    if (isMedia()) {
      const numOrUndef = (id) => { const v = parseFloat(el(id)?.value); return Number.isFinite(v) && v > 0 ? v : undefined; };
      const strOrUndef = (id) => { const v = el(id)?.value?.trim(); return v || undefined; };
      const trig = strOrUndef("msDefTriggers");
      e = {
        id: modelId(),
        ...st,
        arch: strOrUndef("msMediaArch"),
        customEncoder: isBuiltin ? undefined : strOrUndef("msMediaEnc"),
        customVae: isBuiltin ? undefined : strOrUndef("msMediaVae"),
        defaultSteps: numOrUndef("msDefSteps"),
        defaultCfg: numOrUndef("msDefCfg"),
        defaultSampler: strOrUndef("msDefSampler"),
        defaultScheduler: strOrUndef("msDefSched"),
        defaultShift: numOrUndef("msDefShift"),
        defaultFps: numOrUndef("msDefFps"),
        triggerWords: trig ? trig.split(",").map((x) => x.trim()).filter(Boolean) : undefined,
      };
      for (const k of Object.keys(e)) if (e[k] === undefined || e[k] === "") delete e[k];
    } else {
      // useRam: older app versions on the other devices read only that
      e = { id: modelId(), ...st, fallback: el("msFallback").checked || undefined, useRam: st.engine === "ram" || undefined };
      if (e.vision === "auto") delete e.vision;
      for (const k of Object.keys(e)) if (e[k] === undefined || e[k] === "" || e[k] === 0) delete e[k];
      if (e.quant && isBuiltin) e.quantFiles = (quants.find((q) => q.name === e.quant) || {}).files;
    }
    const manual = Object.keys(e).some((k) => k !== "id");
    try {
      await put(manual ? e : { id: e.id, deleted: true });
      notify(manual ? "Impostazioni salvate: valgono dal prossimo avvio del server." : "Torni alle impostazioni automatiche.", "ok", 3500);
      close();
    } catch (err) { notify(errText(err)); }
  }
  async function reset() {
    try { await put({ id: modelId(), deleted: true }); notify("Torni alle impostazioni automatiche.", "ok", 3000); close(); } catch (err) { notify(errText(err)); }
  }

  function wire() {
    el("btnModelSettings")?.addEventListener("click", async () => { await reload(); open(); });
    el("msetClose")?.addEventListener("click", close);
    el("msetSheet")?.addEventListener("click", (e) => { if (e.target === el("msetSheet")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("msetSheet").hidden) close(); });
    el("msetSave")?.addEventListener("click", save);
    // the memory stays in sight while the settings that change it are further down
    if (el("msTop")) {
      new IntersectionObserver(([x]) => el("msTop").classList.toggle("on", !x.isIntersecting && x.boundingClientRect.top < x.rootBounds?.top), { root: el("msetScroll") }).observe(el("msMemLegend"));
      el("msTop").addEventListener("click", () => el("msetScroll").scrollTo({ top: 0, behavior: "smooth" }));
    }
    el("msetReset")?.addEventListener("click", reset);
    el("msFallback")?.addEventListener("change", () => { st.fallback = el("msFallback").checked || undefined; });
    el("msGuide")?.addEventListener("click", () => {
      const hs = [...document.querySelectorAll("#msetSheet .mset-help")];
      const show = hs.some((h) => h.hidden);
      hs.forEach((h) => (h.hidden = !show));
      document.querySelectorAll("#msetSheet .mset-q").forEach((q) => q.classList.toggle("on", show));
    });
    document.querySelectorAll("#msetSheet .mset-q").forEach((q) => q.addEventListener("click", () => {
      const h = document.querySelector(`#msetSheet .mset-help[data-for="${q.dataset.help}"]`);
      if (h) { h.hidden = !h.hidden; q.classList.toggle("on", !h.hidden); }
    }));
    document.querySelectorAll("#msPresets .btn-chip").forEach((b) => b.addEventListener("click", () => applyPreset(b.dataset.preset)));
    document.querySelectorAll("#msMediaPresets .btn-chip").forEach((b) => b.addEventListener("click", () => applyMediaPreset(b.dataset.mpreset)));
    document.querySelectorAll("#msetSheet .seg[data-key]").forEach((g) => g.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      const k = g.dataset.key;
      const v = b.dataset.v;
      st[k] = v === "" || (k === "vision" && v === "auto") ? undefined : NUM_KEYS.includes(k) ? parseInt(v, 10) : v;
      document.querySelectorAll("#msPresets .btn-chip").forEach((x) => x.classList.remove("on"));
      render();
    })));
    document.querySelectorAll("#msetMediaBody .seg[data-mkey]").forEach((g) => g.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      const k = g.dataset.mkey;
      const v = b.dataset.v;
      if (v === "") st[k] = undefined;
      else if (k === "vaeTiling" || k === "cacheNone") st[k] = v === "true";
      else st[k] = v;
      document.querySelectorAll("#msMediaPresets .btn-chip").forEach((x) => x.classList.remove("on"));
      renderMedia();
    })));
    el("msMediaArch")?.addEventListener("change", () => { st.arch = el("msMediaArch").value || undefined; renderMedia(); });
    el("msCtxAuto")?.addEventListener("click", () => { st.ctx = undefined; render(); });
    el("msCtx")?.addEventListener("input", () => { st.ctx = fromSlider(parseInt(el("msCtx").value, 10)); render(); });
    el("msCtxNum")?.addEventListener("change", () => {
      const k = parseInt(el("msCtxNum").value, 10);
      if (Number.isFinite(k) && k > 0) st.ctx = Math.min(ctxMax, Math.max(MIN_CTX, k * 1024));
      render();
    });
    el("msMoe")?.addEventListener("input", () => { st.cpuMoe = parseInt(el("msMoe").value, 10) || undefined; render(); });
    el("selectModel")?.addEventListener("change", updateState);
    setTimeout(reload, 1500);
    setInterval(() => { if (!document.hidden) reload(); }, 60000);
    setInterval(() => { if (!document.hidden) updateState(); }, 2000);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
