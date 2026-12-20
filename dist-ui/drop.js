// "Goccia": every menu, panel and dialog grows out of the button that opened it, like a drop,
// and every button answers a press with a small drop ripple. Only transform/opacity are animated (smooth
// on phones too); nothing runs when the system asks for reduced motion.
const Drop = (() => {
  const reduce = () => window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  let trigger = null;
  const state = new WeakMap(); // panel → was it visible at the last check
  const TRIGGER_SEL = "button, [role='button'], a, .dd-item, summary, label";
  document.addEventListener("pointerdown", (e) => { trigger = e.target.closest?.(TRIGGER_SEL) || null; }, true);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Enter" || e.key === " ") trigger = document.activeElement?.closest?.(TRIGGER_SEL) || null;
  }, true);

  // Grow `el` out of `anchor` (default: the control that was just pressed)
  function open(el, anchor) {
    if (!el) return;
    state.set(el, true); // the watcher below must not start it a second time
    if (reduce() || el.dataset.dropping) return;
    const a = anchor && anchor.isConnected ? anchor : trigger && trigger.isConnected ? trigger : null;
    const r = el.getBoundingClientRect();
    // not laid out yet (just shown): try again on the next frame instead of falling back to the plain fade
    if (!r.width || !r.height) { if (!el.__dropRetry) { el.__dropRetry = 1; requestAnimationFrame(() => { open(el, anchor); el.__dropRetry = 0; }); } return; }
    let ox = r.width / 2, oy = 0;
    if (a && !el.contains(a)) {
      const b = a.getBoundingClientRect();
      if (b.width || b.height) {
        ox = b.left + b.width / 2 - r.left;
        oy = b.top + b.height / 2 - r.top;
      }
    }
    // keep the origin near the panel so the drop never flies in from far away
    ox = Math.max(-40, Math.min(r.width + 40, ox));
    oy = Math.max(-60, Math.min(r.height + 60, oy));
    el.style.setProperty("--drop-ox", `${ox}px`);
    el.style.setProperty("--drop-oy", `${oy}px`);
    // the class stays after the end: taking it away would restart the panel's own fade-in (a second flash)
    el.dataset.dropping = "1";
    el.classList.remove("drop-in");
    void el.offsetWidth;
    el.classList.add("drop-in");
    const done = (ev) => {
      if (ev.target !== el || ev.animationName !== "dropIn") return;
      delete el.dataset.dropping;
      el.removeEventListener("animationend", done);
    };
    el.addEventListener("animationend", done);
    setTimeout(() => { delete el.dataset.dropping; }, 700);
  }

  // Panels opened by the rest of the app: watched, so every new or old one gets the drop by itself
  const SELF = ".dd-menu, .hub-row-menu, .slash-menu, .hub-pop";
  const CARD = ".hub-sheet, .confirm-back, .st-picker, .modal-backdrop";
  const vis = (el) => !el.hidden && el.getClientRects().length > 0 && getComputedStyle(el).visibility !== "hidden" &&
    (!el.matches(".dd-menu") || el.classList.contains("open"));
  function check(el) {
    const now = vis(el);
    const was = state.get(el) || false;
    state.set(el, now);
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
  const mo = new MutationObserver((recs) => {
    const q = new Set();
    chatBox = chatBox?.isConnected ? chatBox : document.getElementById("chatMessages");
    for (const r of recs) {
      if (chatBox && chatBox.contains(r.target)) continue; // answers stream in there: no panels inside
      if (r.type === "attributes") {
        const t = r.target;
        if (t.matches?.(SELF) || t.matches?.(CARD) || r.attributeName === "hidden" || r.attributeName === "style") q.add(t);
      } else r.addedNodes.forEach((n) => q.add(n));
    }
    q.forEach(scan);
  });
  const start = () => {
    document.querySelectorAll(`${SELF}, ${CARD}`).forEach((el) => state.set(el, vis(el)));
    mo.observe(document.body, { subtree: true, childList: true, attributes: true, attributeFilter: ["hidden", "class", "style"] });
  };
  if (document.body) start(); else document.addEventListener("DOMContentLoaded", start);

  // Press ripple: a small drop that spreads from the finger and fades, drawn above the button
  const PRESS_SEL = "button, .btn-chip, .btn-primary, .nav-btn, [role='button'], .dd-item, .select-btn";
  document.addEventListener("pointerdown", (e) => {
    if (reduce() || e.button > 0) return;
    const b = e.target.closest?.(PRESS_SEL);
    if (!b || b.disabled || b.getAttribute("aria-disabled") === "true") return;
    const r = b.getBoundingClientRect();
    if (r.width < 8 || r.height < 8) return;
    const cs = getComputedStyle(b);
    const layer = document.createElement("span");
    layer.className = "drop-press";
    layer.style.cssText = `left:${r.left}px;top:${r.top}px;width:${r.width}px;height:${r.height}px;border-radius:${cs.borderRadius};color:${cs.color}`;
    const dot = document.createElement("span");
    const size = Math.hypot(r.width, r.height) * 2.1;
    dot.style.cssText = `width:${size}px;height:${size}px;left:${e.clientX - r.left - size / 2}px;top:${e.clientY - r.top - size / 2}px`;
    layer.appendChild(dot);
    document.body.appendChild(layer);
    setTimeout(() => layer.remove(), 600);
  }, true);

  return { open };
})();
