// One file of the gallery on the whole screen. Two fingers, a double touch or the wheel make the picture as big as one wants;
// a swipe leafs through the others, down puts it away. What can be done with it is in one row at the bottom. A touch on the
// picture leaves it alone on the screen.
const Viewer = (() => {
  const ic = (d, s = 22) => `<svg class="ic" width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  const I = {
    close: '<path d="M6 6l12 12M18 6L6 18"/>', info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>',
    share: '<circle cx="18" cy="5" r="2.6"/><circle cx="6" cy="12" r="2.6"/><circle cx="18" cy="19" r="2.6"/><path d="M8.3 10.7l7.4-4.3M8.3 13.3l7.4 4.3"/>',
    copy: '<rect x="8" y="8" width="12" height="12" rx="3"/><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2"/>',
    save: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>', change: '<path d="M4 20L15.5 8.5M13 6l5 5"/><path d="M18 3v4M16 5h4M6 4v3M4.500 5.500h3M19 15v3M17.500 16.500h3"/>',
    chat: '<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/>', bin: '<path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/>',
    before: '<path d="M15 5l-7 7 7 7"/>', after: '<path d="M9 5l7 7-7 7"/>',
  };
  const GAP = 24, still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;
  const curve = (n) => getComputedStyle(document.documentElement).getPropertyValue(n).trim();
  let root = null, stage, strip, sheet, ctl = null;
  let list = [], at = 0, slides = new Map();
  let k = 1, x = 0, y = 0;   // how much bigger than when it fits, and how far from the middle
  let whole = false;         // the picture alone, on the whole screen
  let opened = false, back = null;

  const item = (i = at) => Studio.entry(list[i]) || { name: list[i] };
  const film = (i = at) => Pics.isFilm(list[i]);
  const slide = () => slides.get(at);
  const wide = () => matchMedia("(min-width: 860px)").matches;

  // ---------- the window ----------
  function make() {
    root = document.createElement("div");
    root.className = "vw"; root.id = "viewer"; root.hidden = true;
    root.setAttribute("role", "dialog"); root.setAttribute("aria-modal", "true"); root.setAttribute("aria-label", "Galleria");
    root.innerHTML = `<div class="vw-veil"></div><div class="vw-stage"><div class="vw-strip"></div></div>
      <div class="vw-top"><button class="vw-btn" data-do="close" aria-label="Chiudi" title="Chiudi">${ic(I.close)}</button><span class="vw-count" data-no-i18n></span><button class="vw-btn" data-do="info" aria-label="Dettagli" title="Dettagli">${ic(I.info)}</button></div>
      <button class="vw-btn vw-arrow vw-before" data-do="before" aria-label="Precedente" title="Precedente">${ic(I.before)}</button><button class="vw-btn vw-arrow vw-after" data-do="after" aria-label="Successiva" title="Successiva">${ic(I.after)}</button>
      <div class="vw-dock" role="toolbar" aria-label="Cosa farne"></div>
      <div class="vw-cover" hidden></div><div class="vw-sheet" role="dialog" aria-modal="true" hidden><span class="vw-grip"></span><div class="vw-sheet-in"></div></div>`;
    document.body.appendChild(root);
    stage = root.querySelector(".vw-stage"); strip = root.querySelector(".vw-strip"); sheet = root.querySelector(".vw-sheet");
    root.addEventListener("click", (e) => { const b = e.target.closest("[data-do]"); if (b) { SoundFX.click(); DO[b.dataset.do]?.(b); } });
    root.querySelector(".vw-cover").addEventListener("click", closeSheet);
    stage.addEventListener("pointerdown", down); stage.addEventListener("pointermove", move);
    for (const n of ["pointerup", "pointercancel"]) stage.addEventListener(n, up);
    stage.addEventListener("wheel", wheel, { passive: false });
    stage.addEventListener("dragstart", (e) => e.preventDefault());
  }

  /** The row at the bottom: what this device and the model that is on can do with it. */
  function dock() {
    const isV = film(), l = [];
    if (window.AndroidFileBridge?.shareFile) l.push(["share", "Condividi", I.share]);
    else if (!isV && window.ClipboardItem) l.push(["copy", "Copia", I.copy]);
    l.push(["save", "Salva", I.save]);
    if (Studio.tools(item()).length) l.push(["change", isV ? "Continua" : "Modifica", I.change]);
    if (!isV) l.push(["chat", "In chat", I.chat]);
    l.push(["bin", "Elimina", I.bin]);
    root.querySelector(".vw-dock").innerHTML = l.map(([d, n, i]) => `<button data-do="${d}">${ic(i)}<span>${n}</span></button>`).join("");
    root.querySelector(".vw-count").textContent = list.length > 1 ? `${at + 1} / ${list.length}` : "";
    root.querySelector(".vw-before").disabled = at === 0;
    root.querySelector(".vw-after").disabled = at === list.length - 1;
    root.classList.toggle("alone", list.length < 2);
  }

  // ---------- where the picture is ----------
  /** The size it has when it fits: between the two rows of buttons, or on the whole screen when it is alone. */
  function fit(i = at) {
    const s = slides.get(i), W = stage.clientWidth, H = stage.clientHeight, r = s?.ratio || 1;
    const side = whole ? 0 : wide() ? 76 : 12, top = whole ? 0 : 68, low = whole ? 0 : root.querySelector(".vw-dock").offsetHeight + 28;
    let w = Math.min(W - side * 2, (H - top - low) * r);
    if (s?.px) w = Math.min(w, s.px * 1.5); // a small one is not blown up until it is asked to
    return { w: Math.max(40, w), h: Math.max(40, w) / r, cy: (top - low) / 2, W, H };
  }
  function lay(i = at) {
    const s = slides.get(i);
    if (!s) return;
    const f = fit(i);
    Object.assign(s.box.style, { width: `${f.w}px`, height: `${f.h}px`, translate: `0 ${f.cy}px` });
    s.node.style.transform = `translateX(${(i - at) * (f.W + GAP)}px)`;
  }
  const put = () => { const s = slide(); if (s) s.box.style.transform = k === 1 && !x && !y ? "" : `translate3d(${x}px, ${y}px, 0) scale(${k})`; };
  /** Where it is in this very moment, also while something moves it. */
  function hold() {
    const s = slide();
    if (!s?.fly) return;
    const m = new DOMMatrix(getComputedStyle(s.box).transform);
    s.fly.cancel(); s.fly = null;
    k = m.a || 1; x = m.e; y = m.f;
    put();
  }
  /** It goes there by itself. */
  function fly(to, ms = 300, how = "--enter") {
    hold();
    const s = slide(), from = getComputedStyle(s.box).transform;
    ({ k = 1, x = 0, y = 0 } = to);
    put();
    show();
    if (still() || ms <= 0) return Promise.resolve();
    const a = s.fly = s.box.animate([{ transform: from === "none" ? "translate3d(0,0,0) scale(1)" : from }, { transform: `translate3d(${x}px, ${y}px, 0) scale(${k})` }], { duration: ms, easing: curve(how) });
    return a.finished.then(() => { if (s.fly === a) s.fly = null; }, () => {});
  }
  const most = () => { const s = slide(), f = fit(); return Math.max(4, s?.px ? (2 * s.px) / (f.w * devicePixelRatio) : 4); };
  /** How far it can go before an edge of it comes inside the screen. */
  function edges(z = k) {
    const f = fit(), a = Math.max(0, (f.w * z - f.W) / 2), b = Math.max(0, (f.h * z - f.H) / 2);
    return { l: -a, r: a, t: -b - f.cy, b: b - f.cy, tall: f.h * z > f.H };
  }
  const within = (z, px, py) => { const e = edges(z); return { k: z, x: Math.min(e.r, Math.max(e.l, px)), y: z <= 1 ? 0 : e.tall ? Math.min(e.b, Math.max(e.t, py)) : -fit().cy }; };
  const soft = (v, a, b) => (v < a ? a - (a - v) * 0.35 : v > b ? b + (v - b) * 0.35 : v); // it gives a little beyond the edge
  /** Bigger or smaller around a point of the screen, that stays under the finger. */
  function around(z, cx, cy) {
    const f = fit(), ox = cx - f.W / 2, oy = cy - f.H / 2 - f.cy, px = (ox - x) / k, py = (oy - y) / k;
    return { k: z, x: ox - px * z, y: oy - py * z };
  }
  function zoom(z, cx, cy, ms) { z = Math.min(most(), Math.max(1, z)); const p = around(z, cx, cy); return fly(within(z, p.x, p.y), ms); }
  /** A double touch: as big as to fill the screen, or back. */
  function toggle(cx, cy) {
    hold();
    if (k > 1.05) return zoom(1, cx, cy);
    const f = fit(), fill = Math.max(f.W / f.w, f.H / f.h);
    zoom(fill > 1.4 && fill < 3.2 ? fill * 1.02 : 2.5, cx, cy);
  }

  /** The buttons are there unless the picture is alone, or bigger than the screen. */
  function show() { root.classList.toggle("bare", whole || k > 1.02); root.classList.toggle("big", k > 1.02); }
  function alone(on) {
    if (whole === on || film()) return;
    hold();
    const s = slide(), a = s.box.getBoundingClientRect();
    whole = on; k = 1; x = y = 0;
    for (const i of slides.keys()) lay(i);
    put(); show();
    const b = s.box.getBoundingClientRect();
    if (!still() && b.width) {
      const aFly = s.box.animate([{ transform: `translate(${a.left + a.width / 2 - b.left - b.width / 2}px, ${a.top + a.height / 2 - b.top - b.height / 2}px) scale(${a.width / b.width})` }, { transform: "none" }], { duration: 300, easing: curve("--enter") });
      s.fly = aFly;
      aFly.finished.then(() => { if (s.fly === aFly) s.fly = null; }, () => {});
    }
  }

  // ---------- one after the other ----------
  function add(i) {
    if (slides.has(i) || i < 0 || i >= list.length) return;
    const name = list[i], it = item(i), node = document.createElement("div"), box = document.createElement("div");
    node.className = "vw-slide"; box.className = "vw-pic"; node.appendChild(box);
    const s = { node, box, name, ratio: it.width && it.height ? it.width / it.height : 1, px: +it.width || 0 };
    const sized = (w, h) => { if (!w || !h) return; const r = w / h, was = s.ratio; s.px = Math.max(s.px, w); if (Math.abs(r / was - 1) > 0.02) { s.ratio = r; } lay(i); };
    slides.set(i, s);
    strip.appendChild(node);
    lay(i);
    if (film(i)) {
      const v = s.video = document.createElement("video");
      v.controls = true; v.loop = true; v.playsInline = true; v.preload = "metadata";
      v.setAttribute("controlslist", "nodownload noremoteplayback");
      v.addEventListener("loadedmetadata", () => sized(v.videoWidth, v.videoHeight));
      box.appendChild(v);
      Studio.thumbUrl(name).then((u) => { v.poster = u; }, () => {});
    } else {
      const low = new Image();
      low.alt = ""; low.className = "vw-low"; low.draggable = false;
      low.addEventListener("load", () => { if (!s.full) sized(it.width || low.naturalWidth, it.height || low.naturalHeight); });
      Studio.thumbUrl(name).then((u) => { low.src = u; }, () => {});
      box.appendChild(low);
    }
  }
  /** The whole file of the one on the screen, then of its neighbours when they are on this device. */
  async function load(i = at) {
    const s = slides.get(i);
    if (!s || s.asked) return;
    s.asked = true;
    try {
      if (s.video) {
        const u = await Pics.film(s.name);
        if (slides.get(i) !== s || !opened) return;
        s.video.src = u;
        if (i === at && opened) s.video.play().catch(() => {});
      }
      else {
        const img = new Image();
        img.alt = String(item(i).prompt || "").slice(0, 200); img.draggable = false; img.src = await Pics.picture(s.name);
        await img.decode();
        if (slides.get(i) !== s || !opened) return;
        s.full = true; s.px = Math.max(s.px, img.naturalWidth);
        if (Math.abs(img.naturalWidth / img.naturalHeight / s.ratio - 1) > 0.02) { s.ratio = img.naturalWidth / img.naturalHeight; lay(i); }
        s.box.replaceChildren(img);
      }
    } catch (e) {
      s.asked = false;
      if (i === at && opened) notify(film(i) ? "Video non trovato: è su un altro dispositivo e Drive non risponde." : "Immagine non trovata: è su un altro dispositivo e Drive non risponde.", "warn");
    }
    if (i === at) for (const n of [at + 1, at - 1]) if (slides.has(n) && !film(n) && item(n).local !== false) load(n);
  }
  function settle() {
    for (const [i, s] of slides) if (Math.abs(i - at) > 1) { s.video?.pause(); s.node.remove(); slides.delete(i); }
    for (const i of [at, at + 1, at - 1]) add(i);
    for (const i of slides.keys()) lay(i);
    strip.style.transform = "";
    dock(); show();
    load();
  }
  let leafing = null;
  function leaf(way, dx = 0, speed = 0) {
    const to = at + way, W = stage.clientWidth + GAP;
    if (to < 0 || to >= list.length) way = 0;
    slide()?.video?.pause();
    hold();
    const end = () => {
      leafing = null;
      if (way) { const s = slide(); k = 1; x = y = 0; if (s) s.box.style.transform = ""; at += way; if (film() && whole) whole = false; }
      settle();
      if (way) slide()?.video?.play().catch(() => {});
    };
    if (still()) return end();
    const ms = Math.max(140, Math.min(300, Math.abs(way * W + dx) / Math.max(1.6, Math.abs(speed))));
    leafing = strip.animate([{ transform: `translateX(${dx}px)` }, { transform: `translateX(${-way * W}px)` }], { duration: ms, easing: curve("--enter"), fill: "forwards" });
    const mine = leafing;
    mine.finished.then(() => { end(); mine.cancel(); }, () => {});
  }

  // ---------- fingers, mouse, wheel ----------
  const fingers = new Map();
  let act = "", start = null, tap = null, trail = [];
  const middle = () => { const [a, b] = [...fingers.values()]; return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, d: Math.hypot(a.x - b.x, a.y - b.y) }; };
  function down(e) {
    if (e.button > 0 || leafing) return;
    // the bar of a film is of the film
    if (film() && e.target.tagName === "VIDEO" && e.clientY > e.target.getBoundingClientRect().bottom - 72) return;
    fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (!film()) { hold(); stage.setPointerCapture(e.pointerId); }
    if (fingers.size === 2 && !film()) {
      if (act === "leaf" || act === "pull") { strip.style.transform = ""; root.style.removeProperty("--veil"); root.classList.remove("pulled"); k = 1; x = y = 0; put(); }
      act = "pinch"; start = { ...middle(), k, px: x, py: y }; tap = null;
    } else if (fingers.size === 1) { act = ""; start = { x: e.clientX, y: e.clientY, px: x, py: y, t: e.timeStamp, on: !!e.target.closest(".vw-pic") }; trail = [{ x: e.clientX, y: e.clientY, t: e.timeStamp }]; }
  }
  function move(e) {
    const f = fingers.get(e.pointerId);
    if (!f || !start) return;
    f.x = e.clientX; f.y = e.clientY;
    if (act === "pinch") {
      if (fingers.size < 2) return;
      const m = middle(), z = start.k * m.d / Math.max(1, start.d), top = most(), g = z < 1 ? 1 - (1 - z) * 0.55 : z > top ? top * (z / top) ** 0.3 : z;
      const a = fit(), ox = start.x - a.W / 2, oy = start.y - a.H / 2 - a.cy;
      k = g; x = m.x - a.W / 2 - (ox - start.px) / start.k * g; y = m.y - a.H / 2 - a.cy - (oy - start.py) / start.k * g;
      put(); show();
      return;
    }
    const dx = f.x - start.x, dy = f.y - start.y;
    trail.push({ x: f.x, y: f.y, t: e.timeStamp });
    while (trail.length > 2 && e.timeStamp - trail[0].t > 90) trail.shift();
    if (!act) {
      if (Math.hypot(dx, dy) < 8) return;
      act = k > 1.02 ? "pan" : Math.abs(dx) > Math.abs(dy) ? (list.length > 1 ? "leaf" : "none") : "pull";
      if (film() && act !== "none") stage.setPointerCapture(e.pointerId);
      start.x += Math.sign(dx) * Math.min(8, Math.abs(dx)); start.y += Math.sign(dy) * Math.min(8, Math.abs(dy)); // from here, without a jump
      stage.classList.add("moving");
      return move(e);
    }
    if (act === "pan") {
      const a = edges();
      x = soft(start.px + dx, a.l, a.r); y = a.tall ? soft(start.py + dy, a.t, a.b) : -fit().cy + (start.py + dy + fit().cy) * 0.35;
      put();
    } else if (act === "leaf") {
      const end = (dx > 0 && at === 0) || (dx < 0 && at === list.length - 1);
      strip.style.transform = `translateX(${end ? dx * 0.3 : dx}px)`;
    } else if (act === "pull") {
      const far = Math.min(1, Math.abs(dy) / (stage.clientHeight * 0.5));
      k = 1 - far * 0.28; x = dx * 0.6; y = dy;
      root.style.setProperty("--veil", String(1 - far * 0.75));
      root.classList.add("pulled");
      put();
    }
  }
  function up(e) {
    if (!fingers.delete(e.pointerId) || !start) return;
    const was = act, a = trail[0], b = trail.at(-1), ms = Math.max(1, (b?.t || 0) - (a?.t || 0)), late = e.timeStamp - (b?.t || 0) > 60;
    const vx = a && b && !late ? (b.x - a.x) / ms : 0, vy = a && b && !late ? (b.y - a.y) / ms : 0, dx = e.clientX - start.x, dy = e.clientY - start.y;
    if (was === "pinch") {
      if (fingers.size) { const [f] = fingers.values(); act = "pan"; start = { x: f.x, y: f.y, px: x, py: y, t: e.timeStamp }; trail = [{ ...f, t: e.timeStamp }]; return; }
      act = ""; start = null;
      return rest(260);
    }
    if (fingers.size) return;
    const begun = start;
    act = ""; start = null;
    stage.classList.remove("moving");
    if (e.type === "pointercancel") { if (was === "leaf") leaf(0, dx); else if (was === "pull") calm(); else if (was) rest(200); return; }
    if (was === "pan") return rest(Math.abs(vx) + Math.abs(vy) > 0.15 ? 520 : 240, vx * 190, vy * 190);
    if (was === "leaf") return leaf(Math.abs(dx) > stage.clientWidth * 0.28 || (Math.abs(vx) > 0.35 && Math.sign(vx) === Math.sign(dx)) ? (dx < 0 ? 1 : -1) : 0, dx, vx);
    if (was === "pull") return Math.abs(dy) > 120 || (Math.abs(vy) > 0.6 && Math.sign(vy) === Math.sign(dy)) ? close() : calm();
    if (was) return;
    if (film()) { if (!begun.on && e.pointerType === "mouse") close(); return; }
    // a touch: once it leaves the picture alone, twice it makes it bigger. A mouse makes it bigger at once, and beside it closes
    if (e.pointerType === "mouse") {
      const twice = tap && e.timeStamp - tap.t < 350; // who presses twice wants it bigger, not bigger and small again
      tap = { t: e.timeStamp };
      return twice ? undefined : begun.on ? toggle(e.clientX, e.clientY) : close();
    }
    if (tap && e.timeStamp - tap.t < 300 && Math.hypot(e.clientX - tap.x, e.clientY - tap.y) < 40) { clearTimeout(tap.timer); tap = null; return toggle(e.clientX, e.clientY); }
    const mine = tap = { t: e.timeStamp, x: e.clientX, y: e.clientY };
    mine.timer = setTimeout(() => { if (tap !== mine) return; tap = null; if (opened && k <= 1.02) alone(!whole); }, 300);
  }
  /** Let go: it stops where it can be, not smaller than when it fits nor too big. */
  function rest(ms, dx = 0, dy = 0) {
    const z = Math.min(most(), Math.max(1, k)), p = z === k ? { x: x + dx, y: y + dy } : around(z, stage.clientWidth / 2, stage.clientHeight / 2);
    fly(within(z, p.x, p.y), ms);
  }
  function calm() { root.style.removeProperty("--veil"); root.classList.remove("pulled"); fly({}, 260); }
  function wheel(e) {
    e.preventDefault();
    if (film() || !sheet.hidden || leafing) return;
    const goal = Math.min(most(), Math.max(1, k * Math.exp(-e.deltaY * (e.ctrlKey ? 0.01 : e.deltaMode ? 0.05 : 0.0022))));
    const aim = k; hold(); k = k || aim;
    zoom(goal, e.clientX, e.clientY, 140);
  }
  function key(e) {
    if (!opened) return;
    const done = () => { e.preventDefault(); e.stopImmediatePropagation(); };
    if (e.key === "Escape") {
      if (document.querySelector(".confirm-back")) return; // a question is in front of it
      done();
      return sheet.hidden ? close() : closeSheet();
    }
    if (!sheet.hidden || e.ctrlKey || e.metaKey || e.altKey || document.querySelector(".confirm-back")) return;
    const c = [stage.clientWidth / 2, stage.clientHeight / 2];
    if (e.key === "ArrowLeft") { done(); if (!leafing) leaf(-1); } else if (e.key === "ArrowRight") { done(); if (!leafing) leaf(1); }
    else if (e.key === "+" || e.key === "=") { done(); hold(); zoom(k * 1.5, ...c); } else if (e.key === "-") { done(); hold(); zoom(k / 1.5, ...c); }
    else if (e.key === "0") { done(); zoom(1, ...c); } else if (e.key === "Delete") { done(); DO.bin(); }
  }

  // ---------- coming and going ----------
  /** The same picture on the page behind, if it is in view: it grows out of there, and goes back there. */
  function origin(name) {
    const l = [...document.querySelectorAll(`[data-pic="${CSS.escape(name)}"], [data-name="${CSS.escape(name)}"]`)];
    return l.find((x) => { const r = x.getBoundingClientRect(); return r.width > 20 && r.bottom > 40 && r.top < innerHeight - 40 && x.checkVisibility?.() !== false; });
  }
  /** From the place it has there to the one it has here: the part that is cut there comes out meanwhile. */
  function between(from, box) {
    const a = from.getBoundingClientRect(), b = box.getBoundingClientRect(), s = Math.max(a.width / b.width, a.height / b.height);
    const ch = Math.max(0, (b.width - a.width / s) / 2), cv = Math.max(0, (b.height - a.height / s) / 2), r = parseFloat(getComputedStyle(from).borderTopLeftRadius) || 16;
    return { transform: `translate(${a.left + a.width / 2 - b.left - b.width / 2}px, ${a.top + a.height / 2 - b.top - b.height / 2}px) scale(${s})`, clipPath: `inset(${cv}px ${ch}px round ${r / s}px)` };
  }
  function open(names, name, from) {
    if (!root) make();
    list = [...new Set(names?.length ? names : [name])];
    at = Math.max(0, list.indexOf(name));
    if (list[at] !== name) { list = [name]; at = 0; }
    back = document.activeElement;
    slides.forEach((s) => s.node.remove()); slides = new Map(); strip.replaceChildren();
    k = 1; x = y = 0; whole = false; fingers.clear(); act = ""; start = null; tap = null;
    root.classList.remove("pulled", "leaving"); root.style.removeProperty("--veil");
    closeSheet(true);
    root.hidden = false; opened = true;
    window.Bars?.look();
    dock(); // the room it leaves is known only now
    settle();
    root.querySelector('[data-do="close"]').focus({ preventScroll: true });
    if (still()) return;
    root.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 160, easing: "ease" });
    const src = from?.isConnected ? from : origin(name), s = slide();
    if (src && src.getBoundingClientRect().width) s.fly = s.box.animate([between(src, s.box), { transform: "none", clipPath: "inset(0 round 20px)" }], { duration: 300, easing: curve("--enter") });
    else s.fly = s.box.animate([{ transform: "scale(.94)" }, { transform: "none" }], { duration: 300, easing: curve("--enter") });
    s.fly.finished.then(() => { s.fly = null; }, () => {});
  }
  function close() {
    if (!opened) return;
    opened = false;
    clearTimeout(tap?.timer); tap = null;
    const s = slide();
    s?.video?.pause();
    root.classList.add("leaving");
    window.Bars?.look();
    const end = () => { if (opened) return; root.hidden = true; root.classList.remove("leaving", "pulled", "bare", "big"); root.style.removeProperty("--veil"); slides.forEach((z) => { if (z.video) { z.video.removeAttribute("src"); z.video.load(); } z.node.remove(); }); slides = new Map(); };
    if (back?.isConnected) back.focus?.({ preventScroll: true });
    if (still() || !s) return end();
    const from = origin(s.name), now = getComputedStyle(s.box).transform;
    s.fly?.cancel(); s.fly = null;
    if (from) { s.box.style.transform = ""; const to = between(from, s.box); s.box.animate([{ transform: now, clipPath: "inset(0 round 20px)" }, to], { duration: 220, easing: curve("--move"), fill: "forwards" }); }
    else s.box.animate([{ transform: now }, { transform: `${now === "none" ? "" : now} translateY(${y > 0 ? 80 : 12}px) scale(.94)` }], { duration: 200, easing: curve("--leave"), fill: "forwards" });
    root.animate([{ opacity: 1 }, { opacity: 0 }], { duration: from ? 110 : 160, delay: from ? 130 : 40, easing: "ease", fill: "forwards" }).finished.then((a) => { end(); a.cancel(); }, end);
  }

  // ---------- the sheet: details, or what can be done ----------
  function openSheet(title, html) {
    const box = sheet.querySelector(".vw-sheet-in");
    box.innerHTML = `<div class="vw-sheet-head"><h2 id="vwSheetTitle">${title}</h2><button class="vw-btn" data-do="shut" aria-label="Chiudi">${ic(I.close, 20)}</button></div>${html}`;
    sheet.setAttribute("aria-labelledby", "vwSheetTitle");
    sheet.hidden = root.querySelector(".vw-cover").hidden = false;
    slide()?.video?.pause();
    if (!still()) { sheet.animate([{ transform: wide() ? "translateX(40px)" : "translateY(60%)", opacity: 0 }, { transform: "none", opacity: 1 }], { duration: 300, easing: curve("--enter") }); }
    box.querySelector("button")?.focus({ preventScroll: true });
  }
  function closeSheet(now) {
    if (sheet.hidden) return;
    root.querySelector(".vw-cover").hidden = true;
    if (now === true || still()) { sheet.hidden = true; return; }
    sheet.animate([{ transform: "none", opacity: 1 }, { transform: wide() ? "translateX(40px)" : "translateY(40%)", opacity: 0 }], { duration: 140, easing: curve("--leave") }).finished.then(() => { sheet.hidden = true; }, () => { sheet.hidden = true; });
  }
  function details() {
    const it = item(), row = (n, v, d) => (v === "" || v == null ? "" : `<div class="vw-row"><span>${n}</span><b data-no-i18n>${escapeHtml(String(v))}</b>${d ? `<button class="vw-mini" data-do="${d}" aria-label="Copia">${ic(I.copy, 16)}</button>` : ""}</div>`);
    const text = (n, v, d) => (v ? `<div class="vw-text"><div class="vw-text-head"><span>${n}</span><button class="vw-mini" data-do="${d}">${ic(I.copy, 16)}<span>Copia</span></button></div><p data-no-i18n>${escapeHtml(v)}</p></div>` : "");
    openSheet("Dettagli", text("Descrizione", it.prompt, "copyPrompt") + text("Da evitare", it.neg, "copyNeg") + `<div class="vw-rows">${Studio.facts(it).map(([n, v, d]) => row(n, v, d)).join("")}</div>`);
  }
  function change() {
    const l = Studio.tools(item());
    openSheet(film() ? "Cosa farne" : "Modifica", `<div class="vw-tools">${l.map((t, i) => `<button data-do="tool" data-i="${i}"><b>${escapeHtml(t.name)}</b><small>${escapeHtml(t.hint)}</small></button>`).join("")}</div>`);
  }

  const copied = (text) => navigator.clipboard?.writeText(String(text ?? "")).then(() => notify("Copiato.", "ok", 1800), () => notify("Copia non riuscita."));
  /** The file, on this device: fetched from Drive when it was made on another one. */
  async function pathOf(name) {
    return invoke("media_gallery_path", { name }).catch(async () => {
      await invoke("media_local_read", { name, thumb: false });
      return invoke("media_gallery_path", { name });
    });
  }
  const DO = {
    close, before: () => { if (!leafing) leaf(-1); }, after: () => { if (!leafing) leaf(1); }, info: details, change, shut: () => closeSheet(),
    copyPrompt: () => copied(item().prompt), copyNeg: () => copied(item().neg), copySeed: () => copied(item().seed),
    tool(b) { const it = item(), t = Studio.tools(it)[+b.dataset.i]; closeSheet(true); close(); t?.run(); },
    async share() {
      try {
        const res = String(window.AndroidFileBridge.shareFile(await pathOf(list[at])));
        if (!res.startsWith("ok")) throw new Error(res.replace(/^err:/, ""));
      } catch (e) { notify(errText(e)); }
    },
    async copy() {
      try {
        const png = (async () => {
          const img = new Image();
          img.crossOrigin = "anonymous"; img.src = await Pics.picture(list[at]);
          await img.decode();
          const c = document.createElement("canvas");
          c.width = img.naturalWidth; c.height = img.naturalHeight;
          c.getContext("2d").drawImage(img, 0, 0);
          return new Promise((ok, no) => c.toBlob((b) => (b ? ok(b) : no(new Error("Copia non riuscita."))), "image/png"));
        })();
        await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
        notify("Immagine copiata: incollala dove vuoi.", "ok", 2600);
      } catch (_) { notify("Copia non riuscita: usa Salva."); }
    },
    async save() {
      const name = list[at];
      try {
        const path = await pathOf(name), phone = window.AndroidFileBridge?.saveToGallery;
        if (!phone) return notify(`Salvata in ${await invoke("media_export", { name })}`, "ok");
        const res = String(phone(path, Pics.isFilm(name)));
        if (!res.startsWith("ok:")) throw new Error(res.replace(/^err:/, ""));
        notify(`Salvata in ${res.slice(3)}`, "ok");
      } catch (e) { notify(errText(e)); }
    },
    chat() { const it = item(); close(); Studio.toChat(it); },
    async bin() {
      const name = list[at], isV = film();
      if (!(await askConfirm(isV ? "Eliminare questo video da tutti i dispositivi (e da Drive)?" : "Eliminare questa immagine da tutti i dispositivi (e da Drive)?", "Elimina"))) return;
      try { await invoke("media_local_delete", { name }); } catch (e) { return notify(errText(e)); }
      if (opened) {
        if (list.length < 2) close();
        else {
          slides.forEach((s) => { if (s.video) { s.video.pause(); s.video.removeAttribute("src"); s.video.load(); } s.node.remove(); }); slides = new Map();
          list.splice(at, 1); at = Math.min(at, list.length - 1); k = 1; x = y = 0;
          settle();
          Motion.fresh(slide()?.box);
        }
      }
      await Studio.forget(name);
    },
  };

  document.addEventListener("keydown", key, true);
  window.addEventListener("resize", () => { if (!opened) return; k = 1; x = y = 0; slide()?.fly?.cancel(); put(); for (const i of slides.keys()) lay(i); show(); });
  return { open, close, isOpen: () => opened };
})();
