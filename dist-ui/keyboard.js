// The keyboard of the phone. Android says when it starts to move, how far, for how long and along which curve
// (MainActivity.kt). The page never changes size while it moves: the messages and their box slide as one picture, which costs
// nothing, and the page is laid out once: at the end when the keyboard opens, at the beginning when it goes away.
(() => {
  const el = (id) => document.getElementById(id);
  const shell = () => document.querySelector(".app-shell");
  const GAP = 8; // between the box and the keyboard (theme.css, .kb)
  let open = false, sliding = [], before = null;
  let size = innerHeight; // of the page; while the keyboard is open, the one it left
  const bottom = (e) => e.getBoundingClientRect().bottom;
  const parts = () => ({ card: document.querySelector(".composer-card"), box: document.querySelector(".composer-wrap"), list: el("chatScroll"), talk: el("chatMessages"), jump: el("btnChatJump") });
  const inChat = () => el("tab-chat").classList.contains("active");
  const still = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

  function stop() {
    sliding.forEach((a) => a.cancel());
    sliding = [];
    shell().classList.remove("kb-moving");
  }
  /** `at` = when the keyboard started: what was lost since then is taken from the time, so the two stop together. */
  function slide(moves, { ms, curve, at }) {
    ms -= Math.max(0, Math.min(ms * 0.6, Date.now() - at));
    stop();
    shell().classList.add("kb-moving");
    sliding = moves.filter(([e, from, to]) => e && from !== to).map(([e, from, to]) =>
      e.animate(curve.map((v, i) => ({ transform: `translateY(${from + (to - from) * v}px)`, offset: i / (curve.length - 1) })), { duration: ms, fill: "both" }));
  }

  /** `px` > 0: it comes up by so much; < 0: it goes down; 0: it has stopped. True = the page keeps its size until the end. */
  window.__keyboard = (px, ms, curve, at) => {
    px /= window.Bars?.scale() || 1;
    if (!px) {
      // nothing changed size in the end (it was called back at once)
      requestAnimationFrame(() => requestAnimationFrame(() => { if (sliding.length && !sliding.some((a) => a.playState === "running")) sized(); }));
      return false;
    }
    open = px > 0;
    before = null;
    const { card, box, list, talk, jump } = parts();
    if (!inChat() || still()) return false;
    if (px < 0) {
      // the page takes its new size now; if that came first, everything has already gone down by the difference
      const early = innerHeight - size;
      before = { card: bottom(card) - early, talk: bottom(talk) - (isNearBottom(list, 40) ? early : 0), ms, curve, at };
      if (early) { size = innerHeight; sized(); }
      return false;
    }
    if (document.activeElement !== el("chatInput")) return false;
    // what is under the box is not there while one writes: the box goes up by less than the keyboard
    const up = bottom(card) + GAP - (innerHeight - px);
    // the messages go up with it if their end is in view, or if there it would be covered
    const covered = bottom(talk) + parseFloat(getComputedStyle(list).paddingBottom) - (bottom(list) - up);
    const talkUp = isNearBottom(list, 40) ? Math.min(up, Math.max(0, covered)) : 0;
    slide([[box, 0, -up], [jump, 0, -up], [list, 0, -talkUp]], { ms, curve, at });
    return true;
  };

  /** The page has its new size: in the same frame everything is where the slide had brought it, or starts from where it was. */
  function sized() {
    stop();
    if (shell().classList.contains("kb") !== open) shell().classList.toggle("kb", open);
    const { card, talk, box, list, jump } = parts(), was = before;
    if (inChat()) chatStickToBottom(list);
    before = null;
    if (!was) return;
    const fall = bottom(card) - was.card, talkFall = bottom(talk) - was.talk;
    slide([[box, -fall, 0], [jump, -fall, 0], [list, -talkFall, 0]], was);
    const mine = sliding;
    Promise.allSettled(mine.map((a) => a.finished)).then(() => { if (sliding === mine) stop(); });
  }
  window.addEventListener("resize", () => {
    if (sliding.length || before || shell()?.classList.contains("kb") !== open) sized();
    if (!open || innerHeight < size) size = innerHeight;
  });
  /** It is there or not, also when it did not move (the app comes back, the phone is turned). */
  window.__keyboardIs = (shown) => { if (open !== shown) { open = shown; if (!sliding.length && !before) sized(); } };
})();
