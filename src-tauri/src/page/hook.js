// Before anything else in the pages served by this same device (the apps being made): what the console says, what does
// not load, the requests that fail. Other sites are never touched.
(function () {
  if (window.__daemon || !/^(127\.0\.0\.1|0\.0\.0\.0|localhost|\[::1\])$|\.localhost$/.test(location.hostname)) return;
  const log = [];
  const me = window.__daemon = { log, n: 0, seen: 0, agent: 0, picking: false, picked: null };
  const say = (kind, text) => {
    text = String(text).slice(0, 700);
    const last = log[log.length - 1];
    if (last && last.kind === kind && last.text === text) { last.times = (last.times || 1) + 1; last.n = ++me.n; return; }
    log.push({ n: ++me.n, kind, text });
    if (log.length > 400) log.shift();
  };
  const show = (list) => [...list].map((x) => {
    if (x instanceof Error) return x.stack && x.stack.includes(x.message) ? x.stack : `${x.name}: ${x.message}\n${x.stack || ""}`;
    if (x && typeof x === "object") { try { return JSON.stringify(x); } catch (_) {} }
    return String(x);
  }).join(" ");
  // a file the page makes by itself ("Download PDF") has an address that lives a moment, and the browser of a phone cannot save it:
  // the last ones are kept for the app, with the name the page gives them (`keep` in MainActivity.kt)
  const made = new Map(), names = new Map(), make = URL.createObjectURL, press = HTMLAnchorElement.prototype.click;
  const note = (a) => { if (a && a.download && /^(blob|data):/.test(a.href)) { names.set(a.href, a.download); if (names.size > 12) names.delete(names.keys().next().value); } };
  URL.createObjectURL = function (o) { const u = make.apply(this, arguments); if (o instanceof Blob && o.size < 64e6) { made.set(u, o); if (made.size > 6) made.delete(made.keys().next().value); } return u; };
  HTMLAnchorElement.prototype.click = function () { note(this); return press.apply(this, arguments); };
  // the libraries that save files often press a link that is not in the page
  HTMLAnchorElement.prototype.dispatchEvent = function (e) { if (e && e.type === "click") note(this); return EventTarget.prototype.dispatchEvent.call(this, e); };
  addEventListener("click", (e) => note(e.target && e.target.closest && e.target.closest("a[download]")), true);
  me.made = (u) => made.get(u); me.nameOf = (u) => names.get(u) || "";
  const short = (u) => { try { const x = new URL(u, location.href); return x.origin === location.origin ? x.pathname + x.search : x.href; } catch (_) { return String(u); } };
  for (const k of ["error", "warn", "info", "log", "debug"]) {
    const old = console[k];
    console[k] = function () { if (k !== "debug") say(k === "log" ? "info" : k, show(arguments)); return old.apply(this, arguments); };
  }
  addEventListener("error", (e) => {
    const el = e.target;
    if (el && el !== window && (el.src || el.href)) say("error", `Not loaded: ${short(el.src || el.href)} (<${el.tagName.toLowerCase()}>)`);
    else say("error", `${e.message || "Error"}${e.filename ? ` (${short(e.filename)}:${e.lineno}:${e.colno})` : ""}`);
  }, true);
  addEventListener("unhandledrejection", (e) => say("error", `Unhandled promise: ${show([e.reason])}`));
  const get = window.fetch;
  if (get) {
    window.fetch = async function (what, how) {
      const url = short(what && what.url || what), way = (how && how.method || what && what.method || "GET").toUpperCase();
      try {
        const r = await get.apply(this, arguments);
        if (!r.ok && r.type !== "opaque") say("error", `${way} ${url} → ${r.status}`);
        return r;
      } catch (e) { if (e && e.name !== "AbortError") say("error", `${way} ${url} → ${e && e.message || e}`); throw e; }
    };
  }
  const open = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (way, url) {
    this.addEventListener("loadend", () => { if (this.status >= 400 || !this.status && !this.__stopped) say("error", `${String(way).toUpperCase()} ${short(url)} → ${this.status || "no answer"}`); });
    this.addEventListener("abort", () => { this.__stopped = true; });
    return open.apply(this, arguments);
  };
  // a window that waits for somebody stops the page: while the agent is using it, it is answered and noted
  const free = () => Date.now() < me.agent;
  for (const [name, answer] of [["alert", () => undefined], ["confirm", () => true], ["prompt", (_, d) => d ?? ""]]) {
    const old = window[name];
    window[name] = function (text, d) {
      if (!free()) return old.apply(window, arguments);
      const a = answer(text, d);
      say("info", `${name}(${JSON.stringify(String(text ?? ""))})${name === "alert" ? "" : ` → ${JSON.stringify(a)}`}`);
      return a;
    };
  }

  // Automatic live-reload when preview.rs detects that the agent edited any file in this app's folder.
  // Uses the original unwrapped `get` so external servers without `/__daemon_stamp` (e.g. Vite) never log 404 noise.
  if (get) {
    let lastStamp = null, timer = null;
    const pollStamp = () => {
      if (document.hidden || me.picking || Date.now() < me.agent) return;
      get.call(window, "/__daemon_stamp", { cache: "no-store", credentials: "same-origin" }).then((r) => {
        if (!r.ok) { clearInterval(timer); timer = null; return; }
        return r.text().then((s) => {
          if (lastStamp !== null && s && s !== lastStamp) location.reload();
          lastStamp = s;
        });
      }).catch(() => {});
    };
    timer = setInterval(pollStamp, 1500);
    setTimeout(pollStamp, 600);
  }

  // Click-to-inspect ("Punta elemento"): highlights any element under the cursor and captures its selector,
  // dimensions, key styles and outerHTML so the user can ask the agent to modify or debug that exact element.
  let box = null, tip = null, cur = null, pickSeq = 0;
  const cssPath = (el) => {
    if (!el || el.nodeType !== 1) return "";
    if (el.id && /^[A-Za-z_][\w-]*$/.test(el.id)) return `#${el.id}`;
    const parts = [];
    for (let p = el; p && p.nodeType === 1 && parts.length < 5; p = p.parentElement) {
      let s = p.tagName.toLowerCase();
      if (p.id && /^[A-Za-z_][\w-]*$/.test(p.id)) { parts.unshift(`#${p.id}`); break; }
      const cls = typeof p.className === "string" ? p.className.trim().split(/\s+/).filter((c) => c && !/^__daemon/.test(c)).slice(0, 2) : [];
      if (cls.length) s += "." + cls.join(".");
      const sib = p.parentElement ? [...p.parentElement.children].filter((c) => c.tagName === p.tagName) : [];
      if (sib.length > 1) s += `:nth-of-type(${sib.indexOf(p) + 1})`;
      parts.unshift(s);
      if (s === "body" || s === "html") break;
    }
    return parts.join(" > ");
  };
  const showBox = (el) => {
    if (!box || !tip) return;
    if (!el || el.nodeType !== 1 || el === box || el === tip || el.id === "__daemon_pick_box" || el.id === "__daemon_pick_tip") {
      box.style.display = tip.style.display = "none"; return;
    }
    const r = el.getBoundingClientRect();
    box.style.display = tip.style.display = "block";
    Object.assign(box.style, { left: `${r.left}px`, top: `${r.top}px`, width: `${Math.max(2, r.width)}px`, height: `${Math.max(2, r.height)}px` });
    const cls = typeof el.className === "string" ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).map((c) => `.${c}`).join("") : "";
    tip.textContent = `${el.tagName.toLowerCase()}${el.id ? `#${el.id}` : ""}${cls} · ${Math.round(r.width)}×${Math.round(r.height)}`;
    const ty = r.top >= 28 ? r.top - 26 : Math.min(innerHeight - 26, r.bottom + 4);
    Object.assign(tip.style, { left: `${Math.max(4, Math.min(innerWidth - 220, r.left))}px`, top: `${Math.max(4, ty)}px` });
  };
  const onMove = (e) => { if (!me.picking) return; cur = e.target; showBox(cur); };
  const onKey = (e) => { if (me.picking && e.key === "Escape") { e.preventDefault(); e.stopPropagation(); me.pick(false); } };
  const onClick = (e) => {
    if (!me.picking) return;
    e.preventDefault(); e.stopPropagation(); e.stopImmediatePropagation();
    const el = e.target && e.target.nodeType === 1 ? e.target : cur;
    if (el) {
      const r = el.getBoundingClientRect(), cs = getComputedStyle(el);
      me.picked = {
        seq: ++pickSeq,
        selector: cssPath(el),
        tag: el.tagName.toLowerCase(),
        text: (el.innerText || el.textContent || "").replace(/\s+/g, " ").trim().slice(0, 140),
        w: Math.round(r.width), h: Math.round(r.height),
        x: Math.round(r.left), y: Math.round(r.top),
        style: `color:${cs.color}; bg:${cs.backgroundColor}; font:${cs.fontSize}`,
        html: String(el.outerHTML || "").replace(/\s+/g, " ").trim().slice(0, 360),
      };
    }
    me.pick(false);
  };
  me.pick = (on) => {
    on = !!on;
    if (on === me.picking) return me.picking;
    me.picking = on;
    if (on) {
      if (!box) {
        box = document.createElement("div"); box.id = "__daemon_pick_box";
        box.style.cssText = "position:fixed;pointer-events:none;z-index:2147483646;border:2px solid #d97757;background:rgba(217,119,87,.14);border-radius:4px;box-sizing:border-box;display:none;transition:left .04s,top .04s,width .04s,height .04s";
        tip = document.createElement("div"); tip.id = "__daemon_pick_tip";
        tip.style.cssText = "position:fixed;pointer-events:none;z-index:2147483647;background:#1f1d1c;color:#fff;font:600 11px/18px ui-monospace,monospace;padding:2px 7px;border-radius:6px;white-space:nowrap;max-width:260px;overflow:hidden;text-overflow:ellipsis;box-shadow:0 2px 8px rgba(0,0,0,.35);display:none";
        (document.body || document.documentElement).append(box, tip);
      }
      document.documentElement.style.cursor = "crosshair";
      addEventListener("mousemove", onMove, true);
      addEventListener("click", onClick, true);
      addEventListener("keydown", onKey, true);
    } else {
      document.documentElement.style.cursor = "";
      removeEventListener("mousemove", onMove, true);
      removeEventListener("click", onClick, true);
      removeEventListener("keydown", onKey, true);
      if (box) box.style.display = "none";
      if (tip) tip.style.display = "none";
      cur = null;
    }
    return me.picking;
  };
})();
