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
    window.apiTarget = p && model ? { pid, model, provider: p.name } : null;
    if (typeof snap !== "undefined" && snap && typeof renderSnapshot === "function") renderSnapshot(snap);
    else if (typeof updateSendButton === "function") updateSendButton();
  }
  async function load() {
    try { data = (await invoke("providers_get")) || data; } catch (_) {}
    setTarget();
  }
  async function choose(target) {
    try { data = await invoke("providers_set_target", { target }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    if (typeof scheduleSync === "function") scheduleSync(800);
    closePop();
    notify(target ? `Chat con ${window.apiTarget?.model} (${window.apiTarget?.provider})` : "Chat con il modello sulla GPU Colab", "ok", 2500);
  }

  // ------------------------------------------------------------------ model picker (drop popover)
  function popHtml() {
    const cs = typeof chatSnap === "function" ? chatSnap() : null;
    const gm = cs && typeof modelById === "function" ? modelById(cs.activeModelId) : null;
    const gpuOn = !!(cs?.isRunning && gm?.category === "llm" && cs.activeUrl);
    const gpuSub = gpuOn ? `${typeof prettyModelLabel === "function" ? prettyModelLabel(gm.badgeTag) : gm.label} · ${cs.activeHardware || ""}` : "nessun modello acceso";
    const q = filter.trim().toLowerCase();
    let h = `<div class="dd-title">Modello della chat</div>`;
    h += `<button class="dd-item${!data.target ? " selected" : ""}" data-target=""><span>GPU Colab</span><small>${esc(gpuSub)}</small></button>`;
    const many = data.providers.some((p) => (p.models || []).length > 8);
    if (many) h += `<input class="prov-filter" id="provFilter" type="search" placeholder="Cerca un modello…" value="${esc(filter)}">`;
    for (const p of data.providers) {
      const models = (p.models || []).filter((m) => !q || m.toLowerCase().includes(q));
      h += `<div class="prov-group">${esc(p.name)}</div>`;
      if (!(p.models || []).length) {
        h += `<button class="dd-item" data-load="${esc(p.id)}"><span>Carica i modelli</span><small>dal provider</small></button>`;
        continue;
      }
      for (const m of models.slice(0, 60)) {
        const t = `${p.id}|${m}`;
        h += `<button class="dd-item${data.target === t ? " selected" : ""}" data-target="${esc(t)}"><span>${esc(m)}</span></button>`;
      }
      if (models.length > 60) h += `<div class="prov-more">altri ${models.length - 60}: scrivi nella ricerca</div>`;
      if (q && !models.length) h += `<div class="prov-more">nessun modello con «${esc(filter)}»</div>`;
    }
    h += `<button class="dd-item prov-manage" data-manage="1"><span>Gestisci provider API…</span><small>aggiungi OpenRouter, DeepSeek, Groq…</small></button>`;
    return h;
  }
  let popOpen = false;
  function renderPop() {
    const pop = el("provPop");
    pop.innerHTML = popHtml();
    pop.querySelectorAll("[data-target]").forEach((b) => b.addEventListener("click", () => choose(b.dataset.target)));
    pop.querySelectorAll("[data-load]").forEach((b) => b.addEventListener("click", () => loadModels(b.dataset.load, true)));
    pop.querySelector("[data-manage]")?.addEventListener("click", () => { closePop(); openSheet(); });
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
    el("provKey").placeholder = p?.hasKey ? `lascia vuoto per tenere ••••${p.keyEnd}` : "incolla qui la chiave API";
    el("provFormTitle").textContent = p ? `Modifica ${p.name}` : "Nuovo provider";
    el("provName").focus();
  }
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
    const provider = { id: editing || "", name: el("provName").value.trim(), base: el("provBase").value.trim(), key: el("provKey").value.trim() };
    const old = data.providers.find((x) => x.id === editing);
    if (old) provider.models = old.models || [];
    try { data = await invoke("providers_put", { provider }); } catch (e) { notify(errText(e)); return; }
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
    setInterval(load, 60000); // changes synced from the other devices
  }
  window.Providers = { load, openSheet };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
