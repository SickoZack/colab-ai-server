// The list of saved chats: pinned ones first, then the folders, then the rest by date.
// Folders and places are preferences ("chatFolder:<id>", "chatPlace:<chat id>"), so they reach every device
// through the normal sync and never touch the chats themselves.
(() => {
  const CHEV = `<svg class="ic df-chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 6l6 6-6 6"/></svg>`;
  const PIN = `<svg class="ic" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 4h6l-1 6 4 4H6l4-4zM12 14v6"/></svg>`;
  const DOTS = `<svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>`;
  const KEEP = 100; // the newest chats kept, besides every pinned one and every one in a folder (same rule in sync.rs)
  let folders = [];          // [{ id, name, order }]
  const places = new Map();  // chat id → { folder, pinned, title }

  async function load() {
    let prefs = [];
    try { prefs = await invoke("prefs_get"); } catch (_) { return; }
    if (!Array.isArray(prefs)) return;
    folders = prefs.filter((p) => p.id?.startsWith("chatFolder:") && !p.deleted).map((p) => ({ id: p.id.slice(11), name: p.name || "", order: p.order || 0 }));
    folders.sort((a, b) => a.order - b.order || a.name.localeCompare(b.name));
    places.clear();
    for (const p of prefs) if (p.id?.startsWith("chatPlace:")) places.set(p.id.slice(10), { folder: p.folder || "", pinned: !!p.pinned, title: p.title || "" });
  }
  const put = (entry) => invoke("prefs_put", { entry }).then(() => { if (typeof scheduleSync === "function") scheduleSync(); }).catch((e) => notify(errText(e), "warn"));
  function placeOf(id) {
    const p = places.get(id) || { folder: "", pinned: false, title: "" };
    return p.folder && !folders.some((f) => f.id === p.folder) ? { ...p, folder: "" } : p; // folder deleted: back outside
  }
  function setPlace(id, change) {
    const p = { ...placeOf(id), ...change };
    places.set(id, p);
    put({ id: `chatPlace:${id}`, ...p });
    render();
  }
  function saveFolder(f) { put({ id: `chatFolder:${f.id}`, name: f.name, order: f.order }); }
  async function newFolder() {
    const name = await askText("Nome della cartella", "", "Crea");
    if (!name) return null;
    const f = { id: `f${Date.now().toString(36)}`, name, order: Math.max(0, ...folders.map((x) => x.order)) + 1 };
    folders.push(f);
    saveFolder(f);
    render();
    return f;
  }
  const titleOf = (c) => placeOf(c.id).title || c.title || "Chat";

  function trim(list) {
    let n = 0;
    return [...list].sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0)).filter((c) => { const p = placeOf(c.id); return p.pinned || p.folder || n++ < KEEP; });
  }

  // ---- list
  const closed = () => { try { return new Set(JSON.parse(localStorage.getItem("closedFolders") || "[]")); } catch (_) { return new Set(); } };
  /** Under the title: what the chat is doing now, else how long it is and when it was. */
  function metaHtml(c, dt) {
    const now = liveState(c.id);
    return now ? `<span class="drawer-item-meta lc-now" data-state="${now[0]}"><i class="lc-mark" aria-hidden="true"></i><span>${now[1]}</span></span>`
      : `<span class="drawer-item-meta">${c.messages?.length || 0} msg · ${dt}</span>`;
  }
  /** How many are at work, and how many the model in use can follow. */
  function workLine() {
    const runs = snap?.chatRuns || [], places = snap?.chatPlaces || 0;
    if (!runs.length || !places) return "";
    const line = runs.filter((r) => r.waiting).length;
    return `<div class="df-work"><b>${runs.length - line} chat al lavoro</b>${line ? `<b>${line} in coda</b>` : ""}<span>${places === 1 ? "Questo modello ne segue una alla volta" : `Questo modello ne segue ${places} insieme`}</span></div>`;
  }
  function itemHtml(c) {
    const dt = new Date(c.updatedAt || Date.now()).toLocaleDateString(I18N.locale, { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" });
    return `<div class="drawer-item${c.id === currentChatId ? " active" : ""}" data-chat="${escapeHtml(c.id)}"><button class="drawer-item-main" data-open><span class="drawer-item-title" data-no-i18n>${escapeHtml(titleOf(c))}</span>${metaHtml(c, dt)}</button><button class="drawer-more" data-more aria-label="Altro" title="Altro">${DOTS}</button></div>`;
  }
  let drawn = null; // the list as it is now: the same one is not drawn again
  let waiting = 0;
  const free = window.requestIdleCallback ? (f) => requestIdleCallback(f, { timeout: 900 }) : (f) => setTimeout(f, 250);
  /** `now`: it is about to be seen. Closed, it is brought up to date when there is nothing else to do. */
  function render(now) {
    const list = $("chatDrawerList");
    if (!list) return;
    if (now !== true && !$("chatDrawerBackdrop").classList.contains("open")) { waiting ||= free(() => { waiting = 0; render(true); }); return; }
    const query = $("chatFind")?.value.trim();
    if (query) { const h = findHtml(query); if (drawn !== h) { list.innerHTML = drawn = h; list.scrollTop = 0; } return; }
    if (!savedChats.length && !folders.length) { list.innerHTML = drawn = `<div class="dg-empty">Nessuna chat salvata.</div>`; return; }
    const chats = [...savedChats].sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0));
    const pinned = chats.filter((c) => placeOf(c.id).pinned);
    const shut = closed();
    let h = workLine();
    if (pinned.length) h += `<div class="df-group" data-drop="pin"><div class="df-title">${PIN}<span>Fissate</span></div>${pinned.map(itemHtml).join("")}</div>`;
    for (const f of folders) {
      const inside = chats.filter((c) => { const p = placeOf(c.id); return p.folder === f.id && !p.pinned; });
      const isShut = shut.has(f.id);
      h += `<div class="df-group df-folder${isShut ? " shut" : ""}" data-drop="f:${escapeHtml(f.id)}" data-folder="${escapeHtml(f.id)}"><div class="df-head"><button class="df-toggle" data-toggle aria-expanded="${!isShut}">${CHEV}<span class="df-name" data-no-i18n>${escapeHtml(f.name)}</span><span class="df-count">${inside.length}</span></button><button class="drawer-more" data-more aria-label="Altro" title="Altro">${DOTS}</button></div>` +
        (isShut ? "" : `<div class="df-body">${inside.map(itemHtml).join("") || `<div class="df-none">Vuota: trascina qui una chat</div>`}</div>`) + `</div>`;
    }
    const rest = chats.filter((c) => { const p = placeOf(c.id); return !p.pinned && !p.folder; });
    h += `<div class="df-group" data-drop="out">${pinned.length || folders.length ? `<div class="df-title"><span>Altre chat</span></div>` : ""}${rest.map(itemHtml).join("")}</div>`;
    if (drawn === h) return;
    const top = list.scrollTop;
    list.innerHTML = drawn = h;
    list.scrollTop = top;
  }

  // ---- actions
  function openChat(chat) {
    closeChatDrawer();
    showChat(chat);
  }
  async function saveAll(failText) {
    try {
      await invoke("save_chats", { jsonData: JSON.stringify(savedChats) });
      if (typeof scheduleSync === "function") scheduleSync();
    } catch (e) { notify(`${failText}: ${errText(e)}`, "warn"); }
  }
  async function deleteChat(chat) {
    if (!(await askConfirm("Eliminare questa chat? Sparisce da tutti i tuoi dispositivi.", "Elimina"))) return;
    drop(chat.id);
  }
  function drop(id) {
    invoke("stop_chat_stream", { chatId: id }).catch(() => {}); // the answer, and the commands it left running
    if (currentChatId === id) startNewChat();
    aside.delete(id);
    renderLiveStrip();
    savedChats = savedChats.filter((c) => c.id !== id);
    render();
    saveAll("Eliminazione chat non salvata su disco");
  }
  /** A chat just deleted comes back, on the other devices too. */
  function restore(chat) {
    const c = { ...chat, updatedAt: Date.now() };
    savedChats = [c, ...savedChats.filter((x) => x.id !== c.id)];
    render();
    saveAll("Le chat non sono state salvate su disco");
    openChat(c);
  }
  async function deleteFolder(f) {
    if (!(await askConfirm("Eliminare la cartella? Le chat che contiene restano, tra le altre chat.", "Elimina"))) return;
    folders = folders.filter((x) => x !== f);
    put({ id: `chatFolder:${f.id}`, name: f.name, deleted: true });
    render();
  }
  function moveFolder(f, by) {
    const i = folders.indexOf(f), j = i + by;
    if (j < 0 || j >= folders.length) return;
    folders.splice(i, 1);
    folders.splice(j, 0, f);
    folders.forEach((x, k) => { if (x.order !== k + 1) { x.order = k + 1; saveFolder(x); } });
    render();
  }

  // ---- menu of a chat or of a folder
  function popMenu(anchor, title, rows) {
    document.querySelector(".df-layer")?.remove();
    const layer = document.createElement("div");
    layer.className = "hub-pop-layer df-layer";
    layer.innerHTML = `<div class="hub-pop dd-menu open df-pop" role="menu"><div class="dd-title">${title}</div>${rows.map((r, i) => `<button class="dd-item${r.on ? " selected" : ""}${r.danger ? " danger" : ""}" role="menuitem" data-i="${i}"${r.off ? " disabled" : ""}><span${r.raw ? " data-no-i18n" : ""}>${escapeHtml(r.name)}</span></button>`).join("")}</div>`;
    document.body.append(layer);
    const pop = layer.firstElementChild, r = anchor.getBoundingClientRect(), m = 12, w = Math.min(250, innerWidth - 2 * m);
    pop.style.width = `${w}px`;
    pop.style.left = `${Math.max(m, Math.min(r.right - w, innerWidth - w - m))}px`;
    const below = innerHeight - r.bottom - m, h = pop.scrollHeight;
    if (below >= h || below >= r.top) { pop.style.top = `${r.bottom + 4}px`; pop.style.maxHeight = `${below - 4}px`; } else { pop.style.bottom = `${innerHeight - r.top + 4}px`; pop.style.maxHeight = `${r.top - m - 4}px`; }
    if (window.Drop) Drop.open(pop, anchor);
    const close = () => { layer.remove(); document.removeEventListener("keydown", key, true); };
    const key = (e) => { if (e.key === "Escape") { e.stopPropagation(); close(); } };
    document.addEventListener("keydown", key, true);
    layer.addEventListener("click", (e) => {
      const b = e.target.closest("[data-i]");
      if (b) { close(); rows[Number(b.dataset.i)].run(); } else if (e.target === layer) close();
    });
  }
  function moveMenu(anchor, chat) {
    const p = placeOf(chat.id);
    popMenu(anchor, "Sposta in", [
      ...folders.map((f) => ({ name: f.name, raw: true, on: p.folder === f.id, run: () => setPlace(chat.id, { folder: f.id, pinned: false }) })),
      ...(p.folder ? [{ name: "Fuori dalle cartelle", run: () => setPlace(chat.id, { folder: "" }) }] : []),
      { name: "Nuova cartella", run: async () => { const f = await newFolder(); if (f) setPlace(chat.id, { folder: f.id, pinned: false }); } },
    ]);
  }
  function chatMenu(anchor, chat) {
    const p = placeOf(chat.id);
    popMenu(anchor, "Chat", [
      { name: p.pinned ? "Non fissare più" : "Fissa in alto", run: () => setPlace(chat.id, { pinned: !p.pinned }) },
      { name: "Sposta in una cartella", run: () => moveMenu(anchor.isConnected ? anchor : document.querySelector(`[data-chat="${CSS.escape(chat.id)}"] [data-more]`) || $("chatDrawerList"), chat) },
      { name: "Rinomina", run: async () => { const t = await askText("Nome della chat", titleOf(chat), "Salva"); if (t) setPlace(chat.id, { title: t }); } },
      { name: "Elimina", danger: true, run: () => deleteChat(chat) },
    ]);
  }
  function folderMenu(anchor, f) {
    const i = folders.indexOf(f);
    popMenu(anchor, "Cartella", [
      { name: "Rinomina", run: async () => { const t = await askText("Nome della cartella", f.name, "Salva"); if (t) { f.name = t; saveFolder(f); render(); } } },
      { name: "Sposta su", off: i === 0, run: () => moveFolder(f, -1) },
      { name: "Sposta giù", off: i === folders.length - 1, run: () => moveFolder(f, 1) },
      { name: "Elimina cartella", danger: true, run: () => deleteFolder(f) },
    ]);
  }

  // ---- dragging a chat onto a folder: mouse at once, finger after a long press (so the list still scrolls)
  let drag = null, justDragged = 0;
  function startDrag() {
    const r = drag.item.getBoundingClientRect();
    drag.on = true;
    drag.ghost = document.createElement("div");
    drag.ghost.className = "df-ghost";
    drag.ghost.textContent = drag.item.querySelector(".drawer-item-title").textContent;
    drag.ghost.style.maxWidth = `${r.width - 40}px`;
    document.body.append(drag.ghost);
    drag.item.classList.add("dragging");
    $("chatDrawerList").classList.add("is-dragging");
    if (drag.touch) navigator.vibrate?.(12);
    moveDrag(drag.x, drag.y);
  }
  function moveDrag(x, y) {
    drag.ghost.style.transform = `translate(${x + 10}px, ${y - 18}px)`;
    const list = $("chatDrawerList"), b = list.getBoundingClientRect();
    if (y < b.top + 36) list.scrollTop -= 8; else if (y > b.bottom - 36) list.scrollTop += 8;
    const over = document.elementFromPoint(x, y)?.closest?.("[data-drop]") || null;
    if (over !== drag.over) { drag.over?.classList.remove("drop-on"); over?.classList.add("drop-on"); drag.over = over; }
  }
  function endDrag(drop) {
    if (!drag) return;
    clearTimeout(drag.timer);
    const d = drag;
    drag = null;
    if (!d.on) return;
    justDragged = Date.now();
    d.ghost.remove();
    d.item.classList.remove("dragging");
    d.over?.classList.remove("drop-on");
    $("chatDrawerList").classList.remove("is-dragging");
    const to = drop && d.over?.dataset.drop;
    if (!to) return;
    if (to === "pin") setPlace(d.id, { pinned: true });
    else setPlace(d.id, { pinned: false, folder: to === "out" ? "" : to.slice(2) });
  }

  function wire() {
    const list = $("chatDrawerList");
    if (!list || list.dataset.wired) return;
    list.dataset.wired = "1";
    const nu = $("btnDrawerNewChat");
    const line = document.createElement("div");
    line.className = "df-new";
    nu.replaceWith(line);
    line.append(nu);
    line.insertAdjacentHTML("beforeend", `<button class="icon-btn" id="btnNewFolder" aria-label="Nuova cartella" title="Nuova cartella"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.500v5M9.500 13h5"/></svg></button>`);
    $("btnNewFolder").addEventListener("click", newFolder);
    list.addEventListener("click", (e) => {
      if (Date.now() - justDragged < 350) return;
      const chat = savedChats.find((c) => c.id === e.target.closest("[data-chat]")?.dataset.chat);
      const folder = folders.find((f) => f.id === e.target.closest("[data-folder]")?.dataset.folder);
      const more = e.target.closest("[data-more]");
      if (more) { if (chat) chatMenu(more, chat); else if (folder) folderMenu(more, folder); }
      else if (chat) { openChat(chat); const m = e.target.closest("[data-msg]")?.dataset.msg; if (m) showMessage(m); }
      else if (folder && e.target.closest("[data-toggle]")) {
        const s = closed();
        if (!s.delete(folder.id)) s.add(folder.id);
        localStorage.setItem("closedFolders", JSON.stringify([...s]));
        render();
      }
    });
    list.addEventListener("pointerdown", (e) => {
      const item = e.target.closest("[data-chat]");
      if (!item || e.button || e.target.closest("[data-more]") || item.classList.contains("df-hit")) return;
      drag = { item, id: item.dataset.chat, x: e.clientX, y: e.clientY, touch: e.pointerType !== "mouse", on: false };
      if (drag.touch) drag.timer = setTimeout(() => { if (drag) startDrag(); }, 420);
    });
    document.addEventListener("pointermove", (e) => {
      if (!drag) return;
      const far = Math.hypot(e.clientX - drag.x, e.clientY - drag.y) > 7;
      if (!drag.on) {
        if (!far) return;
        if (drag.touch) { endDrag(false); return; } // it is a scroll
        startDrag();
      }
      moveDrag(e.clientX, e.clientY);
    });
    list.addEventListener("touchmove", (e) => { if (drag?.on) e.preventDefault(); }, { passive: false });
    list.addEventListener("contextmenu", (e) => { if (drag?.touch) e.preventDefault(); });
    document.addEventListener("pointerup", () => endDrag(true));
    document.addEventListener("pointercancel", () => endDrag(false));
    load().then(render);
  }
  window.ChatFolders = { rename: (id, title) => setPlace(id, { title }), load, render, trim, titleOf, drop, restore, save: () => saveAll("Le chat non sono state salvate su disco") };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
