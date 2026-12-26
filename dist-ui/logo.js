// The logo: a small demon with two horns, the same in the bar at the top and in the pages (the bot has a face of its own). It blinks,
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
  // Now and then, a few frames each time: an animation that never ends makes the whole window be drawn again at every frame
  // of the screen, 144 times a second on some, also while nothing moves.
  const atWork = () => document.body.classList.contains("at-work");
  const seen = (e) => (e.closest("svg") || e).getClientRects().length > 0;
  setInterval(() => {
    if (document.hidden || still.matches) return;
    for (const e of document.querySelectorAll(".dm-eyes, :is(.bot-top.on:not(.busy), .bot-hello) .bot-face i")) if (seen(e)) e.animate([{ transform: "none" }, { transform: "scaleY(.12)" }, { transform: "none" }], { duration: 260, easing: "ease" });
  }, 5200);
  let side = 0;
  setInterval(() => {
    if (document.hidden || still.matches || !(atWork() || side)) return;
    side = atWork() ? (side > 0 ? -1 : 1) : 0;
    for (const e of document.querySelectorAll(".brand .dm-look")) e.style.transform = side ? `translateX(${side * 6}px)` : "";
  }, 1300);
  // the eyes on the mouse; on a phone there is none
  let at = null;
  const look = () => {
    const { x, y } = at; at = null;
    for (const dm of document.querySelectorAll("svg.dm")) {
      if (atWork() && dm.closest(".brand")) continue;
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
