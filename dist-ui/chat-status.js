// The thin line under the message box: the agent's folder and its last changes to undo on the left, how much of the context
// came from the cache on the right.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const FOLDER = `<svg class="ic" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>`;
  const phone = () => typeof window.AndroidFileBridge?.pickFolder === "function";
  const agentOn = () => el("btnAgentMode")?.getAttribute("aria-pressed") === "true";
  const baseName = (p) => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || String(p || "");
  let open = false;
  let view = null; // null = the short menu; otherwise the folder being looked into

  function recent() { try { return JSON.parse(localStorage.getItem("recentFolders") || "[]"); } catch (_) { return []; } }
  function remember(p) {
    if (p) localStorage.setItem("recentFolders", JSON.stringify([p, ...recent().filter((x) => x !== p)].slice(0, 6)));
  }

  // ---- cache of the last answer that says something about it
  function cacheInfo() {
    if (typeof chatHistory === "undefined") return null;
    for (let i = chatHistory.length - 1; i >= 0; i--) {
      const m = chatHistory[i];
      if (m.role !== "assistant" || !m.promptTokens) continue;
      if (!m.cacheUse && m.cacheTokens != null) continue; // up to 1.0.90: only the last request of the answer, misleading
      if (!m.cacheUse?.prompt && m.isStreaming) return null; // known after the first step
      if (!m.cacheUse?.prompt) return { txt: "cache n.d.", tip: "Il servizio di questo modello non dice quanti token ha riusato dalla cache" };
      const { cached, prompt } = m.cacheUse;
      const pc = Math.min(100, Math.round((cached / prompt) * 100));
      return { txt: `cache ${pc}% · ${fmtTok(cached)} / ${fmtTok(prompt)}`, tip: "Token del contesto riusati dalla cache in tutti i passi dell'ultima risposta: non ricalcolati" };
    }
    return null;
  }

  function sync() {
    const c = el("csCache"), f = el("csFolder");
    if (!c || !f) return;
    const info = cacheInfo();
    const txt = info?.txt || "";
    if (c.textContent !== txt) c.textContent = txt;
    c.title = info?.tip || "";
    f.hidden = !agentOn();
    const dir = window.Bot?.here() ? Bot.home() : activeWorkspaceDir; // the bot has a folder of its own
    const name = baseName(dir);
    if (el("csFolderTxt").textContent !== name) el("csFolderTxt").textContent = name;
    f.title = dir ? `Cartella dell'agente: ${dir}` : "Cartella dell'agente";
  }

  // ---- what holds the agent on this device (fence.rs)
  let safety = null;
  async function readSafety() {
    try { safety = await invoke("agent_safety"); } catch (_) {}
    const auto = document.querySelector('#permMenu .dd-item[data-perm="auto"] small'), full = document.querySelector('#permMenu .dd-item[data-perm="full"] small');
    if (!safety || !auto || !full) return;
    if (safety.fence) auto.textContent = "lavora da solo nella sua cartella, chiuso in un recinto; chiede per il resto";
    if (safety.system !== "android") full.textContent = "legge e cambia tutto quello che puoi tu, chiavi comprese, senza chiedere";
  }

  // ---- folder menu
  const row = (attr, name, sub, sel) => `<button class="dd-item${sel ? " selected" : ""}" ${attr}><span data-no-i18n>${esc(name)}</span>${sub ? `<small data-no-i18n>${esc(sub)}</small>` : ""}</button>`;
  function menuHtml() {
    if (view) {
      const dirs = view.dirs.map((d) => row(`data-go="${esc(d.path)}"`, d.name)).join("");
      return `<div class="dd-title">Scegli la cartella</div><div class="cs-path" data-no-i18n>${esc(view.path || "PC")}</div>` +
        `<div class="cs-list">${view.parent != null ? `<button class="dd-item" data-go="${esc(view.parent)}"><span>↑ Cartella sopra</span></button>` : ""}${dirs || `<div class="cs-none">Nessuna cartella qui dentro</div>`}</div>` +
        `<div class="cs-foot"><button class="btn-chip" data-act="back">Indietro</button><button class="btn-primary" data-use="${esc(view.path)}"${view.path ? "" : " disabled"}>Usa questa</button></div>`;
    }
    const others = recent().filter((p) => p !== activeWorkspaceDir).slice(0, 4);
    // what holds the agent here, and a folder of its own when this one is full of other things
    const held = safety?.fence ? `<div class="tools-hint">I programmi che avvia scrivono solo qui dentro: lo fa rispettare il sistema.</div>` : "";
    const own = safety?.wide ? `<button class="dd-item cs-own" data-use="${esc(safety.own)}"><span>Dagli una cartella tutta sua</span><small>così i tuoi documenti restano fuori</small></button>` : "";
    return `<div class="dd-title">Cartella dell'agente</div>` + row(`data-act="stay"`, baseName(activeWorkspaceDir), activeWorkspaceDir, true) + held + own +
      others.map((p) => row(`data-use="${esc(p)}"`, baseName(p), p)).join("") +
      `<div class="cs-acts"><button class="dd-item" data-act="pick"><span>Scegli un'altra cartella</span></button>` +
      (phone() ? `<button class="dd-item" data-act="app"><span>Usa quella dell'app</span></button>` : `<button class="dd-item" data-act="show"><span>Apri nel gestore file</span></button>`) + `</div>`;
  }
  function render() { el("csPop").innerHTML = menuHtml(); }
  let anchor = null; // the button it was opened from, when it is not the one under the chat (the Settings)
  function place() {
    const r = (anchor || (el("csFolder").hidden ? el("btnTools") : el("csFolder"))).getBoundingClientRect();
    const m = 12, w = Math.min(340, innerWidth - 2 * m), up = r.top > innerHeight / 2;
    Object.assign(el("csPop").style, { width: `${w}px`, left: `${Math.max(m, Math.min(r.left, innerWidth - w - m))}px`, top: up ? "auto" : `${r.bottom + 8}px`, bottom: up ? `${innerHeight - r.top + 8}px` : "auto", maxHeight: `${Math.max(200, (up ? r.top : innerHeight - r.bottom) - 2 * m)}px` });
  }
  async function openMenu(from) {
    if (open) { close(); return; }
    if (window.Bot?.here() && !(from instanceof Element && from !== el("csFolder"))) { Bot.openHome(); return; }
    anchor = from instanceof Element && from !== el("csFolder") ? from : null;
    el("csLayer").classList.toggle("over", !!anchor);
    try { activeWorkspaceDir = await invoke("get_workspace_dir"); } catch (_) {}
    await readSafety();
    open = true;
    view = null;
    render();
    const layer = el("csLayer");
    layer.hidden = false;
    layer.classList.remove("closing");
    place();
    if (window.Drop) Drop.open(el("csPop"), anchor || el("csFolder"));
    el("csFolder").setAttribute("aria-expanded", "true");
  }
  function close() {
    if (!open) return;
    open = false;
    el("csFolder").setAttribute("aria-expanded", "false");
    el("csLayer").classList.add("closing");
    setTimeout(() => { if (!open) { el("csLayer").hidden = true; el("csLayer").classList.remove("closing"); } }, 140);
  }
  async function go(path) {
    try { view = await invoke("list_folders", { path }); render(); } catch (e) { notify(errText(e), "warn"); }
  }
  async function onClick(e) {
    const b = e.target.closest("button");
    if (!b) return;
    if (b.dataset.go != null) return go(b.dataset.go);
    if (b.dataset.use) { close(); return setWorkspace(b.dataset.use); }
    const act = b.dataset.act;
    if (act === "back") { view = null; render(); return; }
    if (act === "pick" && !phone()) return go(activeWorkspaceDir);
    close();
    if (act === "pick") pickPhoneFolder();
    else if (act === "app") setWorkspace("");
    else if (act === "show") openLocalPath(activeWorkspaceDir).catch((err) => notify(`Impossibile aprire la cartella: ${errText(err)}`, "warn"));
  }

  function wire() {
    const card = document.querySelector(".composer-card");
    if (!card || el("chatStatus")) return;
    card.insertAdjacentHTML("afterend", `<div class="chat-status" id="chatStatus"><button class="cs-folder" id="csFolder" aria-haspopup="dialog" aria-expanded="false" hidden>${FOLDER}<span id="csFolderTxt" data-no-i18n></span></button><span class="cs-cache" id="csCache"></span></div>`);
    document.body.insertAdjacentHTML("beforeend", `<div class="hub-pop-layer" id="csLayer" hidden><div class="hub-pop dd-menu open tools-pop" id="csPop" role="dialog" aria-label="Cartella dell'agente"></div></div>`);
    el("csFolder").after(el("btnUndoEdit"));
    el("csFolder").addEventListener("click", () => openMenu());
    el("csPop").addEventListener("click", onClick);
    el("csLayer").addEventListener("click", (e) => { if (e.target === el("csLayer")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && open) { e.preventDefault(); close(); } });
    window.addEventListener("resize", () => { if (open) place(); });
    new MutationObserver(sync).observe(el("btnAgentMode"), { attributes: true, attributeFilter: ["aria-pressed"] });
    invoke("get_workspace_dir").then((p) => { activeWorkspaceDir = p; remember(p); sync(); }).catch(() => {});
    readSafety();
    sync();
  }
  window.ChatStatus = { sync, remember, openMenu, safety: () => safety, readSafety };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
