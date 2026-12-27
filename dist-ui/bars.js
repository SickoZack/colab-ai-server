// Android: the page is on the whole screen, also under the clock and under the line of the gestures (MainActivity.kt). It
// leaves them room by itself (--st above and --sb below, in the style sheets), so what covers the page covers them too and
// nothing is cut along their edge. Here: how much room, and which signs (light or dark) can be read on what is under them.
const Bars = window.Bars = (() => {
  const pb = window.AndroidPowerBridge, root = document.documentElement;
  // the points of the page are bigger or smaller than those of the phone when the interface is resized (Settings)
  const scale = () => parseFloat(root.style.getPropertyValue("--ui-scale")) || 1;
  if (!pb?.setBars) return { look() {}, scale };
  let above = 0, under = 0, dots = 1, told = "";
  function room() {
    root.style.setProperty("--st", `${above / dots / scale()}px`);
    root.style.setProperty("--sb", `${under / dots / scale()}px`);
  }
  window.__bars = (a, b, d) => { above = a; under = b; dots = d || 1; room(); };
  window.__bars(...String(pb.bars()).split(",").map(Number));
  addEventListener("resize", room);

  const parts = (css) => { const n = (css.match(/[\d.]+/g) || []).map(Number), k = css.startsWith("color(") ? 255 : 1; return [n[0] * k || 0, n[1] * k || 0, n[2] * k || 0, n[3] ?? 1]; };
  /** Is it light, what is at this height of the page with all that lies over it? */
  function light(y) {
    const c = [0, 0, 0];
    let left = 1;
    for (const e of [...document.elementsFromPoint(innerWidth / 2, y), root]) {
      const p = parts(getComputedStyle(e).backgroundColor);
      for (let i = 0; i < 3; i++) c[i] += p[i] * p[3] * left;
      left *= 1 - p[3];
      if (left < 0.02) break;
    }
    const [r, g, b] = c.map((v) => ((v /= 255) <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.179; // there black and white are read the same
  }
  /** Something else is in front, or the theme is another one. */
  function look() {
    const hex = "#" + parts(getComputedStyle(document.body).backgroundColor).slice(0, 3).map((n) => Math.round(n).toString(16).padStart(2, "0")).join("");
    const a = [hex, true, light(1), light(innerHeight - 2)], now = a.join();
    if (now !== told) { told = now; pb.setBars(...a); }
  }
  return { look, scale };
})();
