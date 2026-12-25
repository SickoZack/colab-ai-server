// What is wrong in a page that can be seen without understanding it: said to the model in plain words.
(function () {
  const out = [], doc = document.documentElement, vw = doc.clientWidth;
  const add = (t) => { if (out.length < 14 && !out.includes(t)) out.push(t); };
  const mine = (e) => e.closest("#__ai_marks, #__daemon_mouse");
  const seen = (e) => { const r = e.getBoundingClientRect(), s = getComputedStyle(e); return r.width > 1 && r.height > 1 && s.visibility !== "hidden" && s.display !== "none" && +s.opacity > 0.05 && !mine(e); };
  const name = (e) => {
    const t = (e.innerText || e.value || e.getAttribute("aria-label") || e.alt || "").trim().replace(/\s+/g, " ").slice(0, 40);
    const c = typeof e.className === "string" && e.className.trim() ? "." + e.className.trim().split(/\s+/)[0] : "";
    return `<${e.tagName.toLowerCase()}${e.id ? "#" + e.id : c}>${t ? ` "${t}"` : ""}`;
  };
  const all = [...document.body.querySelectorAll("*")].slice(0, 6000).filter(seen);

  // wider than the screen: it moves sideways
  if (doc.scrollWidth > vw + 2) {
    const inside = (e) => { for (let p = e.parentElement; p && p !== document.body; p = p.parentElement) if (/auto|scroll|hidden|clip/.test(getComputedStyle(p).overflowX)) return true; return false; };
    const wide = all.filter((e) => e.getBoundingClientRect().right > vw + 2 && !inside(e)).sort((a, b) => b.getBoundingClientRect().right - a.getBoundingClientRect().right);
    add(`The page is ${doc.scrollWidth} px wide on a ${vw} px screen, so it scrolls sideways${wide.length ? `: ${wide.slice(-1).concat(wide.slice(0, 1)).filter((e, i, l) => l.indexOf(e) === i).map(name).join(", ")} go past the edge` : ""}.`);
  }
  for (const i of document.images) if (i.complete && !i.naturalWidth && i.getAttribute("src")) add(`Picture not shown: ${i.getAttribute("src").slice(0, 80)}`);
  const ids = {};
  document.querySelectorAll("[id]").forEach((e) => { if (!mine(e)) ids[e.id] = (ids[e.id] || 0) + 1; });
  const twice = Object.keys(ids).filter((k) => ids[k] > 1);
  if (twice.length) add(`The same id more than once: ${twice.slice(0, 5).join(", ")}`);
  for (const e of all) {
    const tag = e.tagName;
    if (/^(INPUT|SELECT|TEXTAREA)$/.test(tag) && !/hidden|submit|button|reset|image/.test(e.type) && !(e.labels && e.labels.length) && !e.getAttribute("aria-label") && !e.getAttribute("aria-labelledby") && !e.title) add(`Field without a label: ${name(e)}${e.placeholder ? ` (placeholder "${e.placeholder.slice(0, 30)}")` : ""}`);
    if ((tag === "BUTTON" || tag === "A" && e.href) && !(e.innerText || "").trim() && !e.getAttribute("aria-label") && !e.title && !e.querySelector("img[alt]:not([alt='']), svg title")) add(`Button or link without a name: ${name(e)}`);
  }
  // covered: something else takes the click (of a link on two lines, the piece the agent presses)
  const piece = (e) => { const l = [...e.getClientRects()].filter((r) => r.width > 1 && r.height > 1).sort((a, b) => b.width * b.height - a.width * a.height); return l.length > 1 ? l[0] : e.getBoundingClientRect(); };
  const press = all.filter((e) => /^(BUTTON|A|INPUT|SELECT)$/.test(e.tagName) && !e.disabled);
  for (const e of press.slice(0, 80)) {
    const r = piece(e), x = r.left + r.width / 2, y = r.top + r.height / 2;
    if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) continue;
    const top = document.elementFromPoint(x, y);
    if (top && top !== e && !e.contains(top) && !top.contains(e) && !(e.labels && [...e.labels].some((l) => l.contains(top)))) add(`${name(e)} cannot be pressed: ${name(top)} is on top of it`);
  }
  // text cut or hard to read
  const rgb = (c) => { const m = c.match(/rgba?\(([\d.]+)[, ]+([\d.]+)[, ]+([\d.]+)(?:[,/ ]+([\d.]+))?/); return m && [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]]; };
  const light = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2]); };
  const under = (e) => { for (let p = e; p; p = p.parentElement) { const s = getComputedStyle(p); if (s.backgroundImage !== "none") return null; const c = rgb(s.backgroundColor); if (c && c[3] > 0.95) return c; if (c && c[3] > 0.05) return null; } return [255, 255, 255, 1]; };
  for (const e of all) {
    if (![...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim().length > 1)) continue;
    const s = getComputedStyle(e);
    if (/hidden|clip/.test(s.overflowX) && s.textOverflow !== "ellipsis" && e.scrollWidth > e.clientWidth + 3 && s.whiteSpace === "nowrap") add(`Text cut: ${name(e)}`);
    const fg = rgb(s.color), bg = fg && under(e);
    if (fg && bg && fg[3] > 0.9 && !e.closest("[disabled]")) {
      const a = light(fg), b = light(bg), k = (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      if (k < (parseFloat(s.fontSize) >= 24 ? 2.2 : 3)) add(`Hard to read, little contrast (${k.toFixed(1)}:1): ${name(e)}`);
    }
  }
  if (!all.some((e) => (e.innerText || "").trim() || /^(CANVAS|IMG|SVG|VIDEO|INPUT)$/i.test(e.tagName))) add("The page is empty.");
  return JSON.stringify(out);
})()
