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

  const fmt = (g) => figures(g >= 10 ? g.toFixed(0) : g.toFixed(1));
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
  // Can they start it? true, false (tried, it said no) or null: it is found out at the first start (engines.rs). No list here.
  const ftCompat = (a) => a?.freetoken ?? null;
  const stCompat = (a) => (a?.arch === "nemochonk" ? true : a?.strata ?? null);
  const ENGINE = { gpu: "Solo GPU", ram: "GPU + RAM", freetoken: "FreeToken", strata: "Strata" };
  const ramBudget = (g) => Math.max(0, (HOST_RAM[g] || 12.7) - 7); // same formula as hub.rs / remote_start.py

  // ------------------------------------------------------------------ storage + Server tab label
  async function reload() {
    try { saved = await invoke("model_settings_get"); } catch (_) { saved = []; }
    updateState();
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
    const b = el("btnModelSettings"), ok = isLlm() || isMedia(), c = current(), k = c ? choice(c) : "auto";
    // written only when it changes: this runs every 2 s and every write wakes the page watchers
    if (b.hidden !== !ok) b.hidden = !ok;
    if (el("svToTune").hidden !== !ok) el("svToTune").hidden = !ok;
    say("msetState", k === "auto" ? "" : k ? NAMES[k] : "Regolato a mano");
    say("svTuneSub", k === "auto" ? "Ora automatico" : k ? NAMES[k] : "Regolato a mano");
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
        .then((a) => {
          if (!a || a.error) { arch.delete(key); return a || { error: "nessun dato sul modello" }; }
          return a;
        })
        .catch((e) => { arch.delete(key); return { error: errText(e) }; }));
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

  // ------------------------------------------------------------------ the window
  // Two ways of looking at the same settings, remembered on every device: "Semplice", if it fits and four ready choices;
  // "Esperto", every number and every control. What is computed is the same.
  const card = () => el("msetSheet").firstElementChild, pro = () => localStorage.getItem("modelView") === "pro";
  const span = (t) => { const x = document.createElement("span"); x.textContent = t; return x; };
  const say = (id, t) => { const e = el(id); if (e && e.textContent !== t) e.textContent = t; };
  let shape = ""; // of the pairs, on a wide window

  const tenth = (g) => figures(Math.round(g * 10) / 10);
  /** What fills the memory of the GPU: [name, GB] of the model, of what it has in mind, of the system. */
  function drawMemory(parts, used, vram, fits) {
    Cells.set(el("msMemBar"), ...parts.map(([, gb]) => gb / Math.max(vram, used)));
    say("msTotal", `${tenth(used)} di ${tenth(vram)} GB`);
    el("msMemLegend").replaceChildren(...[...parts, ["Liberi", Math.max(0, vram - used)]].map(([name, gb], k) => { const x = document.createElement("span"), i = document.createElement("i"); i.className = "wcsf"[k]; x.append(i, span(name), span(fmt(gb))); return x; }));
    el("msFit").classList.toggle("no", !fits);
  }
  /** A slider full up to its handle; after `fits` (0-1) the choice does not fit in the memory. */
  function paintSlide(x, fits = 1) {
    x.parentNode.style.setProperty("--v", String((x.value - x.min) / Math.max(1, x.max - x.min)));
    x.parentNode.style.setProperty("--fits", String(Math.max(0, Math.min(1, fits))));
  }
  /** What it uses, one line each: [name, value]. */
  function facts(list) {
    const l = list.filter((x) => x && x[1] !== undefined && x[1] !== "");
    el("msFacts").replaceChildren(...l.map(([n, v]) => { const x = document.createElement("span"), a = document.createElement("small"), b = document.createElement("b"); a.textContent = n; b.textContent = v; x.append(a, b); return x; }));
  }
  const fits = (g, sub, ok) => { const b = document.createElement("button"); b.type = "button"; b.dataset.v = g; b.innerHTML = "<b></b><small></small><small></small>"; b.children[0].textContent = g; b.children[1].textContent = `${tenth(vramOf(g))} GB`; b.children[2].textContent = sub; b.classList.toggle("no", ok === false); b.setAttribute("aria-pressed", String(g === plan)); b.addEventListener("click", () => { SoundFX.click(); plan = g; render(); }); return b; };
  /** One tile for each GPU. In the simple view only those of the account, without the numbers. */
  function drawGpus(list) {
    el("msetGpu").replaceChildren(...list.map((x) => fits(x.g, x.ok == null ? "…" : x.ok ? x.say : "Non ci sta", x.ok)));
    const mine = everyGpu().map((g) => String(g).toUpperCase()), some = list.filter((x) => mine.includes(x.g)), few = some.length ? some : list.filter((x) => /^(T4|L4|A100|G4)$/.test(x.g));
    el("msGpuEasy").replaceChildren(...few.map((x) => { const b = fits(x.g, "", x.ok); b.lastChild.remove(); b.lastChild.textContent = x.ok == null ? "…" : x.ok ? "Ci sta" : "No"; return b; }));
    for (const r of [el("msetGpu"), el("msGpuEasy")]) r.style.setProperty("--k", r.children.length <= 4 ? r.children.length : 3);
  }

  let ctxMax = 1048576;
  const MIN_CTX = 4096;
  const toSlider = (ctx) => Math.round((Math.log(Math.max(MIN_CTX, ctx) / MIN_CTX) / Math.log(ctxMax / MIN_CTX)) * 1000);
  const fromSlider = (v) => Math.min(ctxMax, Math.max(MIN_CTX, Math.round((MIN_CTX * Math.pow(ctxMax / MIN_CTX, v / 1000)) / 1024) * 1024));
  const floorK = (n) => Math.max(MIN_CTX, Math.floor(n / 1024) * 1024);
  const exact = (n) => n.toLocaleString(I18N.locale);
  function buildSteps(train) { ctxMax = Math.max(8192, Math.floor(train || 1048576)); el("msCtxNum").max = String(Math.floor(ctxMax / 1024)); }

  // ------------------------------------------------------------------ the ready choices
  const EASY = { auto: {}, ctx: { kvK: "q8_0", kvV: "q4_0", slots: 1 }, quality: { kvK: "f16", kvV: "f16", slots: 1 }, fast: { slots: 1, ctx: 32768 } };
  const EASY_MEDIA = { auto: {}, quality: { precision: "bf16", cpuOffload: "gpu", vaeTiling: false }, vram: { precision: "fp8", cpuOffload: "cpu", vaeTiling: true }, safe: { precision: "fp8", cpuOffload: "cpu", vaeTiling: true, cacheNone: true } };
  const clean = (o) => { const e = {}; for (const k of Object.keys(o || {}).sort()) if (!["id", "updatedAt", "deleted", "quantFiles", "useRam"].includes(k) && o[k] !== undefined && o[k] !== "" && o[k] !== 0 && !(k === "vision" && o[k] === "auto") && !(Array.isArray(o[k]) && !o[k].length)) e[k] = o[k]; return e; };
  const same = (a, b) => JSON.stringify(clean(a)) === JSON.stringify(clean(b));
  /** Which of the ready choices these settings are: "" if somebody has changed something by hand. The longest context depends on the GPU. */
  function choice(s, media = isMedia()) {
    const c = clean(s);
    for (const [k, v] of Object.entries(media ? EASY_MEDIA : EASY)) if (same(k === "ctx" || k === "quality" ? (media ? c : { ...c, ctx: undefined }) : c, v) && (media || k === "auto" || k === "fast" || c.ctx)) return k;
    return "";
  }
  const NAMES = { auto: "Automatico", ctx: "Più contesto", quality: "Più qualità", fast: "Più veloce", vram: "Più leggero", safe: "Prudente" };
  async function applyPreset(p) {
    if (isMedia()) { st = { ...EASY_MEDIA[p] }; fillFields(); return render(); }
    st = { ...EASY[p] };
    if (p === "ctx" || p === "quality") {
      const a = await factsFor(plan, st.quant);
      if (!a.error) st.ctx = floorK(full(a, vramOf(plan), { ...st, ctx: 0 }).fit);
    }
    await render();
  }

  // ------------------------------------------------------------------ the controls
  const pressed = (box, v) => box?.querySelectorAll("button").forEach((b) => b.setAttribute("aria-pressed", String((b.dataset.v || "") === v)));
  function paintControls() {
    el("msMode").querySelectorAll("button").forEach((b) => b.classList.toggle("on", (b.dataset.mode === "pro") === pro()));
    const now = choice(st);
    el(isMedia() ? "msMediaPresets" : "msPresets").querySelectorAll("button").forEach((b) => b.setAttribute("aria-pressed", String((b.dataset.preset || b.dataset.mpreset) === now)));
    if (isMedia()) {
      for (const k of MEDIA_SEG_KEYS) pressed(document.querySelector(`#msetMediaBody [data-mkey="${k}"]`), st[k] === undefined ? "" : String(st[k]));
      pressed(el("msMediaVars"), st.file || "");
    } else {
      for (const k of KEYS) pressed(document.querySelector(`#msetLlmBody [data-key="${k}"]`), String(st[k] ?? (k === "vision" ? "auto" : "")));
      pressed(el("msQuant"), st.quant || ""); pressed(el("msFall"), st.fallback ? "1" : "");
      el("msCtxAuto").setAttribute("aria-pressed", String(!st.ctx));
      if (st.ctx) { el("msCtx").value = String(toSlider(st.ctx)); if (document.activeElement !== el("msCtxNum")) el("msCtxNum").value = String(Math.round(st.ctx / 1024)); }
      el("msMoe").value = String(st.cpuMoe || 0);
    }
    dirty();
  }
  /** The value of a setting, beside its name: chosen by hand it is orange. */
  function value(id, t, mine) { say(id, t); el(id)?.classList.toggle("mine", !!mine); }
  function dirty() { const y = !same(entry(), current()); if (el("msetSave").hidden === y) { el("msetSave").hidden = !y; if (y && !matchMedia("(prefers-reduced-motion: reduce)").matches) el("msetSave").animate([{ opacity: 0, transform: "scale(.92)" }, { opacity: 1, transform: "none" }], { duration: 260, easing: "cubic-bezier(.05, .7, .1, 1)" }); } }

  /** On a wide window the settings stand in pairs as tall as each other; one that has no partner takes the whole line. */
  function pairs() {
    const box = isMedia() ? el("msetMediaBody") : el("msetLlmBody"), wide = getComputedStyle(box).gridTemplateColumns.split(" ").length > 1;
    const list = [...box.children].filter((e) => !e.hidden), key = `${wide}|${box.clientWidth}|${list.map((e) => e.id + e.querySelectorAll("button, input").length)}|${window.I18N?.lang}`;
    if (key === shape || !pro()) return;
    shape = key;
    list.forEach((e) => { e.classList.remove("alone"); e.style.order = ""; });
    if (!wide) return;
    // Measure heights in a single read pass before mutating order/classes
    const heights = new Map(list.map((e) => [e, e.scrollHeight]));
    let n = 0;
    const alone = [];
    for (const h of [...new Set(list.map((e) => e.dataset.h))]) {
      const l = list.filter((e) => e.dataset.h === h);
      if (h === "wide") { alone.push(...l); continue; }
      while (l.length > 1) {
        const [a, b] = l.splice(0, 2);
        a.style.order = b.style.order = String(++n);
        if (Math.abs(heights.get(a) - heights.get(b)) > 28) { a.classList.add("alone"); b.classList.add("alone"); } // too different: one after the other
      }
      alone.push(...l);
    }
    // those left over from different groups keep company to each other, if they are as tall
    while (alone.length) {
      const a = alone.shift(), k = a.dataset.h === "wide" ? -1 : alone.findIndex((b) => b.dataset.h !== "wide" && Math.abs(heights.get(a) - heights.get(b)) <= 28);
      a.style.order = String(++n);
      if (k < 0) a.classList.add("alone"); else alone.splice(k, 1)[0].style.order = String(n);
    }
  }

  function renderMedia() {
    paintControls();
    if (!mediaProf) return;
    const vram = vramOf(plan), e = estimateMedia(mediaProf, vram, st), y = (x, a, b) => (x ? a : b);
    const auto = (mine, t) => (mine ? t : `Auto, ${t}`);
    value("msMediaVarVal", auto(st.file, e.variantName), st.file);
    value("msPrecVal", auto(st.precision, y(e.useFp8, "FP8", "BF16")), st.precision);
    value("msOffVal", auto(st.cpuOffload, y(e.cpuOff, "CPU", "GPU")), st.cpuOffload);
    value("msTileVal", auto(st.vaeTiling !== undefined, y(e.tiling, "Sì", "No")), st.vaeTiling !== undefined);
    value("msCacheVal", y(st.cacheNone, "Senza", "Auto"), st.cacheNone);
    value("msBackVal", auto(st.backend, y(e.backend === "diffusers", "Diffusers", "ComfyUI")), st.backend);
    value("msArchVal", "", st.arch);
    drawMemory([["Modello", e.denoiser], ["Encoder", e.aux], ["Lavoro", e.act]], e.used, vram, e.fits);
    say("msWord", e.fits ? `Ci sta sulla ${plan}` : `Non ci sta sulla ${plan}`);
    const tips = [];
    if (!e.useFp8) tips.push("precisione FP8");
    if (!e.cpuOff) tips.push("lettura della richiesta sulla CPU");
    if (!e.tiling) tips.push("disegno a pezzi");
    say("msLine", e.fits ? `${e.variantName}, ${y(e.useFp8, "FP8", "BF16")}` : tips.length ? `Prova: ${tips.map((x) => I18N.t(x)).join(", ")}, oppure una GPU più grande.` : "Serve una GPU con più memoria.");
    facts([["Architettura", mediaProf.archLabel || e.variantName], ["Motore", y(e.backend === "diffusers", "Diffusers", "ComfyUI")], ["File", e.variantName], ["Precisione", y(e.useFp8, "FP8", "BF16")], ["Lettura della richiesta", y(e.cpuOff, "Sulla CPU", "Sulla GPU")], ["Disegno a pezzi", y(e.tiling, "Sì", "No")], ["Cache", y(st.cacheNone, "Senza", "In RAM")], ["RAM del computer", `${fmt(e.ram)} GB`], ["Origine", y(mediaProf.builtin, "Dell'app", "Pagina Modelli")]]);
    el("msMemStatus").replaceChildren();
    drawGpus(GPUS.map(([g, v]) => { const x = estimateMedia(mediaProf, v, st); return { g, ok: x.fits, say: "Ci sta" }; }));
    pairs();
  }

  async function render() {
    if (isMedia()) { renderMedia(); return; }
    paintControls();
    const my = ++seq, vram = vramOf(plan), a = await factsFor(plan, st.quant);
    if (my !== seq) return;
    el("msFit").classList.remove("busy");
    if (a.error) {
      say("msWord", "Calcolo non disponibile"); say("msLine", String(a.error)); say("msTotal", ""); el("msMemStatus").textContent = String(a.error); el("msMemLegend").replaceChildren(); facts([]);
      drawGpus(GPUS.map(([g]) => ({ g, ok: null }))); pairs();
      return;
    }
    if (ctxMax !== Math.floor(a.trainCtx)) buildSteps(a.trainCtx);
    const eng = st.engine || a.engine || "gpu", compat = ftCompat(a), stOk = stCompat(a);
    const ft = eng === "freetoken" && compat !== false; // not compatible: llama.cpp runs, its settings stay
    const st1 = eng === "strata" && stOk !== false, nemo = st1 && a.arch === "nemochonk"; // files of its own, one conversation at a time
    el("msMoeSec").hidden = !a.moeLayers || eng === "freetoken" || st1;
    el("msMoe").max = String(a.moeLayers || 0);
    el("msEngramSec").hidden = !a.engram || st1;
    el("msLoopsSec").hidden = !a.loops || st1;
    document.querySelectorAll("#msLoopsSec .sv-chips button").forEach((b) => { b.hidden = Number(b.dataset.v) > a.maxLoops; });
    el("msKvSec").hidden = el("msBatchSec").hidden = ft || st1;
    el("msSpecSec").hidden = ft;
    el("msSlotsSec").hidden = nemo;
    // can they start it? It is found out by trying, and remembered (engines.rs)
    for (const [k, ok] of [["freetoken", compat], ["strata", stOk]]) { const x = document.querySelector(`#msFtSec [data-v="${k}"] small`), t = ok ? "Lo conosce" : ok === false ? "Non lo conosce" : "Si scopre"; if (x.textContent !== t) x.textContent = t; }
    const why = {
      gpu: a.moeLayers ? "il modello entra tutto nella GPU, la scelta più veloce." : "il modello non è MoE: nella RAM andrebbe a circa 1 token al secondo.",
      ram: "il modello non entra nella GPU: gli esperti che avanzano vanno nella RAM.",
      freetoken: "il modello non entra nella GPU: esperti nella RAM, i più usati in cache sulla GPU.",
    };
    const notes = [];
    if (!st.engine) notes.push(`Automatico su ${plan}: ${ENGINE[eng] || eng}, perché ${why[eng] || ""}`);
    if (eng === "freetoken" && compat === false) notes.push(`FreeToken non supporta ancora l'architettura «${a.arch}» di questo modello: partirà llama.cpp con GPU + RAM.`);
    else if (eng === "freetoken" && compat === null) notes.push("FreeToken non ha ancora provato questo modello: se non lo conosce, parte llama.cpp con GPU + RAM.");
    else if (eng === "freetoken" && a.moeLayers) {
      notes.push(`Su ${plan}: esperti nella RAM (fino a ~${fmt(ramBudget(plan))} GB), i più usati in cache sulla GPU.`);
      if (plan === "T4") notes.push("Sulla T4 non è garantito: se non parte, torna a llama.cpp.");
    } else if (eng === "freetoken") notes.push("Questo modello non è MoE: FreeToken lo tiene tutto sulla GPU, come llama.cpp.");
    if (eng === "strata") {
      if (stOk === false) notes.push("L'ultima volta Strata non conosceva questo modello: se è ancora così, parte llama.cpp con GPU + RAM.");
      else if (stOk === null) notes.push("Strata non ha ancora provato questo modello: se non lo conosce, parte llama.cpp con GPU + RAM.");
      else if (nemo) {
        if (a.stNemo) notes.push(`Strata usa una versione di NemoChonk preparata dai suoi autori (${a.stNemo.name}, ${fmt(a.stNemo.gib)} GB), non i file GGUF della lista.`);
        notes.push("Una conversazione alla volta.");
      } else notes.push("Il primo avvio prepara i file del modello: qualche minuto in più e altrettanto spazio sul disco.");
      if (stOk !== false) notes.push("Se non parte, torna a llama.cpp.");
    }
    if (eng === "ram" && !a.moeLayers) notes.push("Solo per modelli MoE: un modello normale nella RAM andrebbe a circa 1 token al secondo.");
    else if (eng === "ram") notes.push(`Su ${plan}: fino a ~${fmt(ramBudget(plan))} GB di esperti nella RAM della macchina.`);
    el("msFtNote").replaceChildren(...notes.flatMap((t, k) => (k ? [" ", span(t)] : [span(t)])));
    const e = full(a, vram, st), free = vram - e.used, ok = e.fits, inRam = e.autoMoe || e.ft || (e.st && e.moeOff > 0);
    if (e.autoMoe && !st.cpuMoe) el("msMoe").value = String(e.autoMoe);
    paintSlide(el("msMoe")); say("msMoeNum", el("msMoe").value);
    // the context: up to where it fits. Nothing fits (e.g. "Solo GPU" with a model bigger than the GPU): it says what to do instead
    const none = e.fit < MIN_CTX;
    if (!st.ctx) { el("msCtx").value = String(toSlider(e.ctx)); if (document.activeElement !== el("msCtxNum")) el("msCtxNum").value = none ? "" : String(Math.round(e.ctx / 1024)); }
    paintSlide(el("msCtx"), none ? 0 : Math.min(1, toSlider(e.fit) / 1000));
    el("msCtxSec").classList.toggle("none", none); el("msCtx").disabled = el("msCtxNum").disabled = none;
    say("msCtxFit", !none ? `Sulla ${plan} ci sta fino a ${exact(floorK(e.fit))} token, il modello arriva a ${kfmt(a.trainCtx)}`
      : a.moeLayers && eng === "gpu" ? `Con Solo GPU il modello non ci sta sulla ${plan}: scegli Automatico, GPU + RAM, FreeToken o Strata`
      : `Sulla ${plan} non resta spazio per il contesto: scegli una versione più piccola o una GPU più grande`);
    const slotsAuto = vram < 19.5 ? 2 : vram < 29.3 ? 3 : 4, V = { auto: vram >= 30 ? "gpu" : "cpu" }, vis = st.vision || V.auto, bat = [st.batch || (vram >= 37 ? 2048 : 1024), st.ubatch || 512], egr = st.engram || (vram < 20 ? "disk" : "ram");
    const auto = (mine, t) => (mine ? t : `Auto, ${t}`), VIS = { gpu: "GPU", cpu: "CPU", off: "Spenta" }, version = nemo && a.stNemo ? a.stNemo.name : st.quant || a.version;
    value("msFtVal", auto(st.engine, ENGINE[eng] || eng), st.engine);
    value("msQuantVal", auto(st.quant, version), st.quant);
    value("msCtxVal", none ? "Non ci sta" : auto(st.ctx, `${exact(e.ctx)} token`), st.ctx);
    value("msMoeVal", st.cpuMoe ? `${st.cpuMoe} di ${a.moeLayers} strati` : e.autoMoe ? `Auto, ${e.autoMoe} di ${a.moeLayers} strati` : "Nessuno", st.cpuMoe);
    say("msMoeUnder", e.moeOff > .05 ? `Libera ${fmt(e.moeOff)} GB, ma scrive più piano` : "Tutto sulla GPU");
    value("msKvVal", auto(st.kvK || st.kvV, e.kK === e.kV ? e.kK : `${e.kK}/${e.kV}`), st.kvK || st.kvV);
    value("msSlotsVal", st1 && !st.slots ? "Auto" : auto(st.slots, String(slotsAuto)), st.slots);
    value("msVisVal", st1 && !st.vision ? "Auto" : auto(st.vision, VIS[vis] || vis), st.vision);
    value("msEngramVal", auto(st.engram, egr === "disk" ? "Disco" : "RAM"), st.engram);
    value("msLoopsVal", auto(st.loops, String(a.loops || "")), st.loops);
    value("msSpecVal", st.spec ? "Spenta" : "Auto", st.spec);
    value("msBatchVal", auto(st.batch || st.ubatch, `${bat[0]}/${bat[1]}`), st.batch || st.ubatch);
    value("msFallVal", st.fallback ? "Lo accorcia" : "Si ferma", st.fallback);

    drawMemory([["Modello", e.weights], ["Contesto", e.context], ["Sistema", e.system]], e.used, vram, ok);
    say("msWord", !ok ? `Non ci sta sulla ${plan}` : inRam ? `Ci sta su ${plan} + RAM` : `Ci sta sulla ${plan}`);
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
    const flat = (p) => (Array.isArray(p) ? p.flatMap((t, m) => (m && t !== "." && t !== ", oppure" ? [" ", span(t)] : [span(t)])) : [span(p)]);
    el("msMemStatus").replaceChildren(...parts.flatMap((p, k) => [...(k ? [" "] : []), ...flat(p)]));
    if (ok) say("msLine", [version, `contesto ${kfmt(e.ctx)}`, a.estTps > 0 && !e.st ? `circa ${a.estTps} token/s` : ""].filter(Boolean).join(", "));
    else el("msLine").replaceChildren(...flat(parts[parts.length - (e.ram > .5 && parts.length > 1 && /RAM/.test(String(parts[parts.length - 1])) ? 2 : 1)]));
    facts([
      ["Motore", eng === "gpu" ? "llama.cpp, solo GPU" : eng === "ram" ? "llama.cpp, GPU + RAM" : ENGINE[eng] || eng],
      ["Versione", version], ["Contesto", none ? "—" : `${exact(e.ctx)} token`],
      !st1 && ["Cache K e V", `${e.kK} e ${e.kV}`], !(st1 && (nemo || !st.slots)) && ["Chat insieme", String(st.slots || slotsAuto)],
      model()?.supportsVision && !(st1 && !st.vision) && ["Immagini", { gpu: "Sulla GPU", cpu: "Sulla CPU", off: "Spenta" }[vis]],
      a.expertCount > 0 && ["Esperti attivi", `${a.expertUsed || "?"} di ${a.expertCount}`], a.moeLayers && ["Esperti in RAM", `${fmt(e.moeOff)} GB`],
      a.engram && !st1 && ["Memoria Engram", egr === "disk" ? "Su disco" : "In RAM"], a.loops && !st1 && ["Cicli di ragionamento", String(st.loops || a.loops)],
      !ft && !st1 && ["Batch e micro", `${bat[0]} e ${bat[1]}`], ["RAM del computer", `${fmt(e.ram)} di ${fmt(HOST_RAM[plan] || 12.7)} GB`],
      ["Contesto massimo", kfmt(a.trainCtx)], a.estTps > 0 && !e.st && ["Velocità stimata", `${a.estTps} token/s`],
    ]);
    // a version that does not fit even alone
    document.querySelectorAll("#msQuant button").forEach((c) => {
      const q = quants.find((x) => x.name === c.dataset.v);
      let onGpu = q ? q.size / GIB - a.cpuGiB - a.tokEmbdGiB : 0;
      if (q && eng !== "gpu" && a.moeLayers && a.weightsGiB > 0) onGpu -= Math.min(a.expertsGiB * (q.size / GIB) / a.weightsGiB, ramBudget(plan)); // its experts may go to the RAM
      c.classList.toggle("no", !!q && onGpu > vram * 0.92);
    });
    pairs();
    if (!el("msetGpu").children.length) drawGpus(GPUS.map(([g]) => ({ g, ok: null })));
    const others = await Promise.all(GPUS.map(async ([g, v]) => [g, v, await factsFor(g, st.quant)]));
    if (my !== seq) return;
    drawGpus(others.map(([g, v, f]) => { if (f.error) return { g, ok: null }; const x = full(f, v, st); return { g, ok: x.fits, say: f.estTps > 0 && !x.st ? `${f.estTps} token/s` : x.autoMoe || x.ft || (x.st && x.moeOff > 0) ? "Con la RAM" : "Ci sta" }; }));
  }

  // ------------------------------------------------------------------ lists that depend on the model
  function chips(box, list, pick) { box.replaceChildren(...list.map(([v, t, sub]) => { const b = document.createElement("button"); b.type = "button"; b.dataset.v = v; b.append(t); if (sub) { const x = document.createElement("small"); x.textContent = sub; b.append(x); } b.addEventListener("click", () => { SoundFX.click(); pick(v || undefined); render(); }); return b; })); }
  const buildQuants = () => chips(el("msQuant"), [["", "Auto"], ...quants.map((q) => [q.name, q.name, `${fmt(q.size / GIB)} GB`])], (v) => { st.quant = v; });
  function buildMediaVars() {
    const vars = mediaProf?.variants || [];
    el("msMediaVarSec").hidden = vars.length <= 1;
    chips(el("msMediaVars"), [["", "Auto"], ...vars.map((v) => [v.file, v.name, `${fmt(v.size / GIB)} GB${v.incompatibleQuant ? " ⚠" : ""}`])], (v) => { st.file = v; });
  }
  const FIELDS = { msMediaEnc: "customEncoder", msMediaVae: "customVae", msDefSteps: "defaultSteps", msDefCfg: "defaultCfg", msDefSampler: "defaultSampler", msDefSched: "defaultScheduler", msDefShift: "defaultShift", msDefFps: "defaultFps", msDefTriggers: "triggerWords" };
  function fillFields() { for (const [id, k] of Object.entries(FIELDS)) el(id).value = Array.isArray(st[k]) ? st[k].join(", ") : st[k] ?? ""; const a = el("msMediaArch"); if (a.options.length) a.value = st.arch || ""; }
  function readField(id) {
    const k = FIELDS[id], t = el(id).value.trim(), n = parseFloat(t);
    st[k] = !t ? undefined : el(id).type === "number" ? (Number.isFinite(n) && n > 0 ? n : undefined) : k === "triggerWords" ? t.split(",").map((x) => x.trim()).filter(Boolean) : t;
    paintControls();
  }

  /** The way of looking at it, chosen here or on another device. */
  function look() { card().classList.toggle("is-pro", pro()); shape = ""; if (!el("msetSheet").hidden) { paintControls(); pairs(); } }
  async function open(from) {
    st = { ...(current() || {}) };
    if (st.useRam && !st.engine) st.engine = "ram"; // settings saved by older versions
    delete st.useRam;
    for (const k of ["id", "updatedAt", "deleted", "quantFiles"]) delete st[k];
    const wanted = acceptedGpus(gpuOption()), hw = (snap?.activeHardware || "").toUpperCase();
    plan = (wanted.length === 1 && GPUS.find(([n]) => n === wanted[0].toUpperCase())?.[0]) || GPUS.find(([n]) => hw.includes(n))?.[0] || "L4";
    say("msetName", ServerPage.title(model()?.label || modelId()).name);
    document.querySelectorAll("#msetSheet .mset-help").forEach((h) => (h.hidden = true));
    document.querySelectorAll("#msetSheet .mset-q").forEach((q) => q.setAttribute("aria-expanded", "false"));
    document.querySelector("#msetSheet .sv-back").hidden = !from;
    const media = isMedia();
    el("msetLlmBody").hidden = el("msPresets").hidden = media; el("msetMediaBody").hidden = el("msMediaPresets").hidden = !media;
    look();
    // the shape it will have, at once: nothing jumps when the numbers come
    say("msWord", "Calcolo…"); say("msTotal", ""); say("msLine", ""); el("msFit").classList.add("busy"); el("msFit").classList.remove("no"); Cells.set(el("msMemBar"), 0, 0, 0);
    el("msMemStatus").replaceChildren(); el("msMemLegend").replaceChildren(); facts([]); drawGpus(GPUS.map(([g]) => ({ g, ok: null })));
    if (!media) { el("msVisSec").hidden = !model()?.supportsVision; buildSteps(1048576); el("msCtxNum").value = ""; quants = []; buildQuants(); } else mediaProf = null;
    paintControls();
    if (from) Sheet.swap("msetSheet"); else Sheet.open("msetSheet");
    el("msetScroll").scrollTop = 0; pairs();
    const id = modelId(), here = () => !el("msetSheet").hidden && modelId() === id, slow = setTimeout(() => here() && el("msFit").classList.contains("busy") && say("msLine", media ? "Carico il profilo del modello…" : "Leggo il modello da Hugging Face: la prima volta può volerci un minuto, poi è immediato."), 700);
    try {
      if (media) {
        const p = await invoke("media_model_profile", { modelId: id });
        if (!here()) return;
        mediaProf = p; isBuiltin = !!p.builtin;
        el("msMediaArchSec").hidden = el("msMediaCompSec").hidden = el("msBackSec").hidden = isBuiltin;
        if (!isBuiltin) {
          el("msMediaArch").replaceChildren(...[["", `Auto (${p.archLabel || p.arch})`], ...(p.supportedArchs || []).map((a) => [a.id, `${a.label} (${a.kind === "video" ? "Video" : "Immagini"})`])].map(([v, t]) => new Option(t, v)));
          const comps = (p.companions || []).map((c) => `${c.role.toUpperCase()}: ${c.file.split("/").pop()}`).join(" · ");
          say("msMediaCompInfo", comps ? `Abbinati in automatico: ${comps}` : "Nessun componente esterno obbligatorio (checkpoint completo o Diffusers).");
        }
        fillFields(); el("msDefFpsWrap").hidden = p.kind !== "video"; buildMediaVars(); el("msFit").classList.remove("busy"); shape = "";
        renderMedia();
      } else {
        try { const r = await invoke("model_quants", { modelId: id }); if (!here()) return; quants = r.quants || []; isBuiltin = !!r.builtin; buildQuants(); shape = ""; } catch (_) {} // what is wrong is said by the numbers
        await render();
      }
    } catch (e) { if (here()) { el("msFit").classList.remove("busy"); say("msWord", "Calcolo non disponibile"); say("msLine", errText(e)); el("msMemStatus").textContent = errText(e); } } finally { clearTimeout(slow); }
  }
  const close = () => Sheet.close(el("msetSheet"));

  async function put(entry) {
    await invoke("model_settings_put", { entry });
    await reload();
    try { scheduleSync(800); } catch (_) {}
  }
  /** What would be saved. `useRam`: older versions on the other devices read only that. */
  function entry() {
    const e = { id: modelId(), ...clean(st) };
    if (isMedia()) { if (isBuiltin) { delete e.customEncoder; delete e.customVae; } return e; }
    if (st.engine === "ram") e.useRam = true;
    if (e.quant && isBuiltin) e.quantFiles = (quants.find((q) => q.name === e.quant) || {}).files;
    return e;
  }
  async function save() {
    const e = entry(), manual = Object.keys(clean(e)).length > 0;
    try {
      await put(manual ? e : { id: e.id, deleted: true });
      const on = snap?.isRunning && snap.activeModelId === e.id;
      notify(!manual ? "Torni alle impostazioni automatiche." : on ? "Impostazioni salvate: valgono quando riavvii il modello." : "Impostazioni salvate: valgono dal prossimo avvio del server.", "ok", 3500);
      if (on) ServerPage.changed();
      close();
    } catch (err) { notify(errText(err)); }
  }

  function wire() {
    const click = (e, f) => e?.addEventListener("click", f);
    click(el("btnModelSettings"), async () => { SoundFX.click(); await reload(); open(); });
    click(el("msetSave"), save);
    click(el("msetReset"), () => { SoundFX.click(); applyPreset("auto"); });
    click(el("msMode"), (e) => {
      const m = e.target.closest("button")?.dataset.mode;
      if (!m || (m === "pro") === pro()) return;
      SoundFX.click();
      Sheet.reshape(card(), () => { setChoice("modelView", m); look(); el("msetScroll").scrollTop = 0; }, ":not(.sv-head, .sv-keep)");
    });
    const helps = () => [...document.querySelectorAll("#msetSheet .sv-set:not([hidden]) .mset-help")];
    const show = (h, y) => { h.hidden = !y; const q = h.parentNode.querySelector(".mset-q"); q.setAttribute("aria-expanded", String(y)); if (y && !matchMedia("(prefers-reduced-motion: reduce)").matches) h.animate([{ opacity: 0, transform: "translateY(-6px)" }, { opacity: 1, transform: "none" }], { duration: 220, easing: "cubic-bezier(.05, .7, .1, 1)" }); };
    click(el("msGuide"), () => { SoundFX.click(); const hs = helps().filter((h) => h.offsetParent || h.hidden), y = hs.some((h) => h.hidden); hs.forEach((h) => show(h, y)); });
    document.querySelectorAll("#msetSheet .mset-q").forEach((q) => { const h = document.querySelector(`#msetSheet .mset-help[data-for="${q.dataset.help}"]`); q.setAttribute("aria-expanded", "false"); click(q, () => { SoundFX.click(); show(h, h.hidden); }); });
    document.querySelectorAll("#msPresets button, #msMediaPresets button").forEach((b) => click(b, () => { SoundFX.click(); applyPreset(b.dataset.preset || b.dataset.mpreset); }));
    document.querySelectorAll("#msetLlmBody [data-key]").forEach((g) => g.querySelectorAll("button").forEach((b) => click(b, () => {
      const k = g.dataset.key, v = b.dataset.v;
      SoundFX.click();
      st[k] = v === "" || (k === "vision" && v === "auto") ? undefined : NUM_KEYS.includes(k) ? parseInt(v, 10) : v;
      render();
    })));
    document.querySelectorAll("#msetMediaBody [data-mkey]").forEach((g) => g.querySelectorAll("button").forEach((b) => click(b, () => {
      const k = g.dataset.mkey, v = b.dataset.v;
      SoundFX.click();
      st[k] = v === "" ? undefined : k === "vaeTiling" || k === "cacheNone" ? v === "true" : v;
      renderMedia();
    })));
    el("msFall").querySelectorAll("button").forEach((b) => click(b, () => { SoundFX.click(); st.fallback = !!b.dataset.v || undefined; render(); }));
    el("msMediaArch").addEventListener("change", () => { st.arch = el("msMediaArch").value || undefined; renderMedia(); });
    for (const id of Object.keys(FIELDS)) el(id).addEventListener("input", () => readField(id));
    click(el("msCtxAuto"), () => { SoundFX.click(); st.ctx = undefined; render(); });
    el("msCtx").addEventListener("input", () => { st.ctx = fromSlider(parseInt(el("msCtx").value, 10)); render(); });
    el("msCtxNum").addEventListener("change", () => { const k = parseInt(el("msCtxNum").value, 10); if (Number.isFinite(k) && k > 0) st.ctx = Math.min(ctxMax, Math.max(MIN_CTX, k * 1024)); render(); });
    el("msMoe").addEventListener("input", () => { st.cpuMoe = parseInt(el("msMoe").value, 10) || undefined; render(); });
    el("selectModel").addEventListener("change", updateState);
    addEventListener("resize", () => { if (!el("msetSheet").hidden) pairs(); });
    setTimeout(reload, 1500);
    setInterval(() => { if (!document.hidden) reload(); }, 60000);
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
  window.ModelSettings = { open: async (from) => { await reload(); open(from); }, look };
})();
