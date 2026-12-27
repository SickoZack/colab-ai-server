// The small movements that make one thing of the whole app: letters that fall on the real dots of the screen, one drop that runs
// along the bar of the pages, a colour that spreads from where one has touched, words that turn, a picture born from squares.
const Details = (() => {
  const root = document.documentElement, still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  const PRESS = "linear(0, .33 9%, .81 20%, 1.09 32%, 1.16 40%, 1.12 52%, 1.03 68%, .99 80%, 1)";
  const run = (el, frames, ms, easing = PRESS, more) => (still() ? null : el?.animate(frames, { duration: ms, easing, ...more }));

  // --- the square of the pixel letters is a whole number of dots of this screen, so they are always sharp (theme.css: --q…)
  const grid = () => { const d = devicePixelRatio || 1; for (const [n, v] of [["2", 2], ["25", 2.5], ["3", 3], ["4", 4]]) root.style.setProperty(`--q${n}`, `${Math.max(1, Math.round(v * d)) / d}px`); };
  grid(); addEventListener("resize", grid);

  // --- the bar of the pages: one drop. Its front leaves fast, its back runs after it; stretched, it gets thinner.
  // The drop holds a light copy of every icon: they change colour exactly where its edge passes
  const nav = document.querySelector(".bottom-nav"), drop = document.createElement("i"), light = new Map();
  drop.className = "nav-drop"; drop.setAttribute("aria-hidden", "true"); nav.append(drop); nav.classList.add("one-drop");
  let here = null, frame = 0, led = null, tab = null;
  const btn = (t) => nav.querySelector(t ? `.nav-btn[data-tab="${t}"]` : ".nav-btn.active");
  function spot(b = btn()) {
    const i = b?.querySelector(".nav-ic"), n = nav.getBoundingClientRect(), r = i?.getBoundingClientRect();
    return r?.width ? { l: r.left - n.left, r: r.right - n.left, t: r.top - n.top, b: r.bottom - n.top, w: n.width, h: n.height } : null;
  }
  function draw(p) { here = p; drop.style.clipPath = `inset(${p.t}px ${p.w - p.r}px ${p.h - p.b}px ${p.l}px round ${Math.min(16, (p.b - p.t) / 2, (p.r - p.l) / 2)}px)`; }
  let late = false; // the bar has changed while the drop was following the pages
  function place() {
    if (led) { late = true; return; }
    late = false;
    const n = nav.getBoundingClientRect(), p = spot(), all = [...nav.querySelectorAll(".nav-btn svg.ic, .nav-btn .nav-ic svg")].filter((g, i, l) => l.indexOf(g) === i).map((g) => [g, g.getBoundingClientRect()]); // first everything is read, then written
    for (const [g, q] of all) {
      let c = light.get(g);
      if (!c) { c = g.cloneNode(true); light.set(g, c); drop.append(c); }
      c.style.cssText = q.width ? `position:absolute;left:${q.left - n.left}px;top:${q.top - n.top}px;width:${q.width}px;height:${q.height}px` : "display:none";
    }
    cancelAnimationFrame(frame);
    if (p) draw(p);
  }
  /** Between two places, along the bar (a row on the phone, a column on a wide window). */
  function between(a, b, front, back) {
    const col = Math.abs(b.t - a.t) > Math.abs(b.l - a.l), [lo, hi, x0, x1] = col ? ["t", "b", "l", "r"] : ["l", "r", "t", "b"], on = b[lo] > a[lo];
    const from = a[lo] + (b[lo] - a[lo]) * (on ? back : front), to = a[hi] + (b[hi] - a[hi]) * (on ? front : back), thin = Math.min(5, Math.max(0, (to - from) / (b[hi] - b[lo]) - 1) * 5);
    return { ...b, [lo]: Math.min(from, to - 20), [hi]: to, [x0]: b[x0] + thin, [x1]: b[x1] - thin };
  }
  function flow() {
    const to = spot();
    cancelAnimationFrame(frame);
    if (!to) return;
    if (!here || here.w !== to.w || here.h !== to.h || still()) return draw(to);
    const from = { ...here }, far = Math.hypot(to.l - from.l, to.t - from.t), t0 = performance.now(), ms = 420 + Math.min(120, far * .35);
    if (far < 1) return draw(to);
    const step = () => {
      const x = Math.min(1, (performance.now() - t0) / ms), y = Math.max(0, (x - .1) / .9);
      if (x === 1) return draw(to);
      draw(between(from, to, 1 - (1 - Math.min(1, x * 1.9)) ** 3.2, y >= 1 ? 1 : 1 - Math.exp(-7.4 * y) * Math.cos(5.6 * y)));
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
  }
  const bold = (t) => { for (const b of nav.querySelectorAll(".nav-btn")) b.classList.toggle("bold", b.dataset.tab === t); };
  const ease = (x) => { x = Math.max(0, Math.min(1, x)); return x * x * (3 - 2 * x); };
  // each page has a gesture of its own
  const GESTURE = {
    server: (s) => { const [a, b] = s.querySelectorAll("rect"); run(a, [{ transform: "translateY(3px)" }, { transform: "none" }], 420); run(b, [{ transform: "translateY(-3px)" }, { transform: "none" }], 420); run(s.querySelector("path"), [{ opacity: 1 }, { opacity: 0 }, { opacity: 1 }, { opacity: 0 }, { opacity: 1 }], 520, "steps(1)"); },
    chat: (s) => run(s, [{ transform: "scale(.55) rotate(-14deg)", transformOrigin: "20% 85%" }, { transform: "none", transformOrigin: "20% 85%" }], 460),
    bot: (s) => run(s, [{ transform: "translateY(4px)" }, { transform: "none" }], 460),
    hub: (s) => { run(s, [{ transform: "rotate(-35deg) scale(.85)" }, { transform: "none" }], 480); run(s.querySelectorAll("path")[1], [{ transform: "rotate(-90deg)" }, { transform: "none" }], 560, PRESS, { delay: 60, fill: "backwards" }); },
    media: (s) => { run(s.querySelector("circle"), [{ transform: "translateY(9px)", opacity: 0 }, { transform: "none", opacity: 1 }], 560, PRESS, { delay: 40, fill: "backwards" }); run(s.querySelector("path"), [{ transform: "translateY(5px)" }, { transform: "none" }], 420); },
  };
  const play = (t) => { const g = btn(t)?.querySelector("svg"); for (const s of [g, light.get(g)]) if (s) GESTURE[t]?.(s); };
  /** pages.js moves the drop together with the pages: `p` goes from 0, the page before, to 1, the next one. */
  const bar = {
    lead(a, b) { cancelAnimationFrame(frame); led = { a: spot(btn(a)), b: spot(btn(b)), from: a, to: b }; nav.classList.add("led"); bold(a); },
    at(p) {
      if (!led?.a || !led.b) return;
      draw(between(led.a, led.b, ease(p / .72), ease((p - .28) / .72)));
      const half = p > .5 ? led.to : led.from;
      if (led.half !== half) bold(led.half = half);
    },
    rest(ok) { const t = led?.to, end = led && (ok ? led.b : led.a); led = null; nav.classList.remove("led"); bold(""); tab = btn()?.dataset.tab; if (late || !end) place(); else draw(end); if (ok && t) play(t); },
  };
  tab = btn()?.dataset.tab;
  new MutationObserver(() => { const b = btn(); if (!b || led || b.dataset.tab === tab) return; tab = b.dataset.tab; flow(); play(tab); }).observe(nav, { subtree: true, attributes: true, attributeFilter: ["class"] });
  const size = new ResizeObserver(() => { here = null; place(); });
  size.observe(nav); nav.querySelectorAll(".nav-btn").forEach((b) => size.observe(b)); // a page more, another language
  document.fonts?.ready.then(place);

  // --- a colour that spreads, or goes back, from a point. Centre and radius are parts of the box: in pixels, on a dense
  // screen, Chromium would start the circle somewhere else and make it smaller
  function circle(x, y, w, h) {
    const far = Math.hypot(Math.max(x, w - x), Math.max(y, h - y)) / (Math.hypot(w, h) / Math.SQRT2) * 100, set = (n, v) => root.style.setProperty(n, `${v.toFixed(3)}%`);
    set("--wave-x", x / w * 100); set("--wave-y", y / h * 100); set("--wave-r", far); set("--wave-out", far * 1.3);
  }
  /** The theme: the dark comes out of the button that was touched, and goes back into it. Gives what to do with the transition. */
  let waves = 0;
  function theme(dark) {
    const mine = ++waves, b = document.querySelector("#btnThemeToggle"), r = b?.getBoundingClientRect(), at = Drop.point() || (r?.width ? { x: r.left + r.width / 2, y: r.top + r.height / 2 } : { x: innerWidth / 2, y: 0 });
    circle(at.x, at.y, innerWidth, innerHeight);
    root.classList.add("wave"); root.classList.toggle("to-light", !dark);
    return (t) => {
      t.ready.then(() => {
        window.Mascot?.theme(dark, at.x, at.y);
        setTimeout(() => { for (const g of b?.querySelectorAll("svg") || []) run(g, [{ transform: "rotate(-90deg) scale(.4)" }, { transform: "none" }], 520); }, dark ? 0 : 400);
      }, () => {});
      // until it has really ended, however slow the phone is
      t.finished.finally(() => { if (mine === waves) root.classList.remove("wave", "to-light"); });
    };
  }
  /** One tile changes state: the new colour is born from the small square and fills it, what is below slides as it grows. */
  function fill(box, from, change) {
    const b = box.getBoundingClientRect(), f = from.getBoundingClientRect(), next = [];
    circle(f.left - b.left, f.top - b.top + f.height / 2, b.width, b.height);
    for (let e = box.nextElementSibling; e; e = e.nextElementSibling) if (e.offsetHeight) next.push([e, e.getBoundingClientRect()]);
    box.style.viewTransitionName = "one-tile"; root.classList.add("wave-tile");
    const t = document.startViewTransition(() => { root.classList.add("theme-now"); change(); void root.offsetWidth; });
    t.ready.then(() => { for (const [e, was] of next) { const r = e.getBoundingClientRect(), x = was.left - r.left, y = was.top - r.top; if (Math.abs(x) + Math.abs(y) > .5) run(e, [{ transform: `translate(${x}px, ${y}px)` }, { transform: "none" }], 460, "cubic-bezier(.3, 0, .1, 1)"); } }, () => {});
    t.finished.finally(() => { box.style.viewTransitionName = ""; root.classList.remove("wave-tile", "theme-now"); if (box.classList.contains("is-ready")) window.Mascot?.happy(); });
  }
  let coming = null; // what to draw when the screen has been photographed: always the last state that came
  /** The server gets ready, or goes off, while one looks at it. True: this one draws it. */
  function server(s, drawIt) {
    if (coming) { coming.s = s; return true; }
    const card = document.querySelector(".status-card"), on = String(s?.badgeStyle).toLowerCase() === "running";
    if (!card || on === card.classList.contains("is-ready") || still() || !document.startViewTransition || !card.offsetParent || card.closest(".near")) return false; // its place is asked last: it makes the browser order the whole page
    const c = coming = { s };
    fill(card, document.querySelector("#statusBadge"), () => { coming = null; drawIt(c.s); });
    return true;
  }

  // --- words that turn: the pixel letters by whole squares, like a display, the numbers smoothly. Every letter turns in a cell of
  // its own, so a long text goes on two lines exactly as it will stay. The old letters are only drawn (css content): the text of
  // the element is always the new one
  function say(el, text, pixels = false) {
    text = String(window.I18N?.t?.(text) ?? text);
    if (!el || (el.dataset.said ?? el.textContent) === text) return;
    const was = el.dataset.said ?? el.textContent; el.dataset.said = text;
    if (still() || !was || document.querySelector(".app-shell.paging") || el.closest(".near") || !el.offsetWidth) { el.textContent = text; return; }
    const css = getComputedStyle(el), h = parseFloat(css.lineHeight) || el.offsetHeight, same = (i) => was.length === text.length && was[i] === text[i], make = (tag, c) => { const x = document.createElement(tag); if (c) x.className = c; return x; };
    const n = Math.max(4, Math.round(h / (parseFloat(css.fontSize) / 8))), room = Math.min(pixels ? 22 : 30, 420 / Math.max(was.length, text.length)), o = (i, how) => ({ duration: pixels ? n * 26 : 260, easing: pixels ? `steps(${n})` : "cubic-bezier(.3, 1.15, .4, 1)", delay: i * room, fill: how });
    const turning = [];
    function row(words, old) {
      const line = make("span", old ? "old" : "new"); let i = 0;
      if (old) line.setAttribute("aria-hidden", "true");
      for (const w of words.split(/( +)|(?<=[\u3000-\u9fff\uff00-\uffef])/).filter(Boolean)) { // Chinese and Japanese go to a new line anywhere
        if (/^ *$/.test(w)) { line.append(w); i += w.length; continue; } // where it may go to a new line
        const word = make("span", "word");
        for (const c of w) {
          const cell = make("span", "cell"), x = make("span"); if (old) x.dataset.c = c; else x.textContent = c;
          cell.append(x); word.append(cell);
          if (same(i)) { if (old) cell.style.visibility = "hidden"; } else turning.push([x, i, old]);
          i += c.length;
        }
        line.append(word);
      }
      return line;
    }
    const box = make("span", pixels ? "turning lines" : "turning"), now = row(text), old = row(was, true), tall = el.offsetHeight;
    box.dataset.noI18n = ""; box.append(now, old); el.replaceChildren(box);
    const to = el.offsetHeight; // one line more, or one less: what is below moves along
    if (Math.abs(to - tall) > 2) el.animate([{ height: `${tall}px` }, { height: `${to}px` }], { duration: 260, delay: to > tall ? 0 : was.length * room + (pixels ? n * 26 : 260) - 60, easing: "cubic-bezier(.3, 0, .1, 1)", fill: "backwards" });
    if (pixels) old.style.textIndent = `${now.firstElementChild.getBoundingClientRect().left - el.getBoundingClientRect().left}px`; // after the small square
    let last = null;
    for (const [x, i, gone] of turning) {
      const a = gone ? x.animate(pixels ? [{ transform: "none" }, { transform: `translateY(${-h}px)` }] : [{ transform: "none", opacity: 1 }, { transform: "translateY(-.7em)", opacity: 0 }], o(i, "both"))
        : x.animate(pixels ? [{ transform: `translateY(${h}px)` }, { transform: "none" }] : [{ transform: "translateY(.7em)", opacity: 0 }, { transform: "none", opacity: 1 }], o(i, "backwards"));
      if (!last || i >= last[1]) last = [a, i];
    }
    const end = () => { if (box.isConnected) el.textContent = text; };
    if (last) last[0].finished.then(end, () => {}); else end();
  }

  // --- send: the arrow leaves, the square to stop arrives; and back
  function swap(b, old, stop) {
    const now = b.firstElementChild;
    if (still() || !old || !now || !b.offsetWidth) return;
    old.classList.add("leaving"); b.append(old);
    old.animate([{ transform: "none", opacity: 1 }, { transform: stop ? "translateY(-15px) scale(.8)" : "scale(.2) rotate(90deg)", opacity: 0 }], { duration: 130, easing: "cubic-bezier(.3, 0, 1, 1)", fill: "forwards" }).finished.finally(() => old.remove());
    run(now, [{ transform: stop ? "scale(0) rotate(-90deg)" : "translateY(13px) scale(.5)" }, { transform: "none" }], 420, PRESS, { delay: 130, fill: "backwards" });
  }

  // --- copied: the tick is drawn on the button, which stays as wide as it is
  const TICK = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path pathLength="1" stroke-dasharray="1" d="M5 12.5l4.5 4.500L19 7.500"/></svg>';
  const ticking = new WeakSet();
  function copied(b) {
    if (!b || ticking.has(b)) return;
    ticking.add(b);
    const was = [...b.childNodes]; b.style.minWidth = `${b.offsetWidth}px`; b.innerHTML = TICK;
    run(b.querySelector("path"), [{ strokeDashoffset: 1 }, { strokeDashoffset: 0 }], 320, "cubic-bezier(.3, 0, .1, 1)"); run(b.firstElementChild, [{ transform: "scale(.7)" }, { transform: "none" }], 420);
    setTimeout(() => { b.replaceChildren(...was); b.style.minWidth = ""; ticking.delete(b); run(b.firstElementChild, [{ transform: "scale(.6)", opacity: 0 }, { transform: "none", opacity: 1 }], 320); }, 1500);
  }

  // --- a picture just made: from large squares to every detail
  function reveal(img) {
    const box = img?.parentElement;
    if (still() || !box || !img.naturalWidth || !img.offsetWidth) return;
    const c = document.createElement("canvas"), x = c.getContext("2d", { alpha: false }), r = img.getBoundingClientRect(), STEPS = [5, 8, 12, 20, 32, 56];
    const paint = (n) => {
      c.width = n; c.height = Math.max(1, Math.round(n * img.offsetHeight / img.offsetWidth)); x.imageSmoothingQuality = "high";
      const k = Math.max(c.width / img.naturalWidth, c.height / img.naturalHeight), w = img.naturalWidth * k, h = img.naturalHeight * k;
      x.drawImage(img, (c.width - w) / 2, (c.height - h) / 2, w, h);
    };
    try { paint(STEPS[0]); } catch (_) { return; }
    c.className = "squares"; c.style.cssText = `left:${img.offsetLeft}px;top:${img.offsetTop}px;width:${img.offsetWidth}px;height:${img.offsetHeight}px`;
    box.append(c); run(box, [{ scale: ".94" }, { scale: "1" }], 620); window.Mascot?.watch(r.left + r.width / 2, r.top + r.height / 2, 1600);
    let i = 0;
    const t = setInterval(() => { if (++i < STEPS.length) return paint(STEPS[i]); clearInterval(t); c.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 260, easing: "ease-out", fill: "forwards" }).finished.finally(() => c.remove()); }, 95);
  }

  // --- what scrolls under the bar at the top fades there, instead of being cut
  const area = document.querySelector(".main-area"), top = document.querySelector(".topbar");
  let under = false;
  function edge(e) { const y = e?.isConnected && e.matches?.(".tab-panel.active") ? e.scrollTop > 3 : under; if (y !== under) top.classList.toggle("over", under = y); }
  area.addEventListener("scroll", (e) => edge(e.target), { capture: true, passive: true });
  new MutationObserver(() => requestAnimationFrame(() => { const p = area.querySelector(":scope > .tab-panel.active"), y = !!p && (window.Pages ? Pages.topOf(p) : p.scrollTop) > 3; if (y !== under) top.classList.toggle("over", under = y); })).observe(nav, { subtree: true, attributes: true, attributeFilter: ["class"] });

  return { bar, theme, server, say, swap, copied, reveal };
})();
window.Details = Details;
