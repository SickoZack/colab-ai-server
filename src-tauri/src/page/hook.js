// Before anything else in the pages served by this same device (the apps being made): what the console says, what does
// not load, the requests that fail. Other sites are never touched.
(function () {
  if (window.__daemon || !/^(127\.0\.0\.1|0\.0\.0\.0|localhost|\[::1\])$|\.localhost$/.test(location.hostname)) return;
  const log = [];
  const me = window.__daemon = { log, n: 0, seen: 0, agent: 0 };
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
})();
