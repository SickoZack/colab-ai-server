// Chat models from API providers (OpenRouter, DeepSeek, Groq, Mistral, OpenAI, any OpenAI-compatible server): what is saved of
// them and the window where they are added. A model is chosen in model-picker.js. The keys stay in Rust (providers.rs).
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
  let data = { providers: [], target: "", team: { on: false, helpers: [] } };
  let editing = null; // provider id being edited ("" = new)

  /** The model of the chat on the screen: the one of the bot in its own, else the one chosen for all the others. */
  const target = () => (window.Bot?.here() ? Bot.target() : null) ?? (data.target || "");
  function setTarget() {
    const [pid, ...rest] = target().split("|");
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
  async function setTeam(on, helpers) {
    try { data = await invoke("providers_set_team", { on, helpers }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    if (typeof scheduleSync === "function") scheduleSync(800);
  }
  async function choose(target) {
    if (window.Bot?.here()) return Bot.choose(target);
    try { data = await invoke("providers_set_target", { target }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    if (typeof scheduleSync === "function") scheduleSync(800);
    notify(target ? `Chat con ${shortModel(window.apiTarget?.model)} (${window.apiTarget?.provider})` : "Chat con il modello sulla GPU Colab", "ok", 2500);
  }

  /** Who goes on, in the chats and in the bot, when the chosen model cannot: "" = nobody, the user is told. */
  async function setBackup(target) {
    try { data = await invoke("providers_set_backup", { target }); } catch (e) { notify(errText(e)); return; }
    if (typeof scheduleSync === "function") scheduleSync(800);
    window.dispatchEvent(new Event("backupchange"));
  }
  /** Chooses it: the models of the picker, or nobody. */
  async function chooseBackup(anchor) {
    const T = (s) => (window.I18N ? I18N.t(s) : s);
    if (data.backup) {
      const i = await askChoice(T("Modello di riserva"), T("Continua lui quando il primo finisce i crediti o non risponde. Vale per le chat e per il bot."), [{ label: T("Scegli un altro modello") }, { label: T("Nessuno: avvisami e basta") }]);
      if (i !== 0 && i !== 1) return;
      if (i === 1) return setBackup("");
    }
    Picker.open({ anchor, cur: data.backup || null, done: (v) => setBackup(v || "gpu") });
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
  async function choosePictures(target) {
    await setImageTarget(target);
    const m = imageModels().find((x) => x.target === target);
    notify(m ? `Immagini in chat con ${shortModel(m.model)} (${m.provider})` : "Immagini in chat con la GPU Colab", "ok", 2500);
  }

  async function loadModels(id) {
    notify("Carico i modelli dal provider…", "info", 2000);
    try {
      await invoke("providers_models", { id });
      data = await invoke("providers_get");
      setTarget(); // the chosen model may now have its context window
      if (typeof scheduleSync === "function") scheduleSync(1500);
    } catch (e) { notify(errText(e)); return; }
    window.Picker?.update();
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
    box.querySelectorAll("[data-models]").forEach((b) => b.addEventListener("click", () => loadModels(b.dataset.models)));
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
    if (id) loadModels(id);
  }

  function inject() {
    if (el("provSheet")) return;
    const wrap = document.createElement("div");
    wrap.innerHTML = `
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
    el("provClose").addEventListener("click", () => { el("provSheet").hidden = true; });
    el("provSheet").addEventListener("click", (e) => { if (e.target === el("provSheet")) el("provSheet").hidden = true; });
    el("provCancel").addEventListener("click", () => { el("provForm").hidden = true; });
    el("provSave").addEventListener("click", saveForm);
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !el("provSheet").hidden) el("provSheet").hidden = true;
    });
  }
  function wire() {
    inject();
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
  window.Providers = { load, openSheet, count: () => data.providers.length, imageModels, imageTarget: () => data.imageTarget || "", setImageTarget,
    target, refresh: setTarget, backup: () => data.backup || "", setBackup, chooseBackup, team: () => data.team || { on: false, helpers: [] }, provider: (id) => data.providers.find((p) => p.id === id), setTeam, choose, choosePictures, gpuPictures: gpuMediaSub,
    all: () => data.providers };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
