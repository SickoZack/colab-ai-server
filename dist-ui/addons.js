// "Skill e plugin": one window with two lists. Skills are written by hand, by the model (skill_save, always
// after asking) or imported; plugins are MCP servers, on the web or, on a PC, programs.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (t) => String(t ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const SUGGESTED = [
    { name: "DeepWiki", target: "https://mcp.deepwiki.com/mcp", note: "spiega i progetti pubblici di GitHub" },
    { name: "Context7", target: "https://mcp.context7.com/mcp", note: "documentazione aggiornata delle librerie" },
  ];
  const phone = () => typeof window.AndroidFileBridge?.pickFolder === "function";
  let tab = "skill", skills = [], plugins = [], editing = null, busy = {};

  async function load() {
    try { skills = (await invoke("skills_list")) || []; } catch (_) {}
    try { plugins = (await invoke("plugins_list")) || []; } catch (_) {}
  }
  const synced = () => { if (typeof scheduleSync === "function") scheduleSync(800); };

  // ---------------------------------------------------------------- lists
  const sw = (on, attr) => `<button class="ad-switch" role="switch" aria-checked="${!!on}" ${attr}><span class="tools-switch${on ? " on" : ""}"></span></button>`;
  function skillList() {
    const rows = skills.map((s) => `<div class="ad-row"><button class="ad-main" data-edit="${esc(s.name)}"><b data-no-i18n>${esc(s.name)}</b><small data-no-i18n>${esc(s.description)}</small></button>${sw(s.enabled, `data-on="${esc(s.name)}" aria-label="Attiva"`)}</div>`).join("");
    return (rows || `<div class="ad-empty">Una skill è una guida che il modello legge quando serve: come fai i tuoi report, le regole di un progetto, un formato preciso. Non ne hai ancora.</div>`) +
      `<div class="ad-actions"><button class="btn-primary" data-act="ask">Falla scrivere al modello</button><button class="btn-chip" data-act="new">Scrivila tu</button><button class="btn-chip" data-act="file">Importa un file</button><button class="btn-chip" data-act="link">Importa da GitHub</button></div>` +
      (skills.length ? `<div class="ad-note">In modalità Agente il modello le sceglie da solo. Per usarne una subito scrivi / e il suo nome nella chat.</div>` : "");
  }
  function pluginState(p) {
    if (busy[p.id]) return "Collego…";
    if (p.blocked === "solo-pc") return "Funziona solo su PC";
    if (p.blocked) return "Arriva da un altro PC: va consentito qui";
    if (p.error) return p.error;
    if (p.tools) return p.tools.length === 1 ? "Collegato · 1 strumento" : `Collegato · ${p.tools.length} strumenti`;
    return p.enabled ? "Si collega al prossimo messaggio" : "Spento";
  }
  function pluginList() {
    const rows = plugins.map((p) => `<div class="ad-row"><button class="ad-main" data-edit="${esc(p.id)}"><b data-no-i18n>${esc(p.name)}</b><small class="${p.error && !busy[p.id] ? "bad" : ""}">${esc(pluginState(p))}</small></button>${p.blocked === "da-consentire" ? `<button class="btn-chip" data-allow="${esc(p.id)}">Consenti</button>` : sw(p.enabled, `data-on="${esc(p.id)}" aria-label="Attiva"`)}</div>`).join("");
    const left = SUGGESTED.filter((s) => !plugins.some((p) => p.url === s.target));
    return (rows || `<div class="ad-empty">Un plugin dà all'agente strumenti nuovi, per esempio un servizio che usi. Funzionano quelli con il protocollo MCP.</div>`) +
      `<div class="ad-actions"><button class="btn-primary" data-act="new">Collega un plugin</button></div>` +
      (left.length ? `<div class="ad-sub">Gratis e senza chiave</div>${left.map((s) => `<div class="ad-row"><span class="ad-main"><b data-no-i18n>${esc(s.name)}</b><small>${esc(s.note)}</small></span><button class="btn-chip" data-sug="${esc(s.name)}">Collega</button></div>`).join("")}` : "") +
      `<div class="ad-note">In Auto l'agente chiede solo per gli strumenti che modificano qualcosa. Ciò che scrivi può arrivare al servizio del plugin: collega solo quelli di cui ti fidi.</div>`;
  }

  // ---------------------------------------------------------------- forms
  const field = (label, html, help = "") => `<label class="prov-field"><span>${label}</span>${html}${help ? `<small>${help}</small>` : ""}</label>`;
  function skillForm() {
    const s = editing;
    return field("Nome", `<input id="adName" maxlength="48" autocomplete="off" spellcheck="false" placeholder="es. report-vendite" value="${esc(s.name)}">`) +
      field("Quando si usa", `<textarea id="adDesc" rows="3" maxlength="500" placeholder="es. Quando chiedo un report delle vendite">${esc(s.description)}</textarea>`, "Il modello decide da qui se leggerla") +
      field("Istruzioni", `<textarea id="adBody" rows="12" placeholder="Passi, regole, formato del risultato, esempi…">${esc(s.body)}</textarea>`) +
      (s.files?.length ? `<div class="ad-sub">File inclusi</div><div class="ad-files">${s.files.map((f, i) => `<span class="ad-file"><span data-no-i18n>${esc(f.path)}</span><button data-rmfile="${i}" aria-label="Togli">×</button></span>`).join("")}</div>` : "") +
      (s.imported ? `<div class="ad-note">Leggila prima di salvarla: il modello seguirà quello che c'è scritto.</div>` : "") + formButtons(s.old, "Salva");
  }
  function pluginForm() {
    const p = editing;
    const local = phone() ? "Un indirizzo https che finisce di solito con /mcp" : "Un indirizzo https, un comando (npx, uvx…) oppure la configurazione JSON «mcpServers»";
    return field("Nome", `<input id="adName" maxlength="40" autocomplete="off" placeholder="es. Il mio servizio" value="${esc(p.name)}">`) +
      field(phone() ? "Indirizzo" : "Indirizzo o comando", `<textarea id="adTarget" rows="2" autocapitalize="off" spellcheck="false" placeholder="https://…/mcp">${esc(p.target)}</textarea>`, local) +
      field("Chiave (se serve)", `<textarea id="adSecret" class="ad-secret" rows="2" autocapitalize="off" autocomplete="off" spellcheck="false" placeholder="${p.hasSecret ? "lascia vuoto per tenere quella salvata" : "chiave, oppure NOME=valore per un comando"}"></textarea>`) +
      `<div class="ad-row"><span class="ad-main"><b>Usa senza chiedere</b><small>L'agente usa i suoi strumenti senza il tuo permesso</small></span>${sw(p.trust, `data-trust aria-label="Usa senza chiedere"`)}</div>` +
      (window.ChatStatus?.safety?.()?.fence ? `<div class="ad-row"><span class="ad-main"><b>Tienilo nel recinto</b><small>Se è un programma: scrive solo in una cartella sua e in quelle che il comando nomina, e non vede chiavi e documenti. Spegnilo se non funziona.</small></span>${sw(!p.free, `data-free aria-label="Tienilo nel recinto"`)}</div>` : "") +
      (p.tools?.length ? `<details class="ad-tools"><summary>Strumenti</summary>${p.tools.map((t) => `<div><b data-no-i18n>${esc(t.name)}</b> <span data-no-i18n>${esc(t.description)}</span></div>`).join("")}</details>` : "") +
      formButtons(p.id, "Salva e collega");
  }
  const formButtons = (exists, ok) => `<div class="ad-foot">${exists ? `<button class="btn-chip st-danger" data-act="delete">Elimina</button>` : ""}<button class="btn-chip" data-act="cancel">Annulla</button><button class="btn-primary" data-act="save">${ok}</button></div>`;

  function render() {
    for (const [id, t] of [["adTabSkill", "skill"], ["adTabPlugin", "plugin"]]) { el(id).classList.toggle("selected", tab === t); el(id).setAttribute("aria-selected", String(tab === t)); }
    el("adTabs").hidden = !!editing;
    el("adTitle").textContent = !editing ? "Skill e plugin" : tab === "skill" ? (editing.old ? "Modifica la skill" : "Nuova skill") : editing.id ? "Modifica il plugin" : "Nuovo plugin";
    const fresh = document.createElement("div");
    fresh.innerHTML = tab === "skill" ? (editing ? skillForm() : skillList()) : (editing ? pluginForm() : pluginList());
    el("adBody0").replaceChildren(...fresh.childNodes);
  }
  function edit(what) { editing = what; render(); el("adBody0").parentElement.scrollTop = 0; }
  function keepTyped() { // what is in the form, before a redraw
    if (tab === "skill") Object.assign(editing, { name: el("adName").value, description: el("adDesc").value, body: el("adBody").value });
  }

  // ---------------------------------------------------------------- actions
  async function askModel() {
    const what = await askText("Cosa deve saper fare la skill?", "", "Continua", 400);
    if (!what) return;
    close();
    switchToTab("chat");
    if (el("btnAgentMode").getAttribute("aria-pressed") !== "true") el("btnAgentMode").click();
    const input = $("chatInput");
    input.value = `Crea una skill per questo: ${what}\nSe ti manca qualcosa di importante chiedimelo, poi salvala con skill_save.`;
    input.dispatchEvent(new Event("input"));
    if (!input.value.trim() || answering()) return;
    sendChat();
  }
  function importFile() {
    const i = document.createElement("input");
    i.type = "file";
    i.accept = ".md,.txt,.zip,.skill,text/markdown,application/zip";
    i.onchange = async () => {
      const f = i.files[0];
      if (!f) return;
      if (f.size > 5e6) { notify("Il file è troppo grande (massimo 5 MB).", "warn"); return; }
      try {
        const zip = /\.(zip|skill)$/i.test(f.name) || /zip/.test(f.type);
        const args = zip ? { zip: await new Promise((ok, no) => { const r = new FileReader(); r.onload = () => ok(String(r.result).split(",")[1]); r.onerror = no; r.readAsDataURL(f); }) } : { text: await f.text(), name: f.name };
        edit({ ...(await invoke("skill_import", args)), imported: true });
      } catch (e) { notify(errText(e), "warn"); }
    };
    i.click();
  }
  async function importLink() {
    const url = await askText("Link GitHub della skill (la cartella o il file SKILL.md)", "", "Importa", 400);
    if (!url) return;
    try { edit({ ...(await invoke("skill_import", { url })), imported: true }); } catch (e) { notify(errText(e), "warn"); }
  }
  async function saveSkill() {
    keepTyped();
    const s = editing;
    try {
      await invoke("skill_put", { skill: { name: s.name, description: s.description, body: s.body, files: s.files || [], enabled: s.old ? s.enabled : true }, old: s.old || null });
    } catch (e) { notify(errText(e), "warn"); return; }
    synced();
    await load();
    edit(null);
  }
  /** The "mcpServers" JSON of the other apps → name, address or command, key. */
  function fromJson(text) {
    let j;
    try { j = JSON.parse(text); } catch (_) { return null; }
    const all = j.mcpServers || j.servers || j;
    const [name, c] = Object.entries(all)[0] || [];
    if (!c || typeof c !== "object") return null;
    const q = (a) => (/^[\w@%+=:,./\\~-]+$/.test(a) ? a : navigator.platform.startsWith("Win") ? `"${a}"` : `'${a.replace(/'/g, "'\\''")}'`);
    const lines = (o, sep) => Object.entries(o || {}).map(([k, v]) => `${k}${sep}${v}`).join("\n");
    const url = c.url || c.serverUrl || c.httpUrl;
    return url ? { name, target: url, secret: lines(c.headers, ": ") } : c.command ? { name, target: [c.command, ...(c.args || [])].map((a) => q(String(a))).join(" "), secret: lines(c.env, "=") } : null;
  }
  async function connect(id) {
    busy[id] = true;
    if (!editing) render();
    try { await invoke("plugin_test", { id }); } catch (e) { notify(errText(e), "warn", 8000); }
    delete busy[id];
    await load();
    if (!editing && !el("adSheet").hidden) render();
  }
  async function putPlugin(p) {
    let id;
    try { id = await invoke("plugin_put", { id: p.id || null, name: p.name, target: p.target, secret: p.secret || null, enabled: p.enabled ?? true, trust: !!p.trust, free: !!p.free }); } catch (e) { notify(errText(e), "warn"); return; }
    synced();
    editing = null;
    await load();
    connect(id);
  }
  async function savePlugin() {
    const p = { ...editing, name: el("adName").value.trim(), target: el("adTarget").value.trim(), secret: el("adSecret").value.trim() };
    if (p.target.startsWith("{")) {
      const j = fromJson(p.target);
      if (!j) { notify("Non riconosco questa configurazione JSON.", "warn"); return; }
      Object.assign(p, { target: j.target, name: p.name || j.name, secret: p.secret || j.secret });
    }
    if (!p.name) { try { p.name = new URL(p.target).hostname.replace(/^(mcp|www|api)\./, "").split(".")[0]; } catch (_) {} }
    putPlugin(p);
  }
  async function onClick(e) {
    const b = e.target.closest("button");
    if (!b) return;
    const d = b.dataset;
    if (d.on != null) {
      const s = tab === "skill" ? skills.find((x) => x.name === d.on) : plugins.find((x) => x.id === d.on);
      s.enabled = !s.enabled;
      render();
      try {
        if (tab === "skill") await invoke("skill_put", { skill: s, old: null });
        else { await invoke("plugin_set", { id: s.id, enabled: s.enabled }); if (s.enabled) connect(s.id); }
        synced();
        await load();
        if (!editing) render();
      } catch (err) { notify(errText(err), "warn"); }
    } else if (d.edit != null) {
      if (tab === "skill") { const s = skills.find((x) => x.name === d.edit); edit({ ...s, files: [...(s.files || [])], old: s.name }); }
      else { const p = plugins.find((x) => x.id === d.edit); edit({ ...p, target: p.url || p.command }); }
    } else if (d.allow != null) {
      const p = plugins.find((x) => x.id === d.allow);
      if (!(await askConfirm(`Questo plugin avvia un programma su questo PC:\n${p.command}\nLo consenti?`, "Consenti", false))) return;
      try { await invoke("plugin_set", { id: p.id, allow: true }); } catch (err) { notify(errText(err), "warn"); return; }
      connect(p.id);
    } else if (d.sug != null) putPlugin(SUGGESTED.find((s) => s.name === d.sug));
    else if (d.trust != null) { editing.trust = !editing.trust; b.setAttribute("aria-checked", String(editing.trust)); b.firstElementChild.classList.toggle("on", editing.trust); }
    else if (d.free != null) { editing.free = !editing.free; b.setAttribute("aria-checked", String(!editing.free)); b.firstElementChild.classList.toggle("on", !editing.free); }
    else if (d.rmfile != null) { keepTyped(); editing.files.splice(+d.rmfile, 1); render(); }
    else if (d.act === "ask") askModel();
    else if (d.act === "new") edit(tab === "skill" ? { name: "", description: "", body: "", files: [] } : { name: "", target: "" });
    else if (d.act === "file") importFile();
    else if (d.act === "link") importLink();
    else if (d.act === "cancel") edit(null);
    else if (d.act === "save") tab === "skill" ? saveSkill() : savePlugin();
    else if (d.act === "delete") {
      if (!(await askConfirm(tab === "skill" ? "Eliminare questa skill da tutti i tuoi dispositivi?" : "Eliminare questo plugin da tutti i tuoi dispositivi?", "Elimina"))) return;
      try { await (tab === "skill" ? invoke("skill_delete", { name: editing.old }) : invoke("plugin_delete", { id: editing.id })); } catch (err) { notify(errText(err), "warn"); return; }
      synced();
      await load();
      edit(null);
    }
  }

  async function openSheet(which) {
    if (which) tab = which;
    editing = null;
    render();
    el("adSheet").hidden = false;
    await load();
    if (!editing) render();
  }
  function close() { el("adSheet").hidden = true; editing = null; }

  function wireUp() {
    if (el("adSheet")) return;
    document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="adSheet" hidden><div class="card hub-sheet-card ad-card" role="dialog" aria-modal="true" aria-labelledby="adTitle">
      <div class="hub-sheet-head"><div class="hub-sheet-name" id="adTitle">Skill e plugin</div><button class="btn-mini" id="adClose">Chiudi</button></div>
      <span class="set-seg ad-tabs" id="adTabs" role="tablist"><button type="button" role="tab" id="adTabSkill">Skill</button><button type="button" role="tab" id="adTabPlugin">Plugin</button></span>
      <div class="ad-body" id="adBody0"></div></div></div>`);
    el("adClose").addEventListener("click", close);
    // a click outside closes the list, never a form being written
    el("adSheet").addEventListener("click", (e) => { if (e.target === el("adSheet") && !editing) close(); });
    el("adTabSkill").addEventListener("click", () => { tab = "skill"; render(); });
    el("adTabPlugin").addEventListener("click", () => { tab = "plugin"; render(); });
    el("adBody0").addEventListener("click", onClick);
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("adSheet").hidden && !document.querySelector(".confirm-back")) { if (editing) edit(null); else close(); } });
    window.__TAURI__?.event?.listen?.("skills-changed", async () => { synced(); await load(); if (!editing && !el("adSheet").hidden) render(); });
    load();
  }

  // ---------------------------------------------------------------- "/name of the skill" in the message box
  const active = () => skills.filter((s) => s.enabled);
  const slash = () => active().map((s) => ({ cmd: `/${s.name}`, args: "[compito]", desc: s.description, skill: s }));
  /** Attaches the skill to the message being written; what is left is the text to send. */
  function use(s, task) {
    const files = (s.files || []).map((f) => `\n\n--- ${f.path} ---\n${f.text}`).join("");
    pendingAttachments.push({ kind: "file", name: `Skill ${s.name}`, textContent: `Segui queste istruzioni per il messaggio qui sopra.\n\n${s.body}${files}`, status: "ready" });
    return task || `Usa la skill ${s.name}.`;
  }
  window.Addons = { open: openSheet, load, slash, use, counts: () => ({ skills: active().length, plugins: plugins.filter((p) => p.enabled && !p.blocked).length }) };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wireUp);
  else wireUp();
})();
