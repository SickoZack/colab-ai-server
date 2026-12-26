// The mouse of the agent, drawn on the page: it glides to where it clicks, and a small ring turns while the model thinks.
// Built with the DOM only: strict sites refuse HTML and styles written as text.
(function (what, x, y, ms, size) {
  const ID = "__daemon_mouse", NS = "http://www.w3.org/2000/svg", ORANGE = "#f4511e";
  const make = (tag, at, into) => { const e = document.createElementNS(NS, tag); for (const k in at) e.setAttribute(k, at[k]); into && into.appendChild(e); return e; };
  let box = document.getElementById(ID);
  if (what === "gone") { if (box) { clearInterval(box.__d && box.__d.spin); box.remove(); } return "ok"; }
  if (!box) {
    if (!document.documentElement) return "ok";
    box = document.createElement("div");
    box.id = ID;
    box.setAttribute("aria-hidden", "true");
    Object.assign(box.style, { position: "fixed", left: "0", top: "0", width: "0", height: "0", margin: "0", padding: "0", border: "0", pointerEvents: "none", zIndex: "2147483647", display: "block", contain: "layout style", colorScheme: "normal" });
    const hand = document.createElement("div");
    Object.assign(hand.style, { position: "absolute", left: "0", top: "0", width: "44px", height: "44px", transformOrigin: "0 0" });
    const svg = make("svg", { width: 44, height: 44, viewBox: "0 0 44 44" }, null);
    make("path", { d: "M3 2.5 L3 23.5 L8.6 18.6 L12.2 27 L16.4 25.2 L12.9 17 L20.4 16.6 Z", transform: "translate(1.2 2.2)", fill: "#000", stroke: "#000", "stroke-width": 3, "stroke-linejoin": "round", opacity: 0.22 }, svg); // its shadow, without a filter: that is made again at every turn of the ring
    make("path", { d: "M3 2.5 L3 23.5 L8.6 18.6 L12.2 27 L16.4 25.2 L12.9 17 L20.4 16.6 Z", fill: ORANGE, stroke: "#fff", "stroke-width": 2, "stroke-linejoin": "round" }, svg);
    const ring = make("g", { opacity: 0 }, svg);
    make("circle", { cx: 30, cy: 30, r: 8.5, fill: "rgba(255,255,255,.92)" }, ring);
    make("circle", { cx: 30, cy: 30, r: 6, fill: "none", stroke: "rgba(244,81,30,.25)", "stroke-width": 2.6 }, ring);
    const turn = make("circle", { cx: 30, cy: 30, r: 6, fill: "none", stroke: ORANGE, "stroke-width": 2.6, "stroke-linecap": "round", "stroke-dasharray": "13 40" }, ring);
    turn.style.transformOrigin = "30px 30px";
    hand.appendChild(svg);
    box.appendChild(hand);
    document.documentElement.appendChild(box);
    box.__d = { hand, ring, turn, x: null, y: null };
  }
  const d = box.__d;
  if (!d) { box.remove(); return "ok"; }
  const view = window.visualViewport, big = (size || 1) / ((view && view.scale) || 1); // the same size also where the page is drawn smaller
  const at = (a, b) => `translate(${a}px, ${b}px) scale(${big}) translate(-3px, -2.5px)`;
  const put = (a, b) => { d.x = a; d.y = b; d.hand.style.transform = at(a, b); };
  const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (d.x === null || d.big !== big) { d.big = big; put(d.x ?? x ?? innerWidth * 0.62, d.y ?? y ?? innerHeight * 0.7); }
  const think = (on) => {
    d.ring.setAttribute("opacity", on ? 1 : 0);
    // turned by hand, twelve steps a turn: an animation without an end keeps the page awake at every frame of the screen
    if (on && !d.spin) { let n = 0; d.spin = setInterval(() => { d.turn.style.transform = `rotate(${(n = (n + 1) % 12) * 30}deg)`; }, calm ? 200 : 100); }
    if (!on && d.spin) { clearInterval(d.spin); d.spin = null; }
  };
  if (what === "think") { think(true); return "ok"; }
  think(false);
  if (what === "move") {
    const x0 = d.x, y0 = d.y, far = Math.hypot(x - x0, y - y0);
    if (ms > 0 && far > 3 && !calm) {
      // a hand does not go straight: a light curve, quick in the middle and slow at the end (idea from ghost-cursor, MIT)
      const bend = Math.min(60, far * 0.16) * (x >= x0 ? -1 : 1), nx = -(y - y0) / far, ny = (x - x0) / far;
      const cx = (x0 + x) / 2 + nx * bend, cy = (y0 + y) / 2 + ny * bend, steps = [];
      for (let i = 0; i <= 24; i++) { const t = i / 24, u = 1 - t; steps.push({ transform: at(u * u * x0 + 2 * u * t * cx + t * t * x, u * u * y0 + 2 * u * t * cy + t * t * y) }); }
      d.go && d.go.cancel();
      d.go = d.hand.animate(steps, { duration: ms, easing: "cubic-bezier(.35,.05,.2,1)" });
    }
    put(x, y);
  }
  if (what === "press") {
    put(x, y);
    d.hand.firstChild.animate([{ transform: "scale(1)" }, { transform: "scale(.82)" }, { transform: "scale(1)" }], { duration: 190 });
    const o = document.createElement("div");
    Object.assign(o.style, { position: "absolute", left: `${x - 22}px`, top: `${y - 22}px`, width: "44px", height: "44px", boxSizing: "border-box", borderRadius: "50%", border: `3px solid ${ORANGE}`, background: "rgba(244,81,30,.18)" });
    box.appendChild(o);
    o.animate([{ transform: `scale(${0.2 * big})`, opacity: 1 }, { transform: `scale(${big})`, opacity: 0 }], { duration: 480, easing: "ease-out" });
    setTimeout(() => o.remove(), 500);
  }
  return "ok";
})
