// Chat models from API providers (OpenRouter, DeepSeek, Groq, Mistral, OpenAI, any OpenAI-compatible server):
// a model picker on the chat header and a sheet to add providers. The keys stay in Rust (providers.rs).
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (t) => String(t ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const PRESETS = [
    { name: "OpenRouter", base: "https://openrouter.ai/api/v1", note: "centinaia di modelli, anche gratis" },
    { name: "Google AI Studio", base: "https://generativelanguage.googleapis.com/v1beta/openai", note: "Gemini, chiave gratis su aistudio.google.com" },
    { name: "DeepSeek", base: "https://api.deepseek.com", note: "DeepSeek V3 / R1" },
    { name: "Groq", base: "https://api.groq.com/openai/v1", note: "velocissimo" },
    { name: "Mistral", base: "https://api.mistral.ai/v1", note: "modelli Mistral" },
    { name: "OpenAI", base: "https://api.openai.com/v1", note: "GPT" },
    { name: "Personalizzato", base: "", note: "qualsiasi server compatibile OpenAI" },
  ];
  let data = { providers: [], target: "" };
  let editing = null; // provider id being edited ("" = new)
  let filter = "";

  function setTarget() {
    const [pid, ...rest] = String(data.target || "").split("|");
    const model = rest.join("|");
    const p = data.providers.find((x) => x.id === pid);
    // context window: from the provider's model list, else the size typed for the provider, else unknown (0)
    const ctx = p && model ? (+(p.ctx || {})[model] || +p.ctxManual || 0) : 0;
    window.apiTarget = p && model ? { pid, model, provider: p.name, ctx, ctxFromList: !!+(p.ctx || {})[model], think: p.think?.[model], isImage: (p.img || []).includes(model) } : null;
    if (typeof updateContextMeter === "function") updateContextMeter();
    if (typeof snap !== "undefined" && snap && typeof renderSnapshot === "function") renderSnapshot(snap);
    else if (typeof updateSendButton === "function") updateSendButton();
  }
  async function load() {
    try { data = (await invoke("providers_get")) || data; } catch (_) {}
    setTarget();
    freshen();
  }
  // Lists saved by an older version lack what the app reads today (context windows, reasoning levels), and
  // providers change their models: the one in use is read again in the background, once a day.
  let freshened = false;
  async function freshen() {
    const p = data.providers.find((x) => x.id === window.apiTarget?.pid);
    const last = +localStorage.getItem(`modelsRead:${p?.id}`) || 0;
    if (!p || freshened || (p.think && Date.now() - last < 864e5)) return;
    freshened = true;
    try {
      await invoke("providers_models", { id: p.id, quiet: true });
      localStorage.setItem(`modelsRead:${p.id}`, String(Date.now()));
      data = (await invoke("providers_get")) || data;
      setTarget();
    } catch (_) {}
  }
  async function choose(target) {
    try { data = await invoke("providers_set_target", { target }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    if (typeof scheduleSync === "function") scheduleSync(800);
    closePop();
    notify(target ? `Chat con ${window.apiTarget?.model} (${window.apiTarget?.provider})` : "Chat con il modello sulla GPU Colab", "ok", 2500);
  }

  // ------------------------------------------------------------------ model picker (drop popover)
  // Each provider (= each API key) is its own fold, named with the key's last characters; inside, the models
  // are grouped by who makes them (Google, OpenAI, Meta…). The search looks through all of them.
  const MAKERS = [
    [/^(google|gemini|gemma)/i, "Google"], [/^(openai|gpt|o\d|chatgpt|text-embedding|whisper|dall-e)/i, "OpenAI"],
    [/^(anthropic|claude)/i, "Anthropic"], [/^(meta|llama)/i, "Meta"], [/^(mistral|codestral|pixtral|ministral|magistral|devstral|open-mistral)/i, "Mistral"],
    [/^deepseek/i, "DeepSeek"], [/^(qwen|alibaba)/i, "Qwen"], [/^(x-ai|xai|grok)/i, "xAI"], [/^(microsoft|phi)/i, "Microsoft"],
    [/^(nvidia|nemotron)/i, "NVIDIA"], [/^(cohere|command)/i, "Cohere"], [/^(moonshot|kimi)/i, "Moonshot"], [/^(z-ai|zhipu|glm)/i, "Zhipu"],
    [/^(minimax)/i, "MiniMax"], [/^(perplexity|sonar)/i, "Perplexity"], [/^(amazon|nova)/i, "Amazon"], [/^(ai21|jamba)/i, "AI21"],
  ];
  const MAKER_SLUG = { "meta-llama": "Meta", "mistralai": "Mistral", "x-ai": "xAI", "z-ai": "Zhipu", "moonshotai": "Moonshot", "nousresearch": "Nous Research", "cognitivecomputations": "Cognitive Computations" };
  function makerOf(id) {
    const [pre, rest] = id.includes("/") ? [id.split("/")[0], id.split("/").slice(1).join("/")] : ["", id];
    if (pre) {
      if (MAKER_SLUG[pre.toLowerCase()]) return MAKER_SLUG[pre.toLowerCase()];
      const hit = MAKERS.find(([re]) => re.test(pre));
      return hit ? hit[1] : pre.replace(/[-_]/g, " ").replace(/\b\w/g, (c) => c.toUpperCase());
    }
    const hit = MAKERS.find(([re]) => re.test(rest));
    return hit ? hit[1] : "Altri";
  }
  function shortName(id) {
    const n = id.includes("/") ? id.split("/").slice(1).join("/") : id;
    return n.replace(/:free$/i, "");
  }
  const fmtCtx = (n) => n >= 1e6 ? `${+(n / 1e6).toFixed(n >= 1048576 && n % 1048576 === 0 ? 0 : 1)}M` : `${Math.round(n / 1000)}k`;
  const openProv = JSON.parse(localStorage.getItem("provOpen") || "{}");
  // free models (OpenRouter marks them ":free") can be listed on their own and come first in each group
  const isFree = (m) => /:free$/i.test(m);
  let freeOnly = localStorage.getItem("provFreeOnly") === "1";
  function popHtml() {
    const cs = typeof chatSnap === "function" ? chatSnap() : null;
    const gm = cs && typeof modelById === "function" ? modelById(cs.activeModelId) : null;
    const gpuOn = !!(cs?.isRunning && gm?.category === "llm" && cs.activeUrl);
    const gpuSub = gpuOn ? `${typeof prettyModelLabel === "function" ? prettyModelLabel(gm.badgeTag) : gm.label} · ${cs.activeHardware || ""}` : "nessun modello acceso";
    const q = filter.trim().toLowerCase();
    const [tPid] = String(data.target || "").split("|");
    let h = imgHtml();
    h += `<div class="dd-title">Testo</div>`;
    h += `<button class="dd-item prov-gpu${!data.target ? " selected" : ""}" data-target=""><span>GPU Colab</span><small>${esc(gpuSub)}</small></button>`;
    const total = data.providers.reduce((n, p) => n + (p.models || []).length, 0);
    const freeTotal = data.providers.reduce((n, p) => n + (p.models || []).filter(isFree).length, 0);
    if (!freeTotal) freeOnly = false;
    if (total > 8 || freeTotal) {
      h += `<div class="prov-tools">`;
      if (total > 8) h += `<input class="prov-filter" id="provFilter" type="search" placeholder="Cerca tra ${total} modelli…" value="${esc(filter)}">`;
      if (freeTotal) h += `<button type="button" class="prov-free-chip${freeOnly ? " selected" : ""}" id="provFreeOnly" aria-pressed="${freeOnly}" title="Mostra solo i modelli gratuiti">Solo gratis <em>${freeTotal}</em></button>`;
      h += `</div>`;
    }
    for (const p of data.providers) {
      const all = p.models || [];
      const models = all.filter((m) => (!freeOnly || isFree(m)) && (!q || m.toLowerCase().includes(q) || makerOf(m).toLowerCase().includes(q)));
      if ((q || freeOnly) && !models.length) continue;
      const isOpen = !!q || freeOnly || (openProv[p.id] ?? (p.id === tPid || data.providers.length === 1));
      const nFree = all.filter(isFree).length;
      const keyTxt = p.hasKey ? `chiave …${esc(p.keyEnd || "")}` : "senza chiave";
      const active = p.id === tPid;
      h += `<div class="prov-sec-tile${isOpen ? " open" : ""}${active ? " active" : ""}">`;
      h += `<button class="prov-head" data-fold="${esc(p.id)}" aria-expanded="${isOpen}"><span class="prov-head-main"><b>${esc(p.name)}</b><small>${keyTxt} · ${all.length ? `${all.length} modelli${nFree ? ` · ${nFree} gratis` : ""}` : "modelli da caricare"}</small></span><span class="activity-chev">›</span></button>`;
      if (isOpen) {
        h += `<div class="prov-body">`;
        if (!all.length) {
          h += `<button class="dd-item" data-load="${esc(p.id)}"><span>Carica i modelli</span><small>dal provider</small></button>`;
        } else {
          const groups = new Map();
          for (const m of models) { const k = makerOf(m); if (!groups.has(k)) groups.set(k, []); groups.get(k).push(m); }
          const order = [...groups.keys()].sort((a, b) => (a === "Altri") - (b === "Altri") || groups.get(b).length - groups.get(a).length || a.localeCompare(b));
          let shown = 0;
          for (const k of order) {
            if (shown >= 120) break;
            const list = groups.get(k).slice().sort((a, b) => isFree(b) - isFree(a));
            const gFree = list.filter(isFree).length;
            if (groups.size > 1) h += `<div class="prov-group">${esc(k)} <em>${list.length}</em>${gFree && !freeOnly ? ` <i class="prov-free">${gFree} gratis</i>` : ""}</div>`;
            for (const m of list.slice(0, q ? 60 : 25)) {
              const t = `${p.id}|${m}`;
              const free = isFree(m);
              const mctx = +(p.ctx || {})[m] || 0;
              const mimg = (p.img || []).includes(m);
              h += `<button class="dd-item${data.target === t ? " selected" : ""}" data-target="${esc(t)}" title="${esc(m)}"><span>${esc(shortName(m))}${free ? ` <i class="prov-free">gratis</i>` : ""}${mimg ? ` <i class="prov-img">immagini</i>` : ""}${mctx && !mimg ? ` <i class="prov-ctx">${fmtCtx(mctx)}</i>` : ""}</span></button>`;
              shown++;
            }
            if (list.length > (q ? 60 : 25)) h += `<div class="prov-more">altri ${list.length - (q ? 60 : 25)} di ${esc(k)}: cercali per nome</div>`;
          }
        }
        h += `</div>`;
      }
      h += `</div>`;
    }
    if (q && !data.providers.some((p) => (p.models || []).some((m) => (!freeOnly || isFree(m)) && (m.toLowerCase().includes(q) || makerOf(m).toLowerCase().includes(q))))) h += `<div class="prov-more">nessun modello${freeOnly ? " gratis" : ""} con «${esc(filter)}»</div>`;
    h += `<button class="dd-item prov-manage" data-manage="1"><span>Gestisci provider API…</span><small>aggiungi OpenRouter, Google AI Studio, DeepSeek, Groq…</small></button>`;
    return h;
  }
  // Who makes the pictures asked for in the chat: the Colab GPU (main or second session) or an API picture model.
  // The text model is chosen below on its own, so text can come from an API and pictures from Colab (or the reverse).
  function gpuMediaSub() {
    const sn = [typeof snap !== "undefined" ? snap : null, typeof mediaSnap !== "undefined" ? mediaSnap : null];
    for (const x of sn) {
      const m = x?.isRunning && x.activeUrl && typeof modelById === "function" ? modelById(x.activeModelId) : null;
      if (m && m.category !== "llm") return `${m.label} · ${x.activeHardware || ""}`;
    }
    return "nessun modello immagini acceso";
  }
  function imgHtml() {
    const list = imageModels();
    const cur = data.imageTarget || "";
    let h = `<div class="dd-title">Immagini in chat</div><div class="prov-img-row">`;
    h += `<button class="dd-item${!cur ? " selected" : ""}" data-img=""><span>GPU Colab</span><small>${esc(gpuMediaSub())}</small></button>`;
    for (const m of list) h += `<button class="dd-item${cur === m.target ? " selected" : ""}" data-img="${esc(m.target)}" title="${esc(m.model)}"><span>${esc(shortName(m.model))}</span><small>${esc(m.provider)} · API</small></button>`;
    if (!list.length) h += `<div class="prov-more">Per le immagini via API aggiungi un provider con modelli immagini (OpenRouter, Google AI Studio, OpenAI).</div>`;
    return h + `</div>`;
  }
  async function chooseImg(target) {
    await setImageTarget(target);
    renderPop();
    const m = imageModels().find((x) => x.target === target);
    notify(m ? `Immagini in chat con ${shortName(m.model)} (${m.provider})` : "Immagini in chat con la GPU Colab", "ok", 2500);
  }
  let popOpen = false;
  function renderPop() {
    const pop = el("provPop");
    pop.innerHTML = popHtml();
    pop.querySelectorAll("[data-target]").forEach((b) => b.addEventListener("click", () => choose(b.dataset.target)));
    pop.querySelectorAll("[data-img]").forEach((b) => b.addEventListener("click", (e) => { e.stopPropagation(); chooseImg(b.dataset.img); }));
    pop.querySelectorAll("[data-load]").forEach((b) => b.addEventListener("click", () => loadModels(b.dataset.load, true)));
    pop.querySelectorAll("[data-fold]").forEach((b) => b.addEventListener("click", () => {
      const id = b.dataset.fold;
      openProv[id] = b.getAttribute("aria-expanded") !== "true";
      localStorage.setItem("provOpen", JSON.stringify(openProv));
      if (typeof SoundFX !== "undefined") SoundFX.click();
      renderPop();
    }));
    pop.querySelector("[data-manage]")?.addEventListener("click", () => { closePop(); openSheet(); });
    el("provFreeOnly")?.addEventListener("click", (e) => {
      e.stopPropagation();
      freeOnly = !freeOnly;
      localStorage.setItem("provFreeOnly", freeOnly ? "1" : "0");
      if (typeof SoundFX !== "undefined") SoundFX.click();
      renderPop();
    });
    const f = el("provFilter");
    f?.addEventListener("input", () => { filter = f.value; const pos = f.selectionStart; renderPop(); const g = el("provFilter"); g?.focus(); g?.setSelectionRange(pos, pos); });
  }
  function openPop() {
    const anchor = el("chatModelInfo");
    if (popOpen) { closePop(); return; }
    renderPop();
    const layer = el("provLayer");
    layer.hidden = false;
    layer.classList.remove("closing");
    const pop = el("provPop");
    const r = anchor.getBoundingClientRect();
    const m = 12, vw = window.innerWidth, vh = window.innerHeight;
    const w = Math.min(340, vw - 2 * m);
    const left = Math.max(m, Math.min(r.left, vw - w - m));
    const top = r.bottom + 8;
    Object.assign(pop.style, { width: `${w}px`, left: `${left}px`, top: `${top}px`, maxHeight: `${Math.max(180, vh - top - m)}px` });
    if (window.Drop) Drop.open(pop, anchor);
    anchor.setAttribute("aria-expanded", "true");
    popOpen = true;
  }
  function closePop() {
    if (!popOpen) return;
    popOpen = false;
    el("chatModelInfo")?.setAttribute("aria-expanded", "false");
    const layer = el("provLayer");
    layer.classList.add("closing");
    setTimeout(() => { if (!popOpen) { layer.hidden = true; layer.classList.remove("closing"); } }, 140);
  }

  async function loadModels(id, reopen) {
    notify("Carico i modelli dal provider…", "info", 2000);
    try {
      await invoke("providers_models", { id });
      data = await invoke("providers_get");
      setTarget(); // the chosen model may now have its context window
      if (typeof scheduleSync === "function") scheduleSync(1500);
    } catch (e) { notify(errText(e)); return; }
    if (reopen && popOpen) renderPop();
    renderSheet();
  }

  // ------------------------------------------------------------------ providers sheet
  function renderSheet() {
    const box = el("provList");
    if (!box) return;
    box.innerHTML = data.providers.length ? data.providers.map((p) => `
      <div class="prov-row">
        <div class="prov-row-main"><b>${esc(p.name)}</b><small>${esc(p.base)} · ${p.hasKey ? `chiave ••••${esc(p.keyEnd)}` : "senza chiave"} · ${(p.models || []).length} modelli</small></div>
        <button class="btn-mini" data-edit="${esc(p.id)}">Modifica</button>
        <button class="btn-mini" data-models="${esc(p.id)}">Aggiorna modelli</button>
        <button class="btn-mini danger" data-del="${esc(p.id)}">Rimuovi</button>
      </div>`).join("") : `<div class="prov-empty">Nessun provider. Scegline uno qui sotto: ti serve solo la sua chiave API.</div>`;
    box.querySelectorAll("[data-edit]").forEach((b) => b.addEventListener("click", () => editForm(b.dataset.edit)));
    box.querySelectorAll("[data-models]").forEach((b) => b.addEventListener("click", () => loadModels(b.dataset.models, false)));
    box.querySelectorAll("[data-del]").forEach((b) => b.addEventListener("click", async () => {
      const p = data.providers.find((x) => x.id === b.dataset.del);
      if (!(await askConfirm(`Rimuovere ${p?.name || "il provider"} e la sua chiave da tutti i dispositivi?`, "Rimuovi"))) return;
      try { data = await invoke("providers_delete", { id: b.dataset.del }); } catch (e) { notify(errText(e)); return; }
      setTarget();
      if (typeof scheduleSync === "function") scheduleSync(800);
      renderSheet();
    }));
  }
  function editForm(id) {
    const p = data.providers.find((x) => x.id === id);
    editing = id || "";
    el("provForm").hidden = false;
    el("provName").value = p?.name || "";
    el("provBase").value = p?.base || "";
    el("provKey").value = "";
    el("provCtx").value = p?.ctxManual ? String(p.ctxManual) : "";
    const known = p ? Object.keys(p.ctx || {}).length : 0;
    el("provCtxHint").textContent = known
      ? `Il provider indica la finestra di ${known} modelli: questa vale solo per gli altri.`
      : "Il provider non indica la finestra dei modelli: se la conosci scrivila qui (es. 128000), così la pillola del contesto e la compattazione automatica la usano.";
    el("provKey").placeholder = p?.hasKey ? `lascia vuoto per tenere ••••${p.keyEnd}` : "incolla qui la chiave API";
    el("provFormTitle").textContent = p ? `Modifica ${p.name}` : "Nuovo provider";
    el("provName").focus();
  }
  window.openProviders = () => openSheet();
  function openSheet() {
    renderSheet();
    el("provPresets").innerHTML = PRESETS.map((p, i) => `<button class="btn-chip" data-preset="${i}"><b>${esc(p.name)}</b><small>${esc(p.note)}</small></button>`).join("");
    el("provPresets").querySelectorAll("[data-preset]").forEach((b) => b.addEventListener("click", () => {
      const pr = PRESETS[+b.dataset.preset];
      editForm("");
      el("provName").value = pr.base ? pr.name : "";
      el("provBase").value = pr.base;
      (pr.base ? el("provKey") : el("provName")).focus();
    }));
    el("provForm").hidden = true;
    el("provSheet").hidden = false;
  }
  async function saveForm() {
    const ctxTxt = el("provCtx").value.trim().toLowerCase().replace(/[\s.,_]/g, "");
    const ctxManual = /^\d+k$/.test(ctxTxt) ? +ctxTxt.slice(0, -1) * 1000 : /^\d+m$/.test(ctxTxt) ? +ctxTxt.slice(0, -1) * 1000000 : (+ctxTxt || 0);
    const provider = { id: editing || "", name: el("provName").value.trim(), base: el("provBase").value.trim(), key: el("provKey").value.trim(), ctxManual };
    const old = data.providers.find((x) => x.id === editing);
    if (old) provider.models = old.models || [];
    try { data = await invoke("providers_put", { provider }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    el("provKey").value = "";
    el("provForm").hidden = true;
    if (typeof scheduleSync === "function") scheduleSync(800);
    renderSheet();
    const id = editing || data.providers[data.providers.length - 1]?.id; // a new provider is added last
    if (id) loadModels(id, false);
  }

  function inject() {
    if (el("provLayer")) return;
    const wrap = document.createElement("div");
    wrap.innerHTML = `
      <div class="hub-pop-layer" id="provLayer" hidden><div class="hub-pop dd-menu open prov-pop" id="provPop" role="dialog" aria-label="Modello della chat"></div></div>
      <div class="hub-sheet" id="provSheet" hidden>
        <div class="card hub-sheet-card prov-card">
          <div class="hub-sheet-head"><div><div class="hub-sheet-name">Provider API</div><div class="hub-sheet-repo">Modelli via internet: la chat funziona anche con la GPU spenta</div></div><button class="btn-mini" id="provClose">Chiudi</button></div>
          <div id="provList"></div>
          <div class="prov-sec">Aggiungi un provider</div>
          <div class="mset-presets prov-presets" id="provPresets"></div>
          <div class="prov-form" id="provForm" hidden>
            <div class="prov-sec" id="provFormTitle">Nuovo provider</div>
            <label class="prov-field"><span>Nome</span><input id="provName" placeholder="es. OpenRouter"></label>
            <label class="prov-field"><span>Indirizzo</span><input id="provBase" placeholder="https://…/v1" inputmode="url" autocapitalize="off" spellcheck="false"></label>
            <label class="prov-field"><span>Chiave API</span><input id="provKey" type="password" autocomplete="off" spellcheck="false"></label>
            <label class="prov-field"><span>Contesto (token)</span><input id="provCtx" inputmode="numeric" placeholder="automatico (es. 128000 o 128k)" autocomplete="off" spellcheck="false"></label>
            <div class="prov-hint" id="provCtxHint"></div>
            <div class="prov-actions"><button class="btn-mini" id="provCancel">Annulla</button><button class="btn primary" id="provSave">Salva e carica i modelli</button></div>
          </div>
          <div class="prov-note">Le chiavi restano nell'app e nel tuo Google Drive (per averle anche sugli altri dispositivi): non vengono mai mostrate. I messaggi della chat vanno al provider che scegli.</div>
        </div>
      </div>`;
    document.body.append(...wrap.children);
    el("provLayer").addEventListener("click", (e) => { if (e.target === el("provLayer")) closePop(); });
    el("provClose").addEventListener("click", () => { el("provSheet").hidden = true; });
    el("provSheet").addEventListener("click", (e) => { if (e.target === el("provSheet")) el("provSheet").hidden = true; });
    el("provCancel").addEventListener("click", () => { el("provForm").hidden = true; });
    el("provSave").addEventListener("click", saveForm);
    document.addEventListener("keydown", (e) => {
      if (e.key !== "Escape") return;
      if (popOpen) closePop();
      else if (!el("provSheet").hidden) el("provSheet").hidden = true;
    });
  }
  function wire() {
    inject();
    el("chatModelInfo")?.addEventListener("click", openPop);
    load();
    setInterval(() => { if (!document.hidden) load(); }, 60000); // changes synced from the other devices
  }
  // picture models of all providers, for Settings → Immagini via API
  function imageModels() {
    const out = [];
    for (const p of data.providers) for (const m of p.img || []) out.push({ target: `${p.id}|${m}`, model: m, provider: p.name });
    return out;
  }
  async function setImageTarget(target) {
    try { data = await invoke("providers_set_image_target", { target }); } catch (e) { notify(errText(e)); return; }
    if (typeof scheduleSync === "function") scheduleSync(800);
  }
  window.Providers = { load, openSheet, count: () => data.providers.length, imageModels, imageTarget: () => data.imageTarget || "", setImageTarget };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
