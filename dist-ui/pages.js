// The pages follow the finger. One number, p (0 = the page before, 1 = the next one), moves everything together: the two pages, the
// drop in the bar, the mascot. Slowly, fast, stopping half way or changing one's mind. Pressing the bar uses the same movement.
const Pages = (() => {
  const $1 = (s, r = document) => r.querySelector(s), shell = $1(".app-shell"), area = $1(".main-area"), bar = $1(".topbar"), nav = $1(".bottom-nav");
  const still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  const inRow = () => getComputedStyle(nav).flexDirection !== "column"; // a column of pages (a wide window, a phone on its side) keeps the short movement of motion.js
  const tabs = () => [...nav.querySelectorAll(".nav-btn")].filter((b) => b.offsetWidth), now = () => $1(".nav-btn.active", nav)?.dataset.tab;
  let S = null, quiet = false, raf = 0;

  // --- two pages side by side. They are the real ones: the next page is on, the one before stays beside it, so nothing is drawn
  // again and only one thing moves. Only the chat and the bot, which are the same panel, need a copy of the page that goes
  function copy(node, later) {
    if (node.localName === "svg") return node.cloneNode(true);
    const c = node.cloneNode(false), y = node.scrollTop, value = /^(textarea|input|select)$/.test(node.localName) ? node.value : "";
    if (node.localName === "img") { c.decoding = "sync"; c.loading = "eager"; }
    if (node.localName === "video") { c.removeAttribute("autoplay"); c.preload = "none"; }
    if (node.localName === "iframe") { c.removeAttribute("src"); c.removeAttribute("srcdoc"); return c; }
    if (value) later.push(() => { c.value = value; });
    if (y) later.push(() => { c.scrollTop = y; }); // read now: in a moment the real one may be hidden
    const inMsg = !!node.closest?.(".msg");
    for (const k of node.childNodes) {
      if (k.nodeType === 3) c.append(k.nodeValue);
      if (k.nodeType !== 1 || k === window.Mascot?.el) continue; // there is only one of it: it goes by itself
      if (inMsg) { c.append(copy(k, later)); continue; }
      const r = k.getBoundingClientRect();
      if (!r.width && !r.height && getComputedStyle(k).display !== "contents") c.append(k.cloneNode(false));
      else if (r.bottom < -60 || r.top > innerHeight + 60) { const e = k.cloneNode(false); e.style.cssText += `;box-sizing:border-box;height:${r.height}px;min-height:${r.height}px;flex-shrink:0`; c.append(e); } // only its room
      else c.append(copy(k, later));
    }
    return c;
  }
  // --- every page is found again where it was left
  const tops = new Map();
  area.addEventListener("scroll", (e) => { const t = e.target; if (t.nodeType === 1 && t.clientHeight) { if (t.scrollTop > 0) tops.set(t, t.scrollTop); else tops.delete(t); } }, { capture: true, passive: true });
  /** How far down a page is, without asking the browser to put it in order. */
  const topOf = (e) => tops.get(e) || 0;
  /** The chat looks after itself: words may have come while it was away. `back`: it has not been away. */
  function placed(panel, back) {
    for (const [e, y] of tops) if (!e.isConnected) tops.delete(e); else if (panel.contains(e) && (back || e.id !== "chatScroll") && e.scrollTop !== y) e.scrollTop = y;
  }

  // --- the pages beside this one are ready before the finger asks for them. Hidden as the others are, a page has to be put in
  // order from nothing in the very frame in which it should start to move. While nobody touches anything they are put beside it,
  // one at a time, out of sight: when it is their turn they only have to slide
  const phone = matchMedia("(pointer: coarse)");
  let idle = 0;
  const away = (p) => { p.classList.remove("near", "before"); p.removeAttribute("aria-hidden"); };
  function ready(wait = 450) {
    clearTimeout(idle);
    idle = setTimeout(() => {
      if (S || f || document.hidden) return S || f ? ready() : 0;
      const on = $1(".tab-panel.active", area), l = phone.matches && inRow() ? tabs() : [], i = l.findIndex((b) => b.dataset.tab === now()), want = new Map();
      if (i >= 0) for (const d of [-1, 1]) { const p = l[i + d] && document.getElementById(panelOf(l[i + d].dataset.tab)); if (p && p !== on) want.set(p, d); }
      for (const p of area.querySelectorAll(":scope > .near")) if (want.get(p) !== (p.classList.contains("before") ? -1 : 1)) away(p); else want.delete(p);
      const [next] = want;
      if (!next) return;
      next[0].classList.toggle("before", next[1] < 0); next[0].setAttribute("aria-hidden", "true"); next[0].classList.add("near");
      if (want.size > 1) ready(120);
    }, wait);
  }
  addEventListener("resize", () => ready()); document.addEventListener("visibilitychange", () => ready());

  // --- one passage
  /** What has to measure the page that comes (the chat, to go to its end) does it when the page is in its place, once, and not
   *  while it is being made. False = there is no passage: do it now. */
  let after = null;
  const wait_ = (f) => !!after && after.push(f) > 0;
  /** What can be read again without hurry (the state of the bot) does it when nothing is moving any more. */
  const resting = [], rest = () => (S ? new Promise((ok) => resting.push(ok)) : Promise.resolve());
  /** `same`: the page before and the next one are the same panel. `slack`: how far the page of now still was from its place. */
  function begin(dir, change, same, slack = 0) {
    cancelAnimationFrame(raf);
    // First all that has to be read, then all that changes, then once more what can be known only now: the browser puts the
    // pages in order one time instead of four, and this is the one frame of a passage that costs something
    const from = now(), panel = $1(".tab-panel.active", area), was = panel.getBoundingClientRect(), hadBar = bar.offsetHeight > 0, later = [];
    const old = same ? copy(panel, later) : panel, scroll = same ? $1("#chatScroll").scrollTop : 0;
    if (same && typeof keepHeights === "function") { keepHeights($1("#chatMessages")); heightsKept = true; } // of the chat that goes, while nothing has changed yet
    window.Mascot?.lift();
    if (same) { old.inert = true; old.classList.add("page-copy"); old.setAttribute("data-no-i18n", ""); old.setAttribute("aria-hidden", "true"); }
    old.classList.add("leaving"); shell.classList.add("paging");
    old.style.cssText = `height:${was.height}px;width:${was.width}px;right:auto;transform:translateX(${-dir * 100}%)`;
    const then = after = [];
    try { change(); } finally { after = null; }
    const next = $1(".tab-panel.active", area), fresh = !next.classList.contains("near"); // else it has already come in, out of sight
    away(next); if (!same) away(old);
    if (same) area.append(old); else placed(next);
    const to = now(), hasBar = bar.offsetHeight > 0, top = area.getBoundingClientRect().top;
    then.forEach((f) => f());
    S = { from, to, dir, old, same, scroll, barGoes: hadBar && !hasBar, barComes: hasBar && !hadBar, p: 0, v: 0, w: area.clientWidth, held: 0, since: performance.now(), slack, at: performance.now(), touch: false, goal: null };
    window.Mascot?.aim(S); Details.bar.lead(from, to);
    old.style.top = `${was.top - top}px`; later.forEach((f) => f());
    if (S.barGoes) shell.classList.add("bar-goes");
    draw(0);
    if (fresh || same) { calm(); requestAnimationFrame(calm); setTimeout(calm, 90); }
  }
  const panelOf = (tab) => (tab === "chat" || (tab === "bot" && window.Bot?.view() === "chat") ? "tab-chat" : `tab-${tab}`);
  /** What comes in with the finger has no need to fade in too. */
  const calm = () => { for (const a of area.getAnimations?.({ subtree: true }) || []) if (a.playState === "running" && a.effect.getComputedTiming().iterations !== Infinity) a.finish(); };
  /** On whole pixels of the screen: half way between two of them the edge of a page shows as a thin line, and words are blurred. */
  const shift = (e, x) => { const k = devicePixelRatio || 1; e.style.transform = `translate3d(${Math.round(x * k) / k}px,0,0)`; };
  function draw(p) {
    const t = performance.now(), { dir, w } = S;
    if (S.slack) { S.slack *= Math.exp(-(t - S.at) / 70); if (Math.abs(S.slack) < .5) S.slack = 0; }
    S.at = t; S.p = p;
    S.x = dir * (S.slack + (1 - p) * w); // where the next page is; the one before is one screen away from it
    shift(area, S.x);
    if (S.barComes) shift(bar, S.x); else if (S.barGoes) shift(bar, S.x - dir * w);
    Details.bar.at(p); window.Mascot?.ride(p, S);
  }
  function finish(ok) {
    const s = S;
    if (!s) return;
    cancelAnimationFrame(raf); S = null;
    if (ok) window.Mascot?.near(s.x); // where it is going to sit: read now, before everything changes
    // back where it was: on again before it stops leaving, so it is never hidden, not even for an instant (it would start again from
    // the top, with everything on it coming in anew)
    if (!ok) { quiet = true; try { switchToTab(s.from); } finally { quiet = false; } }
    if (s.same) s.old.remove(); else { s.old.classList.remove("leaving"); s.old.style.cssText = ""; }
    if (!ok) { if (s.same && s.scroll) $1("#chatScroll").scrollTop = s.scroll; else if (!s.same) placed(s.old, true); calm(); requestAnimationFrame(calm); }
    area.style.transform = bar.style.transform = "";
    shell.classList.remove("paging", "bar-goes");
    Details.bar.rest(ok); window.Mascot?.land(ok); ready();
    requestAnimationFrame(() => { if (!S) resting.splice(0).forEach((f) => f()); });
  }
  /** A spring: it starts with the speed of the finger and stops without bouncing. */
  function settle(goal, v, w) {
    let last = performance.now(), x = S.p;
    S.held = 0; S.goal = goal; S.touch = false; S.v = v;
    const step = () => {
      const t = performance.now();
      for (let dt = Math.min(48, t - last); dt > 0; dt -= 4) { const h = Math.min(4, dt); v += (-w * w * (x - goal) - 2 * w * v) * h; x += v * h; }
      last = t;
      if ((goal ? x >= 1 : x <= 0) || (Math.abs(x - goal) < .0015 && Math.abs(v) < .0004)) return finish(goal === 1);
      S.v = v; draw(x); raf = requestAnimationFrame(step);
    };
    raf = requestAnimationFrame(step);
  }
  /** motion.js asks here first: true if the pages move this way. `moved` false = the same page. */
  function take(old, next, way, change, moved) {
    if (quiet) { change(); return true; }
    if (!next) return false; // a page this device does not have
    let slack = 0;
    if (S) { // what was pressed before is done, then this; from where the pages are, if the one that goes is all in sight or one goes back
      const ok = S.touch ? S.p > .5 : S.goal === 1;
      if (ok && (way !== S.dir || S.p > .6)) slack = way * S.dir * ((1 - S.p) * S.w + S.slack);
      finish(ok);
    }
    if (!moved || !old || still() || !inRow()) { queueMicrotask(() => { away(next); placed(next); window.Mascot?.settle(); ready(); }); return false; }
    begin(way, change, old === next, slack); settle(1, 0, .0125);
    return true;
  }

  // --- the finger
  let f = null, edge = 0, block = 0;
  const free = (t) => {
    if (still() || !t.closest?.(".main-area, .topbar") || !inRow() || String(getSelection() || "").length) return false;
    if (t.closest("input[type=range], select, canvas, dialog, iframe, [contenteditable], .dd-menu, .chat-drawer, .browser-panel")) return false;
    for (let e = t; e && e !== area; e = e.parentElement) if (e.scrollWidth > e.clientWidth + 2 && /auto|scroll/.test(getComputedStyle(e).overflowX)) return false; // it scrolls sideways by itself
    return true;
  };
  const rubber = (d) => Math.sign(d) * 72 * (1 - Math.exp(-Math.abs(d) / 160));
  const slide = (x) => { for (const e of [area, bar]) if (x) shift(e, x); else e.style.transform = ""; };
  function lock(e, dx, t) {
    document.querySelectorAll(".drop-press").forEach((x) => x.remove()); // it was not a tap
    f.on = true; f.x = e.clientX; f.log = [[t, e.clientX]]; f.edge = false; f.base = 0;
    const dir = dx < 0 ? 1 : -1;
    let left = 0;
    if (S) {
      cancelAnimationFrame(raf);
      if (S.goal !== 1 || dir !== S.dir || S.p < .6) { f.base = S.p; S.touch = true; S.since = performance.now(); return wait(); } // the passage under way is taken in hand again
      left = (1 - S.p) * S.w + S.slack; finish(true); // another quick one: on to the next page, without a jump
    }
    const l = tabs(), next = l[l.findIndex((b) => b.dataset.tab === now()) + dir];
    if (!next) { cancelAnimationFrame(edge); f.edge = true; return; }
    if (typeof chatLetGo === "function") chatLetGo();
    begin(dir, () => { quiet = true; try { next.click(); } finally { quiet = false; } }, panelOf(now()) === panelOf(next.dataset.tab), left); // as if it had been pressed, so it loads what it needs
    S.touch = S.first = true; wait();
  }
  /** The finger is still: the page waits, the mascot does not. */
  function wait() { const tick = () => { if (!S || !f?.on) return; S.held = performance.now() - S.since; draw(S.p); raf = requestAnimationFrame(tick); }; cancelAnimationFrame(raf); raf = requestAnimationFrame(tick); }
  // Touch events, listened to on the very thing that was touched: they go on also when changing page takes it away. The time is
  // the one of the finger, not of when the app gets to it: a phone that is busy for a moment must not lose a quick swipe
  addEventListener("touchstart", (ev) => {
    const e = ev.changedTouches?.[0], t = ev.target;
    if (!e) return;
    if (ev.touches.length > 1) { if (f && !f.on) f = null; return; }
    f = free(t) ? { id: e.identifier, x: e.clientX, y: e.clientY, at: ev.timeStamp, on: false } : null;
    if (!f) return;
    const mine = f, one = (x) => [...x.changedTouches].find((k) => k.identifier === mine.id), on = (x) => { const k = one(x); if (k && f === mine) move(k, x.timeStamp); };
    const off = (x) => { const k = one(x); if (!k) return; t.removeEventListener("touchmove", on); t.removeEventListener("touchend", off); t.removeEventListener("touchcancel", off); if (f !== mine) return; if (f.on && x.type === "touchend") move(k, x.timeStamp); up(x.timeStamp); };
    t.addEventListener("touchmove", on, { passive: true }); t.addEventListener("touchend", off); t.addEventListener("touchcancel", off);
  }, { capture: true, passive: true });
  function move(e, t) {
    const dx = e.clientX - f.x, dy = e.clientY - f.y;
    if (!f.on) {
      if (t - f.at > 450 || (Math.abs(dy) > 10 && Math.abs(dy) >= Math.abs(dx))) f = null; // a long press, or it goes up and down
      else if (Math.abs(dx) > 10 && Math.abs(dx) > Math.abs(dy) * 1.25) lock(e, dx, t);
      return;
    }
    f.log.push([t, e.clientX]); while (f.log.length > 2 && t - f.log[0][0] > 90) f.log.shift();
    if (f.edge) { f.now = rubber(dx); slide(f.now); window.Mascot?.bump(f.now); return; }
    if (!S) return;
    const p = f.base - dx * S.dir / S.w;
    if (p < -.05 && !f.base) { const back = S.dir; finish(false); f.on = false; f.at = t; f.x = e.clientX - back * 6; return; } // the other way
    if (Math.abs(e.clientX - (S.spot ?? -99)) > 5) { S.spot = e.clientX; S.since = performance.now(); }
    const q = Math.max(0, Math.min(1, p));
    // if getting the page ready took a moment the finger is already further on: the page runs after it, it does not jump there
    if (S.first) { S.first = false; const far = (q - S.p) * S.w; if (far > 14) S.slack += far; }
    S.p = q; // drawn once per frame, by wait()
  }
  function up(t) {
    const g = f; f = null;
    if (!g.on) return;
    block = performance.now() + 60;
    const a = g.log[0], b = g.log.at(-1), vx = t - b[0] < 70 && b[0] > a[0] ? (b[1] - a[1]) / (b[0] - a[0]) : 0;
    if (g.edge) { // nothing beyond: it comes back
      let x = g.now || 0, v = 0, last = performance.now();
      const back = () => { const t = performance.now(); for (let dt = Math.min(48, t - last); dt > 0; dt -= 4) { const h = Math.min(4, dt); v += (-.0004 * x - .036 * v) * h; x += v * h; } last = t; if (Math.abs(x) < .3) { slide(0); window.Mascot?.bump(0); } else { slide(x); edge = requestAnimationFrame(back); } };
      return back();
    }
    if (!S) return;
    cancelAnimationFrame(raf);
    const v = -vx * S.dir / S.w;
    settle((Math.abs(vx) > .4 ? v > 0 : S.p + v * 160 > .5) ? 1 : 0, v, .0165);
  }
  addEventListener("click", (e) => { if (e.isTrusted && (performance.now() < block || e.target.closest?.(".leaving"))) { // the end of a swipe, or a page that is going away
      e.preventDefault(); e.stopPropagation(); } }, true);
  ready(2500); // the app has just been opened: first what is in sight
  return { take, topOf, wait: wait_, rest, get moving() { return !!S; } };
})();
window.Pages = Pages;
