// How things move: pages, the chosen part of a control, what leaves. Times and curves are those of theme.css ("Movement"), the
// ones of Android; only transform and opacity change, so nothing is laid out while something moves.
const Motion = (() => {
  const still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;
  // times and curves never change: asked once each, because asking makes the browser look at the styles of the whole page again
  const known = new Map(), of = (name) => { if (!known.get(name)) known.set(name, getComputedStyle(document.documentElement).getPropertyValue(name).trim()); return known.get(name); };
  const run = (el, frames, time, curve, more) => el.animate(frames, { duration: parseFloat(of(time)), easing: of(curve), ...more });

  /** From a page to the next: the old one fades while it draws back, the new one comes from the side one is going to.
   *  `way` 1 = the one after, -1 = the one before. The tabs in a column on the left: it goes up and down instead. */
  let last = null;
  function pages(old, now, way, change, moved = true) {
    last?.();
    if (window.Pages?.take(old, now, way, change, moved)) return; // the bar is a row: the pages move as they do under the finger
    if (!old || !now || still()) return change();
    if (old === now) { // the same panel with something else in it: the new one comes from its side
      change();
      if (moved) turn(now, way);
      return;
    }
    const was = old.getBoundingClientRect(), tall = getComputedStyle(document.querySelector(".bottom-nav")).flexDirection === "column";
    change();
    const at = old.parentElement.getBoundingClientRect(), go = (d) => `translate${tall ? "Y" : "X"}(${d * way}px)`;
    old.classList.add("leaving");
    old.style.cssText = `top:${was.top - at.top}px;height:${was.height}px`; // the bar above may have gone meanwhile
    const moves = [
      run(old, [{ opacity: 1, transform: "none" }, { opacity: 0, transform: go(-24) }], "--fast", "--leave", { fill: "forwards" }),
      run(now, [{ transform: go(32) }, { transform: "none" }], "--medium", "--enter"),
      run(now, [{ opacity: 0 }, { opacity: 1 }], "--short", "--move", { delay: 90, fill: "backwards" }),
    ];
    const end = last = () => { moves.forEach((m) => m.cancel()); old.classList.remove("leaving"); old.style.cssText = ""; if (last === end) last = null; };
    moves[0].finished.then(() => { old.classList.remove("leaving"); old.style.cssText = ""; moves[0].cancel(); }, () => {});
  }

  const inFront = (el) => el.matches(".confirm-back");
  /** It goes, and then it is no more. */
  function leave(el) {
    if (!el || el.dataset.leaving) return;
    if (still() || !el.isConnected) return el.remove();
    el.dataset.leaving = "1";
    el.style.pointerEvents = "none";
    if (inFront(el)) window.Bars?.look();
    const inner = inFront(el) ? el.firstElementChild : null;
    if (inner) run(inner, [{}, { transform: "translateY(10px) scale(.97)" }], "--fast", "--leave", { fill: "forwards" });
    run(el, [{}, inner ? { opacity: 0 } : { opacity: 0, transform: "scale(.96)" }], "--fast", "--leave", { fill: "forwards" }).finished.finally(() => el.remove());
  }

  /** A message just sent comes up from the box it was written in. */
  const rise = (el) => { if (el && !still()) run(el, [{ opacity: 0, transform: "translateY(28px)" }, { opacity: 1, transform: "none" }], "--medium", "--enter"); };
  /** Another page inside the same window: from the right (1) or back from the left (-1). */
  function turn(el, way) {
    if (still()) return;
    run(el, [{ transform: `translateX(${32 * way}px)` }, { transform: "none" }], "--medium", "--enter");
    run(el, [{ opacity: 0 }, { opacity: 1 }], "--short", "--move");
  }
  /** Something else is on the screen now. */
  const fresh = (el) => { if (el && !still()) run(el, [{ opacity: 0 }, { opacity: 1 }], "--short", "--move"); };

  // The chosen part of a control: its tile slides under the words, from the one before to the new one
  document.addEventListener("click", (e) => {
    const seg = e.target.closest?.("button")?.closest(".seg, .set-seg"), chosen = () => seg.querySelector(":scope > .on, :scope > .selected");
    const a = seg && !still() && chosen()?.getBoundingClientRect();
    let looks = 12; // some choices take a moment
    const look = () => {
      const now = seg.isConnected && chosen(), b = now && now.getBoundingClientRect();
      if (!b?.width) return;
      if (Math.abs(a.left - b.left) + Math.abs(a.top - b.top) < 2) return --looks && requestAnimationFrame(look);
      run(now, [{ transform: `translate(${a.left - b.left}px, ${a.top - b.top}px) scale(${a.width / b.width}, ${a.height / b.height})` }, { transform: "none" }], "--medium", "--spring", { pseudoElement: "::before" });
    };
    if (a) requestAnimationFrame(look);
  }, true);

  return { pages, turn, leave, rise, fresh };
})();

// ---------------------------------------------------------------- what moves for as long as something is at work
// The signs of a work that goes on (a light on a word, a ring, a small square) have no end. Left to the page, one of them
// alone keeps the whole window awake at every frame of the screen, 144 times a second on some. In the style sheets they are
// "paused": one clock moves them all, ten times a second, and only while there is one.
(() => {
  const SLOW = new Set(["activityShimmer", "bot-look", "brPulse", "brSpin", "gpu-ask", "lcBreath", "prov-breath", "stBlink", "stflow", "streamDot", "svBusy", "svRun", "v2sweep"]);
  // Asking the page for its animations makes it work out every style: at rest, first a look at whether anything that may move
  // is there. What may move is read from the style sheets themselves, so a new sign cannot be forgotten here.
  const names = new RegExp(`animation(-name)?:[^;}]*(^|[\\s,:])(${[...SLOW].join("|")})(?![\\w-])`);
  const found = (rules, to) => {
    for (const r of rules) {
      if (r.selectorText && names.test(r.style.cssText)) to.push(r.selectorText.replace(/(^|[\s>+~,(])::?(before|after)/g, "$1*").replace(/::?(before|after)/g, ""));
      if (r.cssRules?.length && !/keyframes/i.test(r.constructor.name)) found(r.cssRules, to);
    }
    return to;
  };
  let movers = null, rest = 0;
  const mayMove = () => {
    try {
      if (!movers && document.readyState === "complete") movers = [...document.styleSheets].reduce((to, sheet) => found(sheet.cssRules, to), []).join(", ");
      return !movers || !!document.querySelector(movers);
    } catch (_) { return true; }
  };
  setInterval(() => {
    if (document.hidden || --rest > 0) return;
    if (!mayMove()) { rest = 3; return; }
    const now = performance.now();
    for (const a of document.getAnimations()) if (SLOW.has(a.animationName)) a.currentTime = now;
  }, 100);
})();
