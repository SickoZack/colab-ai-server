// Interface language. The UI (and the messages coming from the Rust side) is written in Italian; this layer
// translates what is shown on screen into the chosen language, live, without touching the app logic:
// every Italian text is a key in i18n-data.js, texts with variable parts ({0}, {1}…) are matched as patterns.
// Chat answers, user prompts and code are never touched.
(function () {
  const LANGS = { it: "Italiano", en: "English", es: "Español", ru: "Русский", zh: "中文", ja: "日本語" };
  const pick = (l) => (l && LANGS[l] ? l : null);
  let lang = pick(localStorage.getItem("lang"))
    || pick(String(navigator.language || "").slice(0, 2).toLowerCase())
    || "en";

  const KEYS = window.I18N_KEYS || [];
  const DATA = window.I18N_DATA || {};
  const HKEYS = window.I18N_HTML_KEYS || [];
  const HDATA = window.I18N_HTML_DATA || {};
  const tables = {}; // lang -> { exact: Map, byPrefix: Map, loose: [] }
  const lineCache = {}; // lang -> Map(normalized line -> translated line), bounded LRU
  const htables = {}; // lang -> Map(normalized innerHTML -> translated innerHTML)
  const debug = { on: localStorage.getItem("i18nDebug") === "1", text: new Set(), html: new Set() };
  const looksItalian = (s) => /[a-zà-ù]{3}/i.test(s) && !/^[\w.\-/:@]+$/.test(s);

  const esc = (s) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const norm = (s) => s.replace(/\s+/g, " ").trim();

  function table(l) {
    if (tables[l]) return tables[l];
    const tr = DATA[l] || [];
    const t = { exact: new Map(), byPrefix: new Map(), loose: [] };
    KEYS.forEach((k, i) => {
      const out = tr[i];
      if (!out) return;
      if (!/\{\d+\}/.test(k)) { t.exact.set(k, out); return; }
      const parts = k.split(/\{(\d+)\}/);
      let re = "^", order = [];
      parts.forEach((p, j) => { if (j % 2) { re += "(.+?)"; order.push(Number(p)); } else re += esc(p); });
      const rx = new RegExp(re + "$", "s");
      const entry = { rx, order, out, lit: parts.filter((_, j) => !(j % 2)).join("").length };
      const pre = parts[0];
      if (pre.length >= 3) {
        const key = pre.slice(0, 3);
        if (!t.byPrefix.has(key)) t.byPrefix.set(key, []);
        t.byPrefix.get(key).push(entry);
      } else t.loose.push(entry);
    });
    const byLit = (a, b) => b.lit - a.lit; // most specific pattern first
    t.byPrefix.forEach((v) => v.sort(byLit));
    t.loose.sort(byLit);
    return (tables[l] = t);
  }

  const LOCALES = { it: "it-IT", en: "en-GB", es: "es-ES", ru: "ru-RU", zh: "zh-CN", ja: "ja-JP" };
  /** "2,7" written in Italian is "2.7" where the point parts the decimals. Only what is nothing but figures is touched. */
  const figures = (v) => (/^(en|zh|ja)$/.test(lang) && /^[\d.,\s–~≈+-]+$/.test(v) ? v.replace(/(\d),(\d{1,2})(?!\d)/g, "$1.$2") : v);

  function fill(entry, m) {
    return entry.out.replace(/\{(\d+)\}/g, (_, n) => {
      const idx = entry.order.indexOf(Number(n));
      const v = figures(idx >= 0 ? m[idx + 1] : "");
      // more reasons in the same sentence: each has its own words
      return v.split("; ").map((x) => translateLine(x, 1)).join("; ");
    });
  }

  const LEAD = /^([\s←-⯿✀-➿️\u{1F000}-\u{1FAFF}·•✓✗⚠ℹ⏱…\-–—:]+)(.*)$/su;
  const STAMP = /^(↳ \[[^\]]+\]\s*|\[\d{1,2}:\d{2}(?::\d{2})?\]\s*)(.*)$/s;

  function translateLine(s, depth = 0) {
    if (lang === "it" || !s || depth > 2) return s;
    const t = table(lang);
    const n = norm(s);
    if (!n) return s;
    const cache = (lineCache[lang] ||= new Map());
    let r = cache.get(n);
    if (r === undefined) {
      r = t.exact.get(n);
      if (r == null) {
        const cand = (n.length >= 3 && t.byPrefix.get(n.slice(0, 3))) || [];
        for (const e of cand) { const m = e.rx.exec(n); if (m) { r = fill(e, m); break; } }
        if (r == null) for (const e of t.loose) { const m = e.rx.exec(n); if (m) { r = fill(e, m); break; } }
      }
      if (r == null) {
        // "[12:00:01] text", "⚠ text", "✓ text": translate what follows the stamp or the symbol
        const st = STAMP.exec(n) || LEAD.exec(n);
        if (st && st[2] && st[2] !== n) {
          const inner = translateLine(st[2], depth + 1);
          if (inner !== st[2]) r = st[1] + inner;
        }
      }
      if (depth === 0 && n.length <= 240) {
        if (cache.size >= 2000) cache.delete(cache.keys().next().value);
        cache.set(n, r ?? null);
      }
    }
    if (r == null) { if (debug.on && depth === 0 && looksItalian(n)) debug.text.add(n); return s; }
    const lead = s.match(/^\s*/)[0], trail = s.match(/\s*$/)[0];
    return lead + r + trail;
  }

  function translate(s) {
    if (lang === "it" || !s) return s;
    if (!s.includes("\n")) return translateLine(s);
    return s.split("\n").map((l) => translateLine(l)).join("\n");
  }

  // ---------------------------------------------------------------- live DOM translation
  const ATTRS = ["placeholder", "title", "aria-label", "data-tip"];
  // native <option>s stay Italian: they are hidden behind the app's own lists, which copy their text (and get translated)
  const SKIP = ".md-body, .msg.user, pre code, code, textarea, [contenteditable], [data-no-i18n], script, style, option";
  const SKIP_ATTR = ".md-body, .msg.user, [data-no-i18n]";
  // sentences with bold/links inside are translated whole (their pieces alone make no sense)
  const INLINE = new Set(["B", "STRONG", "EM", "I", "A", "CODE", "BR", "U", "SMALL", "KBD"]);
  const htmlOrig = new WeakMap(); // element -> { orig, out }
  const normHtml = (h) => h.replace(/\s+/g, " ").trim();
  function htable(l) {
    if (htables[l]) return htables[l];
    const m = new Map(), tr = HDATA[l] || [];
    HKEYS.forEach((k, i) => { if (tr[i]) m.set(k, tr[i]); });
    return (htables[l] = m);
  }
  function mixed(el) {
    let text = false, inline = false;
    for (const c of el.childNodes) {
      if (c.nodeType === 3) { if (c.nodeValue.trim()) text = true; }
      else if (c.nodeType === 1) { if (!INLINE.has(c.tagName) || c.id || c.querySelector("[id]")) return false; inline = true; }
    }
    return text && inline;
  }
  function doHtml(el) {
    let rec = htmlOrig.get(el);
    if (rec && el.innerHTML !== rec.out) rec = null; // the app replaced the content
    if (!rec) {
      if (lang === "it") return false; // never translated: nothing to put back
      if (!mixed(el)) return false;
      const cur = el.innerHTML;
      rec = { orig: htmlBack(cur), out: cur };
    }
    const hit = lang === "it" ? null : htable(lang).get(normHtml(rec.orig));
    if (hit == null) {
      if (debug.on && lang !== "it" && looksItalian(el.textContent)) debug.html.add(normHtml(rec.orig));
      if (htmlOrig.has(el)) { htmlOrig.delete(el); if (normHtml(el.innerHTML) !== normHtml(rec.orig)) el.innerHTML = rec.orig; }
      return false; // its pieces are translated one by one
    }
    htmlOrig.set(el, rec);
    if (normHtml(el.innerHTML) !== hit) el.innerHTML = hit;
    rec.out = el.innerHTML; // as the browser serializes it
    return true;
  }

  // The app sometimes copies a label that is already translated (e.g. a select's aria-label onto its own
  // button): map a translated exact text (any language) back to its Italian key so it can follow later switches.
  let rev = null, hrev = null;
  let hrevSer = null; // serialized HTML (as the browser writes it) -> Italian key
  function back(v) {
    if (!rev) {
      rev = new Map();
      const isKey = new Set(KEYS);
      Object.keys(DATA).forEach((l) => KEYS.forEach((k, i) => {
        const o = DATA[l][i];
        if (o && !/\{\d+\}/.test(k) && !isKey.has(o) && !rev.has(o)) rev.set(o, k);
      }));
    }
    const n = norm(v);
    const k = rev.get(n);
    return k == null ? v : v.replace(n, k);
  }
  function htmlBack(h) {
    if (!hrev) {
      hrev = new Map();
      Object.keys(HDATA).forEach((l) => HKEYS.forEach((k, i) => { const o = HDATA[l][i]; if (o && !hrev.has(o)) hrev.set(o, k); }));
    }
    const n = normHtml(h);
    if (hrev.has(n)) return hrev.get(n);
    // compare as the browser serializes it (built once: every entry parsed a single time)
    if (!hrevSer) {
      hrevSer = new Map();
      const t = document.createElement("template");
      for (const [o, k] of hrev) { t.innerHTML = o; const s = normHtml(t.innerHTML); if (!hrevSer.has(s)) hrevSer.set(s, k); }
    }
    return hrevSer.get(n) ?? h;
  }

  const textOrig = new WeakMap(); // text node -> { orig, out }
  const attrOrig = new WeakMap(); // element -> { attr: { orig, out } }

  // the answers are never touched, the buttons the app puts on their code blocks are ("Copia")
  const skipped = (el) => !el || (el.closest && el.closest(SKIP) && !el.closest(".code-block button"));

  function doText(node) {
    if (lang === "it" && !textOrig.has(node)) return; // already Italian (the source language)
    const p = node.parentElement;
    if (skipped(p)) return;
    const v = node.nodeValue;
    let rec = textOrig.get(node);
    if (!rec || (v !== rec.out && v !== rec.orig)) rec = { orig: back(v), out: v };
    const out = translate(rec.orig);
    rec.out = out;
    textOrig.set(node, rec);
    if (node.nodeValue !== out) node.nodeValue = out;
  }

  function doAttrs(el) {
    if (lang === "it" && !attrOrig.has(el)) return;
    if (!el || (el.closest && el.closest(SKIP_ATTR))) return;
    let recs = attrOrig.get(el);
    for (const a of ATTRS) {
      if (!el.hasAttribute(a)) continue;
      const v = el.getAttribute(a);
      recs = recs || {};
      let rec = recs[a];
      if (!rec || (v !== rec.out && v !== rec.orig)) rec = { orig: back(v), out: v };
      rec.out = translate(rec.orig);
      recs[a] = rec;
      if (v !== rec.out) el.setAttribute(a, rec.out);
    }
    if (recs) attrOrig.set(el, recs);
  }

  const appButtons = (el) => el.querySelectorAll?.(".code-block button").forEach((b) => b.childNodes.forEach(doText));

  function walk(root) {
    if (!root) return;
    if (root.nodeType === 3) { doText(root); return; }
    if (root.nodeType !== 1 && root.nodeType !== 9 && root.nodeType !== 11) return;
    if (root.nodeType === 1) {
      if (skipped(root)) { root.querySelectorAll && root.matches("textarea, input") && doAttrs(root); appButtons(root); return; }
      doAttrs(root);
      if (doHtml(root)) return;
    }
    const w = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
      acceptNode: (n) => {
        if (n.nodeType !== 1) return NodeFilter.FILTER_ACCEPT;
        if (n.matches(SKIP)) { if (n.matches("textarea, input")) doAttrs(n); else appButtons(n); return NodeFilter.FILTER_REJECT; }
        doAttrs(n);
        return doHtml(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_SKIP;
      },
    });
    let n;
    while ((n = w.nextNode())) doText(n);
  }

  let titleOrig = null;
  function doTitle() {
    if (titleOrig == null) titleOrig = document.title;
    document.title = translate(titleOrig);
  }

  const SKIP_FAST = ".md-body, .thinking-body, .tool-detail-pre, pre, code, textarea, [data-no-i18n]";
  const obs = new MutationObserver((list) => {
    // in Italian new text is already right: no work at every streamed token (a switch walks the page anyway)
    if (lang === "it" && !debug.on) return;
    for (const m of list) {
      if (m.type === "characterData") {
        const p = m.target.parentElement;
        if (!p || p.closest(SKIP_FAST)) continue;
        if (htmlOrig.has(p)) { doHtml(p); continue; }
        doText(m.target);
      } else if (m.type === "attributes") {
        if (!m.target.closest?.(SKIP_ATTR)) doAttrs(m.target);
      } else {
        const p = m.target.nodeType === 1 ? m.target : m.target.parentElement;
        if (p && p.closest(SKIP_FAST) && !p.closest(".code-block")) continue;
        m.addedNodes.forEach(walk);
      }
    }
  });

  function start() {
    walk(document.body);
    doTitle();
    obs.observe(document.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ATTRS });
  }

  function setLang(l, { save = true } = {}) {
    l = pick(l);
    if (!l) return;
    lang = l;
    document.documentElement.lang = l;
    if (save) localStorage.setItem("lang", l);
    walk(document.body);
    doTitle();
    window.dispatchEvent(new CustomEvent("langchange", { detail: l }));
  }

  // native dialogs too
  const oc = window.confirm.bind(window), oa = window.alert.bind(window), op = window.prompt.bind(window);
  window.confirm = (m) => oc(translate(String(m ?? "")));
  window.alert = (m) => oa(translate(String(m ?? "")));
  window.prompt = (m, d) => op(translate(String(m ?? "")), d);

  window.I18N = { LANGS, get locale() { return LOCALES[lang] || "it-IT"; }, get lang() { return lang; }, setLang, t: translate, debug };
  document.documentElement.lang = lang;
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", start);
  else start();
})();
