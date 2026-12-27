// Composer tools behind one "+" button: attachments, Agente / Web / Deep, search focus and agent permissions.
// The original buttons stay in the page (hidden) and keep their own logic: this panel only clicks them.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (s) => String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const on = (id) => el(id)?.getAttribute("aria-pressed") === "true";
  const PERM_SHORT = { plan: "Solo lettura", ask: "Chiedi", auto: "Auto", full: "Completo" };
  const TOGGLES = [
    ["btnAgentMode", "Agente", "apre, crea e modifica file e programmi sul PC"],
    ["btnWebSearch", "Web", "cerca sul web e legge le pagine"],
    ["btnDeepResearch", "Deep Research", "ricerca approfondita con piano, più ricercatori e report"],
  ];
  let open = false;

  function popHtml() {
    // "Allega file" has its own paperclip button next to "+": the menu keeps only the tools
    let h = `<div class="dd-title">Strumenti</div>`;
    for (const [id, name, sub] of TOGGLES) {
      h += `<button class="dd-item tools-row tools-toggle" data-toggle="${id}" role="switch" aria-checked="${on(id)}"><span>${esc(name)}</span><small>${esc(sub)}</small><span class="tools-switch${on(id) ? " on" : ""}"></span></button>`;
    }
    if (on("btnWebSearch") || on("btnDeepResearch")) {
      h += `<div class="dd-title">Dove cercare <em>· anche più di uno</em></div><div class="tools-chips">`;
      document.querySelectorAll("#focusMenu .dd-item[data-focus]").forEach((b) => {
        h += `<button class="btn-chip${b.classList.contains("selected") ? " selected" : ""}" aria-pressed="${b.classList.contains("selected")}" data-focus="${esc(b.dataset.focus)}">${esc(b.querySelector("span")?.textContent || b.dataset.focus)}</button>`;
      });
      h += `</div>`;
    }
    if (on("btnAgentMode")) {
      const cur = localStorage.getItem("agentPermission") || "auto";
      h += `<div class="dd-title">Permessi dell'agente</div><div class="tools-chips">`;
      for (const [k, v] of Object.entries(PERM_SHORT)) h += `<button class="btn-chip${k === cur ? " selected" : ""}" aria-pressed="${k === cur}" data-perm="${k}">${esc(v)}</button>`;
      h += `</div><div class="tools-hint">${esc(document.querySelector(`#permMenu .dd-item[data-perm="${cur}"] small`)?.textContent || "")}</div>`;
      const dir = String(activeWorkspaceDir || "").replace(/[\\/]+$/, "").split(/[\\/]/).pop();
      h += `<button class="dd-item" data-folder><span>Cartella dell'agente</span><small data-no-i18n>${esc(dir)}</small></button>`;
      const n = window.Addons?.counts() || { skills: 0, plugins: 0 };
      h += `<button class="dd-item" data-addons><span>Skill e plugin</span><small>${n.skills} skill · ${n.plugins} plugin</small></button>`;
    }
    return h;
  }

  // Updated in place (only what changed), never rebuilt: a tap on a switch or a source must not make the
  // whole menu flash. One listener on the menu handles every button, also the ones added later.
  function render() {
    const pop = el("toolsPop");
    const fresh = document.createElement("div");
    fresh.innerHTML = popHtml();
    if (pop.childElementCount && typeof morphChildren === "function") morphChildren(pop, fresh);
    else pop.replaceChildren(...fresh.childNodes);
    sync();
  }
  function onPopClick(e) {
    const b = e.target.closest("button");
    if (!b) return;
    if (b.dataset.folder != null) { close(); window.ChatStatus?.openMenu(); return; }
    if (b.dataset.addons != null) { close(); window.Addons?.open(); return; }
    if (b.dataset.toggle) { el(b.dataset.toggle)?.click(); render(); }
    else if (b.dataset.focus) { if (typeof toggleSearchFocus === "function") toggleSearchFocus(b.dataset.focus); if (typeof SoundFX !== "undefined") SoundFX.click(); render(); }
    else if (b.dataset.perm) { document.querySelector(`#permMenu .dd-item[data-perm="${b.dataset.perm}"]`)?.click(); render(); }
  }

  function place() {
    const anchor = el("btnTools");
    const pop = el("toolsPop");
    const r = anchor.getBoundingClientRect();
    const m = 12, vw = window.innerWidth;
    const w = Math.min(330, vw - 2 * m);
    const left = Math.max(m, Math.min(r.left, vw - w - m));
    Object.assign(pop.style, { width: `${w}px`, left: `${left}px`, top: "auto", bottom: `${window.innerHeight - r.top + 8}px`, maxHeight: `${Math.max(200, r.top - 2 * m)}px` });
  }

  function openPop() {
    if (open) { close(); return; }
    render();
    const layer = el("toolsLayer");
    layer.hidden = false;
    layer.classList.remove("closing");
    place();
    if (window.Drop) Drop.open(el("toolsPop"), el("btnTools"));
    el("btnTools").setAttribute("aria-expanded", "true");
    open = true;
    if (typeof SoundFX !== "undefined") SoundFX.click();
  }
  function close() {
    if (!open) return;
    open = false;
    el("btnTools")?.setAttribute("aria-expanded", "false");
    const layer = el("toolsLayer");
    layer.classList.add("closing");
    setTimeout(() => { if (!open) { layer.hidden = true; layer.classList.remove("closing"); } }, 140);
  }

  // the small label next to "+": what is on right now
  function sync() {
    const chip = el("modeChip");
    if (!chip) return;
    const parts = [];
    if (on("btnAgentMode")) parts.push("Agente");
    if (on("btnDeepResearch")) parts.push("Deep");
    else if (on("btnWebSearch")) parts.push("Web");
    if (on("btnAgentMode")) {
      const p = localStorage.getItem("agentPermission") || "auto";
      if (p !== "auto") parts.push({ plan: "Lettura", ask: "Chiedi", full: "Completo" }[p] || p); // short: the label must fit next to "+"
    }
    // the label must never be cut: try shorter forms until it fits (the permission already says "agent")
    const forms = parts.length ? [parts.join(" · ")] : ["Solo chat"];
    if (parts.length > 2 && parts[0] === "Agente") forms.push(parts.slice(1).join(" · "));
    if (parts.length > 1) forms.push(parts[parts.length - 1] === "Agente" ? "Agente" : parts.slice(-1)[0]);
    let txt = forms[0];
    if (chip.textContent !== txt) chip.textContent = txt;
    for (let i = 1; i < forms.length && chip.clientWidth > 0 && chip.scrollWidth > chip.clientWidth + 1; i++) {
      txt = forms[i];
      chip.textContent = txt;
    }
    chip.title = forms[0];
    chip.classList.toggle("active", parts.length > 0);
    el("btnTools").title = `Strumenti: ${forms[0]}`;
    hint();
  }
  /** The empty box says who will answer, or what it is for while an answer is being written; in short where there is no room. */
  let pen = null, wide = 0, asked = "";
  function hint() {
    if (document.querySelector(".app-shell.paging")) return void requestAnimationFrame(write); // it measures the box: not in the frame in which the pages start to move
    write();
  }
  function write() {
    const box = el("chatInput");
    if (box.value) return; // nobody sees it: said when the box is empty again
    const [t, brief = "Scrivi…"] = window.Bot?.here() ? ["Scrivi al bot…"] : answering() ? (openQuestion() ? ["Rispondi alla domanda…", "Rispondi…"] : ["Aggiungi istruzioni…", "Aggiungi…"])
      : on("btnDeepResearch") ? ["Cosa devo approfondire?…"]
      : on("btnAgentMode") ? [(localStorage.getItem("agentPermission") || "auto") === "plan" ? "Cosa devo progettare?…" : "Chiedi all'agente…"]
      : [on("btnWebSearch") ? "Chiedi o cerca…" : "Scrivi un messaggio…"];
    // measured only when there is something new to measure: another sentence, language or room
    const now = `${t}|${window.I18N?.lang}|${wide}`;
    if (wide && now === asked) return;
    asked = now;
    const css = getComputedStyle(box);
    pen ||= document.createElement("canvas").getContext("2d");
    pen.font = `${css.fontWeight} ${css.fontSize} ${css.fontFamily}`;
    const room = box.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight);
    const said = room <= 0 || pen.measureText(window.I18N ? I18N.t(t) : t).width <= room ? t : brief;
    if (box.placeholder !== said) box.placeholder = said;
  }

  function wire() {
    if (window.ResizeObserver) new ResizeObserver(([e]) => { const w = Math.round(e.contentRect.width); if (w !== wide) { wide = w; hint(); } }).observe(el("chatInput"));
    document.fonts?.ready.then(() => { asked = ""; hint(); });
    const left = document.querySelector(".composer-left");
    if (!left || el("btnTools")) return;
    left.insertAdjacentHTML("afterbegin",
      `<button class="icon-btn sm tools-plus" id="btnTools" aria-label="Strumenti" aria-haspopup="dialog" aria-expanded="false" title="Strumenti"><svg class="ic" width="19" height="19" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg></button>` +
      `<button class="tool-pill mode-chip" id="modeChip" title="Strumenti attivi: tocca per cambiarli"></button>`);
    const wrap = document.createElement("div");
    wrap.innerHTML = `<div class="hub-pop-layer" id="toolsLayer" hidden><div class="hub-pop dd-menu open tools-pop" id="toolsPop" role="dialog" aria-label="Allegati e strumenti"></div></div>`;
    document.body.append(...wrap.children);
    el("toolsPop").addEventListener("click", onPopClick);
    el("btnTools").addEventListener("click", openPop);
    el("modeChip").addEventListener("click", openPop);
    el("toolsLayer").addEventListener("click", (e) => { if (e.target === el("toolsLayer")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && open) close(); });
    window.addEventListener("resize", () => { if (open) place(); });
    // the original buttons change state from other places too (slash commands, synced prefs)
    const mo = new MutationObserver(sync);
    for (const id of ["btnAgentMode", "btnWebSearch", "btnDeepResearch"]) if (el(id)) mo.observe(el(id), { attributes: true, attributeFilter: ["aria-pressed"] });
    if (el("permTxt")) mo.observe(el("permTxt"), { childList: true, characterData: true, subtree: true });
    window.addEventListener("storage", sync);
    // width changes (rotation, chat tab shown, effort label changed): fit the label again
    if (window.ResizeObserver) {
      const ro = new ResizeObserver(() => requestAnimationFrame(sync));
      for (const e of [document.querySelector(".composer-card"), el("chatInput")]) ro.observe(e);
    }
    sync();
  }
  document.addEventListener("permchange", () => { if (open) render(); });
  window.ChatTools = { sync, close, hint };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
