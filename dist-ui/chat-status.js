// The thin line under the message box: where the agent works (this device, or another one of the user), its folder and its last changes to undo on the left, how much of the context
// came from the cache on the right.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const NAME = { phone: "Telefono", pc: "PC", server: "Server" };
  const phone = () => typeof window.AndroidFileBridge?.pickFolder === "function";
  const mine = () => (phone() ? "phone" : "pc");
  /** Where the agent of the chat on the screen works: [device, is it another one than this]. */
  function where() {
    if (window.Bot?.here()) { const k = Bot.place() || mine(); return [k, k !== mine()]; }
    const r = typeof remoteOpen === "function" ? remoteOpen() : null;
    const d = r ? null : workPlace();
    return r || d ? [(r || d).os === "android" ? "phone" : "pc", true] : [mine(), false];
  }
  const agentOn = () => el("btnAgentMode")?.getAttribute("aria-pressed") === "true";
  const baseName = (p) => String(p || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop() || String(p || "");
  let open = false;
  let folders = false; // the page of the folder, when the menu begins with the devices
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
    const [kind, away] = where();
    f.hidden = !agentOn() || away && !window.Bot?.here(); // the tab behind the message box says it
    f.classList.toggle("away", away);
    const own = window.Bot?.here() ? "" : window.ChatFolders?.nameOf?.((typeof remoteOpen === "function" && remoteOpen()?.device) || workPlace()?.id || ChatFolders.me()) || ""; // its name; until it is known, what it is
    if (f.dataset.kind !== kind + own) { f.dataset.kind = kind + own; el("csPlace").innerHTML = `${Places.glyph(kind === "phone" ? "phone" : "pc", 15)}<b${own || kind === "pc" ? " data-no-i18n" : ""}>${esc(own || NAME[kind])}</b>`; }
    const dir = window.Bot?.here() ? Bot.home() : activeWorkspaceDir; // the bot has a folder of its own
    const name = away && !window.Bot?.here() ? "" : baseName(dir); // the folder of the other device is not known here
    if (el("csFolderTxt").textContent !== name) el("csFolderTxt").textContent = name;
    f.title = away ? (kind === "phone" ? "L'agente lavora sul telefono" : "L'agente lavora sul PC") : dir ? `Cartella dell'agente: ${dir}` : "Cartella dell'agente";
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
    // on which device the chat works, when there is more than this one; the folder has a page of its own, or the list would be endless
    const l = window.ChatFolders?.workers?.() || [], on = workPlace()?.id || l.find((d) => d.me)?.id;
    if (l.length > 1 && !anchor && !folders) {
      return `<div class="dd-title">Lavora su</div><div class="pl-list" role="listbox" aria-label="Lavora su">` + l.map((d) => Places.row({ icon: Places.kindOf(d), name: d.kind, sub: d.label ? `<span>${d.label}</span>` : "", on: d.id === on, attr: `role="option" aria-selected="${d.id === on}" data-device="${esc(d.id)}"` })).join("") + `</div><div class="pl-foot">` +
        (workPlace() ? `<p>Usa la cartella scelta lì. Prometio deve essere aperto su quel dispositivo.</p>` : Places.row({ icon: "folder", name: baseName(activeWorkspaceDir), sub: "<span>Cartella dell'agente</span>", attr: 'data-act="folder"', end: "next" })) + `</div>`;
    }
    const places = folders ? `<button type="button" class="pl-back" data-act="devices">${Places.glyph("back", 20)}<span>Lavora su</span></button>` : "";
    return places + `<div class="dd-title">Cartella dell'agente</div>` + row(`data-act="stay"`, baseName(activeWorkspaceDir), activeWorkspaceDir, true) + held + own +
      others.map((p) => row(`data-use="${esc(p)}"`, baseName(p), p)).join("") +
      `<div class="cs-acts"><button class="dd-item" data-act="pick"><span>Scegli un'altra cartella</span></button>` +
      (phone() ? `<button class="dd-item" data-act="app"><span>Usa quella dell'app</span></button>` : `<button class="dd-item" data-act="show"><span>Apri nel gestore file</span></button>`) + `</div>`;
  }
  function render() { el("csPop").innerHTML = menuHtml(); }
  /** From a page of the menu to the other: the window takes its new height while the new page comes from its side. */
  function turn(way) {
    const pop = el("csPop"), h = pop.offsetHeight, old = pop.cloneNode(true);
    render();
    place();
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    pop.classList.remove("drop-in"); // its content would be born a second time
    const now = pop.offsetHeight, kids = [...pop.children];
    // the old page goes out while the new one comes in: never an empty window
    const ghost = document.createElement("div");
    ghost.className = "cs-ghost";
    ghost.setAttribute("aria-hidden", "true");
    ghost.inert = true;
    for (const x of old.querySelectorAll("[id]")) x.removeAttribute("id");
    ghost.append(...old.children);
    pop.append(ghost);
    ghost.animate([{ opacity: 1, transform: "none" }, { opacity: 0, transform: `translateX(${-24 * way}px)` }], { duration: 90, easing: "linear", fill: "forwards" }).finished.catch(() => {}).then(() => ghost.remove());
    pop.animate([{ height: `${h}px` }, { height: `${now}px` }], { duration: 300, easing: "cubic-bezier(.05, .7, .1, 1)" });
    for (const c of kids) c.animate([{ opacity: 0, transform: `translateX(${24 * way}px)` }, { opacity: 1, transform: "none" }], { duration: 260, delay: 80, fill: "backwards", easing: "cubic-bezier(.05, .7, .1, 1)" });
  }
  let anchor = null; // the button it was opened from, when it is not the one under the chat (the Settings)
  function place() {
    const r = (anchor || (!el("csFolder").hidden ? el("csFolder") : !el("placeBar").hidden ? el("placeBar").firstElementChild : el("btnTools"))).getBoundingClientRect();
    const m = 12, w = Math.min(340, innerWidth - 2 * m), up = r.top > innerHeight / 2;
    Object.assign(el("csPop").style, { width: `${w}px`, left: `${Math.max(m, Math.min(r.left, innerWidth - w - m))}px`, top: up ? "auto" : `${r.bottom + 8}px`, bottom: up ? `${innerHeight - r.top + 8}px` : "auto", maxHeight: `${Math.max(200, (up ? r.top : innerHeight - r.bottom) - 2 * m)}px` });
  }
  async function openMenu(from) {
    if (open) { close(); return; }
    if (window.Bot?.here() && !(from instanceof Element && from !== el("csFolder"))) { Bot.openHome(); return; }
    if (remoteOpen()) { notify(where()[0] === "phone" ? "Questa chat lavora sul telefono: usa i file di lì" : "Questa chat lavora sul PC: usa i file di lì", "info", 3500); return; }
    anchor = from instanceof Element && from !== el("csFolder") ? from : null;
    el("csLayer").classList.toggle("over", !!anchor);
    try { activeWorkspaceDir = await invoke("get_workspace_dir"); } catch (_) {}
    await readSafety();
    open = true;
    view = null;
    folders = false;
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
    if (b.dataset.device) { close(); chooseWork(b.dataset.device); return; }
    if (b.dataset.act === "folder" || b.dataset.act === "devices") { folders = b.dataset.act === "folder"; turn(folders ? 1 : -1); return; }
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
    card.insertAdjacentHTML("afterend", `<div class="chat-status" id="chatStatus"><button class="cs-folder" id="csFolder" aria-haspopup="dialog" aria-expanded="false" hidden><span class="cs-place" id="csPlace"></span><span id="csFolderTxt" data-no-i18n></span></button><span class="cs-cache" id="csCache"></span></div>`);
    document.body.insertAdjacentHTML("beforeend", `<div class="hub-pop-layer" id="csLayer" hidden><div class="hub-pop dd-menu open tools-pop" id="csPop" role="dialog" aria-label="Cartella dell'agente"></div></div>`);
    el("csFolder").after(el("btnUndoEdit"));
    el("csFolder").addEventListener("click", () => openMenu());
    el("csPop").addEventListener("click", onClick);
    el("csPop").addEventListener("keydown", (e) => Places.arrows(e, el("csPop")));
    el("csLayer").addEventListener("click", (e) => { if (e.target === el("csLayer")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && open) { e.preventDefault(); close(); } });
    window.addEventListener("resize", () => { if (open) place(); });
    new MutationObserver(sync).observe(el("btnAgentMode"), { attributes: true, attributeFilter: ["aria-pressed"] });
    invoke("get_workspace_dir").then((p) => { activeWorkspaceDir = p; remember(p); sync(); }).catch(() => {});
    readSafety();
    sync();
  }
  window.ChatStatus = { sync, where, remember, openMenu, safety: () => safety, readSafety };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
