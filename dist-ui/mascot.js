// The mascot: a small demon with two horns, only one in the whole app. It has a seat in every page but the one of the bot, who has a
// face of its own: from there it jumps away, over the side of the screen. It gets to its seat with a jump, never stopping in mid air; it sees where one touches, reacts to what happens, and now and then does
// something of its own. Nothing here goes on forever: an animation without an end keeps the whole window awake at every frame.
const Mascot = (() => {
  // as big as the screen: asked once, because asking makes a phone lay out the whole page again (it was nine tenths of the work of a swipe)
  let VW = innerWidth, VH = innerHeight;
  addEventListener("resize", () => { VW = innerWidth; VH = innerHeight; }, true);
  const $1 = (s, r = document) => r.querySelector(s), still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  const SPRING = "linear(0, .33 9%, .81 20%, 1.09 32%, 1.16 40%, 1.12 52%, 1.03 68%, .99 80%, 1)", WIDE = 64, TALL = WIDE * 80 / 68;
  const box = document.createElement("div");
  box.innerHTML = `<svg class="dm" viewBox="16 8 68 80" aria-hidden="true"><g class="dm-body"><path class="dm-ink dm-horn left" d="M27 50C20 37 20 24 25 14C30 24 36 29 45 31L45 50Z"/><path class="dm-ink dm-horn right" d="M73 50C80 37 80 24 75 14C70 24 64 29 55 31L55 50Z"/><rect class="dm-ink" x="22" y="31" width="56" height="54" rx="20"/><g class="dm-look"><g class="dm-lid"><g class="dm-eyes"><rect class="dm-eye" x="39" y="50" width="7" height="15" rx="3"/><rect class="dm-eye" x="54" y="50" width="7" height="15" rx="3"/></g></g><ellipse class="dm-eye dm-mouth" cx="50" cy="74" rx="3.4" ry="4"/><path class="dm-line dm-brow" d="M53 46L63 42"/><path class="dm-line dm-smile" d="M35 60Q41 51 46 60M54 60Q59 51 65 60"/><path class="dm-line dm-squint" d="M36 52L45 57.5L36 63M64 52L55 57.5L64 63"/></g></g></svg>`;
  const me = box.firstElementChild, body = $1(".dm-body", me), gaze = $1(".dm-look", me), horns = [...me.querySelectorAll(".dm-horn")];
  const layer = (name) => { const d = document.createElement("div"); d.className = name; d.setAttribute("aria-hidden", "true"); document.body.append(d); return d; };
  const scene = layer("sky scene"), sky = layer("sky"); // where it flies, and what it plays with

  // ---------------------------------------------------------------- the seats
  const seatFor = (parent, id, before) => { if (!parent) return; const i = document.createElement("i"); i.className = "seat"; if (id) i.id = id; if (before) parent.insertBefore(i, before); else parent.append(i); };
  seatFor($1(".hub-top"), "seatHub", $1("#hubBinBtn")); seatFor($1("label[for=stPrompt]"), "seatMedia"); seatFor($1(".composer-wrap"), "seatChat", $1(".composer-wrap").firstChild);
  const shown = (e) => (e?.getClientRects().length && getComputedStyle(e).visibility !== "hidden" ? e : null);
  const page = () => $1(".bottom-nav .nav-btn.active")?.dataset.tab; // a window that opens over a page leaves it where it is
  const botFace = () => shown($1(".bot-hello .bot-face")) || [...document.querySelectorAll(".bot-head .bot-face")].find(shown);
  const OUT = document.createElement("i"); // no seat: it is beyond the side of the screen
  /** Where it sits in a page. */
  function seatOf(name, root = document) {
    const at = (s) => shown($1(s, root));
    if (name === "server") return at("#tab-server .status-card .logo");
    if (name === "chat") return at("#chatMessages .welcome-top .logo") || at("#seatChat");
    if (name === "bot") return OUT;
    if (name === "hub") return at("#seatHub");
    if (name === "media") return at("#mediaEmpty .logo") || at("#seatMedia") || shown($1(".brand-dot"));
    return shown($1(".brand-dot"));
  }
  /** What it is behind of, in the chat: the message box, or what is over it now (the list of the steps, a goal, what waits to be sent). */
  const cover = (e) => (e?.id === "seatChat" ? [...e.parentNode.children].find((x) => x !== e && x.id !== "quoteChip" && x.offsetHeight && getComputedStyle(x).position !== "absolute") || null : null);
  /** How high it is over the message box: what comes and goes between the two lifts it and lets it down. */
  const height = (e) => (e?.id === "seatChat" ? $1(".composer-card").offsetTop - e.offsetTop : 0);
  function spot(e) { const r = e.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.bottom, w: r.width }; }
  const from = (e) => ({ ...spot(e), hide: cover(e), ink: "var(--text)", eye: e.closest(".card, .welcome-top") ? "var(--surface)" : "var(--bg)" });
  /** Beyond the side of the screen (1 the right, -1 the left), as high and as big as `q`. */
  const beyond = (side, q) => ({ ...q, x: side > 0 ? VW + q.w : -q.w, hide: null, box: null, slip: 0 });
  /** Is a window or a panel over this point? The same rule as the drawing: what has a higher place than the sky. Nobody would see it go.
   *  A word of the app that passes over it (a toast) is not one of them. */
  function covered(q) {
    for (let e = document.elementFromPoint(Math.max(1, Math.min(VW - 1, q.x)), Math.max(1, Math.min(VH - 1, q.y - q.w * .6))); e && e.id !== "toastHost"; e = e.parentElement) if (e.localName === "dialog" || +getComputedStyle(e).zIndex >= 30) return true;
    return false;
  }
  let seat = null, where = "", fly = 0, last = null, trip = null, away = null;
  function sit(e, at) {
    const was = me.parentNode === sky && me.style.visibility !== "hidden" ? drawn : null;
    cancelAnimationFrame(fly); fly = 0; seat = e || null; where = page(); sky.replaceChildren(); sky.style.clipPath = cut = ""; me.style.cssText = dyeAt = ""; drawn = hold = gap = null; beside.disconnect(); high = null;
    if (!e || e === OUT) return me.remove();
    if (was) { put = was; requestAnimationFrame(() => { put = null; }); }
    e.append(me); last = at || spot(e); left = null;
    for (const x of e.parentNode.children) if (x !== e) beside.observe(x);
    if (was) step(was.x - last.x, was.y - last.y);
  }
  // Its seat moves when something beside it comes or goes: it takes a small step there, it is never found somewhere else
  let drawn = null, left = 0, high = null;
  // It never leaves a point to be found in another. When the place where it should be changes all at once (another page pressed
  // while it flies, a seat that moves) it goes on from where one was seeing it, and the difference melts away in a moment
  let put = null, hold = null, gap = null;
  function seen() {
    if (me.parentNode === sky) return me.style.visibility === "hidden" ? null : drawn;
    if (put || !me.isConnected || stepping?.playState !== "running") return put; // `put` on its seat just now: nobody has seen it there yet
    const r = me.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.bottom, w: r.width }; // half way through a small step
  }
  const beside = new ResizeObserver(() => { if (!seat || me.parentNode !== seat) return; const h = height(seat), up = high == null ? 0 : h - high; high = h; if (up && !Pages.moving) { last = spot(seat); return climb(up); } const x = seat.offsetLeft, d = left == null ? 0 : left - x; left = x; if (d && !Pages.moving) { last = spot(seat); step(d, 0); } });
  function step(dx, dy) {
    const d = Math.hypot(dx, dy);
    if (d < 3 || d > 160 || still()) return;
    stepping = me.animate([{ transform: `translate(${dx}px,${dy}px)` }, { transform: `translate(${dx / 2}px,${dy / 2 - Math.min(14, 4 + d / 8)}px)` }, { transform: "none" }], { duration: 200 + d, easing: "ease-in-out" });
  }

  /** Something has come under it: it climbs behind it and looks out from above. It has gone: it drops back on the box. */
  function climb(up) {
    if (Math.abs(up) < 3 || still()) return;
    stepping?.cancel();
    stepping = me.animate(up > 0 ? [{ transform: `translateY(${up}px)`, easing: "cubic-bezier(.2,.7,.3,1)" }, { transform: "translateY(-6px) scale(.97,1.05)", offset: .72, easing: "ease-in-out" }, { transform: "none" }]
      : [{ transform: `translateY(${up}px)`, easing: "cubic-bezier(.5,0,.9,.6)" }, { transform: "translateY(0) scale(1.09,.88)", offset: .68, easing: "ease-out" }, { transform: "none" }], { duration: Math.min(520, 300 + Math.abs(up)) });
  }

  // ---------------------------------------------------------------- the jump
  /** `u` from 0, still on A, to 1, on B: it crouches, stretches, flies in an arc and lands. */
  function pose(u, A, B, dir = 0, speed = 0) {
    const ease = (a, b) => { const x = Math.max(0, Math.min(1, (u - a) / (b - a))); return x * x * (3 - 2 * x); }, bump = (x) => (x > 0 && x < 1 ? Math.sin(Math.PI * x) : 0);
    dir ||= Math.sign(B.x - A.x) || 1;
    const far = Math.hypot(B.x - A.x, B.y - A.y), tall = Math.max(A.w, B.w) * 80 / 68, air = Math.max(0, Math.min(1, (u - .06) / .88));
    const high = Math.max(14, Math.min(46 + far * .16, 130, Math.max(A.y, B.y) > 0 ? Math.min(A.y, B.y) - tall - 6 + Math.abs(A.y - B.y) * .1 : 60)); // not over the top of the screen
    let x = A.x + (B.x - A.x) * air, y = A.y + (B.y - A.y) * air - high * 4 * air * (1 - air), w = A.w + (B.w - A.w) * ease(.1, .9);
    if (hold) { const d = Math.max(Math.hypot(hold.x - x, hold.y - y), Math.abs(hold.w - w)); gap = d > 2 ? { x: hold.x - x, y: hold.y - y, w: hold.w - w, d, t: performance.now() } : null; hold = null; }
    if (gap) { const k = Math.exp((gap.t - performance.now()) / 85); if (k * gap.d < .5) gap = null; else { x += gap.x * k; y += gap.y * k; w += gap.w * k; } }
    const down = bump(u / .12) * .13 + bump((u - .9) / .1) * .1, up = Math.sin(Math.PI * air) * .09, fast = Math.min(.12, Math.abs(speed) * 22);
    const sx = (1 + down * .8 - up * .7 - fast * .6) * w / WIDE, sy = (1 - down + up + fast) * w / WIDE, turn = dir * (9 + fast * 60) * Math.sin(Math.PI * air) * Math.cos(Math.PI * air * .9);
    me.style.transform = `translate3d(${x - WIDE / 2}px,${y - TALL}px,0) rotate(${turn}deg) scale(${sx},${sy})`; drawn = { x, y, w };
    dye(u < .2 ? A.ink : u > .82 ? B.ink : "var(--text)", (u < .5 ? A : B).eye);
    look(dir * 6, u < .5 ? -4 : 4);
    const flap = (air < .5 ? 1 : -1) * Math.sin(Math.PI * air) * 9; ears(flap);
    behind(u < .5 ? A : B);
  }
  /** It goes behind something: what is in front is cut out of the sky. */
  let cut = "";
  function behind(q) {
    let path = "";
    if (q.hide) {
      let r = q.box; // measured by the one who moves the pages; else now
      if (!r) { const b = q.hide.getBoundingClientRect(); r = { left: b.left, top: b.top, width: b.width, height: b.height, k: parseFloat(getComputedStyle(q.hide).borderTopLeftRadius) || 0 }; }
      const k = Math.min(r.k, r.height / 2), w = r.width - 2 * k, h = r.height - 2 * k;
      if (r.width) path = `path(evenodd, "M-400 -400H${VW + 400}V${VH + 400}H-400Z M${r.left + k} ${r.top}h${w}a${k} ${k} 0 0 1 ${k} ${k}v${h}a${k} ${k} 0 0 1 ${-k} ${k}h${-w}a${k} ${k} 0 0 1 ${-k} ${-k}v${-h}a${k} ${k} 0 0 1 ${k} ${-k}Z")`;
    }
    if (path !== cut) sky.style.clipPath = cut = path;
  }
  let earsAt = 0, gazeAt = "", dyeAt = "";
  const ears = (deg) => { deg = Math.round(deg / 2) * 2; // in steps nobody can tell apart: what does not change is not drawn again
    if (deg === earsAt) return; earsAt = deg; horns.forEach((h, i) => { h.style.rotate = deg ? `${(i ? 1 : -1) * deg}deg` : ""; }); };
  const dye = (ink, eye) => { if (ink + eye === dyeAt) return; dyeAt = ink + eye; me.style.setProperty("--ink", ink); me.style.setProperty("--eye", eye); };
  // its movements are kept here: asking the browser for them makes it look at the styles of the whole page
  // (one that holds its last position is not over when it finishes: it stays here until it is taken away)
  const acts = new Set(), keep = (a) => { if (a) { acts.add(a); a.oncancel = () => acts.delete(a); if (a.effect.getTiming().fill === "none" || a.effect.getTiming().fill === "auto") a.onfinish = a.oncancel; } return a; };
  let stepping = null;
  function clear() { delete me.dataset.face; for (const a of [...acts]) a.cancel(); acts.clear(); }
  function takeOff() { cancelAnimationFrame(fly); fly = 0; hold = seen(); gap = null; clear(); stepping?.cancel(); stepping = null; me.style.cssText = `position:absolute;left:0;top:0;width:${WIDE}px;height:${TALL}px;transform-origin:50% 100%;will-change:transform`; dyeAt = ""; sky.append(me); }
  /** A jump that takes its time: `A` and `B` are read at every frame, the page may be moving under it. `turned` = it has gone elsewhere. */
  function jump(A, B, ms, dir, end, t0 = performance.now(), turned) {
    seat = null; fly = -1;
    const step = () => { if (turned?.()) return; const u = Math.min(1, (performance.now() - t0) / ms); pose(u, A(), B(), dir); if (u < 1) fly = requestAnimationFrame(step); else { fly = 0; end(); } };
    step();
  }
  function arrive(e, side) { sit(e); ears(0); if (e === OUT) glance(side); else thud(); settle(); }
  /** The same page, another seat: a chat that begins, a stroll. Or another page, where the pages do not slide (a wide window).
   *  `air`: it was already flying, and from there it goes on. */
  function hop(to, air) {
    const a = !air && seat?.isConnected && seat.getClientRects().length ? seat : null, out = seat === OUT, near = (q) => (q.x > VW / 2 ? 1 : -1);
    let A = a ? inView(from(a)) : air ? { ...air, hide: null, ink: "var(--text)", eye: "var(--bg)" } : !out && last ? { ...last, hide: null, ink: "var(--text)", eye: "var(--bg)" } : null;
    if (!to || still() || (to === OUT ? !A : !A && !out) || (A && covered(A)) || (to !== OUT && covered(from(to)))) return sit(to);
    const side = near(to === OUT ? A : from(to));
    takeOff();
    const B = () => (to === OUT ? beyond(side, A) : inView(from(to)));
    A ||= beyond(side, B()); const b = B(), ms = Math.min(620, 420 + Math.hypot(b.x - A.x, b.y - A.y) * .25) * (to === OUT ? .8 : 1);
    // another page meanwhile: it turns to its seat from where it is. Already in the air, or on its way out, it does not crouch first
    const turned = () => { const n = seatOf(page()); if (!n || n === to || (to !== OUT && shown(to))) return false; hop(n, drawn); return true; };
    jump(() => (a?.isConnected && a.getClientRects().length ? inView(from(a)) : A), B, ms, 0, () => arrive(to, side), performance.now() - (air || to === OUT ? .07 * ms : 0), turned);
  }
  /** `change` moves its seat to another place of the same page, or makes it bigger or smaller: it jumps there from where it was. */
  function reseat(change) {
    const s = seat, A = s && s !== OUT && me.parentNode === s && page() === where && !trip && !fly && !Pages.moving && !still() ? inView(from(s)) : null;
    change();
    const to = A && !covered(A) ? seatOf(page()) : null;
    if (!to || to === OUT) return settle();
    const b = spot(to);
    if (Math.hypot(b.x - A.x, b.y - A.y) < 3 && Math.abs(b.w - A.w) < 2) return;
    A.hide = null; takeOff(); hold = null; // it starts exactly from there, not from where the page has already put it
    const turned = () => { const n = seatOf(page()); if (!n || n === to || shown(to)) return false; hop(n, drawn); return true; };
    jump(() => A, () => inView(from(to)), Math.min(620, 440 + Math.hypot(b.x - A.x, b.y - A.y) * .25), 0, () => arrive(to, 1), performance.now(), turned);
  }
  let later = 0;
  /** To the seat of the page one is on, if it is not there. */
  function settle(home = false) {
    clearTimeout(later);
    if (Pages.moving || fly || trip) { later = setTimeout(settle, 120); return; } // it is in the air: asked again as soon as it is down
    if (!home && away?.contains(me) && shown(away) && page() === where) return;
    const s = seatOf(page());
    if (s && s === seat && (me.parentNode === s || s === OUT)) where = page(); // it had come down here while another page was open over this one
    else if (s) hop(s);
  }

  // ---------------------------------------------------------------- with the finger (pages.js says how far it is)
  function lift() {
    stop();
    const s = me.isConnected && me.parentNode !== sky ? me.parentNode : seatOf(page());
    let A0 = { out: true, side: 0 };
    if (s && s !== OUT && !covered(spot(s))) { A0 = from(s); last = spot(s); if (A0.hide) { const r = A0.hide.getBoundingClientRect(); A0.box = { left: r.left, top: r.top, width: r.width, height: r.height, k: parseFloat(getComputedStyle(A0.hide).borderTopLeftRadius) || 0 }; } }
    takeOff(); if (A0.out && hold) A0.side = hold.x > VW / 2 ? 1 : -1; // it was still on its way out: it turns back from there
    trip = { at: "a", to: "a", hop: 0, phase: -1, when: null, A0, B0: null, seen: 0 };
  }
  /** Always in sight: if its seat goes out at the side, the page runs under its feet; if the page has been scrolled and the seat is
   *  above or below the screen, it comes from just beyond that edge, never from where nobody can see it. */
  function inView(q) {
    const m = q.w / 2 + 12, x = Math.max(m, Math.min(VW - m, q.x)), tall = q.w * 80 / 68, y = q.y < 4 ? -8 : q.y - tall > VH - 4 ? VH + tall + 8 : q.y;
    return { ...q, x, y, slip: y === q.y ? q.x - x : 0 };
  }
  /** Where the two seats are when the pages are still. Measured now and again, not at every frame: a page may still be filling up. */
  function aim(S) {
    if (!trip) return;
    const b = seatOf(S.to, $1(".main-area > .tab-panel.active") || document), was = trip.B0;
    trip.seen = performance.now(); trip.B0 = { out: true };
    if (b && b !== OUT) { trip.B0 = from(b); trip.B0.x -= S.x || 0; if (trip.B0.hide) { const r = trip.B0.hide.getBoundingClientRect(); trip.B0.box = { left: r.left - (S.x || 0), top: r.top, width: r.width, height: r.height, k: parseFloat(getComputedStyle(trip.B0.hide).borderTopLeftRadius) || 0 }; } }
    if (was && !was.out !== !trip.B0.out || Math.hypot(was?.x - trip.B0.x, was?.y - trip.B0.y) > 3) hold ||= seen(); // the seat has moved meanwhile
  }
  function ride(p, S) {
    if (!trip) return;
    const t = performance.now();
    if (t - trip.seen > (trip.hop ? 100 : 400)) aim(S);
    const a = trip.A0, b = trip.B0, hidden = () => { me.style.visibility = "hidden"; hold = gap = null; };
    if (!b || (a.out && b.out)) return hidden();
    const gone = S.x - S.dir * S.w, moved = (q, x) => ({ ...q, x: q.x + x, box: q.box && { ...q.box, left: q.box.left + x } });
    // on the page of the bot it is not there: it leaves over the side its page goes to, and comes in from the side of the page that comes
    let A = a.out ? null : inView(moved(a, gone)), B = b.out ? beyond(-S.dir, A) : inView(moved(b, S.x));
    A ||= beyond(a.side || S.dir, B); trip.A = A; trip.B = B; trip.dir = a.out || b.out ? 0 : S.dir; me.style.visibility = "";
    // it jumps as soon as the next page has room for it, and goes back only if the finger really does
    const when = trip.when ??= b.out ? .3 : S.dir > 0 ? Math.max(.34, Math.min(.6, (b.x + 26) / S.w)) : .5;
    const want = S.goal != null && !S.touch ? (S.goal ? "b" : "a") : p > when ? "b" : p < when - .15 ? "a" : trip.to;
    if (want !== trip.to) { // half way through the jump one goes back: so does it, from where it is
      if (trip.hop) { trip.at = trip.to; trip.hop = t - Math.max(0, 1 - (t - trip.hop) / trip.ms) * trip.ms; } else { trip.hop = t; trip.ms = b.out ? 300 : Math.abs(S.v) > .0022 ? 320 : 400; trip.phase = -1; clear(); }
      trip.to = want;
    }
    if (trip.hop) {
      const u = Math.min(1, (t - trip.hop) / trip.ms), back = trip.at === "b", out = (back ? a : b).out;
      pose(u, back ? B : A, back ? A : B, back ? -trip.dir : trip.dir, S.v);
      if (u === 1) { trip.at = back ? "a" : "b"; trip.hop = 0; if (!out) thud(); else if (!back) glance(-S.dir); }
      return;
    }
    const on = trip.at === "a" ? A : B;
    if ((trip.at === "a" ? a : b).out && !hold && !gap) return hidden();
    pose(0, on, on, S.dir); // seated: the page carries it
    if (on.slip) me.style.transform += ` translateY(${-Math.abs(Math.sin(on.slip / 11)) * 5}px) rotate(${Math.sin(on.slip / 11) * 7}deg)`;
    if (S.touch && S.held > 320) return impatient(S.held - 320, S.dir);
    if (trip.phase >= 0) { trip.phase = -1; clear(); }
    if (trip.at === "b") return look(S.dir * -3, 0);
    const k = Math.min(1, p / when); // about to jump
    me.style.transform += ` scale(${1 + k * .09},${1 - k * .13})`; look(S.dir * 7 * Math.min(1, k * 2), -2 * k); ears(k * 10);
  }
  /** The finger has stopped before the jump: it stares, raises an eyebrow, points at the next page, taps its foot. */
  function impatient(ms, dir) {
    const lean = (a, b, time, hold) => act([{ transform: a }, { transform: b }], time, "ease-out", hold ? { fill: "forwards" } : undefined);
    const PLAN = [
      [0, () => { look(0, -1); ears(0); blink(1); }],
      [520, () => { me.dataset.face = "meh"; lean("none", "rotate(-7deg)", 260, true); }],
      [1450, () => { look(dir * 8, 0); act([{ transform: "rotate(-7deg)" }, { transform: `rotate(${dir * 9}deg)` }, { transform: `rotate(${dir * 5}deg)` }, { transform: `rotate(${dir * 9}deg)` }], 520, "ease-in-out", { fill: "forwards" }); flick(14, 420); }],
      [2150, () => { look(0, -1); lean(`rotate(${dir * 9}deg)`, "none", 240); }],
      [2550, () => { act([0, -7, 0, -7, 0].map((y) => ({ transform: `translateY(${y}px)` })), 460, "ease-in-out"); window.Haptic?.fire?.("tap"); }],
    ], LOOP = 3500, round = Math.floor(ms / LOOP), i = PLAN.findLastIndex(([at]) => ms % LOOP >= at), n = i + round * PLAN.length;
    if (n === trip.phase) return;
    trip.phase = n;
    if (!round || i) PLAN[i][1]();
  }
  /** The pages are about to stop: its seat is looked for while nothing has changed yet. */
  let found = null;
  function near(x = 0) { const e = seatOf(page()) || OUT, at = e === OUT ? null : spot(e); if (at) at.x -= x; found = { e, at }; }
  function land(ok) {
    const f = found; found = null;
    const t = trip, to = f?.e || seatOf(page()) || OUT; hold = seen(); trip = null; clear();
    const on = t && (t.at === "a" ? t.A : t.B), arrived = !t || (!t.hop && t.at === (ok ? "b" : "a"));
    if (arrived || !on || still()) { sit(to, f?.at); look(0, 0); ears(0); return; }
    const A = { ...on, hide: null, box: null }, side = t.B0?.out ? Math.sign(t.B.x) : t.A0.side || Math.sign(t.A.x); let e = to; // the page is there already: it ends its jump
    jump(() => A, () => { if (e !== OUT && !shown(e)) { e = seatOf(page()) || OUT; hold = drawn; } return e === OUT ? beyond(side || 1, A) : inView(from(e)); }, t.hop ? t.ms : 400, t.dir, () => arrive(e, side), t.hop || undefined);
  }
  /** There is nothing beyond the last page: it looks there, then shakes its head. */
  let bumped = false;
  function bump(x) {
    if (!me.isConnected || still()) return;
    if (x) { if (Math.abs(x) > 34) bumped = true; look(-Math.sign(x) * Math.min(8, Math.abs(x) / 5), 0); return; }
    look(0, 0);
    if (bumped) { bumped = false; face("meh", 700); act([0, -8, 8, -6, 0].map((d) => ({ transform: `rotate(${d}deg)` })), 620, "ease-in-out"); }
  }

  // ---------------------------------------------------------------- the body
  let held = null; // the position it holds: the next movement begins from its own first one, and takes its place
  const act = (frames, ms, easing = SPRING, more) => { if (still()) return null; const before = held, a = keep(body.animate(frames, { duration: ms, easing, ...more })); held = more?.fill ? a : null; before?.cancel(); return a; };
  const moves = (l, ms, easing) => act(l.map((transform) => ({ transform })), ms, easing);
  const flick = (deg, ms, delay = 0) => { if (!still()) horns.forEach((h, i) => h.animate([{ transform: "none" }, { transform: `rotate(${(i ? 1 : -1) * deg}deg)` }, { transform: `rotate(${(i ? -1 : 1) * deg * .4}deg)` }, { transform: "none" }], { duration: ms, delay, easing: "ease-out" })); };
  const blink = (n = 1) => { if (!still()) $1(".dm-eyes", me).animate([{ transform: "none" }, { transform: "scaleY(.12)" }, { transform: "none" }], { duration: 170, iterations: n, easing: "ease" }); };
  function look(x, y) { x = Math.round(x) || 0; y = Math.round(y) || 0; const to = x || y ? `translate(${x}px,${y}px)` : ""; if (to !== gazeAt) gaze.style.transform = gazeAt = to; }
  function toward(x, y) { const r = me.getBoundingClientRect(), dx = x - r.left - r.width / 2, dy = y - r.top - r.height * .6, d = Math.hypot(dx, dy) || 1, k = Math.min(1, d / 70); look(dx / d * 8 * k, dy / d * 7 * k); }
  let back = 0, faceT = 0;
  const idle = () => me.isConnected && !trip && !fly;
  function watch(x, y, ms = 1100) { if (!idle()) return; clearTimeout(back); toward(x, y); back = setTimeout(() => look(0, 0), ms); }
  function face(name, ms) { clearTimeout(faceT); me.dataset.face = name; if (ms) faceT = setTimeout(() => { if (me.dataset.face === name) delete me.dataset.face; }, ms); }
  function thud() { look(0, 0); ears(0); moves(["scale(1.16,.8)", "scale(.95,1.07)", "scale(1.03,.97)", "none"], 460, "cubic-bezier(.3,0,.3,1)"); flick(14, 460); window.Haptic?.fire?.("tap"); }
  const glance = (side) => { if (!still()) for (const i of botFace()?.querySelectorAll("i") || []) i.animate([{ translate: "0 0" }, { translate: `${side * 3}px -1px`, offset: .3 }, { translate: `${side * 3}px -1px`, offset: .7 }, { translate: "0 0" }], { duration: 760, easing: "ease-in-out" }); }; // the bot has seen it go

  // ---------------------------------------------------------------- what it reacts to
  let turn = 0;
  addEventListener("click", (e) => { // touched: a hop, then a tickle
    if (!e.target.closest?.(".seat, .logo, .brand-dot")?.contains(me)) return;
    e.preventDefault(); e.stopPropagation(); wake();
    if (turn++ % 2) { face("squint", 800); moves(["none", "rotate(-7deg)", "rotate(7deg)", "rotate(-6deg)", "rotate(6deg)", "rotate(-3deg)", "none"], 800, "cubic-bezier(.3,0,.2,1)"); flick(16, 700); }
    else { face("smile", 850); moves(["none", "scale(1.12,.84)", "translateY(-16px) scale(.93,1.08)", "scale(1.1,.88)", "scale(.98,1.03)", "none"], 850, "cubic-bezier(.3,0,.2,1)"); flick(12, 700, 120); }
    window.Haptic?.fire?.("tap");
  }, true);
  addEventListener("pointerdown", (e) => {
    wake();
    if (e.target.closest?.(".seat, .logo")?.contains(me)) return;
    watch(e.clientX, e.clientY);
    if (!idle() || !e.target.closest?.("#btnMoreMenu, #btnChatSettings, .bot-head .icon-btn")) return; // the settings: it turns to the button
    const r = me.getBoundingClientRect(), side = Math.sign(e.clientX - r.left - r.width / 2) || 1;
    act([{ transform: "none" }, { transform: `translateY(-7px) rotate(${side * 9}deg) scale(.97,1.05)`, offset: .3 }, { transform: `rotate(${side * 7}deg)`, offset: .7 }, { transform: "none" }], 620, "ease-out"); flick(18, 420);
  }, true);
  let typed = 0;
  addEventListener("input", (e) => { wake(); typed ||= requestAnimationFrame(() => { typed = 0; if (!idle() || seat === OUT || still()) return; const r = e.target.getBoundingClientRect?.(); if (r?.width) watch(Math.min(r.right, r.left + 24 + (e.target.value?.length || 0) * 7), r.top + r.height / 2, 900); }); }, true);
  let mouse = null; // its eyes follow the mouse; a phone has none
  addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse" || still() || seat === OUT) return;
    if (!mouse) requestAnimationFrame(() => { const m = mouse; mouse = null; if (idle() && !playing && seat !== OUT) { clearTimeout(back); toward(m.x, m.y); } });
    mouse = { x: e.clientX, y: e.clientY };
  }, { passive: true });
  /** The dark comes: a surprise. The light is back: it half closes its eyes. When the edge of the colour gets to it (details.js). */
  function theme(dark, x, y) {
    if (still()) return;
    const bot = page() === "bot" && botFace();
    if (bot) for (const i of bot.querySelectorAll("i")) i.animate([{ scale: "1" }, { scale: dark ? "1.3 1.25" : "1.1 .3", offset: .3 }, { scale: dark ? "1.3 1.25" : "1.1 .3", offset: .7 }, { scale: "1" }], { duration: 900, delay: 160, easing: "ease-out" });
    if (!idle()) return;
    wake(); clearTimeout(back);
    const r = me.getBoundingClientRect(), far = Math.hypot(r.left + r.width / 2 - x, r.top + r.height / 2 - y) / Math.hypot(Math.max(x, innerWidth - x), Math.max(y, innerHeight - y)), side = Math.sign(x - r.left - r.width / 2) || 1;
    setTimeout(() => {
      if (!idle()) return;
      if (dark) { face("wow", 980); toward(x, y); act([{ transform: "none" }, { transform: "scale(1.1,.86)", offset: .1 }, { transform: "translateY(-15px) scale(.92,1.14)", offset: .3 }, { transform: "scale(1.09,.9)", offset: .5 }, { transform: "scale(.98,1.04)", offset: .66 }, { transform: "none", offset: .8 }, { transform: "none" }], 900, "ease-out"); flick(24, 760, 60); }
      else { face("squint", 760); act([{ transform: "none" }, { transform: `rotate(${-side * 8}deg) scale(1.05,.93)`, offset: .25 }, { transform: `rotate(${-side * 7}deg) scale(1.04,.94)`, offset: .7 }, { transform: "none" }], 860, "ease-in-out"); flick(-14, 700); }
      setTimeout(() => { look(0, 0); blink(2); }, dark ? 1040 : 820);
    }, 120 + 330 * (dark ? far : 1 - far));
  }
  /** An answer has ended, the server is ready. */
  function happy() { if (!idle() || still()) return; wake(); face("smile", 1100); moves(["none", "scale(1.08,.9)", "translateY(-10px) scale(.95,1.06)", "scale(1.07,.92)", "none"], 620, "ease-out"); flick(12, 560, 80); }

  // ---------------------------------------------------------------- when nobody touches it: small things often, now and then
  // something of its own, then it falls asleep
  const now = () => performance.now(), wait = (ms) => new Promise((r) => setTimeout(r, ms)), rnd = (a, b) => a + Math.random() * (b - a), any = (l) => l[Math.random() * l.length | 0];
  let awake = now(), asleep = false, show = 0, playing = 0, next = now() + 14000, before = "";
  function stop() { show++; playing = 0; scene.replaceChildren(); for (const e of document.querySelectorAll(".stroll")) if (!e.contains(me)) e.remove(); }
  function wake() {
    awake = now();
    if (playing) { stop(); delete me.dataset.face; }
    if (!asleep) return;
    asleep = false; if (me.dataset.face === "sleep") delete me.dataset.face;
    blink(1); flick(14, 420);
  }
  const SMALL = [
    () => { look(-6, 0); setTimeout(() => idle() && look(6, 0), 700); setTimeout(() => idle() && look(0, 0), 1400); },
    () => any(horns).animate([{ transform: "none" }, { transform: "rotate(-13deg)" }, { transform: "rotate(9deg)" }, { transform: "none" }], { duration: 420, easing: "ease-in-out" }),
    () => blink(2), () => moves(["none", "rotate(-5deg)", "rotate(-5deg)", "none"], 1300, "ease-in-out"), () => moves(["none", "scale(.96,1.08)", "scale(1.05,.95)", "none"], 700, "ease-in-out"),
  ];
  const middle = () => { const r = me.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height * .55, top: r.top }; };
  function square(x, y, size, colour) { const e = document.createElement("i"); e.style.cssText = `position:absolute;left:0;top:0;width:${size}px;height:${size}px;background:${colour};transform:translate(${x}px,${y}px)`; scene.append(e); return e; }
  const PLAYS = {
    async yawn(on) {
      face("yawn"); act([{ transform: "none" }, { transform: "scale(.93,1.12)", offset: .35 }, { transform: "scale(.94,1.11)", offset: .7 }, { transform: "scale(1.05,.95)", offset: .88 }, { transform: "none" }], 1500, "ease-in-out"); flick(-16, 1400);
      await wait(1250); if (on()) { delete me.dataset.face; blink(2); }
    },
    async sneeze(on) {
      face("squint"); act([{ transform: "none" }, { transform: "rotate(-5deg) scale(.98,1.04)", offset: .3 }, { transform: "rotate(-9deg) scale(.97,1.08)", offset: .62 }, { transform: "rotate(9deg) scale(1.12,.84)", offset: .74 }, { transform: "rotate(-3deg)", offset: .88 }, { transform: "none" }], 1150, "ease-in-out");
      await wait(850); if (!on()) return;
      const m = middle(); flick(22, 420);
      for (let i = 0; i < 7; i++) { const a = rnd(-.5, .7), d = rnd(26, 62), x = m.x + 4, y = m.y + 8; square(x, y, i % 3 ? 4 : 5, i % 2 ? "var(--orange)" : "var(--text)").animate([{ opacity: 1 }, { transform: `translate(${x + Math.cos(a) * d}px,${y + Math.sin(a) * d + 14}px)`, opacity: 0 }], { duration: rnd(420, 640), easing: "cubic-bezier(.1,.7,.3,1)", fill: "forwards" }); }
      await wait(420); if (on()) { delete me.dataset.face; blink(1); }
      await wait(300);
    },
    async flip() {
      const s = me.parentNode, q = from(s), t0 = now();
      takeOff(); seat = null; fly = -1;
      const step = () => { const u = Math.min(1, (now() - t0) / 640), a = s.isConnected ? from(s) : q; pose(u, a, a, 1); me.style.transform = me.style.transform.replace(/rotate\([^)]*\)/, `translateY(${-TALL * .45}px) rotate(${360 * (u < .5 ? 2 * u * u : 1 - 2 * (1 - u) ** 2)}deg) translateY(${TALL * .45}px)`); if (u < 1) fly = requestAnimationFrame(step); else { fly = 0; arrive(s.isConnected ? s : seatOf(page())); } };
      step(); await wait(760);
    },
    async square(on) { // an orange square flies around it: it follows it, gets ready and eats it
      const m = middle(), side = m.x > innerWidth / 2 ? -1 : 1, at = (x, y) => `translate(${x}px,${y}px)`;
      let x = m.x + side * 130, y = m.y - 40;
      const e = square(x, y, 7, "var(--orange)"); e.animate([{ opacity: 0 }, { opacity: 1 }], 200);
      for (let i = 0; i < 6 && on(); i++) {
        const nx = m.x + side * rnd(44, 118), ny = m.y + rnd(-34, 30);
        e.animate([{ transform: at(x, y) }, { transform: at(nx, ny) }], { duration: 230, easing: "cubic-bezier(.3,0,.1,1)", fill: "forwards" }); [x, y] = [nx, ny];
        setTimeout(() => on() && toward(nx, ny), 90); if (i > 2) moves(["none", `scale(1.07,.92) rotate(${side * 3}deg)`, "none"], 360, "ease-in-out");
        await wait(rnd(360, 640));
      }
      if (!on()) return;
      face("wow"); e.animate([{ transform: at(x, y) }, { transform: at((x + m.x) / 2, m.top - 26), offset: .5 }, { transform: `${at(m.x - 3, m.y + 9)} scale(.3)` }], { duration: 400, easing: "ease-in", fill: "forwards" });
      act([{ transform: "none" }, { transform: "translateY(-9px) scale(.94,1.1)", offset: .7 }, { transform: "scale(1.12,.86)", offset: .85 }, { transform: "none" }], 620, "ease-out");
      await wait(400); if (!on()) return;
      e.remove(); look(0, 0); face("smile", 1000); await wait(900);
    },
    async stroll(on) { // it goes to sit somewhere else, looks around and comes back
      const p = perch();
      if (!p) return PLAYS.flip();
      hop(p);
      for (const [ms, f] of [[1100, () => look(-6, 1)], [900, () => look(6, 1)], [900, () => { look(0, 0); moves(["none", "rotate(-6deg)", "rotate(6deg)", "none"], 900, "ease-in-out"); }]]) { await wait(ms); if (!on()) return; f(); }
      await wait(2200); if (!on()) return;
      away = null; settle(true); await wait(700); p.remove();
    },
  };
  /** An edge where it can sit without covering words, buttons or drawings. */
  function perch() {
    const root = $1(".main-area .tab-panel.active"), W = 32, H = 37.6, full = [], free = [];
    if (!root) return null;
    const words = document.createTreeWalker(root, NodeFilter.SHOW_TEXT), g = document.createRange();
    while (words.nextNode()) { const n = words.currentNode; if (!n.nodeValue.trim() || !shown(n.parentElement)) continue; g.selectNodeContents(n); full.push(...g.getClientRects()); }
    for (const e of root.querySelectorAll("svg, img, video, input, textarea, button:not(.starter-card, .set-tile, .sv-tile), .set-line")) if (shown(e)) full.push(e.getBoundingClientRect());
    for (const e of root.querySelectorAll(".card, .starter-card, .set-tile, .bot-ideas button")) {
      const r = e.getBoundingClientRect(), s = getComputedStyle(e);
      if (r.width < 90 || r.top < 110 || r.top > innerHeight - 180 || s.overflow !== "visible" || /paint|content|strict/.test(s.contain) || s.contentVisibility === "auto" || e === seat?.closest(".card")) continue;
      for (const k of [.82, .6, .4, .2]) { const x = r.left + r.width * k; if (!full.some((f) => f.left < x + W / 2 + 3 && f.right > x - W / 2 - 3 && f.top < r.top - 1 && f.bottom > r.top - H - 2)) free.push([e, x - r.left]); }
    }
    if (!free.length) return null;
    const [e, x] = any(free), i = document.createElement("i");
    i.className = "seat stroll"; i.style.left = `${x - W / 2}px`; if (getComputedStyle(e).position === "static") e.style.position = "relative";
    e.append(i); away = i;
    return i;
  }
  async function perform(name) {
    if (still() || !idle() || playing || !PLAYS[name] || covered(spot(me))) return false;
    const id = ++show; playing = id; before = name;
    try { await PLAYS[name](() => id === show && !trip); } finally { if (playing === id) { playing = 0; scene.replaceChildren(); } next = now() + rnd(16000, 32000); }
    return true;
  }
  const answers = () => typeof answering === "function" && answering(), busy = () => document.body.classList.contains("at-work") || answers();
  let was = false;
  setInterval(() => { if (document.hidden) return; const a = answers(); if (was && !a) happy(); was = a; }, 400);
  setInterval(() => {
    if (document.hidden) return;
    settle(); // nothing to do, nearly always
    if (!still()) for (const i of document.querySelectorAll(":is(.bot-top.on:not(.busy), .bot-hello) .bot-face i")) if (i.getClientRects().length && Math.random() < .5) i.animate([{ transform: "none" }, { transform: "scaleY(.12)" }, { transform: "none" }], { duration: 260, easing: "ease" }); // the bot blinks too
    if (still() || !idle() || playing || Pages.moving) return;
    const t = now() - awake, typing = /^(input|textarea)$/i.test(document.activeElement?.localName || "");
    if (busy()) { awake = now(); return look(any([-6, 0, 6]), where === "chat" ? -5 : 3); }
    if (t > 90000) { if (!asleep) { asleep = true; look(0, 2); face("sleep"); } if (t < 600000) moves(["none", "scale(1.02,1.035)", "none"], 2400, "ease-in-out"); return; }
    if (now() > next && t > 5000 && !typing && document.hasFocus()) return void perform(any(Object.keys(PLAYS).filter((n) => n !== before && !(seat?.id === "seatChat" && /stroll|flip/.test(n)))));
    if (t > 2600 && !me.dataset.face && Math.random() < .55) any(SMALL)();
  }, 2700);

  // ---------------------------------------------------------------- when its seat changes under it
  /** What draws a page calls this first: where it was is kept, and it goes to its new seat afterwards. */
  function moving() { if (me.isConnected && me.parentNode !== sky && page() === where) last = spot(me.parentNode); queueMicrotask(settle); }
  addEventListener("resize", () => settle());
  sit(seatOf(page()));
  return { lift, aim, ride, near, land, bump, settle, moving, reseat, theme, happy, watch, perform, get where() { return where; }, get el() { return me; } };
})();
window.Mascot = Mascot;
