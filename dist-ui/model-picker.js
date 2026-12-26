// Choosing a model: the one of the chat, who makes its pictures and its videos, a helper for the team. On top the ones used last and the GPU,
// then one provider at a time (the same model has another price and other limits elsewhere): a tile for every maker, with its
// models behind it. The search looks through all of them, still provider by provider.
const Picker = (() => {
  const el = (id) => document.getElementById(id), esc = (t) => escapeHtml(String(t ?? ""));
  let mode = "text"; // "text", "image" or "video"
  let only = false;  // opened from the page of the pictures: no models of the chat
  let shop = "";     // the provider whose models are shown
  let page = "";     // one of its makers, "*free", "*other" or "*all"; "" = the first page
  let words = "";
  let ask = null;    // somebody else is choosing: { cur, done }
  let anchor = null;

  // ---------------------------------------------------------------- the models
  // Who makes them, the best known first. A maker is told from the name before the slash or, without it, from the model's.
  const MAKERS = [
    ["Google", /^(google|gemini|gemma|nano-banana|learnlm)/], ["OpenAI", /^(openai|gpt|o\d|chatgpt)/], ["Anthropic", /^(anthropic|claude)/],
    ["DeepSeek", /^deepseek/], ["Qwen", /^(qwen|qwq|alibaba)/], ["Mistral", /^(mistral|codestral|pixtral|ministral|magistral|devstral|voxtral|open-mi)/],
    ["Zhipu", /^(z-ai|zai|zhipu|glm)/], ["xAI", /^(x-ai|xai|grok)/], ["Meta", /^(meta|llama|muse)/], ["NVIDIA", /^(nvidia|nemotron)/], ["Moonshot", /^(moonshot|kimi)/],
    ["MiniMax", /^minimax/], ["Microsoft", /^(microsoft|phi)/], ["Amazon", /^(amazon|nova)/], ["Cohere", /^(cohere|command)/], ["Perplexity", /^(perplexity|sonar)/], ["Tencent", /^(tencent|hunyuan|hy\d)/],
  ];
  const TILES = 11; // makers with a tile of their own; the others are together in the last one
  const bare = (id) => id.replace(/^~/, "");
  function makerOf(id) {
    const [pre, ...rest] = bare(id).toLowerCase().split("/");
    const known = MAKERS.find(([, re]) => re.test(pre));
    if (known) return known[0];
    return rest.length ? pre.replace(/[-_]/g, " ").replace(/\b\w/g, (c) => c.toUpperCase()) : "Altri";
  }
  const media = () => mode !== "text" && !ask;
  const size = (n) => (n >= 1e6 ? `${+(n / 1e6).toFixed(n % 1048576 === 0 ? 0 : 1)}M` : n ? `${Math.round(n / 1000)}k` : "");
  let models = [], readFrom = null;
  /** Every model of every provider, once; variants made for work in batches are not for a chat. */
  function all() {
    const from = Providers.all();
    if (readFrom === from) return models;
    readFrom = from;
    models = from.flatMap((p) => (p.models || []).filter((m) => !/:batch$/.test(m)).map((m) => ({
      target: `${p.id}|${m}`, pid: p.id, id: m, name: shortModel(m), maker: makerOf(m), where: p.name, free: /:free$/i.test(m), picture: (p.img || []).includes(m),
      thinks: !!p.think?.[m] && p.think[m] !== "-", ctx: size(Providers.ctxOf(p, m)[0]), cost: (p.cost || {})[m] || "", find: `${m} ${shortModel(m)} ${makerOf(m)} ${p.name}`.toLowerCase(),
    })));
    return models;
  }
  const writes = () => all().filter((m) => !m.picture || ask == null); // a helper has to write
  const current = () => (ask ? ask.cur : media() ? Providers.mediaTarget(mode === "video") : Providers.target());

  // the models used last, the same on every device
  const lately = () => (media() ? (mode === "video" ? "recentFilms" : "recentPictures") : "recentModels");
  const recent = () => { try { return JSON.parse(localStorage.getItem(lately()) || "[]"); } catch (_) { return []; } };
  const remember = (t) => { if (t.includes("|")) setChoice(lately(), JSON.stringify([t, ...recent().filter((x) => x !== t)].slice(0, 5))); };

  // ---------------------------------------------------------------- what is on the screen
  const TICK = '<svg class="ic pk-tick" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12.5l4.5 4.5L19 7.5"/></svg>';
  function row(target, name, bits, plain, tip) {
    const on = current() === target;
    return `<button type="button" class="pk-row${on ? " selected" : ""}" data-t="${esc(target)}"${on ? ' aria-current="true"' : ""}${tip ? ` title="${esc(tip)}"` : ""}><span class="pk-main"><b${plain ? "" : " data-no-i18n"}>${esc(name)}</b><small>${bits}</small></span>${on ? TICK : ""}</button>`;
  }
  function modelRow(m, whose) {
    const [read, written] = esc(m.cost).split("/"), dot = " · ";
    const bits = [m.free && "<i>gratis</i>", whose === true && `<span data-no-i18n>${esc(m.where)}</span>`, m.ctx && `<span data-no-i18n>${m.ctx}</span>`, m.thinks && "<span>ragiona</span>", written && `<span data-no-i18n>$${read} / $${written}</span>`];
    return row(m.target, m.name, bits.filter(Boolean).join(dot), false, m.id);
  }
  const rows = (list) => box(list.map((m) => modelRow(m)));
  const cap = (t, plain) => `<div class="pk-cap"${plain ? " data-no-i18n" : ""}>${esc(t)}</div>`;
  const box = (rows) => (rows.length ? `<div class="pk-box">${rows.join("")}</div>` : "");
  const count = (n) => (n === 1 ? "1 modello" : `${n} modelli`);
  const prices = (l) => (l.some((m) => m.cost) ? '<p class="pk-note">Prezzi in dollari per un milione di token, letti e scritti.</p>' : "");
  /** Under a caption for each maker, or for each provider. */
  function apart(list, by) {
    const groups = new Map();
    for (const m of list) groups.set(m[by], [...(groups.get(m[by]) || []), m]);
    return [...groups].map(([k, l]) => cap(k, k !== "Altri") + rows(l)).join("");
  }
  function gpuRows() {
    if (media()) return [row("", "GPU Colab", esc(Providers.gpuMaker(mode === "video")), true)];
    const one = Team.known("gpu"), two = Team.known("gpu2");
    const line = (k) => (k.on ? `<span data-no-i18n>${esc(k.name)}</span> · <span data-no-i18n>${esc(k.where.split(" · ").pop())}</span>` : "nessun modello acceso");
    const rows = [row(ask ? "gpu" : "", "GPU Colab", line(one), true)];
    if (ask || two.on || current() === "gpu2") rows.push(row("gpu2", "Seconda sessione GPU", line(two), true));
    return rows;
  }
  function home() {
    const list = writes(), last = recent().map((t) => list.find((m) => m.target === t)).filter(Boolean);
    const cur = list.find((m) => m.target === current());
    if (cur && !last.includes(cur)) last.unshift(cur);
    const crew = ask ? "" : box([Team.tile()]);
    if (!list.length) return cap("Colab", true) + box(gpuRows()) + crew + `<div class="pk-empty"><p>Con una chiave API la chat funziona anche a GPU spenta: ci sono centinaia di modelli, molti gratis.</p><button type="button" class="btn-primary" data-act="manage">Aggiungi un provider</button></div>`;
    const shops = Providers.all().filter((p) => list.some((m) => m.pid === p.id));
    if (!shops.some((p) => p.id === shop)) shop = (shops.find((p) => p.id === String(current() ?? "").split("|")[0]) || shops[0]).id;
    const pills = shops.map((p) => `<button type="button" role="tab" class="${p.id === shop ? "selected" : ""}" aria-selected="${p.id === shop}" data-shop="${esc(p.id)}" data-no-i18n>${esc(p.name)}</button>`).join("");
    return (last.length ? cap("Usati di recente") + box(last.slice(0, 4).map((m) => modelRow(m, true))) : "") + cap("Sulla tua GPU") + box(gpuRows()) + crew +
      cap("Con una chiave API") + (shops.length > 1 ? `<div class="set-seg pk-shops" role="tablist" aria-label="Provider">${pills}</div>` : `<div class="pk-shop" data-no-i18n>${esc(shops[0].name)}</div>`) + shelf(list.filter((m) => m.pid === shop)) +
      `<button type="button" class="pk-keys" data-act="manage"><span><b>Provider e chiavi</b><small>aggiungi, togli o cambia una chiave</small></span><span class="activity-chev">›</span></button>`;
  }
  /** The models of one provider: a tile for each maker, or the newest ones when they all come from the same. */
  function shelf(list) {
    const makers = new Map();
    for (const m of list) makers.set(m.maker, (makers.get(m.maker) || 0) + 1);
    const tile = (key, name, n, plain) => `<button type="button" class="pk-tile${key === "*free" ? " free" : ""}" data-page="${esc(key)}"><b${plain ? "" : " data-no-i18n"}>${esc(name)}</b><small>${count(n)}</small></button>`;
    if (makers.size < 3) return rows(list.slice(0, 6)) + (list.length > 6 ? `<div class="pk-tiles">${tile("*all", "Tutti", list.length, true)}</div>` : "") + prices(list);
    const known = knownOf(list), others = list.filter((m) => !known.includes(m.maker)).length, free = list.filter((m) => m.free).length;
    return `<div class="pk-tiles">${free ? tile("*free", "Gratis", free, true) : ""}${known.map((k) => tile(k, k, makers.get(k))).join("")}${others ? tile("*other", "Altri", others, true) : ""}</div>`;
  }
  const knownOf = (list) => MAKERS.map(([k]) => k).filter((k) => list.some((m) => m.maker === k)).slice(0, TILES);
  const inPage = () => {
    const list = writes().filter((m) => m.pid === shop), known = knownOf(list);
    return page === "*all" ? list : page === "*free" ? list.filter((m) => m.free) : page === "*other" ? list.filter((m) => !known.includes(m.maker)) : list.filter((m) => m.maker === page);
  };
  const shopName = () => Providers.provider(shop)?.name || "";

  // ---------------------------------------------------------------- who makes pictures and videos
  function makerRow(m, whose) {
    const film = m.video, bits = [];
    if (whose) bits.push(`<span data-no-i18n>${esc(m.where)}</span>`);
    if (m.photos != null) bits.push(`<span>${!m.photos ? "solo da testo" : !m.text ? "solo da foto" : film ? "da testo o foto" : "crea e modifica"}</span>`);
    if (film && m.seconds) bits.push(`<span>fino a ${+m.seconds} s</span>`);
    if (film && m.audio) bits.push("<span>audio</span>");
    const cost = Makers.price(m.price);
    if (cost) bits.push(`<span>${film ? `${Makers.money(cost)} al secondo` : Makers.money(cost)}</span>`);
    return row(m.target, m.name, bits.join(" · "), false, m.id);
  }
  function makersBody(parts) {
    const film = mode === "video", all = Providers.all(), has = (m) => { const t = `${m.id} ${m.name} ${m.where}`.toLowerCase(); return parts.every((w) => t.includes(w)); };
    const busy = (p) => !Makers.of(p) || Makers.of(p).busy;
    if (parts.length) {
      const list = all.flatMap((p) => Makers.list(p, film)).filter(has);
      if (!list.length) return `<div class="pk-empty"><p>${all.some(busy) ? "Cerco ancora…" : "Nessun modello con questo nome."}</p></div>`;
      const groups = new Map();
      for (const m of list.slice(0, 80)) groups.set(m.where, [...(groups.get(m.where) || []), m]);
      return [...groups].map(([k, l]) => cap(k, true) + box(l.map((m) => makerRow(m)))).join("");
    }
    const gpu = cap("Sulla tua GPU") + box(gpuRows());
    if (!all.length) return gpu + `<div class="pk-empty"><p>Con una chiave API ${film ? "i video si fanno" : "le immagini si fanno"} anche a GPU spenta.</p><button type="button" class="btn-primary" data-act="manage">Aggiungi un provider</button></div>`;
    // the providers that make something, and the ones still being asked
    const shops = all.filter((p) => busy(p) || Makers.of(p).error || Makers.list(p, film).length);
    const list = all.flatMap((p) => Makers.list(p, film)), last = [current(), ...recent()].filter((t, i, l) => t && l.indexOf(t) === i).map((t) => list.find((m) => m.target === t)).filter(Boolean).slice(0, 3);
    const keys = '<button type="button" class="pk-keys" data-act="manage"><span><b>Provider e chiavi</b><small>aggiungi, togli o cambia una chiave</small></span><span class="activity-chev">›</span></button>';
    if (!shops.length) return gpu + `<div class="pk-empty"><p>${film ? "Nessuno dei tuoi provider fa video: aggiungine uno che li faccia." : "Nessuno dei tuoi provider fa immagini: aggiungine uno che le faccia."}</p></div>` + keys;
    if (!shops.some((p) => p.id === shop)) shop = (shops.find((p) => p.id === String(current() ?? "").split("|")[0]) || shops.find((p) => Makers.list(p, film).length) || shops[0]).id;
    const p = shops.find((x) => x.id === shop), s = Makers.of(p), mine = Makers.list(p, film);
    const pills = shops.map((x) => `<button type="button" role="tab" class="${x.id === shop ? "selected" : ""}" aria-selected="${x.id === shop}" data-shop="${esc(x.id)}" data-no-i18n>${esc(x.name)}</button>`).join("");
    const inside = mine.length ? box(mine.map((m) => makerRow(m)))
      : s?.error ? `<div class="pk-empty"><p>${esc(s.error)}</p><button type="button" class="btn-chip" data-again="${esc(p.id)}">Riprova</button></div>`
      : `<div class="pk-empty pk-wait"><p>Guardo che cosa sa fare questo provider…</p></div>`;
    return (last.length ? cap("Usati di recente") + box(last.map((m) => makerRow(m, true))) : "") + gpu + cap("Con una chiave API") +
      (shops.length > 1 ? `<div class="set-seg pk-shops" role="tablist" aria-label="Provider">${pills}</div>` : `<div class="pk-shop" data-no-i18n>${esc(p.name)}</div>`) + inside + keys;
  }
  function body() {
    const parts = words.toLowerCase().split(/\s+/).filter(Boolean);
    if (media()) return makersBody(parts);
    if (parts.length) {
      const list = writes().filter((m) => parts.every((w) => m.find.includes(w) || (m.free && "gratis free".includes(w))));
      if (!list.length) return '<div class="pk-empty"><p>Nessun modello con questo nome.</p></div>';
      return apart(list.slice(0, 60), "where") + (list.length > 60 ? `<p class="pk-note">Altri ${list.length - 60}: scrivi qualche lettera in più.</p>` : "") + prices(list);
    }
    if (!page) return home();
    const list = inPage();
    return (page === "*all" ? "" : `<div class="pk-shop" data-no-i18n>${esc(shopName())}</div>`) + (page === "*free" || page === "*other" ? apart(list, "maker") : rows(list)) + prices(list);
  }
  const title = () => (page === "*free" ? "Gratis" : page === "*other" ? "Altri" : page === "*all" ? shopName() : page || (ask ? "Scegli un modello" : "Modelli"));
  function render(turn) {
    const win = el("pk"), into = el("pkBody"), fresh = document.createElement("div");
    win.dataset.page = page;
    el("pkTitle").textContent = title();
    el("pkBack").hidden = !page;
    el("pkMode").hidden = !!ask || !!page;
    el("pkMode").querySelector('[data-mode="text"]').hidden = only;
    el("pkFind").placeholder = `Cerca tra ${media() ? Providers.all().flatMap((p) => Makers.list(p, mode === "video")).length : writes().length} modelli`;
    el("pkMode").querySelectorAll("button").forEach((b) => { const on = b.dataset.mode === mode; b.classList.toggle("selected", on); b.setAttribute("aria-selected", String(on)); });
    fresh.innerHTML = body();
    if (into.childElementCount && !turn) morphChildren(into, fresh); else into.replaceChildren(...fresh.childNodes);
    if (turn) { into.scrollTop = 0; Motion.turn(into, turn); }
  }

  // ---------------------------------------------------------------- opening, closing, choosing
  const isOpen = () => !!el("pkLayer") && !el("pkLayer").hidden;
  function place() {
    const win = el("pk"), wide = innerWidth > 700, r = anchor?.getBoundingClientRect();
    win.classList.toggle("whole", !wide);
    if (!wide || !r) { win.style.cssText = ""; return; }
    const w = 420, h = Math.min(660, innerHeight - 24), below = innerHeight - r.bottom - 20;
    const top = below >= Math.min(h, 420) ? r.bottom + 8 : Math.max(12, innerHeight - h - 12);
    win.style.cssText = `width:${w}px;left:${Math.max(12, Math.min(r.left, innerWidth - w - 12))}px;top:${top}px;height:${Math.min(h, innerHeight - top - 12)}px`;
  }
  function open(o = {}) {
    if (isOpen()) { close(); if (!o.done) return; }
    build();
    ask = o.done ? { cur: o.cur, done: o.done } : null;
    anchor = o.anchor || el("chatModelInfo");
    shop = page = words = el("pkFind").value = "";
    mode = o.mode || "text";
    only = !!o.only;
    if (mode !== "text") Makers.loadAll();
    el("pkBody").replaceChildren();
    render();
    el("pkLayer").hidden = false;
    place();
    Drop.open(el("pk"), anchor);
    anchor?.setAttribute("aria-expanded", "true");
    if (matchMedia("(pointer: fine)").matches) el("pkFind").focus({ preventScroll: true });
  }
  function close() {
    if (!isOpen()) return;
    el("pkLayer").hidden = true;
    anchor?.setAttribute("aria-expanded", "false");
    ask = null;
  }
  function go(to) {
    const back = !to;
    page = to;
    words = el("pkFind").value = "";
    render(back ? -1 : 1);
  }
  function choose(target) {
    remember(target);
    if (ask) { const { done } = ask; close(); done(target); return; }
    if (media()) { const film = mode === "video"; close(); Providers.chooseMaker(target, film); return; }
    close();
    Providers.choose(target);
  }
  function onClick(e) {
    const b = e.target.closest("button");
    if (!b) return;
    SoundFX.click();
    if (b.dataset.t != null) choose(b.dataset.t);
    else if (b.dataset.page) go(b.dataset.page);
    else if (b.dataset.shop) { shop = b.dataset.shop; render(); }
    else if (b.dataset.again) Makers.load(Providers.provider(b.dataset.again), true);
    else if (b.dataset.mode) {
      const l = ["text", "image", "video"], way = l.indexOf(b.dataset.mode) - l.indexOf(mode);
      if (way) { mode = b.dataset.mode; shop = words = el("pkFind").value = ""; if (mode !== "text") Makers.loadAll(); render(Math.sign(way)); }
    }
    else if (b.id === "pkBack") go("");
    else if (b.id === "pkClose") close();
    else if (b.dataset.team) { close(); Team.open(); }
    else if (b.dataset.act === "manage") { close(); Providers.openSheet(); }
  }
  /** Arrows go through what can be chosen, from the search too. */
  function onKey(e) {
    if (!isOpen()) return;
    if (e.key === "Escape") {
      e.preventDefault(); e.stopPropagation();
      if (words) { words = el("pkFind").value = ""; render(); } else if (page) go(""); else close();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const l = [...el("pkBody").querySelectorAll("button")], i = l.indexOf(document.activeElement);
    e.preventDefault();
    if (e.key === "ArrowUp" && i <= 0) el("pkFind").focus(); else l[Math.min(l.length - 1, i + (e.key === "ArrowDown" ? 1 : -1))]?.focus();
  }
  function build() {
    if (el("pkLayer")) return;
    document.body.insertAdjacentHTML("beforeend", `<div class="pk-layer" id="pkLayer" hidden><div class="pk" id="pk" role="dialog" aria-modal="true" aria-labelledby="pkTitle">
      <div class="pk-head"><button type="button" class="icon-btn" id="pkBack" aria-label="Indietro" hidden><svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 5l-7 7 7 7"/></svg></button><h2 class="set-title" id="pkTitle"></h2><button type="button" class="btn-mini" id="pkClose">Chiudi</button></div>
      <label class="set-find"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/></svg><input type="search" id="pkFind" autocomplete="off" autocapitalize="off" spellcheck="false"></label>
      <div class="set-seg pk-mode" id="pkMode" role="tablist" aria-label="Modelli"><button type="button" role="tab" data-mode="text">Testo</button><button type="button" role="tab" data-mode="image">Immagini</button><button type="button" role="tab" data-mode="video">Video</button></div>
      <div class="pk-body" id="pkBody"></div></div></div>`);
    el("pkLayer").addEventListener("click", (e) => { if (e.target === el("pkLayer")) close(); });
    el("pk").addEventListener("click", onClick);
    el("pkFind").addEventListener("input", (e) => { words = e.target.value; render(); });
    document.addEventListener("keydown", onKey, true);
    addEventListener("resize", () => { if (isOpen()) place(); });
    addEventListener("makers-changed", () => { if (isOpen() && media()) render(); });
  }
  document.addEventListener("DOMContentLoaded", () => el("chatModelInfo")?.addEventListener("click", () => open()));
  return { open, close, isOpen, update: () => { if (isOpen()) render(); } };
})();
