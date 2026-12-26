// Native image/video studio: the app talks to the media server's JSON API (/api/v1/* via the media_api command) instead of
// loading the Gradio web page, or to a model of a provider of APIs, which answers in the same way (makers/studio.rs). What the
// model can do decides which fields are shown. Results stay in a gallery on the device after the GPU is released.
const Studio = (() => {
  const PHASES = [["queue", "Coda"], ["load", "Modelli"], ["encode", "Prompt"], ["sample", "Generazione"], ["decode", "Decodifica"], ["finish", "Rifinitura"], ["save", "Salvataggio"]];
  // what a model can do, in plain words: the server says which of these it has
  const MODES = {
    t2i: ["Crea", "Un'immagine nuova dalla tua descrizione."],
    edit: ["Modifica", "Scrivi cosa cambiare nella foto: il resto rimane com'è."],
    inpaint: ["Ritocca", "Colora una parte della foto: cambia solo quella."],
    i2i: ["Varia", "Un'altra versione della tua immagine, più o meno simile."],
    t2v: ["Da testo", "Il video nasce dalla tua descrizione."],
    i2v: ["Da immagine", "La tua immagine diventa il primo fotogramma: descrivi cosa succede dopo."],
  };
  const SAMPLER_NAMES = {
    euler: "Euler", euler_ancestral: "Euler Ancestral", heun: "Heun", dpmpp_2m: "DPM++ 2M", dpmpp_2m_sde: "DPM++ 2M SDE",
    dpmpp_3m_sde: "DPM++ 3M SDE", res_multistep: "Res Multistep", uni_pc: "UniPC", deis: "DEIS", ddim: "DDIM", lcm: "LCM",
  };
  const SCHED_NAMES = { beta: "Beta", simple: "Simple", normal: "Normal", sgm_uniform: "SGM Uniform", karras: "Karras", exponential: "Exponential", ddim_uniform: "DDIM Uniform", linear_quadratic: "Linear Quadratic", kl_optimal: "KL Optimal" };

  let kind = localStorage.getItem("studioKind") === "video" ? "video" : "image"; // what the page makes: each of the two has its own maker
  let gpu = null;          // the model of pictures or films on the GPU, when it is on: { url, model, video }
  let first = "";          // the GPU just started goes before a model with a key, until the user chooses again
  let src = null;          // who the page is attached to: { target, video } = a model with a key, { url } = the GPU
  let trouble = "";        // why it cannot be used
  let words = null;        // what was written, for the next maker of the same kind: { video, text }
  let url = "";            // tunnel URL the studio is attached to, or the name of the model with a key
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
  const modes = () => info?.caps?.modes || [];
  const has = (m) => modes().includes(m);
  const withPhoto = () => !/^t2/.test(S.mode);
  function clampMode() {
    if (!S || !info || has(S.mode)) return;
    const like = { t2i: "t2v", t2v: "t2i", i2i: has("edit") ? "edit" : "i2v", i2v: "i2i", edit: "i2i", inpaint: "edit" }[S.mode];
    S.mode = has(like) ? like : modes()[0] || "t2i";
  }
  const isVidName = (n) => /\.(mp4|webm|mov)$/i.test(n || "");
  const blobUrls = new Set();
  const api = (path, body) => (src?.target ? invoke("studio_api", { target: src.target, video: src.video, path, body: body ?? null }) : invoke("media_api", body === undefined ? { path } : { path, body }));
  const byKey = () => !!src?.target;

  function famKey() { return `stSettings_${info?.family || "x"}`; }
  function defaults() {
    const c = info?.caps || {};
    const ds = c.default_size || [1024, 1024];
    return {
      mode: modes()[0] || "t2i", prompt: "", negative: c.negative_default ?? "",
      pics: [], end: null, cont: null, mask: null, like: true, join: true,
      seconds: c.seconds ? c.seconds[2] : 5, fps: c.fps || 24, enlarge: 1, smooth: 1,
      w: ds[0], h: ds[1], batch: 1, steps: c.steps ? c.steps[2] : 8, cfg: c.cfg ? c.cfg[2] : 1,
      sampler: c.sampler_default || "euler", scheduler: c.scheduler_default || "simple",
      shift: c.shift ? c.shift[2] : 1, denoise: c.denoise ? c.denoise[2] : 0.65, repaint: c.repaint ? c.repaint[2] : 1, seed: "",
      lora: "", lora_strength: 1, defaults_sig: c.defaults_sig || "", level: "", audio: true,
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
    if (saved.start && !saved.pics) saved.pics = [saved.start]; // until 1.0.99: one picture only
    delete saved.start;
    S = { ...def, ...saved };
    if (words?.video === vid()) S.prompt = words.text; // another model: the same words go to it
    if (!info.caps?.batch || S.batch > info.caps.batch) S.batch = 1;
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

  // ---------- who makes them ----------
  const film = () => kind === "video";
  /** The maker of what the page shows now: the GPU when it has one of this kind, unless another was chosen; null = nobody. */
  function maker() {
    const target = window.Providers?.mediaTarget(film()) || "", here = gpu && gpu.video === film() ? { url: gpu.url } : null;
    return here && (!target || first === gpu.url) ? here : target ? { target, video: film() } : here;
  }
  /** Called at every news of the servers. True = the web page of the server has to be shown instead. */
  function onSnapshot(s, model, ready) {
    const was = gpu?.url;
    gpu = ready ? { url: s.activeUrl, model, video: model?.category === "video" } : null;
    if (gpu && gpu.url !== was) { first = gpu.url; setKind(gpu.video ? "video" : "image", true); } // it was started to be used
    return attach();
  }
  let open = false; // the page was looked at: before that nothing is asked to a provider
  function shown() { open = true; attach(); }
  function attach() {
    const to = open || !maker()?.target ? maker() : null, id = to?.target ? `${to.video ? "film" : "picture"}|${to.target}` : to?.url || "";
    if (id !== url) {
      detach();
      [src, url] = [to, id];
      if (to) {
        if (!to.target) curModel = gpu.model || curModel;
        mode = "checking";
        checkNative();
      }
    }
    paintHead();
    return !!to && !to.target && (mode === "web" || forceWeb) && mode !== "checking";
  }
  function setKind(k, quiet) {
    if (k === kind) return;
    kind = k;
    try { setChoice("studioKind", k); } catch (_) {}
    if (!quiet) attach();
  }

  const PIC = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="4"/><circle cx="9" cy="9" r="1.8"/><path d="M21 15l-4.5-4.5L5.5 21"/></svg>';
  const FILM = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="2.5" y="5" width="13" height="14" rx="3.5"/><path d="M15.5 11l6-3.5v9l-6-3.5"/></svg>';
  /** On top: pictures or films, and who makes them. */
  function paintHead() {
    const native = mode === "native" && !forceWeb, web = !byKey() && !!src;
    for (const b of el("mediaKind").children) { const on = b.dataset.kind === kind; b.classList.toggle("on", on); b.setAttribute("aria-pressed", String(on)); }
    const [name, where] = !src ? [film() ? "Chi fa i video?" : "Chi fa le immagini?", "scegli un modello"]
      : byKey() ? [Providers.makerName(film()).split(" · ")[0], mode === "checking" ? "guardo che cosa sa fare…" : Providers.makerName(film()).split(" · ").slice(1).join(" · ")]
      : [info?.name || gpu?.model?.label || "GPU Colab", mode === "checking" ? "collegamento al generatore…" : info ? `${info.gpu} ${Math.round((info.vram_mb || 0) / 1024)} GB` : "GPU Colab"];
    for (const [id, t, plain] of [["mediaName", name, !!src], ["mediaStatus", where, !!src && mode !== "checking"]]) { const x = el(id); if (x.textContent !== t) x.textContent = t; x.toggleAttribute("data-no-i18n", plain); }
    el("mediaActions").hidden = !web;
    el("btnMediaWeb").hidden = !(web && (mode === "native" || forceWeb));
    el("btnMediaWeb").textContent = forceWeb ? "Versione app" : "Versione web";
    el("imgStudio").hidden = !native;
    paintEmpty(!src || !!trouble || (byKey() && mode === "checking"));
  }
  /** Nobody makes them yet, or who should cannot: what can be done. */
  function paintEmpty(on) {
    const box = el("mediaEmpty");
    box.style.display = on ? "" : "none";
    if (!on) return;
    const n = window.Providers?.count() || 0, v = film();
    const tile = (act, name, small) => `<button type="button" class="pk-tile" data-do="${act}"><b>${name}</b><small>${small}</small></button>`;
    const html = src && !trouble ? '<div class="logo" data-logo aria-hidden="true"></div><p>Guardo che cosa sa fare questo modello…</p>'
      : trouble ? `<div class="logo" data-logo aria-hidden="true"></div><h2>Non riesco a usarlo</h2><p>${esc(trouble)}</p><div class="empty-actions">${tile("again", "Riprova", "guardo di nuovo")}${tile("pick", "Scegli un altro modello", v ? "per i video" : "per le immagini")}</div>`
      : `<div class="logo" data-logo aria-hidden="true"></div><h2>${v ? "Chi fa i video?" : "Chi fa le immagini?"}</h2><p>${v ? "Scegli un modello via internet, oppure accendine uno sulla tua GPU Colab." : "Scegli un modello via internet, oppure accendine uno sulla tua GPU Colab."}</p>
        <div class="empty-actions">${n ? tile("pick", "Scegli un modello", "dai tuoi provider API") : tile("add", "Aggiungi un provider", "ti serve solo la sua chiave")}${tile("server", "GPU Colab", "avvia un modello in Server")}</div>
        <button type="button" class="st-link" data-do="${n ? "add" : "hub"}">${n ? "Aggiungi un altro provider" : "Cerca un modello da scaricare"}</button>`;
    if (box.dataset.sig === html) return;
    box.dataset.sig = html;
    box.innerHTML = html;
    window.Pixel?.fill(box);
  }
  const pickMaker = () => Picker.open({ anchor: el("mediaMaker"), mode: kind, only: true });

  // ---------- attach / detach ----------
  function detach() {
    if (S?.prompt && info) words = { video: vid(), text: S.prompt };
    url = ""; src = null; info = null; mode = "off"; myJob = null; trouble = "";
    stopPolling();
    el("imgStudio").hidden = true;
  }

  async function checkNative() {
    const at = url;
    let tries = 0;
    if (byKey()) {
      trouble = "";
      try {
        const i = await api("info");
        if (at !== url) return;
        [info, mode] = [i, "native"];
      } catch (e) { if (at !== url) return; mode = "off"; trouble = errText(e); return paintHead(); }
    } else while (at === url) {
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
      paintHead();
      await refreshGallery();
      if (at !== url) return;
      await recoverMissedJobs();
      poll(true);
    }
    if (snap) renderSnapshot(snap);
  }

  async function recoverMissedJobs() {
    if (mode !== "native" || byKey()) return; // a provider's work ends in the gallery by itself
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
  const range01 = (id, spec) => { if (spec) { el(id).min = spec[0]; el(id).max = spec[1]; } };
  /** A row of choices: [[value, label, small line]…]; `get` says which is on. */
  function choices(id, list, get, set) {
    const box = el(id), sig = JSON.stringify(list);
    if (box.dataset.sig !== sig) {
      box.dataset.sig = sig; box.innerHTML = "";
      for (const [v, name, small] of list) {
        const b = document.createElement("button");
        b.type = "button"; b.dataset.v = v;
        const t = document.createElement("span"); t.textContent = name; b.appendChild(t);
        if (small) { const m = document.createElement("small"); m.textContent = small; b.appendChild(m); }
        b.addEventListener("click", () => { set(v); syncForm(); saveSettings(); SoundFX.click(); });
        box.appendChild(b);
      }
    }
    for (const b of box.children) { const on = b.dataset.v === String(get()); b.classList.toggle("on", on); b.setAttribute("aria-pressed", String(on)); }
  }
  function buildForm() {
    const c = info.caps;
    clampMode();
    buildSizes();
    el("stW").max = el("stH").max = info.max_side;
    el("stW").step = el("stH").step = info.size_step || 16;
    el("stCustomHint").textContent = `Multipli di ${info.size_step || 16}, da 256 a ${info.max_side} px.`;

    range01("stSteps", c.steps); range01("stCfg", c.cfg); range01("stShift", c.shift);
    el("stCfgName").textContent = c.cfg_name || "CFG";
    el("stSchedWrap").hidden = !c.scheduler;
    el("stSamplerWrap").hidden = !c.sampler;
    el("stSamplerWrap").parentElement.hidden = !c.scheduler && !c.sampler;
    el("stLoraWrap").hidden = !c.lora;
    el("stNegWrap").hidden = !c.negative;
    addTips(el("imgStudio"));

    el("stSeedWrap").hidden = c.seed === false;
    el("stAdvToggle").hidden = c.api && !c.negative && c.seed === false;
    if (el("stAdvToggle").hidden) el("stAdv").hidden = true;

    fillMenu("stSamplerMenu", info.samplers || [], SAMPLER_NAMES, () => S.sampler, (v) => { S.sampler = v; });
    fillMenu("stSchedMenu", info.schedulers || [], SCHED_NAMES, () => S.scheduler, (v) => { S.scheduler = v; });
    fillLoras();
    buildGuide();
    syncForm();
  }


  // ------------------------------------------------------------------ formats
  const IMG_ASPECTS = [["1:1", 1, 1], ["4:5", 4, 5], ["3:4", 3, 4], ["2:3", 2, 3], ["9:16", 9, 16], ["5:4", 5, 4], ["4:3", 4, 3], ["3:2", 3, 2], ["16:9", 16, 9], ["21:9", 21, 9]];
  const LIKE = "Come la foto"; // the shape of the picture you gave
  const LEVEL_NAMES = { low: "Bassa", medium: "Media", high: "Alta", xhigh: "Molto alta", max: "Massima", standard: "Normale", hd: "HD" };
  /** The lengths a model makes, when they are not all the ones in between. */
  const steps = () => { const l = info.caps.seconds_list; return l?.length && l[l.length - 1] - l[0] + 1 !== l.length ? l : null; };
  let sizeTable = []; // [{aspect, tier, w, h, native, over, slow}]
  function ratioName(w, h) {
    const r = w / h;
    let best = IMG_ASPECTS[0], d = 9;
    for (const a of IMG_ASPECTS) { const x = Math.abs(Math.log(r / (a[1] / a[2]))); if (x < d) { d = x; best = a; } }
    return d < 0.04 ? best[0] : `${w}:${h}`;
  }
  function allSizes() { // the server lists what the model makes by itself on this GPU ("16:9 · 720p" for videos)
    return (info.sizes || []).map((z) => {
      const m = String(z.label || "").match(/^(\d+:\d+)\s*·\s*(\S+)/);
      return { ...z, aspect: z.aspect || (m ? m[1] : ratioName(z.w, z.h)), tier: z.tier || (m ? { "1440p": "2K", "2160p": "4K" }[m[2]] || m[2] : `${Math.min(z.w, z.h)}`) };
    });
  }
  /** Sides of a picture shaped a:b with about px pixels, on the grid of the model (as media_caps.py does). */
  function fitted(a, b, px) {
    const st = info.size_step || 16, r = Math.max(0.25, Math.min(4, a / b)), w = Math.max(st, Math.round(Math.sqrt(px * r) / st) * st);
    return [w, Math.max(st, Math.round(w / r / st) * st)];
  }
  const likePhoto = () => !vid() && withPhoto() && S.like && S.mode !== "inpaint";
  /** What the model will really make: with "Come la foto", the pixels of the size chosen in the shape of the photo. */
  function madeSize() {
    const p = S.pics[0];
    if (!likePhoto() || !p?.w) return [S.w, S.h];
    return fitted(p.w, p.h, S.w * S.h);
  }
  /** After the enlargement: 4096 px a side at most (as media_caps.py does). */
  function finalSize(w, h, k) {
    const most = info.caps?.enlarge_side || 4096, f = Math.min(k, Math.max(w, h) * k > most ? most / Math.max(w, h) : k);
    return [Math.round(w * f / 2) * 2, Math.round(h * f / 2) * 2];
  }
  /** The largest size the model makes by itself here, in the shape everybody has in mind. */
  const biggest = () => sizeTable.filter((z) => z.aspect === (vid() ? "16:9" : "1:1")).reduce((a, z) => (z.w * z.h > a.w * a.h ? z : a), { w: 0, h: 0 });
  const kName = (w, h) => { const s = Math.max(w, h) >= 3800 ? "4K" : Math.sqrt(w * h) >= 1900 || Math.max(w, h) >= 2500 ? "2K" : ""; return s; };
  function buildSizes() {
    sizeTable = allSizes();
    const box = el("stAspects");
    box.innerHTML = "";
    const aspects = [LIKE, ...new Set(sizeTable.map((z) => z.aspect))];
    for (const an of aspects) {
      const [a, b] = an === LIKE ? [1, 1] : an.split(":").map(Number);
      const r = a / b;
      const iw = r >= 1 ? 18 : Math.round(18 * r), ih = r >= 1 ? Math.round(18 / r) : 18;
      const bt = document.createElement("button");
      bt.className = "st-aspect";
      bt.dataset.aspect = an;
      bt.setAttribute("role", "radio");
      bt.innerHTML = an === LIKE
        ? `<span class="st-asp-box"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="18" height="18" rx="3"/><path d="M21 15l-5-5L5 21"/></svg></span><span>Foto</span>`
        : `<span class="st-asp-box"><i style="width:${iw}px;height:${ih}px"></i></span><span>${an}</span>`;
      if (an === LIKE) bt.title = "Le stesse proporzioni della foto";
      bt.addEventListener("click", () => { if (an === LIKE) { S.like = true; S.custom = false; syncForm(); saveSettings(); SoundFX.click(); } else { S.like = false; pickSize(an, null); } });
      box.appendChild(bt);
    }
    el("stRatioCustom").hidden = (info.caps || {}).custom_size === false;
    el("stSwap").hidden = vid(); // the upright formats are in the row above
    // a video size of another GPU or model: the nearest one of this list
    if (vid() && sizeTable.length && !sizeTable.some((z) => z.w === S.w && z.h === S.h)) {
      const z = nearestSize(sizeTable.some((x) => x.aspect === ratioName(S.w, S.h)) ? ratioName(S.w, S.h) : "16:9", S.w * S.h);
      if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false; }
    }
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
    return exact ? exact.tier : S.tier || sizeTable.find((z) => z.native)?.tier || sizeTable[0]?.tier || "";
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
    const like = likePhoto();
    const exact = !S.custom && sizeTable.find((z) => z.w === S.w && z.h === S.h);
    const an = currentAspect();
    const shown = [...el("stAspects").children].filter((b) => { b.hidden = b.dataset.aspect === LIKE && (vid() || !withPhoto()); return !b.hidden; });
    // on the phone: rows of equal length (10 → 2 × 5, 6 → 1 × 6)
    el("stAspects").style.setProperty("--cols", String(shown.length <= 6 ? shown.length : Math.ceil(shown.length / 2)));
    for (const b of shown) {
      const on = like ? b.dataset.aspect === LIKE : !!exact && b.dataset.aspect === an;
      b.classList.toggle("on", on); b.setAttribute("aria-checked", String(on));
    }
    // sizes of the chosen aspect
    const tb = el("stTier");
    const of = like ? (exact ? an : "1:1") : exact ? an : sizeTable.some((x) => x.aspect === an) ? an : sizeTable[0]?.aspect;
    const tiers = sizeTable.filter((z) => z.aspect === of);
    tb.hidden = !!info.api && tiers.length < 2; // it makes them in one size
    const photo = S.pics[0];
    const label = (z) => { const [w, h] = like && photo?.w ? fitted(photo.w, photo.h, z.w * z.h) : [z.w, z.h]; return `${w}×${h}`; };
    const sig = tiers.map((z) => `${z.tier}${label(z)}`).join("|");
    if (tb.dataset.sig !== sig) {
      tb.dataset.sig = sig;
      tb.innerHTML = "";
      for (const z of tiers) {
        const b = document.createElement("button");
        b.dataset.tier = z.tier;
        b.innerHTML = `<span data-no-i18n>${z.tier}</span><small data-no-i18n>${label(z)}</small>`;
        b.addEventListener("click", () => pickSize(z.aspect, z.tier));
        tb.appendChild(b);
      }
    }
    tb.querySelectorAll("button").forEach((b) => { const on = !!exact && b.dataset.tier === exact.tier; b.classList.toggle("on", on); b.setAttribute("aria-pressed", String(on)); });
    el("stRatioCustom").classList.toggle("on", !exact && !like);
    el("stRatioCustom").hidden = (info.caps || {}).custom_size === false || like;
    const flipped = sizeTable.find((z) => z.w === S.h && z.h === S.w);
    el("stSwap").hidden = vid() || like || !!info.api; // the upright formats are in the row above
    el("stSwap").disabled = S.w === S.h || (vid() && !flipped);
    const box = el("stSizeInfo");
    box.textContent = "";
    const line = (text, cls) => { const x = document.createElement("span"); if (cls) x.className = cls; x.textContent = text; box.appendChild(x); };
    if (info.api) { // the provider decides the exact pixels
      if (!like) line(`circa ${S.w} × ${S.h} px${vid() && info.caps.seconds ? ` · ${+S.seconds} s` : ""}`);
      const cost = expected();
      if (cost) line(`Costa circa ${Makers.money(cost)}`, "st-max");
      return exact;
    }
    if (vid()) {
      const fps = S.fps, sec = +S.seconds || 4, time = estimate();
      line(`${S.w} × ${S.h} px · ${sec} s · ${sec * fps} fotogrammi${time ? ` · circa ${fmt(time)}` : ""}`);
      if (exact?.slow) line("Lento su questa GPU: prova prima più piccolo o più corto.", "st-slow");
    } else {
      const [w, h] = madeSize();
      line(`${w} × ${h} px · ${((w * h) / 1e6).toFixed(2).replace(".", ",")} MP`);
      if (info.made_px && w * h > info.made_px * 1.35) line("Più grande della misura per cui è nato: a volte ripete le cose. Meglio più piccolo e poi ingrandito.", "st-slow");
    }
    const top = biggest();
    if (top.w) {
      const big = info.caps.enlarge ? finalSize(top.w, top.h, 4) : [0, 0], name = kName(top.w, top.h);
      const size = `${top.w}×${top.h}${name ? ` (${name})` : ""}`;
      line(kName(...big) === "4K" && name !== "4K" ? `Da solo questo modello arriva a ${size} su questa GPU, ingrandito fino a 4K.` : `Da solo questo modello arriva a ${size} su questa GPU.`, "st-max");
    }
    return exact;
  }

  /** Dollars for what is asked now: from the price of the provider, else from what the last one like it cost. */
  function expected() {
    const n = vid() ? +S.seconds || 0 : +S.batch || 1, unit = Makers.price(info.price, currentTier());
    if (unit && n) return unit * n;
    const last = gallery.find((g) => g.cost > 0 && g.family === info.family && (g.opts?.tier || "") === (currentTier() || ""));
    return last ? (last.cost / (vid() ? last.opts?.seconds || n : 1)) * n : 0;
  }

  // How long it will take, from the last video made with this model on this GPU (pixels × seconds × steps)
  function estimate() {
    const last = gallery.find((g) => g.took > 5 && g.model === info.name && g.gpu === info.gpu && isVidName(g.name) && g.width && g.opts?.seconds);
    if (!last) return 0;
    const work = (w, h, s, f, st) => w * h * s * f * (info.caps?.steps ? st || 1 : 1), [bw, bh] = last.opts.base || [last.width, last.height];
    return last.took * work(S.w, S.h, +S.seconds || 4, S.fps, S.steps) / work(bw, bh, last.opts.seconds, last.opts.fps || info.caps.fps || 24, last.steps);
  }

  // ------------------------------------------------------------------ model guide
  const FAST = "È la versione rapida: pochi step bastano, di più non migliora.";
  const WORDS = "Scrivi frasi descrittive, anche lunghe: capisce bene i dettagli.";
  const GUIDE = {
    sd15: ["Stable Diffusion 1.5", ["Nato a 512 px: per più dettaglio usa Ingrandisci invece di alzare la misura.", "Prompt a parole chiave separate da virgole; il prompt negativo conta molto."]],
    sd20: ["Stable Diffusion 2", ["Nato a 768 px: per più dettaglio usa Ingrandisci."]],
    sdxl: ["SDXL / Pony / Illustrious", ["Nato a circa 1 megapixel (1024×1024, 1216×832…).", "Pony e Illustrious capiscono i tag in stile booru (1girl, masterpiece…); CFG tra 5 e 7."]],
    sdxl_vpred: ["SDXL v-prediction", ["CFG basso (3–5) e scheduler Normal o Simple: con valori alti i colori si bruciano."]],
    flux_dev: ["Flux.1 Dev", [WORDS, "La Guida (circa 3,5) dice quanto seguire il prompt: non serve un prompt negativo."]],
    kontext: ["Flux Kontext", ["Scrivi solo cosa cambiare: «metti un cappello rosso», «fallo di notte».", "Con due foto: le guarda insieme, una accanto all'altra."]],
    flux_schnell: ["Flux.1 Schnell", [FAST]],
    chroma: ["Chroma", ["Basato su Flux ma con CFG vero (3–5) e prompt negativo che funziona.", "Più step dei modelli Flux: 24–30 per i dettagli fini."]],
    chroma_radiance: ["Chroma Radiance", ["Lavora direttamente sui pixel: pelle e materiali molto naturali.", "Vuole circa 30 step."]],
    sd3: ["Stable Diffusion 3 / 3.5", ["Buono con il testo nelle immagini e con prompt lunghi.", "CFG tra 4 e 5,5."]],
    qwen_image: ["Qwen-Image", ["Ottimo per scritte e grafiche: metti il testo tra virgolette nel prompt.", "Nato a 1328×1328; capisce bene anche l'italiano."]],
    qwen_edit: ["Qwen-Image-Edit", ["Scrivi solo cosa cambiare, anche i testi: «cambia la scritta in \"APERTO\"».", "Con più foto chiamale per numero: «metti la giacca della foto 2 alla persona della foto 1»."]],
    qwen_image21: ["Qwen-Image 2.1", ["Ottimo per scritte e grafiche: metti il testo tra virgolette nel prompt.", "Fa da solo immagini 2K e sa anche modificare le tue foto."]],
    z_image: ["Z-Image", ["Da 0,5 a 4 megapixel in qualsiasi proporzione.", WORDS]],
    flux2_klein4b: ["Flux.2 Klein 4B", ["Crea e modifica: fino a 4 foto insieme, chiamale «foto 1», «foto 2»."]],
    flux2_klein9b: ["Flux.2 Klein 9B", ["Crea e modifica: fino a 4 foto insieme, chiamale «foto 1», «foto 2»."]],
    flux2_dev: ["Flux.2 Dev", [WORDS, "Fino a 4 megapixel; con più foto mantiene persone, oggetti e materiali."]],
    flux3: ["Flux.3 Klein", [WORDS, "Con più foto chiamale per numero: «la persona della foto 1»."]],
    krea2: ["Krea 2", [WORDS, "La versione Turbo lavora tra 1K e 2K, la Raw fino a 1K."]],
    ideogram46: ["Ideogram 4.6", ["Il migliore per scritte, manifesti e loghi: metti il testo tra virgolette.", "Nato a 2 megapixel; a 4 le scritte restano nitide."]],
    moss_image: ["MOSS-Image", ["Dà il meglio tra 1 e 2 megapixel: oltre, ingrandisci alla fine."]],
    minimax_h3_image: ["MiniMax H3 Image", ["Bastano 6 step. Sulle GPU grandi fa da solo immagini 4K (16 megapixel).", "Con più foto chiamale per numero: «la persona della foto 1»."]],
    anima: ["Anima", ["Fatto per anime e illustrazioni; le scritte lunghe non gli riescono bene."]],
    ernie_image: ["ERNIE-Image", [WORDS]],
    longcat_image: ["LongCat-Image", [WORDS]],
    lumina2: ["Lumina 2", ["Dà il meglio a 1024×1024, regge anche 1024×1536."]],
    diffusers_image: ["Diffusers", ["Impostazioni prese dal repository del modello: parti da quelle consigliate."]],
    wan22_5b: ["Wan 2.2 5B", ["Nato per il 720p: a formati più piccoli perde qualità.", "Descrivi soggetto, azione e movimento di camera in una o due frasi."]],
    wan_t2v: ["Wan Video (da testo)", ["480p è il formato più stabile; 5 secondi sono la sua misura.", "Descrivi soggetto, azione e movimento di camera in una o due frasi."]],
    wan_i2v: ["Wan Video (da immagine)", ["Nel prompt descrivi solo il movimento, non di nuovo la scena."]],
    ltxv: ["LTX-Video", ["Veloce; prompt lunghi e dettagliati danno i risultati migliori."]],
    ltx2: ["LTX-2 (video + audio)", ["Descrivi anche suoni, musica e parole: il video esce con l'audio.", "Prova l'idea a 540p, poi rifalla uguale più grande con lo stesso seed."]],
    minimax_h3: ["MiniMax H3 (video + audio)", ["Puoi scrivere dialoghi e rumori nel prompt: escono nell'audio.", "Il suo formato è 768p: più grande non aggiunge dettagli, meglio ingrandire alla fine."]],
    hunyuan_video: ["HunyuanVideo", ["Molto dettagliato ma lento: prova prima a 480p e pochi secondi."]],
    hunyuan_video15: ["HunyuanVideo 1.5", ["Molto dettagliato ma lento: prova prima a 480p e pochi secondi."]],
    diffusers_video: ["Diffusers (video)", ["Impostazioni prese dal repository del modello: parti da quelle consigliate."]],
  };
  const guideOf = () => {
    const only = !has("t2i") && has("edit"); // made only to edit
    const [name, tips] = GUIDE[only ? { flux_dev: "kontext", qwen_image: "qwen_edit" }[info.arch] || info.arch : info.arch] || [info.name, []];
    const fast = info.caps?.steps && info.caps.steps[2] <= 12 && !tips.includes(FAST) && !/^(minimax|ideogram)/.test(info.arch);
    return [name, fast ? [FAST, ...tips] : tips];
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
    const [name, tips] = guideOf();
    const q = qualitySteps();
    const c = info.caps || {};
    el("stGuide").hidden = !tips.length && !q;
    el("stGuideName").textContent = name;
    const sub = [];
    if (info.made_px && !vid()) sub.push(`nato a ${Math.round(Math.sqrt(info.made_px))}×${Math.round(Math.sqrt(info.made_px))}`);
    if (c.steps) sub.push(`${c.steps[2]} step`);
    if (c.cfg) sub.push(`${c.cfg_name || "CFG"} ${String(c.cfg[2]).replace(".", ",")}`);
    if (c.fps) sub.push(`${c.fps} fps`);
    if (c.sampler && c.sampler_default) sub.push(SAMPLER_NAMES[c.sampler_default] || c.sampler_default);
    el("stGuideSub").textContent = sub.length ? `consigliate: ${sub.join(" · ")}` : "";
    el("stGuideTips").innerHTML = tips.map((t) => `<li>${esc(t)}</li>`).join("");
    const qb = el("stQuality");
    qb.innerHTML = "";
    el("stQualityWrap").hidden = !q;
    for (const [name, n] of q || []) {
      const b = document.createElement("button");
      b.dataset.steps = n;
      b.innerHTML = `<span>${name}</span><small>${n} step</small>`;
      b.addEventListener("click", () => { S.steps = n; syncForm(); saveSettings(); SoundFX.click(); });
      qb.appendChild(b);
    }
  }
  function syncGuide() {
    el("stQuality").querySelectorAll("button").forEach((b) => { const on = +b.dataset.steps === +S.steps; b.classList.toggle("on", on); b.setAttribute("aria-pressed", String(on)); });
  }
  function resetRecommended() {
    const d = defaults();
    for (const k of ["steps", "cfg", "sampler", "scheduler", "shift", "denoise", "repaint", "negative", "seconds", "fps", "enlarge", "smooth", "like"]) S[k] = d[k];
    const z = sizeTable.find((x) => x.w === d.w && x.h === d.h) || nearestSize(vid() ? "16:9" : "1:1", d.w * d.h);
    if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false; } else { S.w = d.w; S.h = d.h; }
    syncForm(); saveSettings(); SoundFX.done?.();
    if (typeof notify === "function") notify("Impostazioni consigliate ripristinate per questo modello.", "ok", 2200);
  }

  function fillMenu(menuId, values, names, _get, set) {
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
    const c = info.caps, m = (clampMode(), S.mode);
    choices("stMode", modes().map((k) => [k, (MODES[k] || [k])[0]]), () => m, (v) => { S.mode = v; if (v !== "i2v") S.cont = null; });
    el("stMode").hidden = modes().length < 2;
    el("stModeHint").textContent = S.cont && m === "i2v" ? "Il nuovo video parte da dove finisce questo: descrivi cosa succede dopo." : (MODES[m] || ["", ""])[1];
    el("stPrompt").placeholder = vid()
      ? (c.audio ? "Scena, azione, movimento di camera, e anche suoni o parole (il video ha l'audio)… anche in italiano"
                 : "Cosa succede nel video: soggetto, azione, movimento di camera… anche in italiano")
      : m === "edit" ? (c.refs > 1 ? "Cosa cambiare: «metti la giacca della foto 2 alla persona della foto 1»… anche in italiano" : "Cosa cambiare nella foto: «fallo di notte», «togli la macchina»… anche in italiano")
      : m === "inpaint" ? "Cosa deve esserci nella zona colorata: «un gatto nero che dorme»… anche in italiano"
      : "Descrivi l'immagine: soggetto, luce, stile, inquadratura… (anche in italiano)";
    if (document.activeElement !== el("stPrompt")) el("stPrompt").value = S.prompt || "";
    if (document.activeElement !== el("stNeg")) el("stNeg").value = S.negative || "";
    renderPics();

    // size: the painted part keeps the photo as it is
    el("stSizeWrap").hidden = m === "inpaint" || (c.api && c.shape === false); // some make them in their own way only
    const exact = syncSizes();
    el("stCustom").hidden = !!exact || likePhoto() || c.custom_size === false;
    if (document.activeElement !== el("stW")) el("stW").value = S.w;
    if (document.activeElement !== el("stH")) el("stH").value = S.h;

    // out of the model: bigger, smoother
    const [w, h] = madeSize();
    const sizes = (c.enlarge || []).map((k) => [k, ...finalSize(w, h, k)]).filter(([k, a, b], i, l) => !i || a * b > l[i - 1][1] * l[i - 1][2] * 1.15);
    if (!sizes.some(([k]) => k === +S.enlarge)) S.enlarge = sizes.length > 1 && S.enlarge > 1 ? sizes[sizes.length - 1][0] : 1;
    el("stEnlargeWrap").hidden = m === "inpaint" || sizes.length < 2;
    choices("stEnlarge", sizes.map(([k, a, b]) => [k, k === 1 ? "No" : `${k}×${kName(a, b) ? ` · ${kName(a, b)}` : ""}`, k === 1 ? "" : `${a}×${b}`]), () => S.enlarge, (v) => { S.enlarge = +v; });

    // time
    el("stDurWrap").hidden = !c.seconds;
    if (c.seconds) {
      const paces = c.fps_choices || [c.fps || 24];
      if (!paces.includes(+S.fps)) S.fps = c.fps || paces[0];
      const [lo, hi, usual] = c.seconds_at?.[S.fps] || c.seconds, l = steps();
      S.seconds = Math.max(lo, Math.min(hi, +S.seconds || usual));
      if (l) { // only some lengths: the slider goes from one to the next
        S.seconds = l.reduce((a, n) => (Math.abs(n - S.seconds) < Math.abs(a - S.seconds) ? n : a));
        el("stDur").min = 0; el("stDur").max = l.length - 1; el("stDur").value = l.indexOf(S.seconds);
      } else { el("stDur").min = lo; el("stDur").max = hi; el("stDur").value = S.seconds; }
      el("stDur").setAttribute("aria-valuetext", `${S.seconds} s`);
      el("stDurV").textContent = `${S.seconds} s`;
      el("stDurHint").textContent = `fino a ${hi} s${c.audio ? " · con audio" : ""}`;
      el("stFpsWrap").hidden = paces.length < 2;
      choices("stFps", paces.map((f) => [f, String(f)]), () => S.fps, (v) => { S.fps = +v; });
      el("stSmoothWrap").hidden = !c.smooth;
      choices("stSmooth", (c.smooth || [1]).map((k) => [k, k === 1 ? "No" : `${S.fps * k} fps`]), () => S.smooth, (v) => { S.smooth = +v; });
    } else el("stFpsWrap").hidden = el("stSmoothWrap").hidden = true;

    // what only some providers let choose
    el("stAudioWrap").hidden = !c.audio_choice;
    choices("stAudio", [["1", "Sì"], ["0", "No"]], () => (S.audio === false ? "0" : "1"), (v) => { S.audio = v === "1"; });
    const levels = c.api ? c.quality || [] : [];
    el("stLevelWrap").hidden = levels.length < 2;
    if (!levels.includes(S.level)) S.level = "";
    choices("stLevel", [["", "Auto"], ...levels.map((l) => [l, LEVEL_NAMES[l] || l])], () => S.level, (v) => { S.level = v; });

    el("stBatchWrap").hidden = !(c.batch > 1);
    if (S.batch > (c.batch || 1)) S.batch = c.batch || 1;
    choices("stBatch", Array.from({ length: c.batch || 1 }, (_, i) => [i + 1, String(i + 1)]), () => S.batch, (v) => { S.batch = +v; });

    const out = (id, v, d = 1) => { el(id).value = v; const t = Number(v).toFixed(d).replace(".", ","); el(`${id}V`).textContent = t; el(id).setAttribute("aria-valuetext", t); };
    el("stStepsWrap").hidden = !c.steps; el("stCfgWrap").hidden = !c.cfg; el("stShiftWrap").hidden = !c.shift;
    if (c.steps) out("stSteps", S.steps, 0);
    if (c.cfg) out("stCfg", S.cfg, 1);
    if (c.shift) out("stShift", S.shift, 1);
    const force = m === "inpaint" ? c.repaint : m === "i2i" ? c.denoise : null;
    el("stDenoiseWrap").hidden = !force;
    if (force) { range01("stDenoise", force); out("stDenoise", m === "inpaint" ? S.repaint : S.denoise, 2); }
    out("stLoraStr", S.lora_strength, 2);
    el("stSamplerTxt").textContent = SAMPLER_NAMES[S.sampler] || S.sampler;
    el("stSchedTxt").textContent = SCHED_NAMES[S.scheduler] || S.scheduler;
    el("stSamplerMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === S.sampler));
    el("stSchedMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === S.scheduler));
    if (S.lora && !onVm(S.lora) && !savedLoras().some((e) => e.file === S.lora)) S.lora = "";
    el("stLoraTxt").textContent = S.lora ? S.lora.replace(/\.(safetensors|pt)$/i, "") : "Nessuno";
    el("stLoraMenu").querySelectorAll(".dd-item").forEach((i) => i.classList.toggle("selected", i.dataset.value === (S.lora || "")));
    el("stLoraStrWrap").hidden = !S.lora;
    if (document.activeElement !== el("stSeed")) el("stSeed").value = S.seed === "" || S.seed == null ? "" : S.seed;

    const bits = [];
    if (c.steps) bits.push(`${S.steps} step`);
    if (c.cfg) bits.push(`${c.cfg_name || "CFG"} ${String(S.cfg).replace(".", ",")}`);
    if (c.sampler && S.sampler !== c.sampler_default) bits.push(SAMPLER_NAMES[S.sampler] || S.sampler);
    if (S.lora) bits.push("LoRA");
    if (S.seed !== "" && S.seed != null) bits.push(`seed ${S.seed}`);
    el("stAdvSummary").textContent = bits.join(" · ");
    syncGuide();
  }

  // ---------- the pictures: one tile each ----------
  let aim = null; // the tile the next picture goes to (null = the first empty one)
  function slots() {
    const c = info.caps, m = S.mode;
    if (!withPhoto()) return [];
    if (m === "edit" && c.refs > 1) return Array.from({ length: Math.min(c.refs, S.pics.length + 1) }, (_, i) => ({ key: i, name: `Foto ${i + 1}`, it: S.pics[i], empty: i ? "Aggiungi una foto da usare insieme" : "La foto da cambiare" }));
    const first = m === "i2v" && S.cont ? { key: "cont", name: "Continua da qui", it: S.cont } : { key: 0, name: m === "i2v" ? "Inizio" : "Foto", it: S.pics[0], empty: m === "i2v" ? "Il primo fotogramma" : "Trascina qui la foto o sceglila" };
    return m === "i2v" && c.last_frame ? [first, { key: "end", name: "Fine", it: S.end, empty: "Come deve finire (se vuoi)" }] : [first];
  }
  function put(key, it) {
    if (key === "end") S.end = it;
    else if (key === "cont") S.cont = it;
    else if (it) S.pics[key] = it;
    else S.pics.splice(key, 1);
    if (key === 0) S.mask = null; // it was painted on another photo
  }
  function renderPics() {
    const list = slots(), box = el("stPics");
    el("stStart").hidden = !list.length;
    const painting = S.mode === "inpaint" && !!S.pics[0];
    el("stPaint").hidden = !painting;
    el("stPaint").textContent = S.mask ? "Ricolora la zona" : "Colora la zona";
    el("stJoinWrap").hidden = !(S.cont && S.mode === "i2v");
    choices("stJoin", [["1", "Unisci"], ["0", "Tieni separato"]], () => (S.join === false ? "0" : "1"), (v) => { S.join = v === "1"; });
    const sig = JSON.stringify([S.mode, painting && S.mask?.veil?.length, list.map((x) => [x.key, x.name, x.it?.name, x.it?.preview?.length])]);
    if (box.dataset.sig === sig) return;
    box.dataset.sig = sig; box.innerHTML = "";
    box.dataset.n = list.length;
    for (const x of list) {
      const t = document.createElement("div");
      t.className = `st-pic${x.it ? "" : " empty"}`; t.dataset.key = x.key;
      const pick = document.createElement("button");
      pick.type = "button"; pick.className = "st-pic-open"; pick.setAttribute("aria-label", x.it ? "Cambia immagine" : x.empty);
      if (x.it) {
        const im = document.createElement("img"); im.src = x.it.preview; im.alt = ""; pick.appendChild(im);
        if (painting && S.mask?.veil) { const v = document.createElement("img"); v.className = "st-veil"; v.src = S.mask.veil; v.alt = ""; pick.appendChild(v); }
      } else {
        pick.innerHTML = `<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>`;
        const e = document.createElement("span"); e.textContent = x.empty; pick.appendChild(e);
      }
      pick.addEventListener("click", () => { if (painting) return paintZone(); aim = x.key === "cont" ? null : x.key; el("stFile").click(); });
      t.appendChild(pick);
      if (x.it) {
        const n = document.createElement("span"); n.className = "st-pic-name"; n.textContent = x.name; t.appendChild(n);
        const off = document.createElement("button");
        off.type = "button"; off.className = "st-pic-x"; off.textContent = "×"; off.setAttribute("aria-label", "Togli");
        off.addEventListener("click", () => { put(x.key, null); saveSettings(); syncForm(); SoundFX.click(); });
        t.appendChild(off);
      }
      for (const [ev, on] of [["dragover", true], ["dragleave", false]]) t.addEventListener(ev, (e) => { e.preventDefault(); e.stopPropagation(); t.classList.toggle("drag", on); });
      t.addEventListener("drop", async (e) => {
        e.preventDefault(); e.stopPropagation(); t.classList.remove("drag");
        aim = x.key === "cont" ? null : x.key;
        for (const f of [...(e.dataTransfer?.files || [])].slice(0, 4)) await usePictureFile(f);
      });
      box.appendChild(t);
    }
  }

  const large = new Map(); // name on the GPU → the picture as it is, to paint on it
  async function usePicture(name, b64, url, from) {
    if (!info || !modes().some((m) => !/^t2/.test(m))) { notify("Questo modello genera solo da testo e non accetta immagini di partenza.", "warn"); return; }
    if (!withPhoto()) S.mode = modes().find((m) => !/^t2/.test(m));
    if (S.cont && aim === null) S.cont = null;
    const list = slots(), key = aim ?? (list.find((x) => !x.it && x.key !== "end") || list[0]).key;
    aim = null;
    renderPics();
    const tile = el("stPics").querySelector(`[data-key="${key}"]`), busy = document.createElement("div");
    busy.className = "st-busy"; busy.textContent = byKey() ? "La preparo…" : "La mando alla GPU…";
    tile?.appendChild(busy);
    try {
      const size = await sizeOf(url);
      // a service wants light photos: 2048 px are more than any of them looks at
      if (byKey() && (Math.max(...size) > 2048 || b64.length > 5e6)) { url = await shrinkDataUrl(url, 2048); b64 = url.split(",")[1]; }
      const r = await api("upload", { name, data_base64: b64 });
      large.set(r.name, url);
      if (large.size > 6) large.delete(large.keys().next().value);
      put(key, { name: r.name, preview: await shrinkDataUrl(url, 384), w: size[0], h: size[1], from });
      if (vid() && key === 0) matchAspect(size);
    } catch (e) {
      notify(`Immagine non caricata: ${errText(e)}`);
    } finally {
      busy.remove();
      saveSettings(); syncForm();
    }
  }
  const sizeOf = (src) => new Promise((ok, no) => { const im = new Image(); im.onload = () => ok([im.naturalWidth, im.naturalHeight]); im.onerror = () => no(new Error("il file non è un'immagine leggibile")); im.src = src; });
  async function paintZone() {
    const p = S.pics[0];
    if (!p) return;
    let url = large.get(p.name);
    if (!url && p.from) try { url = b64url(await invoke("media_local_read", { name: p.from, thumb: false }), mimeOf(p.from)); } catch (_) {}
    const got = await MaskEditor.open(url || p.preview, S.mask?.veil);
    if (!got) return;
    try {
      const r = await api("upload", { name: "mask.png", data_base64: got.mask.split(",")[1], mask: true });
      S.mask = { name: r.name, veil: got.veil };
    } catch (e) { notify(`Zona non salvata: ${errText(e)}`); }
    saveSettings(); syncForm();
  }

  // the video takes the shape of its first picture: nothing gets cropped away
  function matchAspect([w, h]) {
    const off = (an) => { const [a, b] = an.split(":").map(Number); return Math.abs(Math.log(w / h / (a / b))); };
    const an = [...new Set(sizeTable.map((z) => z.aspect))].sort((a, b) => off(a) - off(b))[0];
    const z = an && (sizeTable.find((x) => x.aspect === an && x.tier === currentTier()) || nearestSize(an, S.w * S.h));
    if (z) { S.w = z.w; S.h = z.h; S.tier = z.tier; S.custom = false; }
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

  async function usePictureFile(file) {
    if (!file || !/^image\/(png|jpeg|webp)$/.test(file.type)) { notify("Usa un'immagine PNG, JPG o WebP.", "warn"); return; }
    if (file.size > 40 * 1024 * 1024) { notify("Immagine troppo grande (massimo 40 MB).", "warn"); return; }
    const b64 = arrayBufferToBase64(await file.arrayBuffer());
    await usePicture(file.name, b64, b64url(b64, file.type));
  }

  async function usePictureOf(item) { // from the gallery
    try {
      const b64 = await invoke("media_local_read", { name: item.name, thumb: false });
      await usePicture(item.name, b64, b64url(b64, mimeOf(item.name)), item.name);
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
    const c = info.caps, m = S.mode, first = S.pics[0];
    if (withPhoto() && !first && !(S.cont && m === "i2v")) { notify(m === "i2v" ? "Scegli prima l'immagine di partenza." : "Scegli prima la foto.", "warn"); return; }
    if (m === "inpaint" && !S.mask) { notify("Colora prima la zona da cambiare.", "warn"); return paintZone(); }
    if (S.lora && c.lora && !onVm(S.lora) && !(await ensureLora(S.lora))) return;
    await send(request());
  }

  function request() {
    const c = info.caps, m = S.mode, first = S.pics[0];
    const body = {
      mode: m, prompt: S.prompt, negative: c.negative ? S.negative || "" : "", width: S.w, height: S.h,
      seed: S.seed === "" || S.seed == null ? -1 : Number(S.seed), lora: c.lora ? S.lora || "" : "", lora_strength: S.lora_strength,
    };
    if (c.steps) body.steps = S.steps;
    if (c.cfg) body.cfg = S.cfg;
    if (c.sampler) body.sampler = S.sampler;
    if (c.scheduler) body.scheduler = S.scheduler;
    if (c.shift) body.shift = S.shift;
    if (S.enlarge > 1 && m !== "inpaint") body.enlarge = S.enlarge;
    if (first && withPhoto()) body.image = first.name;
    if (info.api) { // in the words of the provider: a shape and a size by name
      if (!likePhoto()) { body.aspect = c.shape ? currentAspect() : ""; }
      body.tier = currentTier();
      if (S.level) body.quality = S.level;
      if (c.audio_choice) body.audio = S.audio !== false;
      if (!c.seconds && vid()) { delete body.seconds; }
    }
    if (vid()) {
      if (c.seconds) body.seconds = S.seconds;
      body.fps = S.fps;
      if (S.smooth > 1) body.smooth = S.smooth;
      if (m === "i2v" && S.end && c.last_frame) body.last_image = S.end.name;
      if (m === "i2v" && S.cont) { body.continue_from = S.cont.name; body.join = S.join !== false; }
    } else {
      body.batch = S.batch;
      if (likePhoto()) body.like_photo = true;
      if (m === "edit") body.images = S.pics.slice(0, c.refs || 1).map((p) => p.name);
      if (m === "i2i") body.denoise = S.denoise;
      if (m === "inpaint") { body.denoise = S.repaint; body.mask = S.mask.name; }
    }
    return body;
  }

  /** A service refused the photos because they are heavy: half as big, and asked again. */
  async function lighter() {
    const all = [...S.pics, S.end].filter(Boolean);
    if (!all.length || all.some((p) => p.light || !large.get(p.name))) return false;
    for (const p of all) {
      const u = await shrinkDataUrl(large.get(p.name), 1024), r = await api("upload", { name: "photo.jpg", data_base64: u.split(",")[1] });
      large.set(r.name, u); p.name = r.name; p.light = true;
    }
    saveSettings();
    return send(request());
  }

  /** Another GPU has none of the pictures: the ones of the gallery go up again by themselves. */
  async function sendAgain() {
    const all = [...(S.cont ? [S.cont] : S.pics), S.end].filter(Boolean);
    if (S.mode === "inpaint" || !all.length || all.some((p) => !p.from)) return false;
    for (const p of all) p.name = await toGpu(p.from);
    saveSettings();
    return true;
  }
  /** A file of the gallery up to the GPU → its name there. */
  async function toGpu(name) {
    const b64 = await invoke("media_local_read", { name, thumb: false });
    return (await api("upload", { name, data_base64: b64 })).name;
  }

  async function send(body, path = "generate", again = false) {
    busyStart = true;
    el("stGo").classList.add("busy");
    try {
      const r = await api(path, body);
      myJob = r.job_id;
      SoundFX.send();
      renderProgress({ running: true, info: { state: "busy", title: "Invio richiesta…", pct: 1, phase: "queue" } });
      poll(true);
      return true;
    } catch (e) {
      const t = errText(e);
      if (/già una generazione/.test(t)) {
        notify("C'è già una generazione in corso: la seguo.", "info");
        poll(true);
      } else if (path === "generate" && /immagine di partenza|sulla GPU: sceglil|Colora prima/.test(t)) {
        if (!again && await sendAgain().catch(() => false)) return await send(request(), path, true);
        S.pics = []; S.end = S.cont = S.mask = null; saveSettings(); syncForm();
        notify("Le immagini non sono più sulla GPU (è una macchina nuova): sceglile di nuovo.", "warn");
      } else if (path === "generate") {
        notify(t);
      } else throw e;
      return false;
    } finally {
      busyStart = false;
      el("stGo").classList.remove("busy");
    }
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
    if (byKey() && p.job_id === myJob && p.info?.state === "error" && /troppo grandi/.test(p.info.title) && await lighter().catch(() => false)) return;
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
    // a provider's work is in the gallery already: only its small picture is missing
    if (byKey()) for (const it of items) { markHandled(it.name); saved.push(it.name); await makeThumb(it.name).catch(() => {}); }
    else for (const it of items) {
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
    if (saved.length && (show || !lastShown.length)) {
      showResults(saved);
      // one column: what was made is under the form
      if (show && el("stProg").offsetLeft === document.querySelector(".studio-form").offsetLeft && !document.hidden) el("stProg").scrollIntoView({ block: "start", behavior: "smooth" });
    }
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
    // "Rifinitura" only when the work has it
    if (i.phase === "finish") card.dataset.finish = "1"; else if (!running || i.phase === "queue") delete card.dataset.finish;
    const phases = byKey() ? [["queue", "Richiesta"], ["sample", "Generazione"], ["save", "Salvataggio"]] : PHASES.filter(([k]) => k !== "finish" || card.dataset.finish || (running && (S?.enlarge > 1 || S?.smooth > 1)));
    el("stGo").hidden = running;
    el("stStop").hidden = !running;
    el("stStop").textContent = running && i.pct > 0 ? `Ferma · ${Math.round(i.pct)}%` : "Ferma"; // on the phone the bar is further down
    el("stProgTitle").textContent = st === "idle" ? "Pronto · scrivi un prompt e premi Genera" : (i.title || "");
    el("stProgPct").textContent = running || st === "done" ? `${Math.round(i.pct || 0)}%` : "";
    el("stBarFill").style.width = `${running || st === "done" ? Math.max(2, i.pct || 0) : 0}%`;
    const cur = phases.findIndex(([k]) => k === i.phase);
    el("stPhases").innerHTML = running || st === "done"
      ? phases.map(([k, l], n) => `<span class="${st === "done" || (cur >= 0 && n < cur) ? "done" : n === cur ? "cur" : ""}">${l}</span>`).join("")
      : "";
    const meta = [];
    if (i.elapsed != null && st !== "idle") meta.push(`Tempo ${fmt(i.elapsed)}`);
    if (i.detail) meta.push(i.detail);
    const cost = st === "done" ? (p.items || []).reduce((a, x) => a + (+x.cost || 0), 0) : 0;
    if (cost) meta.push(`costo ${Makers.money(cost)}`);
    if (i.eta != null && running) meta.push(`circa ${fmt(i.eta)} rimanenti`);
    el("stProgMeta").textContent = meta.join(" · ");
  }

  // ---------- results / gallery ----------
  async function thumbUrl(name) {
    if (thumbs.has(name)) return thumbs.get(name);
    const b64 = await invoke("media_local_read", { name, thumb: true }).catch((e) => { if (!isVidName(name)) throw e; return ""; });
    const u = b64 ? b64url(b64, "image/jpeg") : await makeThumb(name);
    thumbs.set(name, u);
    return u;
  }
  /** The small picture of a file that has none: the first moment of a film, or the picture itself but light. */
  const making = new Map();
  function makeThumb(name) {
    if (!making.has(name)) making.set(name, (async () => {
      const full = mediaUrl(name, await invoke("media_local_read", { name, thumb: false }));
      let u;
      try { u = isVidName(name) ? await firstFrame(full) : await shrinkDataUrl(full, 512); } finally { dropUrl(full); }
      if (!/^data:image\/jpeg/.test(u)) throw new Error("anteprima non riuscita");
      await invoke("studio_thumb", { name, dataBase64: u.split(",")[1] }).catch(() => {});
      thumbs.set(name, u);
      return u;
    })().finally(() => making.delete(name)));
    return making.get(name);
  }
  function firstFrame(u) {
    return new Promise((ok, no) => {
      const v = document.createElement("video"), end = setTimeout(() => no(new Error("il video non si apre")), 12000);
      v.muted = true; v.playsInline = true; v.preload = "auto";
      v.onerror = () => { clearTimeout(end); no(new Error("il video non si apre")); };
      v.onloadeddata = () => { v.currentTime = Math.min(0.1, (v.duration || 1) / 2); };
      v.onseeked = () => {
        clearTimeout(end);
        const k = Math.min(1, 512 / Math.max(v.videoWidth, v.videoHeight)), cv = document.createElement("canvas");
        cv.width = Math.round(v.videoWidth * k); cv.height = Math.round(v.videoHeight * k);
        cv.getContext("2d").drawImage(v, 0, 0, cv.width, cv.height);
        ok(cv.toDataURL("image/jpeg", 0.85));
      };
      v.src = u;
    });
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
    if (it.length || o.seconds) tech.push(`${String(it.length || o.seconds).replace(".", ",")} s`);
    if (it.fps) tech.push(`${Math.round(it.fps)} fps`);
    if (o.mode && MODES[o.mode] && !/^t2/.test(o.mode)) tech.push(MODES[o.mode][0]);
    if (o.enlarge > 1) tech.push(`ingrandita ${o.enlarge}×`);
    if (it.seed != null) tech.push(`seed ${it.seed}`);
    if (it.steps > 1) tech.push(`${it.steps} step`);
    if (it.cfg > 1) tech.push(`CFG ${it.cfg}`);
    if (o.sampler) tech.push(SAMPLER_NAMES[o.sampler] || o.sampler);
    if (o.lora) tech.push(`LoRA ${o.lora}`);
    if (o.batch > 1) tech.push(`immagine ${(it.batch_index || 0) + 1} di ${o.batch}`);
    if (it.model) tech.push(it.api ? `${it.model} (${it.gpu})` : it.model);
    if (it.cost > 0) tech.push(`costo ${Makers.money(it.cost)}`);
    rows.push(esc(tech.join(" · ")));
    el("stViewerInfo").innerHTML = rows.join("<br>");
    const here = mode === "native" && !!info, c = info?.caps || {}, show = (id, on) => { el(id).hidden = !on; };
    show("stVSizes", false);
    show("stVReuse", here && !!it.prompt); show("stVVariant", here && !!it.prompt && it.family === info.family);
    show("stVEdit", here && !isV && has("edit")); show("stVPaint", here && !isV && has("inpaint"));
    show("stVStart", here && !isV && (has("i2v") || has("i2i")));
    show("stVCont", here && isV && c.continue); show("stVBigger", here && (c.enlarge || c.smooth));
    show("stVTools", [...el("stVTools").children].some((b) => !b.hidden));
    el("stVChat").hidden = isV; // the chat takes pictures as attachments
    el("stVShare").hidden = !(window.AndroidFileBridge && typeof window.AndroidFileBridge.shareFile === "function");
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
    const o = it.opts || {}, [w, h] = o.base || [it.width, it.height]; // the size the model made, before the enlargement
    S.prompt = it.prompt || "";
    S.negative = it.neg || "";
    if (it.family === info.family) {
      if (w && h && !sizeTable.some((z) => z.w === w && z.h === h) && vid()) matchAspect([w, h]);
      else if (w && h) { S.w = w; S.h = h; S.like = false; S.custom = !sizeTable.some((z) => z.w === w && z.h === h); }
      if (it.steps) S.steps = it.steps;
      if (it.cfg != null) S.cfg = it.cfg;
      for (const k of ["sampler", "scheduler", "shift", "lora_strength", "seconds", "fps"]) if (o[k] != null) S[k] = o[k];
      if (o.denoise != null) S[o.mode === "inpaint" ? "repaint" : "denoise"] = o.denoise;
      S.lora = o.lora || "";
      S.batch = o.batch || 1; S.enlarge = o.enlarge || 1; S.smooth = o.smooth || 1;
      if (o.mode && /^t2/.test(o.mode) && has(o.mode)) S.mode = o.mode;
    }
    S.seed = randomSeed ? "" : (it.seed ?? "");
    saveSettings();
    syncForm();
  }

  /** The file open in the viewer becomes the photo to work on, in the way chosen. */
  async function workOn(way) {
    const it = viewing;
    if (!it) return;
    closeViewer();
    S.mode = way; S.cont = null; S.pics = []; S.mask = null; aim = 0;
    syncForm();
    await usePictureOf(it);
    if (way === "inpaint") await paintZone(); else el("stPrompt").focus();
  }
  async function goOn() { // a clip that starts where this one ends
    const it = viewing;
    if (!it) return;
    closeViewer();
    notify("Mando il video alla GPU…", "info", 2500);
    try {
      S.cont = { name: await toGpu(it.name), from: it.name, preview: thumbs.get(it.name) || await thumbUrl(it.name) };
      S.mode = "i2v"; S.end = null; S.enlarge = S.smooth = 1;
      matchAspect(it.opts?.base || [it.width || 16, it.height || 9]);
      if (it.family === info.family) S.prompt = it.prompt || S.prompt;
      saveSettings(); syncForm(); el("stPrompt").focus();
    } catch (e) { notify(`Video non caricato: ${errText(e)}`); }
  }
  /** Bigger or smoother, from the file as it is. */
  function showSizes() {
    const it = viewing, c = info.caps, box = el("stVSizes"), isV = isVidName(it.name);
    box.innerHTML = "";
    const add = (name, small, ask) => {
      const b = document.createElement("button"); b.className = "btn-chip";
      const t = document.createElement("span"); t.textContent = name; b.appendChild(t);
      if (small) { const x = document.createElement("small"); x.textContent = small; b.appendChild(x); }
      b.addEventListener("click", () => ask ? finishFile(it, ask) : (box.hidden = true, el("stVTools").hidden = false));
      box.appendChild(b);
    };
    let last = it.width * it.height;
    for (const k of (c.enlarge || []).filter((x) => x > 1)) {
      const [w, h] = finalSize(it.width, it.height, k);
      if (w * h > last * 1.15) add(`${k}×${kName(w, h) ? ` · ${kName(w, h)}` : ""}`, `${w}×${h}`, { enlarge: k });
      last = Math.max(last, w * h);
    }
    if (isV && c.smooth && (it.fps || 24) <= 60) add("Più fluido", `${Math.round((it.fps || it.opts?.fps || 24) * 2)} fps`, { smooth: 2 });
    if (!box.children.length) return notify("È già alla misura più grande (4K).", "info");
    add("Indietro");
    el("stVTools").hidden = true; box.hidden = false;
  }
  async function finishFile(it, what) {
    closeViewer();
    const meta = { prompt: it.prompt, neg: it.neg, seed: it.seed, cfg: it.cfg, steps: it.steps, family: it.family };
    try {
      try { await send({ name: it.name, ...what, meta }, "finish"); } catch (e) {
        if (!/sulla GPU/.test(errText(e))) throw e;
        notify("Mando il file alla GPU…", "info", 2500);
        await send({ name: await toGpu(it.name), ...what, meta }, "finish");
      }
      el("stProg").scrollIntoView({ block: "center", behavior: "smooth" });
    } catch (e) { notify(errText(e)); }
  }

  // ---------- setting help ("?" next to each label: hover on desktop, tap on the phone) ----------
  const num = (v) => String(v).replace(".", ",");
  function tipText(key) {
    const c = info?.caps || {};
    const rec = (t) => `<br><b>Consigliato:</b> ${t}`;
    const top = biggest();
    const T = {
      prompt: (vid()
        ? (c.audio ? "Descrivi la scena e soprattutto l'azione: chi fa cosa, come si muove la camera, e anche i suoni o le parole: l'audio viene generato insieme al video." : "Descrivi la scena e soprattutto l'azione: chi fa cosa, come si muove la camera.")
        : S.mode === "edit" ? (c.refs > 1 ? "Scrivi solo cosa cambiare: il modello guarda le foto e lascia stare il resto. Chiamale per numero: «foto 1», «foto 2»." : "Scrivi solo cosa cambiare: il modello guarda la foto e lascia stare il resto.")
        : S.mode === "inpaint" ? "Scrivi cosa deve esserci nella zona colorata, non cosa togliere."
        : "Descrivi soggetto, ambiente, luce, stile e inquadratura.")
        + "<br>Puoi scrivere in italiano: viene tradotto in inglese prima dell'invio." + rec("frasi concrete e visive, 1–3 righe."),
      quality: "Sceglie gli step in base a quelli consigliati per questo modello: <b>Veloce</b> per provare le idee, <b>Bilanciata</b> per l'uso normale, <b>Qualità</b> per il risultato finale (circa il doppio del tempo).",
      format: info?.api ? "Prima le proporzioni, poi la misura: ci sono solo quelle che questo modello accetta. Più grande vuol dire più dettaglio, ma di solito costa di più." + (withPhoto() && !vid() ? "<br>«Foto» tiene le proporzioni della tua immagine." : "")
        : "Prima le proporzioni, poi la misura. Ci sono solo quelle che questo modello sa fare da solo su questa GPU: più grande vuol dire più dettaglio, ma anche più tempo." + (withPhoto() && !vid() ? "<br>«Foto» tiene le proporzioni della tua immagine." : "") + rec(c.default_size ? `${c.default_size[0]}×${c.default_size[1]}, al massimo ${top.w}×${top.h}` : ""),
      enlarge: "Alla fine il risultato viene ingrandito con Real-ESRGAN, che ricostruisce i dettagli fini invece di sfocare. Funziona con ogni modello, fino a 4K." + rec(vid() ? "No per provare, 2× per il video finale." : "No per provare, 2× o 4× per stampare."),
      seconds: "Lunghezza del video. Il tempo di generazione cresce più o meno in proporzione." + rec(c.seconds ? `${c.seconds[2]} s` : "5 s"),
      fps: "Quanti fotogrammi al secondo fa il modello: 24 è il passo del cinema, 48 e 50 danno movimenti molto fluidi ma il doppio del lavoro." + rec(String(c.fps || 24)),
      smooth: "Alla fine aggiunge un fotogramma tra uno e l'altro (RIFE): movimento più fluido senza rifare il video. Costa pochi secondi." + rec("2× se il video va a scatti."),
      join: "«Unisci»: alla fine hai un video solo, con quello di prima e la continuazione. «Tieni separato»: solo la parte nuova." + rec("Unisci"),
      audio: "Il video esce con i suoni e le parole che descrivi. Senza audio di solito costa meno.",
      level: "Quanto lavora il modello: più qualità vuol dire più tempo e più spesa. «Auto» lascia scegliere a lui.",
      batch: info?.api ? "Quante immagini generare in una volta. Ognuna si paga." : "Quante immagini generare in una volta, con seed diversi: utile per scegliere la migliore. Il tempo cresce quasi in proporzione." + rec("1 per provare, 2–4 per scegliere."),
      negative: "Cose da evitare nel risultato (es. sfocato, deformato, testo)." + rec("lascia il testo predefinito."),
      steps: "Quante volte il modello ripassa il risultato. Più step = più dettaglio e pulizia, ma più tempo; oltre un certo punto non migliora."
        + rec(c.steps ? `${c.steps[2]}` : "il valore predefinito"),
      cfg: "Quanto seguire il prompt alla lettera. Basso = più libero e naturale, alto = più fedele ma con colori saturi e artefatti." + rec(c.cfg ? num(c.cfg[2]) : "1"),
      denoise: S.mode === "inpaint"
        ? "Quanto rifare la zona colorata: 1 = da zero, meno = resta qualcosa di quello che c'era." + rec(c.repaint ? num(c.repaint[2]) : "1")
        : "Quanto cambiare l'immagine di partenza: 0,3 = ritocchi leggeri, 0,65 = cambia molto mantenendo la composizione, 1 = quasi ignora l'originale." + rec(c.denoise ? num(c.denoise[2]) : "0,65"),
      sampler: "L'algoritmo che toglie il rumore a ogni step. <b>Euler</b> è stabile e prevedibile; <b>DPM++ 2M</b> dà più dettaglio con 20+ step; le versioni <b>SDE/Ancestral</b> sono più varie ma meno ripetibili." + rec(SAMPLER_NAMES[c.sampler_default] || c.sampler_default || "Euler"),
      scheduler: "Come vengono distribuiti gli step tra forme grandi e dettagli fini." + rec(SCHED_NAMES[c.scheduler_default] || c.scheduler_default || "il valore predefinito"),
      shift: "Sposta il lavoro del modello: valori alti curano di più composizione e forme, valori bassi i dettagli fini e la texture." + rec(c.shift ? num(c.shift[2]) : "1"),
      seed: "Il numero che decide la casualità. Stesso seed + stesse impostazioni = stesso risultato. Vuoto = casuale. Usa <b>Ultimo</b> per ritoccare il prompt mantenendo la stessa composizione." + rec("casuale; fissalo quando trovi un risultato che ti piace."),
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
    for (const b of el("mediaKind").children) b.addEventListener("click", () => { SoundFX.click(); setKind(b.dataset.kind); });
    el("mediaMaker").addEventListener("click", pickMaker);
    el("mediaEmpty").addEventListener("click", (e) => {
      const act = e.target.closest("[data-do]")?.dataset.do;
      if (!act) return;
      SoundFX.click();
      if (act === "pick") pickMaker();
      else if (act === "add") Providers.openSheet();
      else if (act === "again") { url = ""; attach(); }
      else switchToTab(act);
    });
    window.addEventListener("maker-chosen", (e) => { first = e.detail.target ? "" : gpu?.url || ""; if (e.detail.video !== film()) setKind(e.detail.video ? "video" : "image", true); attach(); });
    window.addEventListener("makers-changed", () => { if (mode !== "off" || !src) paintHead(); });
    el("btnMediaWeb").addEventListener("click", () => {
      forceWeb = !forceWeb;
      SoundFX.click();
      if (forceWeb) { loadedMediaUrl = ""; } else { el("mediaFrame").src = "about:blank"; loadedMediaUrl = ""; }
      if (snap) renderSnapshot(snap);
    });
    el("stPrompt").addEventListener("input", () => { S.prompt = el("stPrompt").value; saveSettings(); });
    el("stNeg").addEventListener("input", () => { S.negative = el("stNeg").value; saveSettings(); });
    el("stPrompt").addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); generate(); } });
    const dim = (id, key) => el(id).addEventListener("change", () => {
      const st = info?.size_step || 16;
      let v = Math.round((parseInt(el(id).value, 10) || 1024) / st) * st;
      v = Math.max(256, Math.min(info?.max_side || 2048, v));
      S[key] = v; S.custom = true; S.like = false;
      const most = info?.max_px || 0; // the other side makes room: what counts is how many pixels there are
      if (most && S.w * S.h > most) { const o = key === "w" ? "h" : "w"; S[o] = Math.max(256, Math.floor(most / v / st) * st); }
      saveSettings(); syncForm();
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
    range("stCfg", "cfg"); range("stShift", "shift"); range("stLoraStr", "lora_strength");
    range("stDur", "seconds", (v) => { const n = parseInt(v, 10); return steps()?.[n] ?? n; });
    el("stDenoise").addEventListener("input", () => { S[S.mode === "inpaint" ? "repaint" : "denoise"] = parseFloat(el("stDenoise").value); syncForm(); saveSettings(); });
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
      const keep = { prompt: S.prompt, negative: S.negative, pics: S.pics, end: S.end, cont: S.cont, mask: S.mask, mode: S.mode };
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
    el("stPickFile").addEventListener("click", () => { aim = null; el("stFile").click(); });
    el("stPaint").addEventListener("click", paintZone);
    el("stFile").addEventListener("change", async () => {
      const f = el("stFile").files?.[0];
      el("stFile").value = "";
      if (f) await usePictureFile(f); else aim = null;
    });
    el("stPickGallery").addEventListener("click", () => {
      aim = null;
      const pics = gallery.filter((g) => !isVidName(g.name));
      if (!pics.length) { notify("Non ci sono immagini in galleria: generane una o sceglila dal dispositivo.", "info"); return; }
      renderGrid(el("stPickerGrid"), pics, async (it) => { el("stPicker").hidden = true; await usePictureOf(it); });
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
    el("stVStart").addEventListener("click", () => workOn(has("i2v") ? "i2v" : "i2i"));
    el("stVEdit").addEventListener("click", () => workOn("edit"));
    el("stVPaint").addEventListener("click", () => workOn("inpaint"));
    el("stVCont").addEventListener("click", goOn);
    el("stVBigger").addEventListener("click", showSizes);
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
  /** What is being made with a key, for who keeps the app awake. */
  const busy = () => (byKey() && el("stGo").hidden ? (vid() ? "Creo un video" : "Creo le immagini") : "");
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
  return { onSnapshot, shown, reload, busy, reloadLoras, openViewer: openByName, refreshGallery, thumbUrl };
})();
