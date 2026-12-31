// "Goccia": every menu, panel and dialog grows out of the button that opened it, like a drop,
// and every button answers a press with a small drop ripple. Only transform/opacity are animated (smooth
// on phones too); nothing runs when the system asks for reduced motion.
const Drop = (() => {
  const reduce = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  let trigger = null;
  const state = new WeakMap(); // panel → was it visible at the last check
  const TRIGGER_SEL = "button, [role='button'], a, .dd-item, summary, label";
  // where one has touched, and when: a window is born there, even if the button is wide or has gone meanwhile
  let press = null;
  const rectOf = (e) => { const b = e?.isConnected && e.getBoundingClientRect(); return b && (b.width || b.height) ? { left: b.left, top: b.top, right: b.right, bottom: b.bottom } : null; };
  const PRESS_SEL = "button, .btn-chip, .btn-primary, .nav-btn, [role='button'], .dd-item, .select-btn";
  document.addEventListener("pointerdown", (e) => {
    trigger = e.target.closest?.(TRIGGER_SEL) || null;
    const b = !reduce() && e.button <= 0 ? e.target.closest?.(PRESS_SEL) : null;
    const box = rectOf(trigger);
    const cs = trigger ? getComputedStyle(trigger) : null;
    press = { x: e.clientX, y: e.clientY, at: performance.now(), el: trigger, box, round: cs ? parseFloat(cs.borderTopLeftRadius) || 0 : 0 };
    if (!b || b.disabled || b.getAttribute("aria-disabled") === "true") return;
    const r = b === trigger ? box : rectOf(b);
    if (!r || r.right - r.left < 8 || r.bottom - r.top < 8) return;
    const bcs = b === trigger ? cs : getComputedStyle(b);
    const w = r.right - r.left, h = r.bottom - r.top;
    const layer = document.createElement("span");
    layer.className = "drop-press";
    layer.style.cssText = `left:${r.left}px;top:${r.top}px;width:${w}px;height:${h}px;border-radius:${bcs.borderRadius};color:${bcs.color}`;
    const dot = document.createElement("span");
    const size = Math.hypot(w, h) * 2.1;
    dot.style.cssText = `width:${size}px;height:${size}px;left:${e.clientX - r.left - size / 2}px;top:${e.clientY - r.top - size / 2}px`;
    layer.appendChild(dot);
    document.body.appendChild(layer);
    setTimeout(() => layer.remove(), 600);
  }, true);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") { trigger = document.activeElement?.closest?.(TRIGGER_SEL) || null; press = null; }
  }, true);

  /** The place of `el` in the page without its transforms. */
  function layout(el) { let x = 0, y = 0; for (let e = el; e; e = e.offsetParent) { x += e.offsetLeft; y += e.offsetTop; const p = e.offsetParent; if (p) { x += p.clientLeft - (p === document.body ? 0 : p.scrollLeft); y += p.clientTop - (p === document.body ? 0 : p.scrollTop); } } return { left: x, top: y, width: el.offsetWidth, height: el.offsetHeight }; }
  /** Where it is born: the point that was touched; with no recent touch, the middle of the button; without that, its own middle. */
  function birth(el, anchor) {
    const fresh = press && performance.now() - press.at < 1500 && !(press.el && el.contains(press.el)) ? press : null;
    if (fresh) return { x: fresh.x, y: fresh.y, box: fresh.box, round: fresh.round };
    const box = rectOf(anchor) || rectOf(trigger && !el.contains(trigger) ? trigger : null);
    return box ? { x: (box.left + box.right) / 2, y: (box.top + box.bottom) / 2, box, round: 14 } : null;
  }
  /** The drop of the press is drawn over everything: once a window comes or goes it would stay in the air, without its button. */
  const dry = (delay = 0) => document.querySelectorAll(".drop-press").forEach((e) => e.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 110, delay, fill: "forwards" }));
  // Grow `el` out of the point that was touched
  function open(el, anchor) {
    if (!el) return;
    state.set(el, true); // the watcher below must not start it a second time
    if (reduce() || el.dataset.dropping) return;
    if (!el.offsetWidth || !el.offsetHeight) { if (!el.__dropRetry) { el.__dropRetry = 1; requestAnimationFrame(() => { open(el, anchor); el.__dropRetry = 0; }); } return; }
    const from = birth(el, anchor), whole = el.offsetWidth >= innerWidth - 1 && el.offsetHeight >= innerHeight * .96;
    const aim = () => {
      const r = layout(el), far = el.matches(".sv-card") ? innerHeight : 0, ox = from ? Math.max(-24 - far, Math.min(r.width + 24 + far, from.x - r.left)) : r.width / 2, oy = from ? Math.max(-40 - far, Math.min(r.height + 40 + far, from.y - r.top)) : r.height / 2; // a sheet at the bottom comes from the button, however high it is
      el.style.setProperty("transform-origin", `${ox}px ${oy}px`, "important");
      if (whole) { // the whole screen: it is the button that widens up to the edges
        const b = from?.box || { left: r.left + ox, right: r.left + ox, top: r.top + oy, bottom: r.top + oy }, pc = (v, all) => `${Math.max(0, Math.min(100, v / all * 100)).toFixed(3)}%`;
        el.style.setProperty("--bt", pc(b.top - r.top, r.height)); el.style.setProperty("--br", pc(r.left + r.width - b.right, r.width)); el.style.setProperty("--bb", pc(r.top + r.height - b.bottom, r.height)); el.style.setProperty("--bl", pc(b.left - r.left, r.width)); el.style.setProperty("--bq", `${Math.min(24, from?.round || 14)}px`);
      }
    };
    el.__shut?.forEach((a) => a.cancel()); el.__shut = null;
    dry(60); aim(); el.dataset.dropping = "1"; el.classList.remove("drop-in", "grow-in"); void el.offsetWidth; el.classList.add(whole ? "grow-in" : "drop-in");
    if (whole) for (const c of el.children) c.animate([{ opacity: 0, transform: "none" }, { opacity: 0, transform: "none", offset: .42 }, { opacity: 1, transform: "none" }], { duration: 440 }); // the words when there is room to read them
    const watch = new ResizeObserver(aim); watch.observe(el); // what arrives later makes it grow: it is still born there
    if (el.__dropTimer) clearTimeout(el.__dropTimer);
    const done = (ev) => { if (ev && (ev.target !== el || !/^(dropIn|growIn|svIn)$/.test(ev.animationName))) return; clearTimeout(el.__dropTimer); el.__dropTimer = 0; delete el.dataset.dropping; watch.disconnect(); el.removeEventListener("animationend", done); };
    el.addEventListener("animationend", done); el.__dropTimer = setTimeout(done, 700);
  }

  /** A window as big as the screen goes back where it came from: what is in it fades, the page goes into the button. */
  function shut(el) {
    if (reduce() || el.__shut || !el.classList.contains("grow-in")) return;
    const v = (n) => el.style.getPropertyValue(n), full = "inset(0% 0% 0% 0% round 28px)", small = `inset(${v("--bt")} ${v("--br")} ${v("--bb")} ${v("--bl")} round ${v("--bq")})`;
    el.__shut = [el.animate([{ clipPath: full, opacity: 1 }, { clipPath: small, opacity: 1, offset: .82 }, { clipPath: small, opacity: 0 }], { duration: 200, easing: "cubic-bezier(.3, 0, .3, 1)", fill: "forwards" }), ...[...el.children].map((c) => c.animate([{ opacity: 1 }, { opacity: 0 }], { duration: 90, fill: "forwards" }))];
  }
  // Panels opened by the rest of the app: watched, so every new or old one gets the drop by itself
  const SELF = ".dd-menu, .hub-row-menu, .slash-menu, .hub-pop";
  const CARD = ".hub-sheet, .confirm-back, .st-picker, .modal-backdrop, #setSheet";
  const vis = (el) => !el.hidden && (!el.matches(".dd-menu") || el.classList.contains("open")) && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden"; // what costs is asked last
  function check(el) {
    const now = vis(el);
    const was = state.get(el) || false;
    state.set(el, now);
    if (now !== was && el.matches(CARD)) window.Bars?.look();
    if (!now || was) return;
    if (el.matches(CARD)) open(el.firstElementChild);
    else open(el);
  }
  function scan(root) {
    if (!(root instanceof Element)) return;
    if (root.matches(SELF) || root.matches(CARD)) check(root);
    root.querySelectorAll?.(`${SELF}, ${CARD}`).forEach(check);
  }
  // handled in the observer itself (before the browser paints), so a panel never shows one frame of its old fade-in
  let chatBox = null;
  const MOVED = ".main-area, .topbar, .tab-panel, .nav-drop, .sky, .sky *, .seat *, .logo *, .sv *, .sv-ghost, .drop-press, #ctxBarFill, #stBarFill, #spMouse, #btnChatJump";
  const mo = new MutationObserver((recs) => {
    const q = new Set();
    chatBox = chatBox?.isConnected ? chatBox : document.getElementById("chatMessages");
    for (const r of recs) {
      if (chatBox && chatBox.contains(r.target)) continue; // answers stream in there: no panels inside
      if (r.type === "attributes") {
        const t = r.target;
        if (r.attributeName === "style" && t.matches?.(MOVED)) continue; // they move at every frame, and hide no window
        if (t.matches?.(SELF) || t.matches?.(CARD)) q.add(t);
        else if (r.attributeName === "hidden") q.add(t);
      } else r.addedNodes.forEach((n) => { if (n instanceof Element && !n.classList.contains("drop-press")) q.add(n); });
    }
    for (const m of recs) if (m.type === "attributes" && m.target.matches?.(".pk-layer, #setSheet")) { const l = m.target, w = l.querySelector(".grow-in"); if (w && (l.hidden || (l.id === "setSheet" && !l.classList.contains("open") && w.dataset.up))) { delete w.dataset.up; shut(w); } else if (w && l.classList.contains("open")) w.dataset.up = "1"; }
    q.forEach(scan);
  });
  const start = () => {
    document.querySelectorAll(`${SELF}, ${CARD}`).forEach((el) => state.set(el, vis(el)));
    mo.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden", "class", "style"] });
  };
  if (document.body) start(); else document.addEventListener("DOMContentLoaded", start);

  return { open, dry, /** The last touch, if it is recent. */ point: () => (press && performance.now() - press.at < 1500 ? { x: press.x, y: press.y } : null) };
})();
