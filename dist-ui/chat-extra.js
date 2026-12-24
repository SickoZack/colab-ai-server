// Chat extras: slash commands, agent to-dos, interactive visuals, in-app browser bridge,
// edit-and-rewind, and the second GPU session (e.g. images while the LLM keeps running).
// Classic script sharing globals with app.js (invoke, listen, $, chatHistory, snap, ...).

// ---------------------------------------------------------------- settings / goal
let subagentsEnabled = localStorage.getItem("subagentsEnabled") === "true";
function currentGoal(id = currentChatId) { return id ? localStorage.getItem(`goal:${id}`) || "" : pendingGoal; }
let pendingGoal = ""; // goal set before the chat has an id
function setGoal(g) {
  if (currentChatId) {
    if (g) localStorage.setItem(`goal:${currentChatId}`, g); else localStorage.removeItem(`goal:${currentChatId}`);
  } else pendingGoal = g;
  renderGoalBar();
}
function renderGoalBar() {
  const bar = $("goalBar");
  if (!bar) return;
  const g = currentGoal();
  bar.hidden = !g;
  if (g) $("goalText").textContent = g;
}

// ---------------------------------------------------------------- slash commands
const SLASH = [
  { cmd: "/goal", args: "<obiettivo>", desc: "Obiettivo della sessione: l'agente lavora finché non è raggiunto", run: (a) => { setGoal(a); notify(a ? "Obiettivo impostato" : "Obiettivo rimosso", "ok", 2500); } },
  { cmd: "/plan", desc: "Modalità Plan (sola lettura): esplora e progetta senza modificare file", run: () => { setPerm("plan"); notify("Modalità Plan (sola lettura) attiva", "ok", 2500); } },
  { cmd: "/build", desc: "Torna in modalità Auto/Build (modifica file nella workspace)", run: () => { setPerm("auto"); notify("Modalità Auto/Build attiva", "ok", 2500); } },
  { cmd: "/deep", args: "[domanda]", desc: "Attiva/usa Deep Research multi-step con verifica fonti", run: (a) => {
    if (!deepResearchEnabled) $("btnDeepResearch")?.click();
    if (!a) notify("Deep Research attiva", "ok", 2500);
  }, send: (a) => a },
  { cmd: "/ricorda", args: "<nota>", desc: "Salva una preferenza/nota nella memoria persistente (sincronizzata su Drive)", run: async (a) => {
    if (!a) { notify("Scrivi cosa ricordare dopo /ricorda", "info", 2500); return; }
    try { await invoke("memory_put", { text: a, category: "preferenze" }); if (typeof refreshMemoryList === "function") refreshMemoryList(); scheduleSync(800); notify("Salvato nella memoria persistente", "ok", 2500); } catch (e) { notify(errText(e), "warn"); }
  } },
  { cmd: "/undo", desc: "Annulla l'ultima modifica ai file fatta dall'agente", run: () => $("btnUndoEdit")?.click() || invoke("undo_last_agent_edit", { messageIds: answerIds() }).then((m) => { notify(m, "ok", 3500); refreshUndoBtn?.(); }).catch((e) => notify(errText(e), "warn")) },
  { cmd: "/piano", args: "<compito>", desc: "Prima crea la lista dei passi (to-do), poi esegui", send: (a) => `Prima crea il piano con todo_write, poi eseguilo passo per passo:\n${a}` },
  { cmd: "/cerca", args: "<domanda>", desc: "Ricerca web approfondita con fonti", send: (a) => `Cerca sul web in modo approfondito (più query, leggi le pagine) e rispondi con le fonti:\n${a}`, web: true },
  { cmd: "/browser", args: "<url o compito>", desc: "Usa il browser integrato", send: (a) => `Usa il browser integrato (browser_open ecc.) per: ${a}` },
  { cmd: "/immagine", args: "<descrizione>", desc: "Genera un'immagine (serve un modello immagini attivo)", send: (a) => `Genera un'immagine con generate_image: ${a}` },
  { cmd: "/video", args: "<descrizione>", desc: "Genera un video (serve un modello video attivo)", send: (a) => `Genera un video con generate_video: ${a}` },
  { cmd: "/visual", args: "<argomento>", desc: "Spiegazione con grafico interattivo", send: (a) => `Spiegamelo con una spiegazione visiva interattiva (blocco \`\`\`visual): ${a}` },
  { cmd: "/compatta", desc: "Compatta subito il contesto", run: () => compactChat() },
  { cmd: "/nuova", desc: "Nuova conversazione", run: () => $("btnClearChat")?.click() },
  { cmd: "/agente", desc: "Accende/spegne la modalità agente", run: () => $("btnAgentMode")?.click() },
  { cmd: "/web", desc: "Accende/spegne la ricerca web", run: () => $("btnWebSearch")?.click() },
  { cmd: "/sottoagenti", desc: "Accende/spegne i sotto-agenti", run: () => { subagentsEnabled = !subagentsEnabled; setChoice("subagentsEnabled", subagentsEnabled); notify(`Sotto-agenti ${subagentsEnabled ? "attivi" : "spenti"}`, "ok", 2500); } },
  { cmd: "/esporta", desc: "Esporta la chat in Markdown", run: () => $("btnExportChat")?.click() },
  { cmd: "/skill", desc: "Crea, modifica o importa le skill", run: () => window.Addons?.open("skill") },
  { cmd: "/plugin", desc: "Collega o gestisci i plugin", run: () => window.Addons?.open("plugin") },
  { cmd: "/aiuto", desc: "Elenco dei comandi", run: () => showSlashMenu("/", true) },
];

// returns true when the text was a command (handled here)
function handleSlash(text) {
  const m = text.match(/^(\/[a-zà-ù0-9-]+)\s*([\s\S]*)$/i);
  if (!m) return false;
  const c = SLASH.find((x) => x.cmd === m[1].toLowerCase()) || window.Addons?.slash().find((x) => x.cmd === m[1].toLowerCase());
  if (!c) return false;
  const arg = m[2].trim();
  if (c.skill) { $("chatInput").value = Addons.use(c.skill, arg); hideSlashMenu(); return false; }
  if (c.run && (!c.send || !arg)) { c.run(arg); $("chatInput").value = ""; hideSlashMenu(); return true; }
  if (c.send) {
    if (!arg) { notify(`Scrivi cosa dopo ${c.cmd}`, "info", 2500); return true; }
    if (c.run) c.run(arg);
    if (c.web && !webSearchEnabled) $("btnWebSearch")?.click();
    $("chatInput").value = c.send(arg);
    hideSlashMenu();
    return false; // continue as a normal message with the rewritten text
  }
  return false;
}

let slashSel = 0;
function showSlashMenu(prefix, all) {
  const box = $("slashMenu");
  if (!box) return;
  const q = (prefix || "").toLowerCase();
  const items = [...SLASH, ...(window.Addons?.slash() || [])].filter((x) => all || x.cmd.startsWith(q.split(/\s/)[0]));
  if (!items.length || (!all && /\s/.test(q))) { hideSlashMenu(); return; }
  slashSel = Math.min(slashSel, items.length - 1);
  box.innerHTML = items.map((x, i) => `<button class="slash-item${i === slashSel ? " sel" : ""}" data-cmd="${x.cmd}"><b>${x.cmd}</b>${x.args ? ` <i>${escapeHtml(x.args)}</i>` : ""}<span>${escapeHtml(x.desc)}</span></button>`).join("");
  box.hidden = false;
  box.querySelectorAll(".slash-item").forEach((b) => b.addEventListener("mousedown", (e) => {
    e.preventDefault();
    pickSlash(b.dataset.cmd);
  }));
}
function hideSlashMenu() { const b = $("slashMenu"); if (b) b.hidden = true; slashSel = 0; }
function pickSlash(cmd) {
  const c = SLASH.find((x) => x.cmd === cmd);
  const input = $("chatInput");
  if (c && !c.args) { input.value = cmd; hideSlashMenu(); sendChat(); return; }
  input.value = cmd + " ";
  input.focus();
  hideSlashMenu();
}
function slashKeydown(e) {
  const box = $("slashMenu");
  if (!box || box.hidden) return false;
  const items = [...box.querySelectorAll(".slash-item")];
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    slashSel = (slashSel + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    showSlashMenu($("chatInput").value);
    return true;
  }
  if (e.key === "Tab" || (e.key === "Enter" && !/\s/.test($("chatInput").value))) {
    e.preventDefault();
    if (items[slashSel]) pickSlash(items[slashSel].dataset.cmd);
    return true;
  }
  if (e.key === "Escape") { hideSlashMenu(); return true; }
  return false;
}

// ---------------------------------------------------------------- to-do list (agent plan)
function parseTodo(st) {
  try { return JSON.parse(st.detail || "[]"); } catch (_) { return []; }
}
function todoHtml(items, open = true) {
  const done = items.filter((i) => i.status === "completed").length;
  // the step to keep in view when the list is folded: the running one, else the next to do, else the last
  const cur = Math.max(0, items.findIndex((i) => i.status === "in_progress") >= 0
    ? items.findIndex((i) => i.status === "in_progress")
    : (items.findIndex((i) => i.status !== "completed") >= 0 ? items.findIndex((i) => i.status !== "completed") : items.length - 1));
  return `<button type="button" class="todo-head" aria-expanded="${open}" title="${open ? "Comprimi" : "Mostra tutto"}"><span>To-do</span><span class="todo-count">${done}/${items.length} completati</span><svg class="ic todo-chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg></button>` +
    items.map((i, k) => `<div class="todo-item ${i.status}${k === cur ? " current" : ""}"><span class="todo-box"></span><span>${escapeHtml(i.content || "")}</span></div>`).join("");
}
// folds / unfolds a to-do card when its head is tapped; `save` remembers the choice
function wireTodoFold(card, isOpen, save) {
  card.classList.toggle("collapsed", !isOpen);
  card.addEventListener("click", (e) => {
    const head = e.target.closest(".todo-head");
    if (!head) return;
    e.stopPropagation();
    const open = card.classList.contains("collapsed");
    card.classList.toggle("collapsed", !open);
    head.setAttribute("aria-expanded", String(open));
    head.title = open ? "Comprimi" : "Mostra tutto";
    save(open);
    try { SoundFX.click(); } catch (_) {}
  });
}
// the live plan pinned above the composer while the agent works (like Claude Code); folded by default
// so it never covers the chat, it shows the running step and opens with a tap
function renderPinnedTodo() {
  const box = $("todoPinned");
  if (!box) return;
  const last = [...chatHistory].reverse().find((m) => m.role === "assistant");
  const st = last?.isStreaming ? (last.toolSteps || []).find((s) => s.kind === "todo") : null;
  if (!st) { box.hidden = true; return; }
  const items = parseTodo(st);
  const open = localStorage.getItem("todoCollapsed") === "0";
  const html = todoHtml(items, open);
  if (box.dataset.html !== html) { box.innerHTML = html; box.dataset.html = html; } // no flashing while streaming
  box.classList.toggle("collapsed", !open);
  box.hidden = !items.length;
  if (!box.dataset.wired) {
    box.dataset.wired = "1";
    wireTodoFold(box, open, (o) => { localStorage.setItem("todoCollapsed", o ? "0" : "1"); box.dataset.html = ""; });
  }
}

// ---------------------------------------------------------------- interactive visuals
// ```visual blocks: a self-contained HTML page shown in a sandboxed frame (scripts allowed, no access
// to the app, no network to the app). Height follows the content.
const pageAddresses = new Map(); // page → its address
let pagesSize = 0;
/** Shows a page written by the model, apart from everything of the app. On the PC it has an address of its own
 *  (visuals.rs): the app's page refuses the scripts of others, and a frame filled from here would inherit that. */
function fillFrame(frame, html) {
  frame.setAttribute("sandbox", "allow-scripts");
  frame.setAttribute("referrerpolicy", "no-referrer");
  const address = window.AndroidPowerBridge ? null : window.__TAURI__.core.convertFileSrc;
  if (!address) frame.srcdoc = html;
  else if (pageAddresses.has(html)) frame.src = pageAddresses.get(html);
  else invoke("visual_page", { html }).then((id) => {
    if ((pagesSize += html.length) > 12e6) { pageAddresses.clear(); pagesSize = html.length; } // the app keeps the last 40 MB
    pageAddresses.set(html, address(id, "visual"));
    frame.src = pageAddresses.get(html);
  }).catch(() => {});
}
function renderVisualBlock(code) {
  const wrap = document.createElement("div");
  wrap.className = "visual-block";
  const frame = document.createElement("iframe");
  frame.loading = "lazy";
  const dark = document.documentElement.dataset.theme !== "light";
  const css = `<style>:root{color-scheme:${dark ? "dark" : "light"};--text:${dark ? "#f5f4ee" : "#1f1e1c"};--muted:${dark ? "#a8a59b" : "#6f6c63"};--accent:${dark ? "#d97757" : "#c96442"};--surface:${dark ? "#3a3a37" : "#f2f0e8"}}html,body{margin:0;background:transparent;}body{padding:8px 4px;color:var(--text);font:14px/1.5 system-ui,-apple-system,"Segoe UI",sans-serif}</style>`;
  const sizer = `<script>(function(){function s(){var b=document.body;parent.postMessage({__visualH:Math.ceil(b.getBoundingClientRect().height)+16},"*")}new ResizeObserver(s).observe(document.body);addEventListener("load",s);setTimeout(s,300)})();<\/script>`;
  fillFrame(frame, `<!doctype html><html><head><meta charset="utf-8">${css}</head><body>${code}${sizer}</body></html>`);
  frame.style.height = "320px";
  wrap.appendChild(frame);
  const bar = document.createElement("div");
  bar.className = "visual-bar";
  const lbl = document.createElement("span");
  lbl.textContent = "Spiegazione interattiva";
  const src = document.createElement("button");
  src.className = "btn-mini";
  src.textContent = "Codice";
  src.addEventListener("click", () => { navigator.clipboard?.writeText(code); src.textContent = "Copiato"; setTimeout(() => (src.textContent = "Codice"), 1400); });
  bar.append(lbl, src);
  wrap.appendChild(bar);
  return wrap;
}
window.addEventListener("message", (e) => {
  const h = e.data && e.data.__visualH;
  if (!h) return;
  document.querySelectorAll(".visual-block iframe, iframe.code-preview-frame").forEach((f) => {
    if (f.contentWindow === e.source) f.style.height = `${Math.min(1400, Math.max(120, h + 4))}px`;
  });
});

// ---------------------------------------------------------------- generated media thumbnails in steps
const thumbCache = new Map(); // gallery name -> data URL (the chat re-renders while streaming)
async function fillGalleryThumbs(root) {
  for (const img of root.querySelectorAll("img[data-gallery]:not([src])")) {
    const name = img.dataset.gallery;
    try {
      if (!thumbCache.has(name)) {
        const b64 = await invoke("media_local_read", { name, thumb: true });
        thumbCache.set(name, `data:image/jpeg;base64,${b64}`);
      }
      // the streaming render may have swapped nodes meanwhile: fill every copy still on screen
      document.querySelectorAll(`img[data-gallery="${CSS.escape(name)}"]:not([src])`).forEach((x) => (x.src = thumbCache.get(name)));
      img.src = thumbCache.get(name);
    } catch (_) { img.remove(); }
  }
}
function galleryThumbsHtml(detail) {
  const names = [...String(detail || "").matchAll(/\[gallery:([^\]]+)\]/g)].map((m) => m[1]);
  return names.length ? `<div class="gen-thumbs">${names.map((n) => `<img data-gallery="${escapeHtml(n)}" alt="${escapeHtml(n)}"${thumbCache.has(n) ? ` src="${thumbCache.get(n)}"` : ""}>`).join("")}</div>` : "";
}

// ---------------------------------------------------------------- edit + rewind
function startEditMessage(idx, el) {
  if (chatBusy()) return;
  const msg = chatHistory[idx];
  const box = document.createElement("div");
  box.className = "edit-box";
  const ta = document.createElement("textarea");
  ta.value = msg.content || "";
  ta.rows = 2;
  ta.setAttribute("aria-label", "Modifica il messaggio");
  // as tall as its text, up to a part of the screen
  const grow = () => { ta.style.height = "auto"; ta.style.height = `${ta.scrollHeight + 2}px`; };
  ta.addEventListener("input", grow);
  const row = document.createElement("div");
  row.className = "edit-actions";
  const cancel = document.createElement("button");
  cancel.className = "btn-chip";
  cancel.textContent = "Annulla";
  const ok = document.createElement("button");
  ok.className = "btn-chip accent";
  ok.textContent = "Invia da qui";
  row.append(cancel, ok);
  box.append(ta, row);
  el.replaceChildren(box);
  grow();
  ta.focus({ preventScroll: true });
  // all of it in view, buttons too: now and when the phone's keyboard takes its room
  const show = () => {
    if (box.isConnected) el.scrollIntoView({ block: "nearest" });
    else window.removeEventListener("resize", show);
  };
  window.addEventListener("resize", show);
  show();
  chatAutoStick = false; // the chat stays here while the message is changed
  updateJumpButton();
  cancel.addEventListener("click", () => { renderChat(true); updateJumpButton(); });
  ok.addEventListener("click", async () => {
    const t = ta.value.trim();
    if (!t) return;
    await resendFrom(idx, t);
  });
}

// ---------------------------------------------------------------- browser status on the globe button
// "live": the agent used the browser in the last seconds of a running answer (orange, pulsing);
// "idle": a browser is open but nobody is using it now (grey dot); nothing: no browser yet.
// So the browser can stay hidden and the globe still tells whether the agent is browsing.
const BR_HOLD_MS = 7000; // the model thinks between two browser actions: stay "live" across those pauses
let brOpened = false, brShown = false, brLastAct = 0, brLive = null, brTimer = null;
const chatRunning = () => [currentChatId, ...aside.keys()].some((id) => unfinished(id));
/** An answer is running and has already used the browser: the agent may need the page again. */
const agentBrowsing = () => chatRunning() && brOpened;
function updateBrowserBtn() {
  const btn = $("btnBrowser");
  if (!btn) return;
  const live = chatRunning() && Date.now() - brLastAct < BR_HOLD_MS;
  const open = brShown || bpOpen || bpDetached;
  btn.classList.toggle("br-live", live);
  btn.classList.toggle("br-idle", !live && brOpened);
  btn.classList.toggle("br-shown", open);
  btn.title = live ? (open ? "L'agente sta navigando: tocca per nascondere il browser" : "L'agente sta navigando: tocca per guardare")
    : brOpened ? (open ? "Browser in pausa: tocca per nasconderlo" : "Browser in pausa: tocca per aprirlo")
    : "Browser integrato (l'agente lo usa per siti dinamici e per provare le app)";
  btn.setAttribute("aria-label", btn.title);
  if (live !== brLive) {
    brLive = live;
    try { window.AndroidAgentBrowser?.setBusy?.(live); } catch (_) {}
  }
  clearTimeout(brTimer);
  if (live) brTimer = setTimeout(updateBrowserBtn, BR_HOLD_MS - (Date.now() - brLastAct) + 50);
}
function noteBrowserUse(open) {
  brLastAct = Date.now();
  if (open) brOpened = true;
  updateBrowserBtn();
}
// called on every streaming redraw: a running browser step means the agent is browsing
window.noteBrowserSteps = (msg) => {
  const st = (msg?.toolSteps || []).filter((x) => x.kind === "browser");
  if (!st.length) { if (brLive) updateBrowserBtn(); return; }
  if (st.some((x) => !x.done)) noteBrowserUse(true);
  else { brOpened = true; updateBrowserBtn(); }
};
// straight from the agent's events too, so the globe reacts even before the chat is redrawn
if (typeof listen === "function") listen("chat-delta", (ev) => {
  const st = ev?.payload?.toolStep;
  if (st?.kind !== "browser") return;
  brOpened = true;
  brLastAct = Date.now();
  setTimeout(updateBrowserBtn, 0); // after the app has marked the answer as running
});
window.__abShown = (v) => { brShown = !!v; if (v) brOpened = true; updateBrowserBtn(); };
// the native Android browser follows the app's light / dark theme
function syncBrowserTheme() {
  try { window.AndroidAgentBrowser?.setTheme?.(document.documentElement.dataset.theme !== "light"); } catch (_) {}
}

// ---------------------------------------------------------------- in-app browser bridge (Android)
window.__abDone = (req, ok, data) => { invoke("agent_browser_reply", { req, ok: !!ok, data: String(data ?? "") }).catch(() => {}); };
function wireAgentBrowser() {
  listen("agent-browser", (ev) => {
    const { req, op, arg } = ev.payload || {};
    const br = window.AndroidAgentBrowser;
    if (br && op !== "downloads") noteBrowserUse(op === "open");
    if (!br) { window.__abDone(req, false, "Browser non disponibile su questo dispositivo"); return; }
    try {
      if (op === "open") br.open(req, arg);
      else if (op === "eval") br.eval(req, arg);
      // screenshot, real touches, keys, downloads: same (req, arg) shape in MainActivity.kt
      else if (["shot", "click", "scroll", "drag", "key", "downloads"].includes(op) && typeof br[op] === "function") br[op](req, String(arg ?? ""));
      else window.__abDone(req, false, "operazione non disponibile: aggiorna l'app");
    } catch (e) { window.__abDone(req, false, String(e)); }
  });
  $("btnBrowser")?.addEventListener("click", async () => {
    const br = window.AndroidAgentBrowser;
    if (br) { br.show(!brShown); return; } // the globe shows the browser, or hides it when it is in front
    try {
      if (bpOpen) await invoke("agent_browser_dock", { action: "hide" }); // the page stays: the globe brings it back
      else if (bpDetached) { bpDetached = false; await invoke("agent_browser_dock", { action: "attach" }); }
      else await invoke("open_agent_browser", { url: null });
    } catch (e) { notify(errText(e)); }
  });
  wireBrowserPanel();
  syncBrowserTheme();
  new MutationObserver(syncBrowserTheme).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  updateBrowserBtn();
}

// ---------------------------------------------------------------- docked browser panel (Linux)
// The page is a native webview that Rust lays over #bpSlot: the UI only reports where the slot is.
let bpOpen = false, bpDetached = false, bpCovered = false, bpWatch = null;
function bpReport() {
  const panel = $("browserPanel"), slot = $("bpSlot");
  if (!panel || !slot) return;
  const r = slot.getBoundingClientRect();
  const visible = bpOpen && !panel.hidden && !bpCovered && !document.hidden && r.width > 20 && r.height > 20;
  const z = window.uiNativeZoom || 1; // page zoom (interface size): CSS pixels → window pixels
  invoke("agent_browser_bounds", { x: r.left * z, y: r.top * z, w: r.width * z, h: r.height * z, visible }).catch(() => {});
}
// little room left beside the browser: the Server page goes to one column
function bpNarrow() {
  const main = document.querySelector(".main-area");
  document.querySelector(".app-shell")?.classList.toggle("main-narrow", bpOpen && !!main && main.clientWidth < 720);
}
function setBrowserOpen(open, url) {
  bpOpen = open;
  if (open) brOpened = true;
  clearInterval(bpWatch);
  if (open) bpWatch = setInterval(bpCheckCovered, 250);
  setTimeout(updateBrowserBtn, 0);
  $("browserPanel").hidden = !open;
  document.querySelector(".app-shell")?.classList.toggle("browser-open", open);
  bpNarrow();
  if (url) $("bpUrl").textContent = url;
  requestAnimationFrame(() => requestAnimationFrame(bpReport));
}
// a menu, dialog or popup of the app drawn over the panel would end up under the native page:
// hide the page while something covers it
function bpCheckCovered() {
  if (!bpOpen) return;
  const r = $("bpSlot").getBoundingClientRect();
  const pts = [[0.5, 0.5], [0.08, 0.06], [0.92, 0.06], [0.08, 0.94], [0.92, 0.94], [0.5, 0.1]];
  const panel = $("browserPanel");
  let covered = false;
  for (const [fx, fy] of pts) {
    const top = document.elementFromPoint(r.left + r.width * fx, r.top + r.height * fy);
    if (top && !panel.contains(top) && !top.closest("#toastHost")) { covered = true; break; }
  }
  if (covered !== bpCovered) { bpCovered = covered; bpReport(); }
}
function wireBrowserPanel() {
  const panel = $("browserPanel");
  if (!panel || window.AndroidAgentBrowser) return;
  const shell = document.querySelector(".app-shell");
  const saved = Number(localStorage.getItem("browserWidth") || 0);
  if (saved > 0) shell.style.setProperty("--bw", `${saved}px`);
  listen("agent-browser-dock", (ev) => {
    const p = ev.payload || {};
    if (p.detached) {
      bpDetached = true;
      setBrowserOpen(false);
      notify("Browser aperto in una finestra separata. Premi il globo nella chat per riagganciarlo.", "info", 6000);
      return;
    }
    if (p.open || p.hidden) bpDetached = false;
    if (p.hidden) brOpened = true;
    setBrowserOpen(!!p.open, p.url);
  });
  listen("agent-browser-url", (ev) => { if (ev.payload) $("bpUrl").textContent = ev.payload; });
  const dock = (action) => invoke("agent_browser_dock", { action }).catch((e) => notify(errText(e)));
  $("bpHide").addEventListener("click", () => dock("hide"));
  // closing would take the page away from the agent: while it works, × only hides
  $("bpClose").addEventListener("click", () => {
    if (!agentBrowsing()) { brOpened = false; dock("close"); return; }
    dock("hide");
    notify("Browser nascosto: l'agente continua a usarlo. Per rivederlo premi il globo nella chat.", "info", 5000);
  });
  $("bpDetach").addEventListener("click", () => dock("detach"));
  new ResizeObserver(() => bpReport()).observe($("bpSlot"));
  new ResizeObserver(() => requestAnimationFrame(bpNarrow)).observe(document.querySelector(".main-area"));
  window.addEventListener("resize", bpReport);
  document.addEventListener("visibilitychange", bpReport);
  // drag the left edge to change the width
  const grip = $("bpResize");
  grip.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    grip.setPointerCapture(e.pointerId);
    grip.classList.add("drag");
    bpCovered = true; bpReport(); // the native page would swallow the drag
    const move = (ev) => {
      const w = Math.max(320, Math.min(window.innerWidth - 480, window.innerWidth - ev.clientX));
      shell.style.setProperty("--bw", `${w}px`);
    };
    const up = () => {
      grip.classList.remove("drag");
      grip.removeEventListener("pointermove", move);
      grip.removeEventListener("pointerup", up);
      const w = parseInt(getComputedStyle($("browserPanel")).width, 10);
      if (w) localStorage.setItem("browserWidth", String(w));
      bpCovered = false; bpReport();
    };
    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", up);
  });
}

// ---------------------------------------------------------------- second GPU session
let mediaSnap = null;
let mediaPending = 0; // time of the click on Avvia, until the session answers
function renderMediaSession(s) {
  mediaSnap = s;
  const card = $("mediaSession");
  if (!card) return;
  if (s && (s.isStarting || s.isRunning)) mediaPending = 0;
  // just pressed: "Avvio in corso…" at once, also before the first answer from the session
  if (mediaPending && Date.now() - mediaPending < 20000 && !(s && (s.isStarting || s.isRunning || s.isStopping))) {
    $("msBadge").textContent = "Avvio in corso…";
    $("msBadge").className = "ms-badge warn";
    $("msStart").hidden = true;
    $("msStop").hidden = true;
    return;
  }
  mediaPending = 0;
  const busy = s && (s.isStarting || s.isStopping);
  const on = s && (s.isRunning || s.isStarting);
  $("msBadge").textContent = s && s.badgeText ? prettyStatus(s.badgeText) : "Spenta";
  $("msBadge").className = `ms-badge ${s?.isRunning ? "on" : busy ? "warn" : ""}`;
  $("msStart").hidden = !!on;
  $("msStop").hidden = !on && !busy;
  $("msStop").textContent = s?.isStarting ? "Annulla" : "Spegni";
  $("msModel").disabled = !!on;
  $("msGpu").disabled = !!on;
  renderMediaTab();
}
function fillMediaSelectors() {
  const sm = $("msModel"), sg = $("msGpu");
  if (!sm || !catalog) return;
  const cur = sm.value;
  sm.innerHTML = catalog.models.filter((m) => !hiddenModels().has(m.id) || m.id === cur)
    .map((m) => `<option value="${m.id}">${escapeHtml(m.label)}</option>`).join("");
  const hasOpt = (v) => !!v && [...sm.options].some((o) => o.value === v);
  const saved = localStorage.getItem("msModel");
  const firstMedia = catalog.models.find((m) => m.category !== "llm");
  sm.value = hasOpt(cur) ? cur : (hasOpt(saved) ? saved : (firstMedia?.id || sm.options[0]?.value || ""));
  // "Scelgo io" is only for the first session: its panel is there
  if (!sg.options.length) sg.innerHTML = catalog.gpus.map((g, i) => `<option value="${i}"${g.choose ? " hidden disabled" : ""}>${escapeHtml(g.label)}</option>`).join("");
  sg.value = savedMediaGpu();
  if (snap?.isSignedIn && Array.isArray(snap.eligibleGpus) && snap.eligibleGpus.length) {
    updateMediaGpuEligibility(new Set(snap.eligibleGpus.map((x) => String(x).toUpperCase())));
  }
  updateMediaGpuFit();
}
// Kept by name: the place in the list changes (older versions saved the place)
const GPU_PLACES = ["auto", "together", "fast", "B200", "G4", "H100", "A100-80", "A100-40", "L4", "V100", "T4"];
function savedMediaGpu() {
  const v = localStorage.getItem("msGpu") || "auto";
  const id = /^\d+$/.test(v) ? GPU_PLACES[+v] : v;
  return String(Math.max(0, catalog.gpus.findIndex((g) => g.id === id && !g.choose)));
}
const saveMediaGpu = () => localStorage.setItem("msGpu", catalog.gpus[Number($("msGpu").value)]?.id || "auto");
function updateMediaGpuEligibility(elig) {
  const sg = $("msGpu");
  if (!sg || !catalog?.gpus?.length) return;
  catalog.gpus.forEach((g, idx) => {
    const opt = sg.options[idx];
    if (!opt) return;
    const gpus = Array.isArray(g.gpus) ? g.gpus : [];
    const availGpus = elig ? gpus.filter((x) => elig.has(String(x).toUpperCase())) : gpus;
    const available = !elig || availGpus.length > 0;
    opt.disabled = !available || !!g.choose;
    opt.dataset.small = ""; // the label is written again below: the size check adds its note after
    if (idx === 0 && elig && availGpus.length > 0) {
      opt.textContent = `Auto (${acceptedGpus(g).join(" → ")})`;
    } else {
      opt.textContent = available ? g.label : `${g.label} · non nel piano`;
    }
  });
  const curOpt = sg.options[Number(sg.value)];
  if (curOpt && curOpt.disabled) {
    sg.value = "0";
    saveMediaGpu();
  }
  updateMediaGpuFit();
}
window.updateMediaGpuEligibility = updateMediaGpuEligibility;
// GPUs the chosen model does not fit in (e.g. a big video model on a T4): marked, not choosable
function updateMediaGpuFit() {
  const sg = $("msGpu"), sm = $("msModel");
  if (!sg || !sm || !catalog?.gpus?.length) return;
  const m = catalog.models.find((x) => x.id === sm.value);
  const bad = (g) => !!m && ((m.noT4 && String(g).toUpperCase() === "T4") || (m.excludedGpus || []).some((x) => String(x).toUpperCase() === String(g).toUpperCase()));
  catalog.gpus.forEach((g, idx) => {
    const opt = sg.options[idx];
    if (!opt || idx === 0 || g.choose) return;
    const fits = (g.gpus || []).some((x) => !bad(x));
    if (opt.dataset.small === "1" && fits) { opt.dataset.small = ""; opt.disabled = /non nel piano/.test(opt.textContent); opt.textContent = opt.textContent.replace(/ · troppo piccola per questo modello$/, ""); }
    if (!fits && opt.dataset.small !== "1") { opt.dataset.small = "1"; opt.disabled = true; opt.textContent += " · troppo piccola per questo modello"; }
  });
  const cur = sg.options[Number(sg.value)];
  if (cur && cur.disabled) { sg.value = "0"; saveMediaGpu(); }
}
function wireMediaSession() {
  fillMediaSelectors();
  $("msModel")?.addEventListener("change", () => { localStorage.setItem("msModel", $("msModel").value); updateMediaGpuFit(); });
  window.mediaStartFailed = () => { mediaPending = 0; renderMediaSession(mediaSnap); };
  $("msGpu")?.addEventListener("change", saveMediaGpu);
  $("msStart")?.addEventListener("click", async () => {
    mediaPending = Date.now();
    renderMediaSession(mediaSnap);
    SoundFX.click();
    try {
      await invoke("start_or_switch_server", { modelId: $("msModel").value, gpuIndex: parseInt($("msGpu").value, 10) || 0, gpus: acceptedGpus(gpuOption("msGpu")), slot: "media" });
    } catch (e) { mediaPending = 0; renderMediaSession(mediaSnap); notify(errText(e)); }
    // no answer at all: show the real state again
    setTimeout(() => { if (mediaPending) invoke("get_media_state").then((st) => { mediaPending = 0; renderMediaSession(st); }).catch(() => {}); }, 20000);
  });
  $("msStop")?.addEventListener("click", async () => {
    try { await invoke("stop_server", { slot: "media" }); } catch (e) { notify(errText(e)); }
  });
  listen("media-state-update", (ev) => renderMediaSession(ev.payload));
  invoke("get_media_state").then((s) => renderMediaSession(s)).catch(() => {});
}

// ---------------------------------------------------------------- chat sync between devices (Google Drive)
let syncEnabled = localStorage.getItem("syncChats") !== "false";
let syncTimer = null, syncBusy = false, lastStamp = "";
/** The list after a sync that began at `since`. What was written here in the meantime is newer, and the chats at work
 *  stay as they are (the app does not send them until they are over). */
function adoptChats(merged, since) {
  const here = new Map(savedChats.map((c) => [c.id, c]));
  const mine = (c) => unfinished(c.id) || compactions.has(c.id);
  const out = merged.map((c) => {
    const h = here.get(c.id);
    here.delete(c.id);
    if (h && (mine(h) || (h.updatedAt || 0) > (c.updatedAt || 0))) return h;
    if (h && (h.updatedAt || 0) < (c.updatedAt || 0) && aside.has(c.id)) aside.get(c.id).messages = null; // it went on elsewhere
    return c;
  });
  savedChats = [...[...here.values()].filter((h) => mine(h) || (h.updatedAt || 0) >= since), ...out];
}
async function syncChatsNow() {
  if (!syncEnabled || syncBusy || !snap?.isSignedIn) return;
  syncBusy = true;
  const since = Date.now();
  if ($("syncState") && !$("syncState").dataset.synced) {
    $("syncState").textContent = "Sincronizzazione in corso…";
  }
  try {
    const merged = JSON.parse(await invoke("sync_chats"));
    try { lastStamp = await invoke("sync_remote_stamp"); } catch (_) {}
    if (!Array.isArray(merged)) return;
    adoptChats(merged, since);
    await window.ChatFolders?.load();
    window.Addons?.load();
    window.Providers?.load(); // providers and models chosen on the other devices
    const cur = chatBusy() ? null : savedChats.find((c) => c.id === currentChatId); // never swapped under a running answer
    const shownLast = chatHistory[chatHistory.length - 1]?.id;
    const curLast = cur?.messages?.[cur.messages.length - 1]?.id;
    // the open chat was continued on another device: show the newer copy
    if (cur && curLast && curLast !== shownLast && cur.messages.length > chatHistory.length) {
      chatHistory = cur.messages.map((m) => ({ ...m }));
      recountContext();
      renderChat(true);
    }
    renderChatDrawer();
    try { Studio?.reloadLoras?.(); } catch (_) {}
    try { Studio?.refreshGallery?.(); } catch (_) {} // pictures and videos made on the other devices
    try { await window.applySyncedPrefs?.(); } catch (_) {}
    try { refreshMemoryList(); } catch (_) {}
    if ($("syncState")) { $("syncState").textContent = `Sincronizzate ${new Date().toLocaleTimeString().slice(0, 5)}`; $("syncState").dataset.synced = "1"; }
  } catch (e) {
    $("syncState") && ($("syncState").textContent = `Sincronizzazione non riuscita: ${errText(e)}`);
  } finally {
    syncBusy = false;
  }
}
function scheduleSync(ms = 1500) { clearTimeout(syncTimer); syncTimer = setTimeout(syncChatsNow, ms); }

async function installDsh() {
  const b = $("btnInstallDsh");
  b.disabled = true;
  b.textContent = "Installazione in corso… (1-2 minuti)";
  try {
    const r = await invoke("install_deepseek_harness", { currentUrl: snap?.activeUrl || null });
    notify(r, "ok", 6000);
    await invoke("get_initial_state").then((st) => st?.snapshot && renderSnapshot(st.snapshot));
  } catch (e) {
    notify(errText(e), "warn", 12000);
  } finally {
    b.disabled = false;
    b.textContent = "Installa DeepSeek Harness";
  }
}

async function refreshMemoryList() {
  const box = $("memoryList");
  if (!box) return;
  try {
    const items = await invoke("memory_get");
    if (!Array.isArray(items) || !items.length) {
      box.innerHTML = '<div class="memory-empty">Nessuna nota salvata. Usa /ricorda o chiedi all\'agente di ricordare qualcosa.</div>';
      return;
    }
    box.innerHTML = "";
    for (const m of items) {
      const row = document.createElement("div");
      row.className = "memory-item";
      const txt = document.createElement("span");
      const cat = m.category && m.category !== "generale" ? `[${m.category}] ` : "";
      txt.textContent = cat + (m.text || "");
      const del = document.createElement("button");
      del.className = "btn-mini";
      del.textContent = "×";
      del.title = "Elimina nota";
      del.addEventListener("click", async () => {
        try { await invoke("memory_delete", { id: m.id }); refreshMemoryList(); scheduleSync(800); } catch (_) {}
      });
      row.append(txt, del);
      box.appendChild(row);
    }
  } catch (_) {}
}

function wireChatExtras() {
  const input = $("chatInput");
  input?.addEventListener("input", () => {
    const v = input.value;
    if (v.startsWith("/") && !v.includes("\n")) showSlashMenu(v); else hideSlashMenu();
  });
  input?.addEventListener("blur", () => setTimeout(hideSlashMenu, 120));
  $("goalClear")?.addEventListener("click", () => setGoal(""));
  const chk = $("chkSubagents");
  if (chk) {
    chk.checked = subagentsEnabled;
    chk.addEventListener("change", () => { subagentsEnabled = chk.checked; setChoice("subagentsEnabled", subagentsEnabled); });
  }
  wireAdblock();
  wireAgentBrowser();
  wireMediaSession();
  const sc = $("chkSyncChats");
  if (sc) {
    sc.checked = syncEnabled;
    sc.addEventListener("change", () => { syncEnabled = sc.checked; localStorage.setItem("syncChats", String(syncEnabled)); if (syncEnabled) syncChatsNow(); });
  }
  $("btnInstallDsh")?.addEventListener("click", installDsh);
  $("btnAddMemory")?.addEventListener("click", async () => {
    const inp = $("memoryInput");
    const val = inp?.value.trim();
    if (!val) return;
    try {
      await invoke("memory_put", { text: val, category: "preferenze" });
      inp.value = "";
      refreshMemoryList();
      scheduleSync(800);
      notify("Memoria salvata", "ok", 2200);
    } catch (e) { notify(errText(e), "warn"); }
  });
  $("memoryInput")?.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); $("btnAddMemory")?.click(); } });
  $("btnChatSettings")?.addEventListener("click", () => refreshMemoryList());
  refreshMemoryList();
  setTimeout(syncChatsNow, 2500);
  // near-instant pull: a tiny probe every 8 s, the real download only when the Drive file changed
  setInterval(async () => {
    if (document.hidden || !syncEnabled || syncBusy || !snap?.isSignedIn) return;
    try { const st = await invoke("sync_remote_stamp"); if (st && st !== lastStamp) syncChatsNow(); } catch (_) {}
  }, 8000);
  setInterval(() => { if (!document.hidden) syncChatsNow(); }, 180000);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) scheduleSync(800); });
  renderGoalBar();
}
// after app.js init() has loaded the catalog
function bootChatExtras() {
  if (!catalog?.models?.length) { setTimeout(bootChatExtras, 150); return; }
  wireChatExtras();
}
if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", bootChatExtras);
else bootChatExtras();

// ---------------------------------------------------------------- ad blocking in the agent's browser (adblock.rs)
function wireAdblock() {
  const chk = $("chkAdblock");
  const apply = (st) => {
    if (!st) return;
    if (chk) chk.checked = !!st.enabled;
    if ($("adblockCount")) $("adblockCount").textContent = st.count ? `${st.count.toLocaleString("it-IT")} domini bloccati.` : "";
    // Android: the browser is a native WebView, it reads the list itself
    try { window.AndroidAgentBrowser?.setAdblock?.(st.path || "", !!st.enabled); } catch (_) {}
  };
  const load = () => invoke("adblock_state").then(apply).catch(() => {});
  load();
  setTimeout(load, 90000); // the list is downloaded in the background the first time
  chk?.addEventListener("change", () => {
    invoke("adblock_set", { enabled: chk.checked }).then((st) => {
      apply(st);
      if (typeof scheduleSync === "function") scheduleSync(800);
      notify(chk.checked ? "Pubblicità bloccata nel browser dell'agente (vale dalla prossima pagina aperta)" : "Blocco pubblicità spento", "ok", 3000);
    }).catch((e) => notify(errText(e)));
  });
}
