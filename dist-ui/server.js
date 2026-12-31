// The page of the server. In sight there is only what turns it on; everything else opens with a touch, in a window born there
// (drop.js) and that goes back there. Three things: the bars made of squares, the windows, the page.

/** Many things that move as one: every one is put at the same point of its way in the same frame. Left each to itself, what is only
 *  carried runs ahead of the edges that are cut, and the space between two blocks opens and closes. */
function glide(ms, done) {
  const all = [], ease = (x) => { let a = 0, b = 1, t = x; for (let i = 0; i < 22; i++) { t = (a + b) / 2; (3 * .2 * (1 - t) ** 2 * t + t ** 3 < x) ? a = t : b = t; } return 3 * (1 - t) * t * t + t ** 3; }; // cubic-bezier(.2, 0, 0, 1)
  let t0 = 0, id = 0, over = false;
  const put = (p) => { for (const a of all) a.currentTime = p * 1000; };
  const stop = () => { if (over) return; over = true; cancelAnimationFrame(id); clearTimeout(late); for (const a of all) a.cancel(); done?.(); }, late = setTimeout(stop, ms + 600);
  const tick = (t) => { t0 ||= t; const x = Math.min(1, (t - t0) / ms); if (x === 1) return stop(); put(ease(x)); id = requestAnimationFrame(tick); };
  id = requestAnimationFrame(tick);
  return { add(e, from, to) { const a = e.animate([from, to], { duration: 1000, fill: "both" }); a.pause(); a.currentTime = 0; all.push(a); }, stop };
}

/** A bar made of squares: as many whole ones as there is room for, and never a piece of one. */
const Cells = (() => {
  const count = (bar) => { const w = bar.clientWidth; return w ? Math.max(1, Math.round((w + 2) / 8)) : 0; };
  const wide = (k, n) => (k ? `calc((100% + 2px) * ${k} / ${n} - 1px)` : "0px"); // it ends in the middle of the space after its last square: on the very edge a sliver of the next one would be seen
  function draw(bar) {
    const n = count(bar), parts = bar.__parts;
    if (!n) return;
    bar.style.setProperty("--n", n);
    if (!parts) return;
    let from = 0, sum = 0;
    const all = parts.reduce((a, b) => a + b, 0);
    [...bar.children].forEach((e, i) => {
      sum += parts[i] || 0;
      // each part has at least one square, and what is left free is seen, however little it is
      let to = Math.round(Math.min(1, sum) * n);
      if (parts[i] > 0) to = Math.max(from + 1, to);
      to = Math.min(to, all < .999 && all > 0 ? Math.max(from, n - 1) : n);
      e.style.width = wide(to - from, n); e.style.marginRight = to > from ? "1px" : "0px";
      from = to;
    });
  }
  const seen = new ResizeObserver((l) => l.forEach((x) => draw(x.target)));
  return {
    /** `parts`: how much of the bar each of its pieces takes, from 0 to 1. */
    set(bar, ...parts) { if (!bar) return; if (!bar.__parts) seen.observe(bar); if (String(bar.__parts) === String(parts)) return; bar.__parts = parts; draw(bar); },
    watch(bar) { seen.observe(bar); draw(bar); },
  };
})();

/** The windows of this page: one in front at a time. From one to another they do not close and open: the same sheet takes its new shape. */
const Sheet = (() => {
  const el = (id) => document.getElementById(id), still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  const all = () => [...document.querySelectorAll(".sv-sheet")], front = () => all().find((s) => !s.hidden) || null;
  const MS = 360;
  let opener = null;
  function open(id) {
    const s = el(id);
    if (!s || !s.hidden) return;
    if (!front()) opener = document.activeElement;
    s.hidden = false;
    s.firstElementChild.focus({ preventScroll: true });
  }
  function close(s = front()) {
    if (!s || s.hidden) return;
    Drop.dry(); s.hidden = true;
    s.dispatchEvent(new Event("sheet-close"));
  }
  const side = (a, b) => `inset(${a.top - b.top}px ${b.right - a.right}px ${b.bottom - a.bottom}px ${a.left - b.left}px round 28px)`;
  /** `card` had the shape `was`: its edges run to the new one, what is in it comes from the side one is going to. Only pictures are moved. */
  function morph(card, was, way = 0, stays = null) {
    if (still() || !was?.width) return;
    const now = card.getBoundingClientRect(), k = now.width / card.offsetWidth || 1; // the interface may have been made bigger
    if (!now.width) return;
    const sc = (r) => ({ left: r.left / k, top: r.top / k, right: r.right / k, bottom: r.bottom / k }), a = sc(was), b = sc(now);
    const u = { left: Math.min(a.left, b.left), top: Math.min(a.top, b.top), right: Math.max(a.right, b.right), bottom: Math.max(a.bottom, b.bottom) };
    const ghost = document.createElement("i"), dl = a.left - b.left, dt = a.top - b.top, dr = a.right - b.right, by = (x, y) => ({ transform: `translate(${x}px,${y}px)` }), here = { transform: "none" };
    card.__glide?.stop(); document.querySelectorAll(".drop-press").forEach((e) => e.remove());
    ghost.className = "sv-ghost";
    ghost.style.cssText = `left:${u.left}px;top:${u.top}px;width:${u.right - u.left}px;height:${u.bottom - u.top}px`;
    card.after(ghost); // after it: the first thing in the sheet is the window itself, for who looks for it there (drop.js)
    card.classList.add("morphing");
    const g = card.__glide = glide(MS, () => { ghost.remove(); card.classList.remove("morphing"); card.__glide = null; }), show = (e) => e.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 200, delay: 60, easing: "ease-out", fill: "backwards" });
    g.add(ghost, { clipPath: side(a, u) }, { clipPath: side(b, u) });
    g.add(card, { clipPath: side(a, b) }, { clipPath: side(b, b) });
    for (const e of card.children) {
      if (e.matches(".sv-head")) { g.add(e.firstElementChild, by(dl, dt), here); g.add(e.lastElementChild, by(dr, dt), here); if (way) show(e.querySelector("h2")); }
      else if (stays?.has(e)) { const p = stays.get(e), q = e.getBoundingClientRect(); if (q.width) g.add(e, by((p.left - q.left) / k, (p.top - q.top) / k), here); } // it was there before: it only goes to its new place
      else { g.add(e, by(way ? 32 * way : 0, dt), here); show(e); }
    }
  }
  /** Something in the window changes: what was there stays in sight, only what is new appears. `fresh`: the parts that are filled again. */
  function reshape(card, change, fresh = "") {
    const was = card.getBoundingClientRect(), stays = new Map([...card.children].filter((e) => e.offsetHeight && !(fresh && e.matches(fresh))).map((e) => [e, e.getBoundingClientRect()]));
    change(); morph(card, was, 0, stays);
  }
  /** From a window to the next (1) or back (-1): the dark behind them stays as it is. */
  function swap(to, way = 1) {
    const a = front(), b = el(to);
    if (!a) return open(to);
    if (!b || a === b) return;
    const was = a.firstElementChild.getBoundingClientRect(), card = b.firstElementChild;
    for (const s of [a, b]) s.classList.add("cut");
    card.dataset.dropping = "1"; // it does not grow like a drop: it takes the place of the other
    card.classList.remove("drop-in");
    card.style.transformOrigin = a.firstElementChild.style.transformOrigin;
    b.hidden = false; a.hidden = true;
    a.dispatchEvent(new Event("sheet-close"));
    morph(card, was, way);
    card.focus({ preventScroll: true });
    requestAnimationFrame(() => requestAnimationFrame(() => { for (const s of [a, b]) s.classList.remove("cut"); delete card.dataset.dropping; }));
  }
  const step = (s) => s.querySelector(".sv-back:not([hidden])");
  document.addEventListener("click", (e) => {
    const s = e.target.closest?.(".sv-sheet");
    if (!s) return;
    const back = e.target.closest(".sv-back");
    if (back) { SoundFX.click(); swap(back.dataset.svBack, -1); } else if (e.target === s || e.target.closest("[data-sv-close]")) close(s);
  });
  // Esc, and the Back key of Android: first the list that is open, then one step back, then the window
  document.addEventListener("keydown", (e) => {
    const s = e.key === "Escape" && !openDropdown && front();
    if (!s) return;
    e.stopPropagation();
    const b = step(s);
    if (b) { e.preventDefault(); swap(b.dataset.svBack, -1); } else close(s);
  }, true);
  // what is behind cannot be reached while a window is open, whoever opens or closes it
  const shell = document.querySelector(".app-shell"), look = () => { const f = !!front(); if (shell.inert === f) return; shell.inert = f; if (!f && opener?.isConnected) { opener.focus?.({ preventScroll: true }); opener = null; } };
  for (const s of all()) { s.firstElementChild.tabIndex = -1; new MutationObserver(look).observe(s, { attributes: true, attributeFilter: ["hidden"] }); }
  return { open, close, swap, reshape, get front() { return front(); } };
})();

const ServerPage = (() => {
  const el = (id) => document.getElementById(id), sv = el("sv"), still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  const seen = () => el("tab-server").classList.contains("active") && !document.hidden && !document.querySelector(".app-shell.paging");
  const write = (e, t) => { if (e && e.textContent !== t) e.textContent = t; };
  let s = null, stale = false, trouble = false, now = "";

  // ---------------------------------------------------------------- the words
  /** A name of the catalogue in pieces: "LLM · Qwen4-35B-A3B MoE (Contesto 512k) · ⚠ …" */
  function title(label) {
    const [name, warn] = splitModelLabel(label).name.split(" · ⚠ "), m = /^(.*?)\s*\(([^()]*)\)\s*$/.exec(name);
    return { name: (m ? m[1] : name).trim(), note: m ? m[2].trim() : "", warn: warn || "" };
  }
  const kind = (x) => (x.isStarting ? (x.gpuSearch ? "search" : "start") : x.isRunning || x.activeEndpoint ? "on" : "off");
  /** The tile of the state is one line when under it there is something to read: the numbers, or, on a phone, the GPUs it is asking for. */
  const wide = matchMedia("(min-width: 900px), (min-width: 720px) and (max-height: 500px)"), shell = document.querySelector(".app-shell"), small = (k) => k === "on" || (k === "search" && !(wide.matches && !shell.classList.contains("main-narrow")));
  const shape = (k) => { sv.dataset.now = k; sv.classList.toggle("small", small(k)); };
  const money = (x) => /^[\d.,]+/.exec(x.usageSummary || "")?.[0];
  function line() {
    if (!s) return "";
    if (s.isStarting) return s.gpuSearch || (now === "Cerco una GPU…" && el("statusBadge").dataset.said === I18N.t(now)) ? "" : now || "Preparo tutto…"; // not twice the same words
    if (kind(s) === "on") return figures((s.sessionCostText || "").replace(/^[^:]*:\s*/, ""));
    if (!s.isSignedIn) return "Accedi con Google per usare le GPU di Colab";
    return money(s) ? `${figures(money(s))} unità disponibili` : "";
  }
  function words() {
    const t = line(), e = el("svLine");
    if ((e.dataset.it ?? "") !== t) { e.dataset.it = t; e.textContent = t; if (s?.isStarting && t && seen() && !still()) e.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }], { duration: 260, easing: "cubic-bezier(.05, .7, .1, 1)" }); }
    const idle = +el("selectIdleShutdown").value, live = !!s?.isStarting, ts = el("tsState").textContent, on = el("chkTailscale").checked;
    write(el("svIdleSub"), idle ? `Dopo ${idle} min` : "Mai"); el("btnSvIdle").classList.toggle("lit", !!idle);
    write(el("svTsSub"), ts); el("btnSvTs").classList.toggle("lit", on);
    write(el("svTsHow"), on ? "La GPU entra nella tua rete" : "Ora passa da Cloudflare");
    write(el("svLogSub"), live ? "In diretta" : trouble ? "Un errore" : "Tutto bene"); el("btnSvLog").classList.toggle("lit", live || trouble);
  }
  /** What the machine writes while it starts, said in a few words; the register keeps it whole. A line that is only for technicians
   *  changes nothing, one that nobody has foreseen is shown as it is. */
  const STEPS = [
    [/scarico (la )?llama\.cpp|scarico il motore|install|dipendenze|kernel cuda|cloudflared\.|motore scelto|preparo anche/i, "Preparo il motore…"],
    [/riscaric|scarico|scaricat|download|controllo i file|^✓ pronto .*GiB/i, "Scarico il modello…"],
    [/in memoria|in vram|in caricamento|^avvio (strata|freetoken|motore|comfyui)|avvio comfyui|variante \(|--fit/i, "Carico il modello in memoria…"],
    [/avviato con successo|tunnel|tailscale|\bdns\b|\/v1\/models|interfaccia (pronta|web|grafica)/i, "Apro il collegamento…"],
    [/^(gpu pronta|riutilizzo gpu)|jupyter|script remoto/i, "GPU pronta, la preparo…"],
    [/^(cerco una gpu|richiesta gpu|giro \d|tentativo)|non disponibile/i, "Cerco una GPU…"],
  ];
  function plain(t) {
    const step = STEPS.find(([re]) => re.test(t))?.[1];
    if (step !== "Scarico il modello…") return step || (/[={}<>]|:\/\/|\/content|\w_\w+_|\(\)|\.gguf|Harness|^\d+\.\d|MiB|MB (di )?VRAM|Warning|KV \d|^Modello (richiesto|selezionato|universale)|^Quantizzazione|riconosce «/.test(t) ? "" : t.replace(/^(?:ℹ|[^\p{L}\p{N}«"(])+/u, "").split("\n")[0].replace(/\.{3}$/, "…"));
    const gb = /(\d[\d.,]*) (?:di|\/) (\d[\d.,]*) GB/.exec(t), pc = /(\d+(?:[.,]\d+)?) ?%/.exec(t);
    return gb ? `Scarico il modello: ${gb[1]} di ${gb[2]} GB` : pc ? `Scarico il modello: ${pc[1]}%` : /^Scarico il modello: /.test(now) ? now : step; // the last number stays until there is another
  }
  /** A new line of the register: while it starts, the last one is what the page says. Not the notices of the app, nor the second GPU. */
  function note(text, aside) {
    const second = /^\[2ª sessione\]/.test(text), t = String(text || "").replace(/^(\[2ª sessione\] )?(\[[\d:]+\] )?/, "").trim(); // "[2ª sessione] [10:16:13] …"
    if (!t) return;
    if (/^(⚠|✗|❌)|\b[Ee]rrore\b|non riuscit/.test(t)) trouble = true;
    if (!aside && !second) now = plain(t) || now;
    if (s) words();
  }

  // ---------------------------------------------------------------- from a state to another
  const PARTS = () => ({ hero: sv.querySelector(".status-card"), search: el("gpuSearch"), pick: sv.querySelector(".sv-pick"), met: el("svMet"), tiles: sv.querySelector(".sv-tiles") });
  const EASE = "cubic-bezier(.05, .7, .1, 1)", MS = 460;
  const bare = (e) => { const c = e.cloneNode(true); for (const x of [c, ...c.querySelectorAll("[id]")]) x.removeAttribute("id"); c.inert = true; return c; };
  let finish = null;
  /** Drawn all at once, then shown as a movement: the edges of all the blocks run together, so the space between them never changes.
   *  What moves is carried, what arrives is uncovered between the two around it, what goes is covered in the same way; the mascot
   *  jumps to its new place. */
  function around(next, draw) {
    const to = kind(next);
    const badge = el("statusBadge"), start = () => { const g = document.createRange(); g.selectNodeContents(badge.querySelector(".new") || badge); return g.getBoundingClientRect().left; };
    if (to === sv.dataset.now && s && seen() && !still()) { // only other words: in the middle of the tile they begin somewhere else
      if (next.badgeText === s.badgeText) { shape(to); draw(); return; }
      const said = badge.dataset.said, x = start(); shape(to); draw();
      if (badge.dataset.said !== said) { const dx = x - start(); if (Math.abs(dx) > 1) badge.animate([{ transform: `translateX(${dx}px)` }, { transform: "none" }], { duration: 300, easing: EASE }); }
      return;
    }
    if (!s || !seen() || still()) { finish?.(); shape(to); return draw(); }
    const parts = PARTS(), names = Object.keys(parts), k = sv.getBoundingClientRect().width / sv.offsetWidth || 1;
    const rects = (l) => Object.fromEntries(l.filter(([, e]) => e.offsetHeight).map(([n, e]) => [n, e.getBoundingClientRect()]));
    const inside = () => Object.fromEntries([...parts.pick.children].map((e, i) => [i, e.getBoundingClientRect()]));
    const was = rects(Object.entries(parts)), rows = inside(), head = parts.hero.querySelector(".st-main").getBoundingClientRect(), little = sv.classList.contains("small");
    const copies = Object.fromEntries(["search", "met"].filter((n) => was[n]).map((n) => { const c = bare(parts[n]), o = getComputedStyle(parts[n]); c.__look = `display:grid !important;grid-template-columns:${o.gridTemplateColumns};gap:${o.gap};padding:${o.padding};align-content:${o.alignContent}`; return [n, c]; })), x0 = start();
    const act = parts.pick.querySelector(".sv-act"), buttons = [...act.children].filter((b) => !b.hidden).map((b) => [bare(b), b.offsetLeft, b.offsetTop, b.offsetWidth, b.id]);
    finish?.();
    const fades = [], extra = [];
    const change = () => {
      shape(to);
      if (little !== sv.classList.contains("small")) { badge.dataset.said = ""; badge.textContent = ""; } // in another place, in another size: the letters do not turn, they are written
      draw();
    };
    if (window.Mascot?.reseat) Mascot.reseat(change); else change();
    const g = glide(MS, () => { finish = null; for (const a of fades) a.cancel(); for (const e of extra) e.remove(); for (const n of names) parts[n].classList.remove("bare"); }), go = (e, [a, b]) => g.add(e, a, b);
    finish = g.stop;
    const base = sv.getBoundingClientRect(), at = (r) => r && { left: (r.left - base.left) / k, top: (r.top - base.top) / k, right: (r.right - base.left) / k, bottom: (r.bottom - base.top) / k };
    const now = rects(Object.entries(parts)), A = {}, B = {}, columns = getComputedStyle(sv).display === "grid" ? [["hero", "met"], ["search", "pick", "tiles"]] : [["hero", "search", "pick", "met", "tiles"]];
    for (const n of names) { A[n] = at(was[n]); B[n] = at(now[n]); }
    const clip = (box, top, bottom) => `inset(${top - box.top}px 0px ${box.bottom - bottom}px 0px round 28px)`;
    const put = (e, b) => { e.style.cssText = `left:${b.left}px;top:${b.top}px;width:${b.right - b.left}px;height:${b.bottom - b.top}px;${e.__look || ""}`; sv.prepend(e); extra.push(e); };
    for (const col of columns) col.forEach((n, i) => {
      const a = A[n], b = B[n], up = col.slice(0, i).reverse().find((x) => A[x] && B[x]), down = col.slice(i + 1).find((x) => A[x] && B[x]);
      if (!a && b) go(parts[n], [{ clipPath: clip(b, up ? A[up].bottom + 8 : b.top, down ? A[down].top - 8 : b.bottom) }, { clipPath: clip(b, b.top, b.bottom) }]);
      else if (a && !b && copies[n]) { const c = copies[n]; c.classList.add("gone"); put(c, a); go(c, [{ clipPath: clip(a, a.top, a.bottom) }, { clipPath: clip(a, up ? B[up].bottom + 8 : a.top, down ? B[down].top - 8 : a.bottom) }]); }
      else if (a && b) {
        const same = Math.abs((a.bottom - a.top) - (b.bottom - b.top)) < 1;
        if (same && n !== "hero") { if (Math.abs(a.top - b.top) + Math.abs(a.left - b.left) > 1) go(parts[n], [{ transform: `translate(${a.left - b.left}px,${a.top - b.top}px)` }, { transform: "none" }]); return; }
        // it changes size: its edges run, what is in it is carried
        const u = { left: b.left, right: b.right, top: Math.min(a.top, b.top), bottom: Math.max(a.bottom, b.bottom) }, ghost = document.createElement("i");
        ghost.className = "sv-ghost in"; put(ghost, u); parts[n].classList.add("bare");
        go(ghost, [{ clipPath: clip(u, a.top, a.bottom) }, { clipPath: clip(u, b.top, b.bottom) }]);
        if (n === "pick") for (const [i, e] of [...parts.pick.children].entries()) { const p = at(rows[i]), q = at(e.getBoundingClientRect()); go(e, [{ transform: `translateY(${(p.top + p.bottom - q.top - q.bottom) / 2}px)` }, { transform: "none" }]); }
      }
    });
    const main = parts.hero.querySelector(".st-main"), fade = (e) => { if (e.offsetHeight) fades.push(e.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 240, delay: 140, easing: "ease-out", fill: "backwards" })); };
    if (little !== sv.classList.contains("small")) for (const e of parts.hero.children) { if (!e.matches(".logo")) fade(e); }
    else { const p = at(head), q = at(main.getBoundingClientRect()); go(main, [{ transform: `translateY(${p.top - q.top}px)` }, { transform: "none" }]); go(badge, [{ transform: `translateX(${(x0 - start()) / k}px)` }, { transform: "none" }]); for (const e of [el("statusMore"), ...parts.hero.children]) if (!e.matches(".logo, .st-main")) fade(e); }
    // the button of before goes away over the one that takes its place: its colour changes, it does not blink
    const seenNow = [...act.children].filter((b) => !b.hidden).map((b) => b.id).join();
    if (seenNow !== buttons.map((b) => b[4]).join()) for (const [c, x, y, w] of buttons) { c.classList.add("sv-was"); c.style.cssText = `left:${x}px;top:${y}px;width:${w}px`; act.append(c); extra.push(c); c.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 200, easing: "ease-out", fill: "forwards" }).finished.then(() => c.remove(), () => {}); }
    if (to === "on" && next.isRunning) setTimeout(() => window.Mascot?.happy(), 1000);
  }

  // ---------------------------------------------------------------- the page
  /** Called at every new state, after the words of the state have been written. */
  function paint(next) {
    if (next.isStarting && !s?.isStarting) { trouble = false; stale = false; now = ""; }
    s = next;
    if (!s.isRunning && !s.isStarting) stale = false;
    if (s.isRunning && /CONFIGURAZIONE VECCHIA/.test(s.badgeText || "")) stale = true; // the title asks for it: the button is there
    const on = kind(s) === "on", go = el("btnStart"), stop = el("btnStop"), other = s.isRunning && (el("selectModel").value || s.selectedModelId) !== s.activeModelId;
    // to turn on, to change, to try again; and to turn off
    go.hidden = s.isStarting || (on && s.isRunning && !other && !stale);
    write(go, on ? (!s.isRunning ? "Avvia" : other ? "Cambia modello" : "Riavvia modello") : s.isSignedIn ? "Avvia" : "Accedi con Google");
    go.disabled = !!s.isStopping; go.classList.toggle("main", !on);
    stop.hidden = !on && !s.isStarting;
    write(stop, s.isStopping ? "Spegnimento…" : s.isStarting ? "Ferma" : "Spegni");
    stop.disabled = !!s.isStopping; stop.classList.toggle("main", !s.isStarting);
    el("btnSvInfo").hidden = !on;
    el("btnSvRestart").hidden = !s.isRunning;
    const url = s.activeUrl || "", net = /^http:\/\/100\./.test(url);
    el("urlRow").hidden = el("urlActs").hidden = !url; write(el("svVia"), net ? "Nella tua rete Tailscale" : "Passa da Cloudflare");
    el("svHwRow").hidden = !s.activeHardware; el("sessionRow").hidden = !s.sessionCostText;
    write(el("ddGpuTxt"), gpuSaid(s)); second(); words();
  }
  /** Longer than the screen: what goes under the bar of the pages fades there, instead of being cut. */
  const page = el("tab-server"), room = () => { if (s) shape(kind(s)); if (page.clientHeight) page.classList.toggle("long", sv.offsetHeight > page.clientHeight - 8); };
  new ResizeObserver(room).observe(page); new ResizeObserver(room).observe(sv);

  // ---------------------------------------------------------------- the models
  const KINDS = [["llm", "Chat"], ["image", "Immagini"], ["video", "Video"]];
  let shown = "";
  function row(o) {
    const b = document.createElement("button");
    b.type = "button"; b.setAttribute("role", "option"); b.setAttribute("aria-selected", String(!!o.on));
    b.innerHTML = '<span><b></b><small></small></span><i aria-hidden="true"></i>';
    b.querySelector("b").textContent = o.name; const x = b.querySelector("small"); x.textContent = o.note || ""; x.hidden = !o.note; if (o.warn) x.className = "warn";
    b.disabled = !!o.off;
    b.addEventListener("click", o.pick);
    return b;
  }
  /** What is worth saying of a model on one line: a problem, the GPUs it is too big for, or what its name says between brackets. */
  function about(m) {
    const t = title(m.label), small = [...new Set([...(m.noT4 ? ["T4"] : []), ...(m.excludedGpus || [])])];
    return { name: t.name, warn: !!t.warn, note: t.warn || (small.length ? `Troppo grande per ${small.join(", ")}` : t.note === "Hub" ? "Dalla pagina Modelli" : t.note) };
  }
  function models(kindOf, slide) {
    const sel = el("selectModel"), hidden = hiddenModels(), list = (catalog?.models || []).filter((m) => !hidden.has(m.id) || m.id === sel.value);
    const have = KINDS.filter(([k]) => list.some((m) => m.category === k)); shown = have.some(([k]) => k === kindOf) ? kindOf : have[0]?.[0] || "";
    const tabs = el("svKinds"), box = el("svModels");
    if (tabs.children.length !== have.length) tabs.replaceChildren(...have.map(([k, n]) => { const b = document.createElement("button"); b.type = "button"; b.dataset.kind = k; b.textContent = n; b.addEventListener("click", () => { if (k === shown) return; SoundFX.click(); const way = KINDS.findIndex((x) => x[0] === k) > KINDS.findIndex((x) => x[0] === shown) ? 1 : -1; Sheet.reshape(el("svModel").firstElementChild, () => models(k), "#svModels"); if (!still()) for (const b of box.children) b.animate([{ transform: `translateX(${28 * way}px)` }, { transform: "none" }], { duration: 300, easing: EASE }); }); return b; }));
    tabs.hidden = have.length < 2;
    for (const b of tabs.children) b.classList.toggle("on", b.dataset.kind === shown);
    box.replaceChildren(...list.filter((m) => m.category === shown).map((m) => row({ ...about(m), on: m.id === sel.value, pick: (e) => take(m.id, e.currentTarget) })));
    box.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }
  function take(id, tile) {
    const sel = el("selectModel");
    SoundFX.click();
    if (sel.value !== id) { sel.value = id; sel.dispatchEvent(new Event("change", { bubbles: true })); syncCustomSelects(); }
    for (const b of el("svModels").children) b.setAttribute("aria-selected", String(b === tile));
    setTimeout(() => { if (!el("svModel").hidden) Sheet.close(el("svModel")); }, still() ? 0 : 160); // one sees what has been chosen, then it closes
  }

  // ---------------------------------------------------------------- the second GPU
  function second() {
    const m = typeof mediaSnap === "undefined" ? null : mediaSnap, alive = !!(m && (m.isRunning || m.isStarting || m.isStopping)), b = el("svToSecond");
    b.hidden = !alive && kind(s || {}) !== "on"; // alone it would be the first
    write(el("svSecondSub"), alive ? el("msBadge").textContent : "Per immagini e video"); write(el("svSecondDo"), alive ? "Vedi" : "Aggiungi");
  }

  // ---------------------------------------------------------------- the switching off
  function idle() {
    const sel = el("selectIdleShutdown"), box = el("svIdleRow");
    if (!box.children.length) box.replaceChildren(...[...sel.options].map((o) => {
      const b = document.createElement("button"), n = parseInt(o.value, 10);
      b.type = "button"; b.dataset.v = o.value; b.innerHTML = n ? "<b></b><small>minuti</small>" : "<b>Mai</b>"; if (n) b.firstElementChild.textContent = String(n);
      b.addEventListener("click", () => { SoundFX.click(); if (sel.value !== o.value) { sel.value = o.value; sel.dispatchEvent(new Event("change", { bubbles: true })); } idle(); });
      return b;
    }));
    for (const b of box.children) b.setAttribute("aria-pressed", String(b.dataset.v === sel.value));
    words();
  }

  // ---------------------------------------------------------------- what opens what
  const on = (id, f) => el(id).addEventListener("click", f);
  on("ddModelBtn", () => { SoundFX.click(); models(modelById(el("selectModel").value)?.category); Sheet.open("svModel"); });
  on("ddGpuBtn", () => { SoundFX.click(); syncCustomSelects(); second(); Sheet.open("svGpu"); });
  on("btnSvTs", () => { SoundFX.click(); words(); Sheet.open("svTs"); });
  on("btnSvIdle", () => { SoundFX.click(); idle(); Sheet.open("svIdle"); });
  let logPoll = 0;
  const stopLogPoll = () => { if (logPoll) { clearInterval(logPoll); logPoll = 0; } };
  const pollLog = () => {
    if (el("svLog").hidden || document.hidden) return;
    invoke("get_initial_state").then((st) => {
      if (st?.logs) window.syncServerLogs?.(st.logs);
      if (st?.snapshot) renderSnapshot(st.snapshot);
    }).catch(() => {});
  };
  on("btnSvLog", () => {
    SoundFX.click(); trouble = false; words();
    Sheet.open("svLog"); window.stickLogToEnd?.();
    stopLogPoll(); pollLog(); logPoll = setInterval(pollLog, 1500);
  });
  el("svLog").addEventListener("sheet-close", stopLogPoll);
  on("btnSvInfo", () => { SoundFX.click(); Sheet.open("svInfo"); });
  on("svToTune", () => { SoundFX.click(); ModelSettings.open("svModel"); });
  on("svToHub", () => { SoundFX.click(); Sheet.close(); setTimeout(() => switchToTab("hub"), still() ? 0 : 120); });
  on("svToSecond", () => { SoundFX.click(); Sheet.swap("svSecond"); });
  on("btnSvRestart", () => { SoundFX.click(); Sheet.close(); el("btnStart").click(); });
  el("chkTailscale").addEventListener("change", () => { const c = el("svTs").firstElementChild; Sheet.reshape(c, () => { el("tsSteps").hidden = !el("chkTailscale").checked; }); setTimeout(words); }, true);
  el("selectIdleShutdown").addEventListener("change", () => setTimeout(idle));
  new MutationObserver(() => { if (s) second(); }).observe(el("msBadge"), { childList: true, characterData: true, subtree: true });
  new MutationObserver(words).observe(el("tsState"), { childList: true, characterData: true, subtree: true });
  document.querySelectorAll("#svMet .bar").forEach((b) => Cells.watch(b));

  return { around, paint, note, title, idle, words, /** The settings of the model that is on have changed: they are taken with a restart. */ changed() { if (s?.isRunning) { stale = true; paint(s); } }, get stale() { return stale; } };
})();
