// The logo: a small demon with two horns, the same in the bar at the top and in the pages (the bot has a face of its own). It blinks (theme.css),
// follows the mouse with its eyes, looks around while the app works, and plays when it is touched: a hop, then a tickle.
(() => {
  const still = matchMedia("(prefers-reduced-motion: reduce)");
  const PLAYS = [
    ["smile", 850, ["none", "scale(1.12,.84)", "translateY(-11px) scale(.93,1.08)", "scale(1.1,.88)", "scale(.98,1.03)", "none"]],
    ["squint", 800, ["none", "rotate(-7deg)", "rotate(7deg)", "rotate(-6deg)", "rotate(6deg)", "rotate(-3deg)", "none"]],
  ];
  const now = new WeakMap(); // drawing → what it is doing
  let turn = 0;
  function play(dm) {
    const [face, ms, steps] = PLAYS[turn++ % PLAYS.length], old = now.get(dm);
    if (old) { clearTimeout(old.end); old.move?.cancel(); }
    dm.dataset.face = face;
    const move = still.matches ? null : dm.querySelector(".dm-body").animate(steps.map((transform) => ({ transform })), { duration: ms, easing: "cubic-bezier(.3,0,.2,1)" });
    now.set(dm, { move, end: setTimeout(() => { delete dm.dataset.face; now.delete(dm); }, ms) });
    window.Haptic?.fire("tap");
  }
  document.addEventListener("click", (e) => {
    const dm = e.target.closest?.(".brand, .logo")?.querySelector("svg.dm");
    if (dm) play(dm);
  });
  // the eyes on the mouse; on a phone there is none
  let at = null;
  const look = () => {
    const { x, y } = at; at = null;
    for (const dm of document.querySelectorAll("svg.dm")) {
      const r = dm.getBoundingClientRect();
      if (!r.width) continue;
      const go = (d) => Math.max(-1, Math.min(1, d / 160));
      dm.querySelector(".dm-look").style.transform = `translate(${(go(x - r.left - r.width / 2) * 6).toFixed(1)}px,${(go(y - r.top - r.height / 2) * 5).toFixed(1)}px)`;
    }
  };
  addEventListener("pointermove", (e) => {
    if (e.pointerType !== "mouse" || still.matches) return;
    if (!at) requestAnimationFrame(look);
    at = { x: e.clientX, y: e.clientY };
  }, { passive: true });
  window.Logo = { play };
})();
