// Native image/video studio: the app talks to the media server's JSON API (/api/v1/* via the media_api
// command) instead of loading the Gradio web page. The server's caps decide which fields are shown.
// Results are copied into a local gallery that stays on the device after the GPU is released.
const Studio = (() => {
  const PHASES = [["queue", "Coda"], ["load", "Modelli"], ["encode", "Prompt"], ["sample", "Generazione"], ["decode", "Decodifica"], ["save", "Salvataggio"]];
  const SAMPLER_NAMES = {
    euler: "Euler", euler_ancestral: "Euler Ancestral", heun: "Heun", dpmpp_2m: "DPM++ 2M", dpmpp_2m_sde: "DPM++ 2M SDE",
    dpmpp_3m_sde: "DPM++ 3M SDE", res_multistep: "Res Multistep", uni_pc: "UniPC", deis: "DEIS", ddim: "DDIM", lcm: "LCM",
  };
  const SCHED_NAMES = { beta: "Beta", simple: "Simple", normal: "Normal", sgm_uniform: "SGM Uniform", karras: "Karras", exponential: "Exponential", ddim_uniform: "DDIM Uniform", linear_quadratic: "Linear Quadratic", kl_optimal: "KL Optimal" };

  let url = "";            // tunnel URL the studio is attached to
  let info = null;         // /api/v1/info
  let curModel = null;     // catalog entry of the model the studio is attached to (loraBase)
  let mode = "off";        // off | checking | native | web
  let forceWeb = false;
  let pollTimer = null;
  let pollFails = 0;
  let myJob = null;        // job id started (or followed) by this app
  let gallery = [];        // local gallery index (newest first)
  let lastShown = [];      // names in the result card
  let viewing = null;      // gallery item open in the viewer
  let S = null;            // current settings
  let busyStart = false;
  const thumbs = new Map();
  const handled = new Set(JSON.parse(localStorage.getItem("stHandled") || "[]"));

  const el = (id) => document.getElementById(id);
  const vid = () => !!info?.caps?.video;
  const supportsTextMode = () => (info?.caps?.modes || []).some((m) => /^(t2i|t2v)$/.test(m));
  const supportsImageMode = () => (info?.caps?.modes || []).some((m) => /^(i2i|i2v|edit)$/.test(m));
  function clampMode() {
    if (!S || !info) return;
    const canTxt = supportsTextMode();
    const canImg = supportsImageMode();
    if (canTxt && !canImg) {
      S.mode = "t2i";
      S.start = null;
    } else if (canImg && !canTxt) {
      S.mode = "i2i";
    }
  }
  const isVidName = (n) => /\.(mp4|webm|mov)$/i.test(n || "");
  const blobUrls = new Set();
  const api = (path, body) => invoke("media_api", body === undefined ? { path } : { path, body });

  function famKey() { return `stSettings_${info?.family || "x"}`; }
  function defaults() {
    const c = info?.caps || {};
    const ds = c.default_size || [1024, 1024];
    const onlyImg = supportsImageMode() && !supportsTextMode();
    return {
      mode: onlyImg ? "i2i" : "t2i", prompt: "",
      negative: c.negative_default ?? (info?.family === "chroma" ? "low quality, blurry, worst quality, artifacts, deformed" : ""),
      seconds: c.seconds ? c.seconds[2] : 5, preset: c.preset_default || "",
      img_strength: c.img_strength ? c.img_strength[2] : 0.7,
      ...Object.fromEntries((c.toggles || []).map((t) => [t.key, t.default !== false])),
      w: ds[0], h: ds[1], batch: 1, steps: c.steps ? c.steps[2] : 8, cfg: c.cfg ? c.cfg[2] : 1,
      sampler: c.sampler_default || "euler",
      scheduler: c.scheduler_default || "beta",
      shift: c.shift ? c.shift[2] : 1, denoise: c.denoise ? c.denoise[2] : 0.65, seed: "",
      lora: "", lora_strength: 1, hires: 1, hires_denoise: 0.35, start: null,
      defaults_sig: c.defaults_sig || "",
    };
  }
  function loadSettings() {
    let saved = {};
    try { saved = JSON.parse(localStorage.getItem(famKey()) || "{}"); } catch (_) {}
    const def = defaults();
    // If the user changed default generation parameters in ⚙ Impostazioni del modello, apply the new defaults
    if (def.defaults_sig && saved.defaults_sig !== def.defaults_sig) {
      for (const k of ["steps", "cfg", "sampler", "scheduler", "shift"]) delete saved[k];
      saved.defaults_sig = def.defaults_sig;
    }
    S = { ...def, ...saved };
    clampMode();
  }
  function saveSettings() {
    try { localStorage.setItem(famKey(), JSON.stringify(S)); } catch (_) {}
  }
  function markHandled(name) {
    handled.add(name);
    const arr = [...handled].slice(-400);
    try { localStorage.setItem("stHandled", JSON.stringify(arr)); } catch (_) {}
  }
  const b64url = (b64, mime) => `data:${mime};base64,${b64}`;
  const mimeOf = (name) => (/\.jpe?g$/i.test(name) ? "image/jpeg" : /\.webp$/i.test(name) ? "image/webp"
    : /\.mp4$/i.test(name) ? "video/mp4" : /\.webm$/i.test(name) ? "video/webm" : /\.mov$/i.test(name) ? "video/quicktime" : "image/png");
  // full-size files: images as data URLs, videos as blob URLs (a data URL of several MB stutters when seeking)
  function mediaUrl(name, b64) {
    if (!isVidName(name)) return b64url(b64, mimeOf(name));
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const u = URL.createObjectURL(new Blob([bytes], { type: mimeOf(name) }));
    blobUrls.add(u);
    return u;
  }
  function dropUrl(u) { if (u && blobUrls.has(u)) { URL.revokeObjectURL(u); blobUrls.delete(u); } }
  const fmt = (sec) => { sec = Math.max(0, Math.round(sec || 0)); return `${Math.floor(sec / 60)}:${String(sec % 60).padStart(2, "0")}`; };

  // ---------- attach / detach (called from renderSnapshot) ----------
  function onSnapshot(s, model, ready) {
    const frame = el("mediaFrame");
    curModel = model || curModel;
    if (!ready) {
      if (url) detach();
      return false;
    }
    if (s.activeUrl !== url) {
      url = s.activeUrl;
      info = null;
      mode = "checking";
      el("mediaStatus").textContent = `${model?.badgeTag || ""} · collegamento al generatore…`;
      checkNative();
    }
    const native = mode === "native" && !forceWeb;
    el("imgStudio").hidden = !native;
    el("btnMediaWeb").hidden = !(mode === "native" || forceWeb);
    el("btnMediaWeb").textContent = forceWeb ? "Versione app" : "Versione web";
    if (frame) frame.style.display = native || mode === "checking" ? "none" : "block";
    return native || mode === "checking"; // true: the caller must not load the iframe
  }

  function detach() {
    url = ""; info = null; mode = "off"; myJob = null;
    stopPolling();
    el("imgStudio").hidden = true;
    el("btnMediaWeb").hidden = true;
  }

  async function checkNative() {
    const at = url;
    let tries = 0;
    while (at === url) {
      try {
        const i = await api("info");
        if (at !== url) return;
        info = i;
        await loadLoraLib();
        mode = i?.caps?.native ? "native" : "web";
        break;
      } catch (e) {
        const t = errText(e);
        if (/versione vecchia|non consentita/.test(t) || ++tries >= 4) { mode = "web"; break; }
        await new Promise((r) => setTimeout(r, 2500));
      }
    }
    if (at !== url) return;
    if (mode === "native") {
      loadSettings();
      buildForm();
      await refreshGallery();
      await recoverMissedJobs();
      poll(true);
    }
    if (snap) renderSnapshot(snap);
  }

  async function recoverMissedJobs() {
    if (mode !== "native") return;
    try {
      const data = await api("jobs");
      const jobs = Array.isArray(data?.jobs) ? data.jobs : [];
      const missed = [];
      for (const j of jobs) {
        if (j?.status !== "done" || !Array.isArray(j.items)) continue;
        for (const it of j.items) {
          if (it?.name && !handled.has(it.name)) missed.push(it);
        }
      }
      if (missed.length) {
        await collect(missed, true);
        notify(`Recuperat${missed.length === 1 ? "o 1 risultato" : `i ${missed.length} risultati`} generat${missed.length === 1 ? "o" : "i"} in background.`);
      }
    } catch (_) {}
  }

  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && mode === "native") {
      recoverMissedJobs();
      poll(true);
    }
  });

  // ---------- form ----------
  function buildForm() {
    const c = info.caps;
    el("mediaStatus").textContent = `${info.name} · ${info.gpu} ${Math.round((info.vram_mb || 0) / 1024)} GB`;
    const canTxt = supportsTextMode();
    const canImg = supportsImageMode();
    clampMode();
    el("stMode").hidden = !(canTxt && canImg);
    const btnT2i = el("stMode").querySelector('[data-mode="t2i"]');
    const btnI2i = el("stModeI2i");
    if (btnT2i) { btnT2i.hidden = !canTxt; btnT2i.textContent = vid() ? "Da testo" : "Crea"; }
    if (btnI2i) { btnI2i.hidden = !canImg; btnI2i.textContent = "Da immagine"; }
    el("stPrompt").placeholder = vid()
      ? (c.audio ? "Scena, azione, movimento di camera, e anche suoni o parole (il video ha l'audio)… anche in italiano"
                 : "Cosa succede nel video: soggetto, azione, movimento di camera… anche in italiano")
      : "Descrivi l'immagine: soggetto, luce, stile, inquadratura… (anche in italiano)";
    el("stPromptLabel").textContent = "Prompt";

    // formats: aspect ratio + size tier (built around the model's native size), or a custom size
    buildSizes();
    el("stW").max = el("stH").max = info.max_side;
    el("stCustomHint").textContent = `Multipli di 16, da 256 a ${info.max_side} px.`;

    // video length and speed preset
    el("stDurWrap").hidden = !c.seconds;
    if (c.seconds) {
      el("stDur").min = c.seconds[0]; el("stDur").max = c.seconds[1];
      el("stDurHint").textContent = `${c.fps || 24} fps${c.audio ? " · con audio" : ""}`;
    }
    const pb = el("stPreset");
    pb.innerHTML = "";
    el("stPresetWrap").hidden = !(c.presets && c.presets.length > 1);
    for (const pr of c.presets || []) {
      const b = document.createElement("button");
      b.textContent = pr.label;
      b.dataset.id = pr.id;
      b.addEventListener("click", () => { S.preset = pr.id; syncForm(); saveSettings(); SoundFX.click(); });
      pb.appendChild(b);
    }
    el("stBatchWrap").hidden = !(c.batch > 1);
    const tg = el("stToggles");
    tg.innerHTML = "";
    for (const t of c.toggles || []) {
      const f = document.createElement("div");
      f.className = "field st-toggle-row";
      f.innerHTML = `<span class="field-label" data-tip="${t.key}"></span><div class="seg small"><button data-v="1"></button><button data-v="0"></button></div>`;
      f.querySelector(".field-label").textContent = t.label;
      const [on, off] = f.querySelectorAll("button");
      on.textContent = t.on; off.textContent = t.off;
      for (const b of [on, off]) b.addEventListener("click", () => { S[t.key] = b.dataset.v === "1"; syncForm(); saveSettings(); SoundFX.click(); });
      f.dataset.key = t.key;
      tg.appendChild(f);
    }
    if (c.img_strength) { el("stImgStr").min = c.img_strength[0]; el("stImgStr").max = c.img_strength[1]; }
    addTips(el("imgStudio"));

    // batch
    const bb = el("stBatch");
    bb.innerHTML = "";
    for (let n = 1; n <= (c.batch || 1); n++) {
      const b = document.createElement("button");
      b.textContent = String(n);
      b.dataset.n = n;
      b.addEventListener("click", () => { S.batch = n; syncForm(); saveSettings(); SoundFX.click(); });
      bb.appendChild(b);
    }

    // sliders
    const setRange = (id, spec, fallback) => {
      const r = el(id);
      const [lo, hi] = spec || fallback;
      r.min = lo; r.max = hi;
    };
    el("stStepsWrap").hidden = !c.steps;
    if (c.steps) { setRange("stSteps", c.steps); el("stSteps").step = 1; }
    setRange("stCfg", c.cfg, [1, 10]);
    el("stCfgWrap").hidden = !c.cfg;
    el("stShiftWrap").hidden = !c.shift;
    if (c.shift) setRange("stShift", c.shift);
    if (c.denoise) setRange("stDenoise", c.denoise);
    el("stSchedWrap").hidden = !c.scheduler;
    el("stSamplerWrap").hidden = !c.sampler;
    el("stLoraWrap").hidden = !c.lora;
    el("stNegWrap").hidden = !c.negative;

    // hires
    const hb = el("stHires");
    hb.innerHTML = "";
    el("stHiresWrap").hidden = !c.hires;
    for (const f of c.hires || []) {
      const b = document.createElement("button");
      b.textContent = f === 1 ? "No" : `${String(f).replace(".", ",")}×`;
      b.dataset.f = f;
      b.addEventListener("click", () => { S.hires = f; syncForm(); saveSettings(); SoundFX.click(); });
      hb.appendChild(b);
    }

    fillMenu("stSamplerMenu", info.samplers || [], SAMPLER_NAMES, () => S.sampler, (v) => { S.sampler = v; });
    fillMenu("stSchedMenu", info.schedulers || [], SCHED_NAMES, () => S.scheduler, (v) => { S.scheduler = v; });
    fillLoras();
    buildGuide();
    syncForm();
  }


  // ------------------------------------------------------------------ formats
  const IMG_ASPECTS = [["1:1", 1, 1], ["4:5", 4, 5], ["3:4", 3, 4], ["2:3", 2, 3], ["9:16", 9, 16], ["5:4", 5, 4], ["4:3", 4, 3], ["3:2", 3, 2], ["16:9", 16, 9], ["21:9", 21, 9]];
  const IMG_TIERS = [["Bozza", 0.45], ["Standard", 1], ["Grande", 1.5], ["Massima", 2.25]];
  let sizeTable = []; // [{aspect, tier, w, h}]
  function ratioName(w, h) {
    const r = w / h;
    let best = IMG_ASPECTS[0], d = 9;
    for (const a of IMG_ASPECTS) { const x = Math.abs(Math.log(r / (a[1] / a[2]))); if (x < d) { d = x; best = a; } }
    return d < 0.04 ? best[0] : `${w}:${h}`;
  }
  function imgSizes() {
    const c = info.caps || {};
    const ds = c.default_size || [1024, 1024];
    const px = info.native_px || ds[0] * ds[1];
    const st = info.size_step || 16;
    const maxSide = info.max_side || 2048;
    const out = [];
    for (const [an, a, b] of IMG_ASPECTS) {
      let last = "";
      for (const [tn, k] of IMG_TIERS) {
        let w = Math.sqrt(px * k * a / b), h = w * b / a;
        const big = Math.max(w, h);
        if (big > maxSide) { w *= maxSide / big; h *= maxSide / big; }
        w = Math.max(256, Math.floor(w / st) * st); h = Math.max(256, Math.floor(h / st) * st);
        const key = `${w}x${h}`;
        if (key === last) continue; // the GPU limit made two tiers identical
        last = key;
        out.push({ aspect: an, tier: tn, w, h });
      }
    }
    return out;
  }
  function vidSizes() {
    return (info.sizes || []).map((z) => {
      const m = String(z.label || "").match(/^(\d+:\d+)\s*·\s*(\S+)/);
      return { aspect: m ? m[1] : ratioName(z.w, z.h), tier: m ? m[2] : `${Math.min(z.w, z.h)}p`, w: z.w, h: z.h, slow: !!z.slow };
    });
  }
  function buildSizes() {
    sizeTable = vid() ? vidSizes() : imgSizes();
    const box = el("stAspects");
    box.innerHTML = "";
    const aspects = [...new Set(sizeTable.map((z) => z.aspect))];
    for (const an of aspects) {
      const [a, b] = an.split(":").map(Number);
      const r = a / b;
      const iw = r >= 1 ? 18 : Math.round(18 * r), ih = r >= 1 ? Math.round(18 / r) : 18;
      const bt = document.createElement("button");
      bt.className = "st-aspect";
      bt.dataset.aspect = an;
      bt.setAttribute("role", "radio");
      bt.innerHTML = `<span class="st-asp-box"><i style="width:${iw}px;height:${ih}px"></i></span><span>${an}</span>`;
      bt.addEventListener("click", () => pickSize(an, null));
      box.appendChild(bt);
    }
    el("stRatioCustom").hidden = (info.caps || {}).custom_size === false;
    el("stSwap").hidden = vid(); // the upright formats are in the row above
    // a video size of another GPU or model: the nearest one of this list
    if (vid() && sizeTable.length && !sizeTable.some((z) => z.w === S.w && z.h === S.h)) {
      const z = nearestSize(sizeTable.some((x) => x.aspect === ratioName(S.w, S.h)) ? ratioName(S.w, S.h) : "16:9", S.w * S.h);
      if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false; }
    }
    // on the phone: rows of equal length (10 → 2 × 5, 6 → 1 × 6)
    box.style.setProperty("--cols", String(aspects.length <= 6 ? aspects.length : Math.ceil(aspects.length / 2)));
  }
  function nearestSize(aspect, px) {
    const off = (z) => Math.abs(Math.log((z.w * z.h) / px));
    return sizeTable.filter((z) => z.aspect === aspect).sort((a, b) => off(a) - off(b))[0];
  }
  function currentAspect() {
    const exact = sizeTable.find((z) => z.w === S.w && z.h === S.h);
    return exact ? exact.aspect : ratioName(S.w, S.h);
  }
  function currentTier() {
    const exact = sizeTable.find((z) => z.w === S.w && z.h === S.h);
    return exact ? exact.tier : (S.tier || "Standard");
  }
  function pickSize(aspect, tier) {
    const list = sizeTable.filter((z) => z.aspect === aspect);
    if (!list.length) return;
    const want = tier || currentTier();
    const z = list.find((x) => x.tier === want) || nearestSize(aspect, S.w * S.h);
    S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false;
    syncForm(); saveSettings(); SoundFX.click();
  }
  function syncSizes() {
    const exact = !S.custom && sizeTable.find((z) => z.w === S.w && z.h === S.h);
    const an = currentAspect();
    el("stAspects").querySelectorAll(".st-aspect").forEach((b) => {
      const on = !!exact && b.dataset.aspect === an;
      b.classList.toggle("on", on); b.setAttribute("aria-checked", String(on));
    });
    // tiers of the chosen aspect
    const tb = el("stTier");
    const tiers = sizeTable.filter((z) => z.aspect === (exact ? an : (sizeTable.some((x) => x.aspect === an) ? an : sizeTable[0]?.aspect)));
    const sig = tiers.map((z) => `${z.tier}${z.w}x${z.h}`).join("|");
    if (tb.dataset.sig !== sig) {
      tb.dataset.sig = sig;
      tb.innerHTML = "";
      for (const z of tiers) {
        const b = document.createElement("button");
        b.dataset.tier = z.tier;
        b.innerHTML = `<span>${z.tier}</span><small>${z.w}×${z.h}</small>`;
        b.addEventListener("click", () => pickSize(z.aspect, z.tier));
        tb.appendChild(b);
      }
    }
    tb.querySelectorAll("button").forEach((b) => b.classList.toggle("on", !!exact && b.dataset.tier === exact.tier));
    el("stRatioCustom").classList.toggle("on", !exact);
    const flipped = sizeTable.find((z) => z.w === S.h && z.h === S.w);
    el("stSwap").disabled = S.w === S.h || (vid() && !flipped);
    const mp = (S.w * S.h) / 1e6;
    const native = info.native_px ? (S.w * S.h) / info.native_px : null;
    if (vid()) {
      const fps = info.caps?.fps || 24, sec = +S.seconds || 4;
      const time = estimate();
      el("stSizeInfo").textContent = `${S.w} × ${S.h} px · ${sec} s · ${sec * fps} fotogrammi${time ? ` · circa ${fmt(time)}` : ""}`;
      if (exact?.slow) {
        const b = document.createElement("span");
        b.className = "st-slow"; b.textContent = "Lento su questa GPU: prova prima più piccolo o più corto.";
        el("stSizeInfo").append(b);
      }
      return exact;
    }
    const note = native == null ? "" : native > 1.6 ? " · sopra la risoluzione nativa: più lento, a volte doppioni" : native < 0.6 ? " · bozza veloce" : " · vicino alla risoluzione nativa";
    el("stSizeInfo").textContent = `${S.w} × ${S.h} px · ${mp.toFixed(2).replace(".", ",")} MP${note}`;
    return exact;
  }

  // How long it will take, from the last video made with this model on this GPU (pixels × seconds × steps)
  function estimate() {
    const last = gallery.find((g) => g.took > 5 && g.model === info.name && g.gpu === info.gpu && isVidName(g.name) && g.width && g.opts?.seconds);
    if (!last) return 0;
    const work = (w, h, s, st) => w * h * s * (info.caps?.steps ? st || 1 : 1);
    return last.took * work(S.w, S.h, +S.seconds || 4, S.steps) / work(last.width, last.height, last.opts.seconds, last.steps);
  }

  // ------------------------------------------------------------------ model guide
  const GUIDE = {
    sd15: ["Stable Diffusion 1.5", ["Nato a 512 px: per più dettaglio usa la Rifinitura HD invece di alzare tanto la risoluzione.", "Prompt a parole chiave separate da virgole; il prompt negativo conta molto."]],
    sdxl: ["SDXL / Pony / Illustrious", ["Nativo a circa 1 megapixel (1024×1024, 1216×832…).", "Pony e Illustrious capiscono i tag in stile booru (1girl, masterpiece…); CFG tra 5 e 7."]],
    sdxl_vpred: ["SDXL v-prediction", ["CFG basso (3–5) e scheduler Normal o Simple: con valori alti i colori si bruciano."]],
    flux_dev: ["Flux.1 Dev", ["Scrivi frasi descrittive, anche lunghe; il CFG resta a 1 (la guida è già nel modello).", "Regge bene fino a 2 megapixel e qualsiasi proporzione."]],
    flux_schnell: ["Flux.1 Schnell", ["Modello rapido: 4 step bastano, oltre non migliora.", "CFG a 1 e niente prompt negativo."]],
    chroma: ["Chroma", ["Basato su Flux ma con CFG vero (3–5) e prompt negativo che funziona.", "Più step dei modelli Flux: 24–30 per i dettagli fini."]],
    sd3: ["Stable Diffusion 3 / 3.5", ["Buono con il testo nelle immagini e con prompt lunghi.", "CFG tra 4 e 5,5."]],
    qwen_image: ["Qwen-Image", ["Ottimo per scritte e grafiche: metti il testo tra virgolette nel prompt.", "Nativo a 1328×1328; capisce bene anche l'italiano."]],
    qwen_image21: ["Qwen-Image 2.1", ["Ottimo per scritte e grafiche: metti il testo tra virgolette nel prompt.", "CFG a 1: la guida è già nel modello."]],
    z_image: ["Z-Image", ["Le versioni Turbo vogliono pochi step e CFG basso; le normali 20–30 step."]],
    flux2_klein4b: ["Flux.2 Klein 4B", ["Modello rapido: 4 step bastano, oltre non migliora.", "CFG a 1 e niente prompt negativo."]],
    flux2_klein9b: ["Flux.2 Klein 9B", ["Modello rapido: 4 step bastano, oltre non migliora.", "CFG a 1 e niente prompt negativo."]],
    flux2_dev: ["Flux.2 Dev", ["Scrivi frasi descrittive, anche lunghe."]],
    krea2: ["Krea 2", ["Scrivi frasi descrittive, anche lunghe."]],
    minimax_h3_image: ["MiniMax H3 Image", ["Nativo a circa 4 megapixel (2048×2048): bastano 6 step."]],
    wan22_5b: ["Wan 2.2 5B", ["Nato per il 720p: a formati più piccoli perde qualità.", "24 fotogrammi al secondo, da testo o da un'immagine di partenza.", "Descrivi soggetto, azione e movimento di camera in una o due frasi."]],
    hunyuan_video15: ["HunyuanVideo 1.5", ["Molto dettagliato ma lento: prova prima a 480p e pochi secondi."]],
    lumina2: ["Lumina 2", ["Le versioni Turbo vogliono pochi step e CFG basso; le normali 20–30 step."]],
    diffusers_image: ["Diffusers", ["Impostazioni prese dal repository del modello: parti da quelle consigliate."]],
    wan_t2v: ["Wan Video (da testo)", ["16 fotogrammi al secondo; 480p è il formato più stabile.", "Descrivi soggetto, azione e movimento di camera in una o due frasi."]],
    wan_i2v: ["Wan Video (da immagine)", ["Parte dalla tua immagine: scegli un formato con le stesse proporzioni.", "Nel prompt descrivi solo il movimento, non di nuovo la scena."]],
    ltxv: ["LTX-Video", ["Veloce, 24 fps; prompt lunghi e dettagliati danno i risultati migliori.", "I lati sono multipli di 32."]],
    ltx2: ["LTX-2 (video + audio)", ["Descrivi anche suoni, musica e parole: il video esce con l'audio.", "Prova l'idea a 540p, poi rifalla uguale a 720p o 1080p con lo stesso seed."]],
    minimax_h3: ["MiniMax H3 (video + audio)", ["24 fps con audio: puoi scrivere dialoghi e rumori nel prompt."]],
    hunyuan_video: ["HunyuanVideo", ["Molto dettagliato ma lento: prova prima a 480p e pochi secondi."]],
    diffusers_video: ["Diffusers (video)", ["Impostazioni prese dal repository del modello: parti da quelle consigliate."]],
  };
  function qualitySteps() {
    const c = info.caps || {};
    if (!c.steps) return null;
    const [lo, hi, d] = c.steps;
    const clamp = (v) => Math.max(lo, Math.min(hi, Math.round(v)));
    const fast = clamp(Math.max(lo, d <= 8 ? d - 2 : d * 0.6));
    const best = clamp(d <= 8 ? d + 2 : d * 1.5);
    return [["Veloce", fast], ["Bilanciata", d], ["Qualità", best]];
  }
  function buildGuide() {
    const g = GUIDE[info.arch] || null;
    const box = el("stGuide");
    const q = qualitySteps();
    box.hidden = !g && !q;
    if (box.hidden) return;
    el("stGuideName").textContent = g ? g[0] : info.name;
    const c = info.caps || {};
    const sub = [];
    if (c.default_size && !vid()) sub.push(`nativo ${info.native_px ? Math.round(Math.sqrt(info.native_px)) + "²" : c.default_size.join("×")}`);
    if (c.steps) sub.push(`${c.steps[2]} step`);
    if (c.cfg) sub.push(`CFG ${String(c.cfg[2]).replace(".", ",")}`);
    if (c.fps) sub.push(`${c.fps} fps`);
    if (c.sampler && c.sampler_default) sub.push(SAMPLER_NAMES[c.sampler_default] || c.sampler_default);
    el("stGuideSub").textContent = sub.length ? `consigliate: ${sub.join(" · ")}` : "";
    el("stGuideTips").innerHTML = (g ? g[1] : []).map((t) => `<li>${t.replace(/[&<>]/g, (x) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" }[x]))}</li>`).join("");
    const qb = el("stQuality");
    qb.innerHTML = "";
    el("stQualityWrap").hidden = !q || !!(c.presets && c.presets.length > 1);
    for (const [name, n] of q || []) {
      const b = document.createElement("button");
      b.dataset.steps = n;
      b.innerHTML = `<span>${name}</span><small>${n} step</small>`;
      b.addEventListener("click", () => { S.steps = n; syncForm(); saveSettings(); SoundFX.click(); });
      qb.appendChild(b);
    }
  }
  function syncGuide() {
    el("stQuality").querySelectorAll("button").forEach((b) => b.classList.toggle("on", +b.dataset.steps === +S.steps));
  }
  function resetRecommended() {
    const d = defaults();
    for (const k of ["steps", "cfg", "sampler", "scheduler", "shift", "denoise", "negative", "hires", "hires_denoise", "img_strength", "seconds", "preset"]) S[k] = d[k];
    const z = sizeTable.find((x) => x.w === d.w && x.h === d.h) || sizeTable.find((x) => x.aspect === "1:1" && x.tier === "Standard") || nearestSize("16:9", d.w * d.h);
    if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false; } else { S.w = d.w; S.h = d.h; }
    syncForm(); saveSettings(); SoundFX.done?.();
    if (typeof notify === "function") notify("Impostazioni consigliate ripristinate per questo modello.", "ok", 2200);
  }

  function fillMenu(menuId, values, names, get, set) {
    const menu = el(menuId);
    menu.innerHTML = "";
    for (const v of values) {
      const it = document.createElement("button");
      it.className = "dd-item";
      it.dataset.value = v;
      it.textContent = names[v] || v;
      it.addEventListener("click", () => { closeDropdown(); set(v); syncForm(); saveSettings(); SoundFX.click(); });
      menu.appendChild(it);
    }
  }

  // ---------- LoRA library: added once, remembered per model and synced between devices ----------
  let loraLib = [];
  async function loadLoraLib() {
    try { loraLib = (await invoke("lora_library_get")) || []; } catch (_) { loraLib = []; }
  }
  // a saved LoRA shows up in every model of its base (Wan LoRAs in all Wan models…); old entries without a base: only where added
  const savedLoras = () => loraLib.filter((e) => !e.deleted && e.file && (e.base ? loraFits(e.base, curModel?.loraBase) : e.family === info?.family));
  const onVm = (f) => (info?.loras || []).includes(f);
  const loraName = (v) => v.replace(/\.(safetensors|pt)$/i, "");
  async function rememberLora(u, file, base) {
    if (!info?.family || !file) return;
    const old = loraLib.find((e) => e.url === u && !e.deleted);
    try {
      loraLib = await invoke("lora_library_put", { entry: { id: old?.id || `${info.family}|${u}`, url: u, file, family: old?.family || info.family, base: base || old?.base || curModel?.loraBase || undefined } });
      if (typeof scheduleSync === "function") scheduleSync(500);
    } catch (_) {}
  }
  async function forgetLora(e) {
    try {
      loraLib = await invoke("lora_library_put", { entry: { id: e.id, url: e.url, file: e.file, family: e.family, deleted: true } });
      if (typeof scheduleSync === "function") scheduleSync(500);
    } catch (_) {}
    if (S.lora === e.file && !onVm(e.file)) S.lora = "";
    fillLoras(); syncForm(); saveSettings();
  }
  // Downloads a saved LoRA to this GPU if it isn't there yet (new Colab VMs start empty)
  async function ensureLora(file) {
    if (!file || onVm(file)) return true;
    const e = savedLoras().find((x) => x.file === file);
    if (!e) return false;
    notify(`Scarico il LoRA ${loraName(file)} su questa GPU…`, "info", 4000);
    el("stLoraTxt").textContent = `${loraName(file)} · download…`;
    try {
      const r = await api("lora", { url: e.url, token: "" });
      info.loras = r.loras || info.loras;
      const got = (r.message || "").split(": ").pop();
      if (got && got !== file && onVm(got)) { S.lora = got; rememberLora(e.url, got); }
      fillLoras(); syncForm();
      return onVm(S.lora || file);
    } catch (err) {
      notify(`LoRA non scaricato: ${errText(err)}`, "warn", 8000);
      syncForm();
      return false;
    }
  }
  function fillLoras() {
    const menu = el("stLoraMenu");
    menu.innerHTML = "";
    const saved = savedLoras();
    const list = ["", ...new Set([...(info.loras || []), ...saved.map((e) => e.file)])];
    for (const v of list) {
      const it = document.createElement("button");
      it.className = "dd-item lora-item";
      it.dataset.value = v;
      const e = saved.find((x) => x.file === v);
      const lab = document.createElement("span");
      lab.textContent = v ? loraName(v) : "Nessuno";
      it.appendChild(lab);
      if (e) {
        const tag = document.createElement("small");
        tag.className = "lora-tag";
        tag.textContent = onVm(v) ? "salvato" : "salvato · si scarica quando lo scegli";
        it.appendChild(tag);
        const x = document.createElement("span");
        x.className = "lora-x";
        x.title = "Togli dai LoRA salvati (su tutti i dispositivi)";
        x.textContent = "×";
        x.addEventListener("click", (ev) => { ev.stopPropagation(); forgetLora(e); });
        it.appendChild(x);
      }
      it.addEventListener("click", async () => {
        closeDropdown(); S.lora = v; syncForm(); saveSettings(); SoundFX.click();
        if (v && !onVm(v)) await ensureLora(v);
      });
      menu.appendChild(it);
    }
  }

  function syncForm() {
    if (!info) return;
    const c = info.caps;
    clampMode();
    const isI2i = supportsImageMode() && (S.mode !== "t2i" || !supportsTextMode());
    document.querySelectorAll("#stMode button[data-mode]").forEach((b) => b.classList.toggle("on", b.dataset.mode === (isI2i ? "i2i" : "t2i")));
    el("stStart").hidden = !isI2i;
    el("stDenoiseWrap").hidden = !(isI2i && c.denoise);
    el("stPromptLabel").textContent = "Prompt";
    if (document.activeElement !== el("stPrompt")) el("stPrompt").value = S.prompt || "";
    if (document.activeElement !== el("stNeg")) el("stNeg").value = S.negative || "";

    const preset = syncSizes();
    el("stCustom").hidden = !!preset;
    if (document.activeElement !== el("stW")) el("stW").value = S.w;
    if (document.activeElement !== el("stH")) el("stH").value = S.h;
    if (S.batch > (c.batch || 1)) S.batch = c.batch || 1;
    el("stBatch").querySelectorAll("button").forEach((b) => b.classList.toggle("on", +b.dataset.n === S.batch));

    const out = (id, v, d = 1) => { el(id).value = v; el(`${id}V`).textContent = Number(v).toFixed(d).replace(".", ","); };
    if (c.steps) out("stSteps", S.steps, 0);
    if (c.seconds) {
      S.seconds = Math.max(c.seconds[0], Math.min(c.seconds[1], +S.seconds || c.seconds[2]));
      el("stDur").value = S.seconds;
      el("stDurV").textContent = `${S.seconds} s`;
    }
    // an empty preset list (server without presets) must not break the form
    if (c.presets?.length && !c.presets.some((x) => x.id === S.preset)) S.preset = c.preset_default || c.presets[0].id;
    el("stPreset").querySelectorAll("button").forEach((b) => b.classList.toggle("on", b.dataset.id === S.preset));
    el("stToggles").querySelectorAll(".st-toggle-row").forEach((f) => {
      const v = S[f.dataset.key] !== false;
      f.querySelectorAll("button").forEach((b) => b.classList.toggle("on", (b.dataset.v === "1") === v));
    });
    el("stImgStrWrap").hidden = !(isI2i && c.img_strength);
    if (c.img_strength) out("stImgStr", S.img_strength, 2);
    out("stCfg", S.cfg, 1);
    if (c.shift) out("stShift", S.shift, 1);
    if (c.denoise) out("stDenoise", S.denoise, 2);
    out("stHiresDen", S.hires_denoise, 2);
    out("stLoraStr", S.lora_strength, 2);
    el("stSamplerTxt").textContent = SAMPLER_NAMES[S.sampler] || S.sampler;
    el("stSchedTxt").textContent = SCHED_NAMES[S.scheduler] || S.scheduler;
    el("stSamplerMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === S.sampler));
    el("stSchedMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === S.scheduler));
    if (S.lora && !onVm(S.lora) && !savedLoras().some((e) => e.file === S.lora)) S.lora = "";
    el("stLoraTxt").textContent = S.lora ? S.lora.replace(/\.(safetensors|pt)$/i, "") : "Nessuno";
    el("stLoraMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === (S.lora || "")));
    el("stLoraStrWrap").hidden = !S.lora;
    el("stHires").querySelectorAll("button").forEach((b) => b.classList.toggle("on", +b.dataset.f === +S.hires));
    el("stHiresDenWrap").hidden = !(S.hires > 1);
    if (document.activeElement !== el("stSeed")) el("stSeed").value = S.seed === "" || S.seed == null ? "" : S.seed;

    const bits = [];
    if (c.steps) bits.push(`${S.steps} step`);
    if (c.cfg) bits.push(`CFG ${String(S.cfg).replace(".", ",")}`);
    if (isI2i && c.img_strength) bits.push(`fedeltà ${String(S.img_strength).replace(".", ",")}`);
    if (c.sampler && S.sampler !== "euler") bits.push(SAMPLER_NAMES[S.sampler] || S.sampler);
    if (S.lora) bits.push("LoRA");
    if (S.hires > 1) bits.push(`HD ${String(S.hires).replace(".", ",")}×`);
    if (S.seed !== "" && S.seed != null) bits.push(`seed ${S.seed}`);
    el("stAdvSummary").textContent = bits.join(" · ");
    syncGuide();
    renderStart();
  }

  function renderStart() {
    const box = el("stStartImg");
    if (S.start?.preview) {
      box.innerHTML = "";
      const img = document.createElement("img");
      img.src = S.start.preview;
      img.alt = "Immagine di partenza";
      box.appendChild(img);
    } else if (!box.querySelector(".st-start-empty")) {
      box.innerHTML = `<span class="st-start-empty">Trascina qui un'immagine o sceglila</span>`;
    }
  }

  // ---------- start image ----------
  async function useStartFromBase64(name, b64, previewUrl) {
    if (!supportsImageMode()) {
      notify("Questo modello genera solo da testo e non accetta immagini di partenza.", "warn");
      return;
    }
    const box = el("stStartImg");
    const busy = document.createElement("div");
    busy.className = "st-busy";
    busy.textContent = "Caricamento sulla GPU…";
    box.appendChild(busy);
    try {
      const r = await api("upload", { name, data_base64: b64 });
      // small preview kept in settings (the full image stays on the VM library)
      S.start = { name: r.name, preview: await shrinkDataUrl(previewUrl, 512) };
      S.mode = "i2i";
      if (vid()) await matchAspect(S.start.preview);
      saveSettings();
      syncForm();
    } catch (e) {
      notify(`Immagine non caricata: ${errText(e)}`);
    } finally {
      busy.remove();
    }
  }

  // the video takes the shape of its first picture: nothing gets cropped away
  function matchAspect(src) {
    return new Promise((resolve) => {
      const im = new Image();
      im.onload = () => {
        const r = im.width / im.height;
        const off = (an) => { const [a, b] = an.split(":").map(Number); return Math.abs(Math.log(r / (a / b))); };
        const an = [...new Set(sizeTable.map((z) => z.aspect))].sort((a, b) => off(a) - off(b))[0];
        const z = an && (sizeTable.find((x) => x.aspect === an && x.tier === currentTier()) || nearestSize(an, S.w * S.h));
        if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; }
        resolve();
      };
      im.onerror = () => resolve();
      im.src = src;
    });
  }

  function shrinkDataUrl(src, max) {
    return new Promise((resolve) => {
      const im = new Image();
      im.onload = () => {
        const k = Math.min(1, max / Math.max(im.width, im.height));
        const cv = document.createElement("canvas");
        cv.width = Math.round(im.width * k); cv.height = Math.round(im.height * k);
        cv.getContext("2d").drawImage(im, 0, 0, cv.width, cv.height);
        resolve(cv.toDataURL("image/jpeg", 0.85));
      };
      im.onerror = () => resolve(src);
      im.src = src;
    });
  }

  async function useStartFile(file) {
    if (!supportsImageMode()) {
      notify("Questo modello genera solo da testo e non accetta immagini di partenza.", "warn");
      return;
    }
    if (!file || !/^image\/(png|jpeg|webp)$/.test(file.type)) {
      notify("Usa un'immagine PNG, JPG o WebP.", "warn");
      return;
    }
    if (file.size > 40 * 1024 * 1024) { notify("Immagine troppo grande (massimo 40 MB).", "warn"); return; }
    const buf = await file.arrayBuffer();
    const b64 = arrayBufferToBase64(buf);
    await useStartFromBase64(file.name, b64, b64url(b64, file.type));
  }

  async function useStartFromGallery(item) {
    if (!supportsImageMode()) {
      notify("Questo modello genera solo da testo e non accetta immagini di partenza.", "warn");
      return;
    }
    try {
      const b64 = await invoke("media_local_read", { name: item.name, thumb: false });
      await useStartFromBase64(item.name, b64, b64url(b64, mimeOf(item.name)));
    } catch (e) {
      notify(`Immagine non disponibile: ${errText(e)}`);
    }
  }

  // ---------- generate / cancel ----------
  async function generate() {
    if (busyStart) return;
    clampMode();
    S.prompt = el("stPrompt").value.trim();
    S.negative = el("stNeg").value;
    saveSettings();
    if (!S.prompt) { notify("Scrivi prima un prompt.", "warn"); el("stPrompt").focus(); return; }
    if (S.mode !== "t2i" && !S.start?.name) { notify("Scegli prima l'immagine di partenza.", "warn"); return; }
    const c = info.caps;
    if (S.lora && c.lora && !onVm(S.lora) && !(await ensureLora(S.lora))) return;
    if (vid()) return generateVideo(c);
    const body = {
      mode: S.mode === "t2i" ? "t2i" : "i2i",
      prompt: S.prompt, negative: S.negative || "", width: S.w, height: S.h, batch: S.batch,
      cfg: S.cfg, sampler: S.sampler, seed: S.seed === "" || S.seed == null ? -1 : Number(S.seed),
      lora: S.lora || "", lora_strength: S.lora_strength,
    };
    if (c.steps) body.steps = S.steps;
    if (c.scheduler) body.scheduler = S.scheduler;
    if (c.shift) body.shift = S.shift;
    if (S.mode !== "t2i") { body.image = S.start.name; body.denoise = S.denoise; }
    if (c.hires && S.hires > 1) { body.hires_scale = S.hires; body.hires_denoise = S.hires_denoise; }
    await send(body);
  }

  async function send(body) {
    busyStart = true;
    el("stGo").classList.add("busy");
    try {
      const r = await api("generate", body);
      myJob = r.job_id;
      SoundFX.send();
      renderProgress({ running: true, info: { state: "busy", title: "Invio richiesta…", pct: 1, phase: "queue" } });
      poll(true);
    } catch (e) {
      const t = errText(e);
      if (/già una generazione/.test(t)) {
        notify("C'è già una generazione in corso: la seguo.", "info");
        poll(true);
      } else if (/immagine di partenza/.test(t)) {
        S.start = null; saveSettings(); syncForm();
        notify("L'immagine di partenza non è più sulla GPU (VM nuova?): sceglila di nuovo.", "warn");
      } else {
        notify(t);
      }
    } finally {
      busyStart = false;
      el("stGo").classList.remove("busy");
    }
  }

  async function generateVideo(c) {
    const body = {
      mode: S.mode === "t2i" ? "t2v" : "i2v",
      prompt: S.prompt, negative: S.negative || "", width: S.w, height: S.h, seconds: S.seconds,
      seed: S.seed === "" || S.seed == null ? -1 : Number(S.seed),
      lora: c.lora ? (S.lora || "") : "", lora_strength: S.lora_strength,
    };
    if (c.presets?.length && S.preset) body.preset = S.preset;
    if (c.cfg) body.cfg = S.cfg;
    if (c.steps) body.steps = S.steps;
    if (c.sampler) body.sampler = S.sampler;
    if (c.scheduler) body.scheduler = S.scheduler;
    if (c.shift) body.shift = S.shift;
    for (const t of c.toggles || []) body[t.key] = S[t.key] !== false;
    if (S.mode !== "t2i") { body.image = S.start.name; if (c.img_strength) body.img_strength = S.img_strength; }
    await send(body);
  }

  async function cancel() {
    try { await api("cancel", {}); SoundFX.click(); } catch (e) { notify(errText(e)); }
    poll(true);
  }

  // ---------- progress polling ----------
  function stopPolling() { clearTimeout(pollTimer); pollTimer = null; }
  function poll(now) {
    stopPolling();
    pollTimer = setTimeout(tick, now ? 0 : 800);
  }
  async function tick() {
    if (mode !== "native") return;
    const at = url;
    let p;
    try {
      p = await api("progress");
      pollFails = 0;
    } catch (e) {
      if (at !== url) return;
      pollFails++;
      if (pollFails >= 3) setProgMeta(`Connessione con la GPU instabile, riprovo… (${errText(e)})`);
      pollTimer = setTimeout(tick, Math.min(5000, 800 * pollFails));
      return;
    }
    if (at !== url) return;
    renderProgress(p);
    if (p.running) {
      if (myJob == null) myJob = p.job_id;
      pollTimer = setTimeout(tick, document.hidden ? 3000 : 700);
      return;
    }
    stopPolling();
    const fresh = (p.items || []).filter((it) => !handled.has(it.name));
    if (fresh.length) await collect(fresh, p.job_id === myJob);
    if (p.job_id === myJob) {
      if (p.info?.state === "done") {
        SoundFX.done();
        if (document.hidden) {
          invoke("notify_native", {
            title: "Daemon",
            body: vid() ? "Video pronto nella galleria!" : "Immagine pronta nella galleria!",
          }).catch(() => {});
        }
      }
      myJob = null;
    }
  }

  async function collect(items, show) {
    const saved = [];
    for (const it of items) {
      try {
        const meta = { ...it, model: info?.name || "", gpu: info?.gpu || "" };
        await invoke("media_save_result", { name: it.name, meta });
        markHandled(it.name);
        saved.push(it.name);
      } catch (e) {
        notify(`Risultato non copiato sul dispositivo: ${errText(e)}`);
      }
    }
    await refreshGallery();
    if (saved.length && (show || !lastShown.length)) showResults(saved);
  }

  function setProgMeta(text) { el("stProgMeta").textContent = text; }

  function renderProgress(p) {
    const i = p.info || {};
    const st = i.state || "idle";
    const card = el("stProg");
    card.classList.toggle("busy", st === "busy");
    card.classList.toggle("error", st === "error");
    card.classList.toggle("done", st === "done");
    const running = !!p.running;
    el("stGo").hidden = running;
    el("stStop").hidden = !running;
    el("stProgTitle").textContent = st === "idle" ? "Pronto · scrivi un prompt e premi Genera" : (i.title || "");
    el("stProgPct").textContent = running || st === "done" ? `${Math.round(i.pct || 0)}%` : "";
    el("stBarFill").style.width = `${running || st === "done" ? Math.max(2, i.pct || 0) : 0}%`;
    const cur = PHASES.findIndex(([k]) => k === i.phase);
    el("stPhases").innerHTML = running || st === "done"
      ? PHASES.map(([k, l], n) => `<span class="${st === "done" || (cur >= 0 && n < cur) ? "done" : n === cur ? "cur" : ""}">${l}</span>`).join("")
      : "";
    const meta = [];
    if (i.elapsed != null && st !== "idle") meta.push(`Tempo ${fmt(i.elapsed)}`);
    if (i.detail) meta.push(i.detail);
    if (i.eta != null && running) meta.push(`circa ${fmt(i.eta)} rimanenti`);
    el("stProgMeta").textContent = meta.join(" · ");
  }

  // ---------- results / gallery ----------
  async function thumbUrl(name) {
    if (thumbs.has(name)) return thumbs.get(name);
    const b64 = await invoke("media_local_read", { name, thumb: true });
    const u = b64url(b64, "image/jpeg");
    thumbs.set(name, u);
    return u;
  }

  async function showResults(names) {
    lastShown = names;
    const grid = el("stResultGrid");
    grid.innerHTML = "";
    grid.classList.toggle("multi", names.length > 1);
    el("stResult").hidden = false;
    grid.querySelectorAll("video").forEach((v) => dropUrl(v.src));
    grid.innerHTML = "";
    for (const n of names) {
      if (isVidName(n)) {
        const v = document.createElement("video");
        v.controls = true; v.loop = true; v.playsInline = true;
        thumbUrl(n).then((u) => { v.poster = u; }).catch(() => {});
        grid.appendChild(v);
        try {
          const b64 = await invoke("media_local_read", { name: n, thumb: false });
          v.src = mediaUrl(n, b64);
        } catch (_) {}
        continue;
      }
      const img = document.createElement("img");
      img.alt = "Immagine generata";
      grid.appendChild(img);
      try {
        const b64 = await invoke("media_local_read", { name: n, thumb: false });
        img.src = b64url(b64, mimeOf(n));
      } catch (_) {}
      img.addEventListener("click", () => openViewer(gallery.find((g) => g.name === n)));
    }
  }

  async function refreshGallery() {
    try { gallery = await invoke("media_local_list"); } catch (_) { gallery = []; }
    window.dispatchEvent(new CustomEvent("gallery-changed", { detail: gallery }));
    renderGrid(el("stGallery"), gallery, (it) => openViewer(it));
    el("stGalEmpty").hidden = gallery.length > 0;
    el("stGalCount").textContent = gallery.length ? `${gallery.length}` : "";
  }

  function renderGrid(box, items, onPick) {
    box.innerHTML = "";
    for (const it of items) {
      const b = document.createElement("button");
      b.className = "st-thumb";
      b.title = it.prompt || "";
      const img = document.createElement("img");
      img.alt = "";
      img.loading = "lazy";
      b.appendChild(img);
      if (isVidName(it.name)) {
        const badge = document.createElement("span");
        badge.className = "st-play";
        badge.innerHTML = `<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5v14l11-7z"/></svg>${it.opts?.seconds ? `${it.opts.seconds} s` : "Video"}`;
        b.appendChild(badge);
      }
      b.addEventListener("click", () => { SoundFX.click(); onPick(it); });
      box.appendChild(b);
      thumbUrl(it.name).then((u) => { img.src = u; }).catch(() => {});
    }
  }

  async function openViewer(it) {
    if (!it) return;
    viewing = it;
    el("stViewer").hidden = false;
    const img = el("stViewerImg");
    const video = el("stViewerVid");
    const isV = isVidName(it.name);
    img.hidden = isV;
    video.hidden = !isV;
    if (isV) { video.poster = thumbs.get(it.name) || ""; } else { img.src = thumbs.get(it.name) || ""; }
    const o = it.opts || {};
    const rows = [];
    if (it.prompt) rows.push(`<b>Prompt:</b> ${esc(it.prompt)}`);
    if (it.neg) rows.push(`<b>Negativo:</b> ${esc(it.neg)}`);
    const tech = [`${it.width}×${it.height}`];
    if (o.seconds) tech.push(`${o.seconds} s`);
    tech.push(`seed ${it.seed}`);
    if (o.preset) tech.push((info?.caps?.presets || []).find((x) => x.id === o.preset)?.label || o.preset);
    if (o.audio === false) tech.push("muto");
    if (it.steps && it.family === "chroma") tech.push(`${it.steps} step`);
    if (it.cfg != null) tech.push(`CFG ${it.cfg}`);
    if (o.sampler) tech.push(SAMPLER_NAMES[o.sampler] || o.sampler);
    if (o.scheduler && it.family === "chroma") tech.push(SCHED_NAMES[o.scheduler] || o.scheduler);
    if (o.lora) tech.push(`LoRA ${o.lora}`);
    if (o.hires_scale > 1) tech.push(`HD ${o.hires_scale}×`);
    if (o.batch > 1) tech.push(`immagine ${(it.batch_index || 0) + 1} di ${o.batch}`);
    if (it.model) tech.push(it.model);
    rows.push(esc(tech.join(" · ")));
    el("stViewerInfo").innerHTML = rows.join("<br>");
    const sameFam = info && it.family === info.family;
    el("stVReuse").disabled = !info;
    el("stVVariant").disabled = !sameFam || mode !== "native";
    const canStart = mode === "native" && !isV && supportsImageMode();
    el("stVStart").hidden = !canStart;
    el("stVChat").hidden = isV; // the chat takes pictures as attachments
    el("stVShare").hidden = !(window.AndroidFileBridge && typeof window.AndroidFileBridge.shareFile === "function");
    el("stVStart").disabled = !canStart;
    try {
      const b64 = await invoke("media_local_read", { name: it.name, thumb: false });
      if (viewing !== it) return;
      if (isV) { video.src = mediaUrl(it.name, b64); video.play().catch(() => {}); }
      else img.src = b64url(b64, mimeOf(it.name));
    } catch (_) {}
  }
  function closeViewer() {
    const v = el("stViewerVid");
    v.pause();
    dropUrl(v.src);
    v.removeAttribute("src");
    v.load();
    el("stViewer").hidden = true; el("stViewerImg").src = ""; viewing = null;
  }
  const esc = (t) => String(t).replace(/[&<>"]/g, (ch) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[ch]));

  function reuse(it, randomSeed) {
    const o = it.opts || {};
    S.prompt = it.prompt || "";
    S.negative = it.neg || "";
    S.w = it.width || S.w; S.h = it.height || S.h;
    S.custom = false;
    if (it.family === info.family) {
      if (it.steps) S.steps = it.steps;
      if (it.cfg != null) S.cfg = it.cfg;
      for (const k of ["sampler", "scheduler", "shift", "denoise", "lora_strength", "hires_denoise", "seconds", "preset", "img_strength", "audio", "teacache"]) if (o[k] != null) S[k] = o[k];
      S.lora = o.lora || "";
      S.hires = o.hires_scale || 1;
      S.batch = o.batch || 1;
    }
    S.seed = randomSeed ? "" : (it.seed ?? "");
    saveSettings();
    syncForm();
  }

  // ---------- setting help ("?" next to each label: hover on desktop, tap on the phone) ----------
  const num = (v) => String(v).replace(".", ",");
  function tipText(key) {
    const c = info?.caps || {};
    const fam = info?.family || "";
    const rec = (t) => `<br><b>Consigliato:</b> ${t}`;
    const sizeDef = c.default_size ? `${c.default_size[0]}×${c.default_size[1]}` : "";
    const T = {
      mode: vid()
        ? "<b>Da testo</b>: il video nasce solo dalla descrizione. <b>Da immagine</b>: la tua immagine diventa il primo fotogramma e il prompt descrive cosa succede dopo."
        : "<b>Crea</b>: immagine nuova dal prompt. <b>" + "Da immagine" + "</b>: parte da una tua immagine e la cambia secondo il prompt.",
      prompt: (vid()
        ? "Descrivi la scena e soprattutto l'<b>azione</b>: chi fa cosa, come si muove la camera" + (c.audio ? ", e anche i suoni o le parole: l'audio viene generato insieme al video." : ".")
        : "Descrivi soggetto, ambiente, luce, stile e inquadratura.")
        + " Puoi scrivere in italiano: viene tradotto in inglese prima dell'invio." + rec("frasi concrete e visive, 1–3 righe."),
      quality: "Sceglie gli step in base a quelli consigliati per questo modello: <b>Veloce</b> per provare le idee, <b>Bilanciata</b> per l'uso normale, <b>Qualità</b> per il risultato finale (circa il doppio del tempo).",
      format: "Prima le proporzioni, poi la dimensione: <b>Standard</b> è la risoluzione nativa del modello, la migliore per composizione e tempi. <b>Bozza</b> è più rapida, <b>Grande</b> e <b>Massima</b> danno più dettaglio ma usano più memoria e tempo. <b>Ruota</b> scambia orizzontale e verticale."
        + rec(sizeDef),
      seconds: "Lunghezza del video. Il tempo di generazione cresce più o meno in proporzione." + rec(c.seconds ? `${c.seconds[2]} s` : "5 s"),
      preset: "<b>20 step</b>: segue molto meglio il prompt, ma è 3–4× più lento. <b>4 step</b>: distillato LightX2V, veloce ma meno preciso." + rec("Qualità per il risultato finale, Veloce per provare."),
      audio: "Genera anche la traccia audio (rumori ambientali, voci, musica) sincronizzata con il video. Con <b>Muto</b> il video esce senza audio." + rec("Con audio."),
      teacache: "Salta i calcoli quasi uguali tra uno step e l'altro: circa 2× più veloce con qualità quasi identica." + rec("Attivo."),
      batch: "Quante immagini generare in una volta, con seed diversi: utile per scegliere la migliore. Il tempo cresce quasi in proporzione." + rec("1 per provare, 2–4 per scegliere."),
      negative: "Cose da evitare nel risultato (es. sfocato, deformato, testo). Ha effetto pieno solo con CFG sopra 1." + rec("lascia il testo predefinito."),
      steps: "Quante volte il modello ripassa il risultato. Più step = più dettaglio e pulizia, ma più tempo; oltre un certo punto non migliora."
        + rec(c.steps ? `${c.steps[2]}` : "il valore predefinito"),
      cfg: (c.cfg && c.cfg[2] <= 1
        ? "Quanto seguire il prompt alla lettera. Questo modello è <b>distillato</b>: è già tarato per CFG 1, valori più alti raddoppiano il tempo e possono bruciare i colori."
        : "Quanto seguire il prompt alla lettera. Basso = più libero e naturale, alto = più fedele ma con colori saturi e artefatti.")
        + rec(c.cfg ? num(c.cfg[2]) : "1"),
      denoise: "Quanto cambiare l'immagine di partenza: 0,3 = ritocchi leggeri, 0,65 = cambia molto mantenendo la composizione, 1 = quasi ignora l'originale." + rec(c.denoise ? num(c.denoise[2]) : "0,65"),
      img_strength: "Quanto il video resta legato alla tua immagine nei primi fotogrammi. Alto = identico all'immagine ma con meno movimento; basso = più movimento, ma il soggetto può cambiare un po'." + rec(c.img_strength ? num(c.img_strength[2]) : "0,7"),
      sampler: "L'algoritmo che toglie il rumore a ogni step. <b>Euler</b> è stabile e prevedibile; <b>DPM++ 2M</b> dà più dettaglio con 20+ step; le versioni <b>SDE/Ancestral</b> sono più varie ma meno ripetibili." + rec("Euler."),
      scheduler: "Come vengono distribuiti gli step tra forme grandi e dettagli fini." + rec(fam === "chroma" ? "Beta (tarato per Chroma)." : "il valore predefinito."),
      shift: "Sposta il lavoro del modello: valori alti curano di più composizione e forme, valori bassi i dettagli fini e la texture." + rec(c.shift ? num(c.shift[2]) : "1"),
      seed: "Il numero che decide la casualità. Stesso seed + stesse impostazioni = stesso risultato. Vuoto = casuale. Usa <b>Ultimo</b> per ritoccare il prompt mantenendo la stessa composizione." + rec("casuale; fissalo quando trovi un risultato che ti piace."),
      hires: "Ingrandisce l'immagine e ripassa i dettagli una seconda volta: più nitida, utile per stampa o zoom. Circa raddoppia il tempo." + rec("No per provare, 1,5× per il risultato finale."),
      hires_denoise: "Quanto la rifinitura HD può cambiare l'immagine: bassa = solo più nitida, alta = aggiunge dettagli nuovi ma può alterare volti e forme." + rec("0,35."),
      lora: "Piccolo modello aggiuntivo che insegna uno stile, un personaggio o un concetto. Si scarica da CivitAI o Hugging Face incollando il link." + rec("Nessuno, se non ti serve uno stile preciso."),
      lora_strength: "Quanto applicare il LoRA: 0 = niente, 1 = pieno, oltre 1 = esagerato (spesso artefatti); valori negativi lo invertono." + rec("0,8–1."),
    };
    return T[key] || "";
  }
  function addTips(root) {
    root.querySelectorAll("[data-tip]").forEach((lab) => {
      if (lab.querySelector(":scope > .tip-i")) return;
      const b = document.createElement("button");
      b.type = "button";
      b.className = "tip-i";
      b.textContent = "?";
      b.setAttribute("aria-label", "Cosa fa questa impostazione");
      b.dataset.key = lab.dataset.tip;
      lab.appendChild(b);
    });
  }
  let tipFor = null;
  let hoverFor = null;
  let hoverTimer = null;
  function showTip(btn) {
    const html = tipText(btn.dataset.key);
    if (!html) return;
    let pop = el("tipPop");
    if (!pop) { pop = document.createElement("div"); pop.id = "tipPop"; pop.className = "tip-pop"; pop.setAttribute("role", "tooltip"); document.body.appendChild(pop); }
    pop.innerHTML = html;
    document.querySelectorAll(".tip-i.on").forEach((x) => x.classList.remove("on"));
    btn.classList.add("on");
    tipFor = btn;
    const r = btn.getBoundingClientRect();
    pop.style.left = "0px"; pop.style.top = "0px";
    pop.classList.add("show");
    const pw = pop.offsetWidth, ph = pop.offsetHeight;
    const left = Math.max(10, Math.min(innerWidth - pw - 10, r.left + r.width / 2 - pw / 2));
    const top = r.bottom + 8 + ph < innerHeight ? r.bottom + 8 : Math.max(10, r.top - ph - 8);
    pop.style.left = `${left}px`; pop.style.top = `${top}px`;
  }
  function hideTip() {
    el("tipPop")?.classList.remove("show");
    tipFor?.classList.remove("on");
    tipFor = null;
  }
  function wireTips() {
    const root = el("imgStudio");
    addTips(root);
    // desktop: hovering the label (or its "?") shows the help
    root.addEventListener("mouseover", (e) => {
      const lab = e.target.closest("[data-tip]");
      if (!lab || !root.contains(lab)) return;
      if (lab.classList.contains("seg") && !e.target.classList.contains("tip-i")) return; // mode switch: only its "?"
      const b = lab.querySelector(":scope > .tip-i");
      if (!b || b === tipFor || b === hoverFor) return;
      // shown only after the pointer rests ~1 s on the setting, so moving across the form stays quiet
      clearTimeout(hoverTimer);
      hoverFor = b;
      hoverTimer = setTimeout(() => { if (hoverFor === b) showTip(b); }, 1000);
    });
    root.addEventListener("mousemove", (e) => {
      if (!hoverFor || tipFor) return;
      const b = hoverFor;
      clearTimeout(hoverTimer);
      hoverTimer = setTimeout(() => { if (hoverFor === b) showTip(b); }, 1000);
    });
    root.addEventListener("mouseout", (e) => {
      const lab = e.target.closest("[data-tip]");
      if (lab && !lab.contains(e.relatedTarget)) { clearTimeout(hoverTimer); hoverFor = null; hideTip(); }
    });
    // phone: tap the "?" to open, tap anywhere else to close
    document.addEventListener("click", (e) => {
      const b = e.target.closest(".tip-i");
      if (b) { e.preventDefault(); e.stopPropagation(); if (b === tipFor) hideTip(); else showTip(b); return; }
      if (tipFor) hideTip();
    }, true);
    root.addEventListener("focusin", (e) => { if (e.target.classList?.contains("tip-i")) showTip(e.target); });
    root.addEventListener("focusout", (e) => { if (e.target.classList?.contains("tip-i")) hideTip(); });
    window.addEventListener("scroll", hideTip, true);
  }

  // ---------- events ----------
  function wire() {
    wireTips();
    el("btnMediaWeb").addEventListener("click", () => {
      forceWeb = !forceWeb;
      SoundFX.click();
      if (forceWeb) { loadedMediaUrl = ""; } else { el("mediaFrame").src = "about:blank"; loadedMediaUrl = ""; }
      if (snap) renderSnapshot(snap);
    });
    document.querySelectorAll("#stMode button[data-mode]").forEach((b) => b.addEventListener("click", () => {
      if (b.dataset.mode === "i2i" && !supportsImageMode()) return;
      if (b.dataset.mode === "t2i" && !supportsTextMode()) return;
      S.mode = b.dataset.mode; syncForm(); saveSettings(); SoundFX.click();
    }));
    el("stPrompt").addEventListener("input", () => { S.prompt = el("stPrompt").value; saveSettings(); });
    el("stNeg").addEventListener("input", () => { S.negative = el("stNeg").value; saveSettings(); });
    el("stPrompt").addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); generate(); } });
    const dim = (id, key) => el(id).addEventListener("change", () => {
      let v = Math.round((parseInt(el(id).value, 10) || 1024) / 16) * 16;
      v = Math.max(256, Math.min(info?.max_side || 2048, v));
      S[key] = v; S.custom = true; saveSettings(); syncForm();
    });
    dim("stW", "w"); dim("stH", "h");
    el("stSwap").addEventListener("click", () => {
      if (!S || S.w === S.h) return;
      const flipped = sizeTable.find((z) => z.w === S.h && z.h === S.w);
      if (vid() && !flipped) return;
      [S.w, S.h] = [S.h, S.w];
      if (flipped) { S.tier = flipped.tier; S.custom = false; }
      syncForm(); saveSettings(); SoundFX.click();
    });
    el("stRatioCustom").addEventListener("click", () => { S.custom = true; syncForm(); saveSettings(); SoundFX.click(); });
    el("stGuideReset").addEventListener("click", resetRecommended);
    const range = (id, key, num = parseFloat) => el(id).addEventListener("input", () => { S[key] = num(el(id).value); syncForm(); saveSettings(); });
    range("stSteps", "steps", (v) => parseInt(v, 10));
    range("stCfg", "cfg"); range("stShift", "shift"); range("stDenoise", "denoise");
    range("stDur", "seconds", (v) => parseInt(v, 10));
    range("stImgStr", "img_strength");
    range("stHiresDen", "hires_denoise"); range("stLoraStr", "lora_strength");
    el("stSeed").addEventListener("change", () => {
      const v = el("stSeed").value.trim();
      S.seed = v === "" || Number(v) < 0 ? "" : Math.floor(Number(v));
      saveSettings(); syncForm();
    });
    el("stSeedRandom").addEventListener("click", () => { S.seed = ""; saveSettings(); syncForm(); SoundFX.click(); });
    el("stSeedLast").addEventListener("click", () => {
      const last = gallery.find((g) => g.family === info?.family);
      if (!last) { notify("Non hai ancora generato niente con questo modello.", "info"); return; }
      S.seed = last.seed; saveSettings(); syncForm(); SoundFX.click();
    });
    el("stAdvToggle").addEventListener("click", () => {
      const open = el("stAdv").hidden;
      el("stAdv").hidden = !open;
      el("stAdvToggle").setAttribute("aria-expanded", String(open));
      SoundFX.click();
    });
    el("stReset").addEventListener("click", () => {
      const keep = { prompt: S.prompt, negative: S.negative, start: S.start, mode: S.mode };
      S = { ...defaults(), ...keep };
      saveSettings(); syncForm(); notify("Valori consigliati ripristinati.", "ok", 3000);
    });
    setupDropdown("stSamplerBtn", "stSamplerMenu");
    setupDropdown("stSchedBtn", "stSchedMenu");
    setupDropdown("stLoraBtn", "stLoraMenu");
    el("stLoraAdd").addEventListener("click", async () => {
      const u = el("stLoraUrl").value.trim();
      if (!u) { notify("Incolla il link o l'ID del LoRA.", "warn"); return; }
      const btn = el("stLoraAdd");
      btn.disabled = true; btn.textContent = "Controllo…";
      // check what the link is BEFORE downloading it on the GPU
      let chk = null;
      try { chk = await invoke("lora_inspect", { url: u }); } catch (_) {}
      const mb = curModel?.loraBase || "";
      const modelName = curModel ? splitModelLabel(curModel.label).name : "questo modello";
      if (chk?.isLora === false) {
        btn.disabled = false; btn.textContent = "Aggiungi";
        if (!(await askConfirm("Questo link non sembra un LoRA (è un modello completo o un altro tipo di file). Scaricarlo comunque come LoRA?", "Scarica comunque", false))) return;
      } else if (chk?.base && mb && !loraFits(chk.base, mb)) {
        btn.disabled = false; btn.textContent = "Aggiungi";
        if (!(await askConfirm(`Questo LoRA è per ${chk.label}, mentre ${modelName} accetta LoRA ${LORA_BASE_LABELS[mb] || mb}: con questo modello non funzionerebbe. Lo salvo comunque tra i LoRA (comparirà nei modelli ${chk.label})?`, "Salva tra i LoRA", false))) return;
        loraLib = await invoke("lora_library_put", { entry: { id: `none:${chk.base}|${u}`, url: u, file: String(chk.name || "lora").replace(/[^\w.-]+/g, "_") + ".safetensors", family: `none:${chk.base}`, base: chk.base, name: chk.name } });
        if (typeof scheduleSync === "function") scheduleSync(500);
        el("stLoraUrl").value = "";
        notify(`Salvato tra i LoRA di ${chk.label}.`, "ok", 4500);
        return;
      }
      btn.disabled = true; btn.textContent = "Scarico…";
      try {
        const r = await api("lora", { url: u, token: "" });
        info.loras = r.loras || info.loras;
        const fromMsg = (r.message || "").split(": ").pop();
        const added = onVm(fromMsg) ? fromMsg : (info.loras || []).find((x) => r.message && r.message.includes(x));
        if (added) { S.lora = added; await rememberLora(u, added, chk?.base); }
        fillLoras(); syncForm(); saveSettings();
        el("stLoraUrl").value = "";
        notify(r.message || "LoRA pronto.", "ok");
      } catch (e) {
        notify(errText(e));
      } finally {
        btn.disabled = false; btn.textContent = "Aggiungi";
      }
    });
    el("stGo").addEventListener("click", generate);
    el("stStop").addEventListener("click", cancel);
    el("stPickFile").addEventListener("click", () => el("stFile").click());
    el("stStartImg").addEventListener("click", () => { if (!S.start) el("stFile").click(); });
    el("stFile").addEventListener("change", async () => {
      const f = el("stFile").files?.[0];
      el("stFile").value = "";
      if (f) await useStartFile(f);
    });
    const drop = el("stStartImg");
    drop.addEventListener("dragover", (e) => { e.preventDefault(); e.stopPropagation(); drop.classList.add("drag"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("drag"));
    drop.addEventListener("drop", async (e) => {
      e.preventDefault(); e.stopPropagation();
      drop.classList.remove("drag");
      const f = e.dataTransfer?.files?.[0];
      if (f) await useStartFile(f);
    });
    el("stPickGallery").addEventListener("click", () => {
      const pics = gallery.filter((g) => !isVidName(g.name));
      if (!pics.length) { notify("Non ci sono immagini in galleria: generane una o sceglila dal dispositivo.", "info"); return; }
      renderGrid(el("stPickerGrid"), pics, async (it) => { el("stPicker").hidden = true; await useStartFromGallery(it); });
      el("stPicker").hidden = false;
    });
    el("stPickerClose").addEventListener("click", () => { el("stPicker").hidden = true; });
    el("stPicker").addEventListener("click", (e) => { if (e.target === el("stPicker")) el("stPicker").hidden = true; });

    // the viewer opens also from the chat's gallery (left panel): it lives at page level, not in this tab
    document.body.appendChild(el("stViewer"));
    el("stVClose").addEventListener("click", closeViewer);
    el("stViewer").addEventListener("click", (e) => { if (e.target.classList.contains("st-viewer-img")) closeViewer(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("stViewer").hidden) closeViewer(); });
    el("stVReuse").addEventListener("click", () => { if (viewing) { reuse(viewing, false); closeViewer(); notify("Impostazioni caricate: modifica e premi Genera.", "ok", 3500); } });
    el("stVVariant").addEventListener("click", () => { if (viewing) { reuse(viewing, true); closeViewer(); generate(); } });
    el("stVStart").addEventListener("click", async () => { const it = viewing; if (!it) return; closeViewer(); await useStartFromGallery(it); });
    // the picture goes to the chat as an attachment (downloaded from Drive first when it was made elsewhere)
    el("stVChat").addEventListener("click", async () => {
      const it = viewing;
      if (!it || isVidName(it.name)) return;
      try {
        const b64 = await invoke("media_local_read", { name: it.name, thumb: false });
        let dataUrl = b64url(b64, mimeOf(it.name));
        try { if (typeof resizeDataUrl === "function") dataUrl = await resizeDataUrl(dataUrl, 1280); } catch (_) {}
        pendingAttachments.push({ kind: "image", name: it.name, dataUrl });
        closeViewer();
        if (typeof closeChatDrawer === "function") closeChatDrawer();
        if (typeof switchToTab === "function") switchToTab("chat");
        if (typeof renderAttachments === "function") renderAttachments();
        document.getElementById("chatInput")?.focus();
      } catch (e) { notify(errText(e)); }
    });
    el("stVShare").addEventListener("click", async () => {
      if (!viewing) return;
      try {
        const path = await invoke("media_gallery_path", { name: viewing.name }).catch(async () => {
          await invoke("media_local_read", { name: viewing.name, thumb: false }); // made on another device: fetched first
          return invoke("media_gallery_path", { name: viewing.name });
        });
        const res = String(window.AndroidFileBridge.shareFile(path));
        if (!res.startsWith("ok")) throw new Error(res.replace(/^err:/, ""));
      } catch (e) { notify(errText(e)); }
    });
    el("stVExport").addEventListener("click", async () => {
      if (!viewing) return;
      try {
        if (viewing.local === false) await invoke("media_local_read", { name: viewing.name, thumb: false });
        if (window.AndroidFileBridge && typeof window.AndroidFileBridge.saveToGallery === "function") {
          const localPath = await invoke("media_gallery_path", { name: viewing.name });
          const res = String(window.AndroidFileBridge.saveToGallery(localPath, isVidName(viewing.name)));
          if (res.startsWith("ok:")) notify(`Salvata in ${res.slice(3)}`, "ok");
          else throw new Error(res.replace(/^err:/, ""));
        } else {
          const p = await invoke("media_export", { name: viewing.name });
          notify(`Salvata in ${p}`, "ok");
        }
      } catch (e) { notify(errText(e)); }
    });
    el("stVDelete").addEventListener("click", async () => {
      const it = viewing;
      if (!it) return;
      if (!(await askConfirm(isVidName(it.name) ? "Eliminare questo video da tutti i dispositivi (e da Drive)?" : "Eliminare questa immagine da tutti i dispositivi (e da Drive)?", "Elimina"))) return;
      try {
        await invoke("media_local_delete", { name: it.name });
        thumbs.delete(it.name);
        closeViewer();
        lastShown = lastShown.filter((n) => n !== it.name);
        if (!lastShown.length) el("stResult").hidden = true; else showResults(lastShown);
        await refreshGallery();
      } catch (e) { notify(errText(e)); }
    });
    document.addEventListener("visibilitychange", () => { if (!document.hidden && mode === "native") poll(true); });
    // local gallery is visible even without a GPU (e.g. to browse old images): loaded once at start
    refreshGallery();
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
  function reload() {
    if (!url) return;
    SoundFX.click();
    info = null;
    mode = "checking";
    checkNative();
  }

  async function reloadLoras() {
    await loadLoraLib();
    if (info && mode === "native") { fillLoras(); syncForm(); }
  }
  // used by the gallery of the chat panel
  const openByName = async (name) => {
    let it = gallery.find((g) => g.name === name);
    if (!it) { await refreshGallery(); it = gallery.find((g) => g.name === name); }
    if (it) openViewer(it);
  };
  return { onSnapshot, reload, reloadLoras, openViewer: openByName, refreshGallery, thumbUrl };
})();
