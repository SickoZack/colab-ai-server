// Providers of APIs: any service that answers to a key. What each one is (where it answers, its models, how much they hold, what
// they make) is found by the app (providers/look.rs); here is what is saved of them and the window where they are added. A model
// is chosen in model-picker.js. The keys stay in Rust.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (t) => String(t ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  // the best known, to start without typing: all the others are in the search
  const KNOWN = [
    { name: "OpenRouter", base: "https://openrouter.ai/api/v1", note: "di tutto, anche gratis" },
    { name: "Google AI Studio", base: "https://generativelanguage.googleapis.com/v1beta/openai", note: "chat, immagini e video" },
    { name: "NVIDIA", base: "https://integrate.api.nvidia.com/v1", note: "chat e immagini, gratis per provare" },
    { name: "OpenAI", base: "https://api.openai.com/v1", note: "chat e immagini" },
    { name: "fal.ai", base: "https://fal.run", note: "solo immagini e video" },
    { name: "DeepSeek", base: "https://api.deepseek.com", note: "chat, costa poco" },
    { name: "Groq", base: "https://api.groq.com/openai/v1", note: "chat, velocissimo" },
    { name: "Mistral", base: "https://api.mistral.ai/v1", note: "chat" },
    { name: "Vercel", base: "https://ai-gateway.vercel.sh/v1", note: "di tutto, chat e immagini" },
    { name: "OpenCode", base: "https://opencode.ai/inference/openai/v1", note: "chat, paghi a consumo" },
    { name: "OpenCode Go", base: "https://opencode.ai/inference/go/openai/v1", note: "chat, in abbonamento" },
  ];
  // the public catalogue is of the ones to talk to: these only make pictures and films. Here is only where they are
  const DRAWERS = [["Black Forest Labs", "https://api.bfl.ai"], ["Ideogram", "https://api.ideogram.ai"], ["Kie.ai", "https://api.kie.ai"], ["Luma AI", "https://api.lumalabs.ai"], ["Recraft", "https://external.api.recraft.ai"], ["Replicate", "https://api.replicate.com/v1"], ["Runway", "https://api.dev.runwayml.com"], ["Stability AI", "https://api.stability.ai"]]
    .map(([name, base]) => ({ name, base }));
  let data = { providers: [], target: "", team: { on: false, helpers: [] } };

  /**
   * How much a model holds and who says it: the user, a refusal of the provider, its list, the size typed for the whole provider,
   * the public catalogue. The same order as `ctx_for` in providers.rs. [0, ""] = nobody.
   */
  function ctxOf(p, m) {
    const of = (l, who) => [+(l || {})[m] || 0, who];
    return [of(p?.ctxMine, "mine"), of(p?.ctxSeen, "seen"), of(p?.ctx, "list"), [+p?.ctxManual || 0, "typed"], of(p?.ctxKnown, "known")].find(([n]) => n > 0) || [0, ""];
  }

  /** The model of the chat on the screen: the one of the bot in its own, else the one chosen for all the others. */
  const target = () => (window.Bot?.here() ? Bot.target() : null) ?? (data.target || "");
  const asked = new Set(), askedHow = new Set(); // models whose size, or whose way of thinking, was looked for
  function setTarget() {
    const [pid, ...rest] = target().split("|");
    const model = rest.join("|");
    const p = data.providers.find((x) => x.id === pid);
    const [ctx, ctxFrom] = p && model ? ctxOf(p, model) : [0, ""];
    window.apiTarget = p && model ? { pid, model, provider: p.name, ctx, ctxFrom, think: p.think?.[model], isImage: (p.img || []).includes(model) } : null;
    // nobody says how much it holds: the app looks for it, once
    if (window.apiTarget && !ctx && p.ctxKnown && !window.apiTarget.isImage && !asked.has(target())) {
      asked.add(target());
      invoke("providers_size", { target: target() }).then((d) => { if (d?.providers) { data = d; setTarget(); } }).catch(() => {});
    }
    // nobody says how it thinks: its server is asked, once (providers/ask.rs)
    if (window.apiTarget && !window.apiTarget.isImage && !askedHow.has(target())) {
      const it = target(), again = () => askedHow.delete(it); // no answer: the next time it is chosen (providers.rs stops after three)
      askedHow.add(it);
      invoke("providers_thinking", { target: target() }).then((d) => { if (d?.providers) { data = d; setTarget(); } else again(); }).catch(again);
    }
    if (typeof updateContextMeter === "function") updateContextMeter();
    if (typeof snap !== "undefined" && snap && typeof renderSnapshot === "function") renderSnapshot(snap);
    else if (typeof updateSendButton === "function") updateSendButton();
  }
  async function load() {
    const fresh = await invoke("providers_get").catch(() => null);
    // against what is held now, not what the last reading said: every choice made meanwhile has changed it
    if (fresh && JSON.stringify(fresh) !== JSON.stringify(data)) { data = fresh; setTarget(); }
    freshen();
  }
  // Lists saved by an older version lack what the app finds today, and providers change their models: the one in use is read
  // again in the background once a day, the others only when they are of the old kind.
  let freshened = false;
  async function freshen() {
    if (freshened) return;
    const mine = window.apiTarget?.pid, last = (id) => +localStorage.getItem(`modelsRead:${id}`) || 0;
    const old = data.providers.filter((p) => ((!p.ctxKnown || !(p.found >= 2)) && Date.now() - last(`${p.id}:old`) > 36e5) || (p.id === mine && Date.now() - last(p.id) > 864e5));
    if (!old.length) return;
    freshened = true;
    for (const p of old.sort((a, b) => (b.id === mine) - (a.id === mine))) {
      localStorage.setItem(`modelsRead:${p.id}:old`, String(Date.now()));
      try {
        await invoke("providers_models", { id: p.id, quiet: true });
        localStorage.setItem(`modelsRead:${p.id}`, String(Date.now()));
        data = (await invoke("providers_get")) || data;
        setTarget();
      } catch (_) {}
    }
  }
  const sync = (ms = 800) => { if (typeof scheduleSync === "function") scheduleSync(ms); };
  async function setTeam(on, helpers) {
    try { data = await invoke("providers_set_team", { on, helpers }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    sync();
  }
  async function choose(target) {
    if (window.Bot?.here()) return Bot.choose(target);
    try { data = await invoke("providers_set_target", { target }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    sync();
    notify(target ? `Chat con ${shortModel(window.apiTarget?.model)} (${window.apiTarget?.provider})` : "Chat con il modello sulla GPU Colab", "ok", 2500);
  }
  /** The size of a model as the user knows it (0 = as the app finds it). */
  async function setSize(tokens) {
    try { data = await invoke("providers_set_size", { target: target(), tokens }); } catch (e) { notify(errText(e)); return false; }
    setTarget();
    sync();
    return true;
  }

  /** Who goes on, in the chats and in the bot, when the chosen model cannot: "" = nobody, the user is told. */
  async function setBackup(target) {
    try { data = await invoke("providers_set_backup", { target }); } catch (e) { notify(errText(e)); return; }
    sync();
    window.dispatchEvent(new Event("backupchange"));
  }
  /** Chooses it: the models of the picker, or nobody. */
  async function chooseBackup(anchor) {
    const T = (s) => (window.I18N ? I18N.t(s) : s);
    if (data.backup) {
      const i = await askChoice(T("Modello di riserva"), T("Continua lui quando il primo finisce i crediti o non risponde. Vale per le chat e per il bot."), [{ label: T("Scegli un altro modello") }, { label: T("Nessuno: avvisami e basta") }]);
      if (i !== 0 && i !== 1) return;
      if (i === 1) return setBackup("");
    }
    Picker.open({ anchor, cur: data.backup || null, done: (v) => setBackup(v || "gpu") });
  }

  // ------------------------------------------------------------------ who makes pictures and videos: one choice for the whole app
  const mediaTarget = (video) => (video ? data.videoTarget : data.imageTarget) || "";
  /** The model of pictures (or films) that is on a GPU now. */
  function gpuMaker(video) {
    const sn = [typeof snap !== "undefined" ? snap : null, typeof mediaSnap !== "undefined" ? mediaSnap : null];
    for (const x of sn) {
      const m = x?.isRunning && x.activeUrl && typeof modelById === "function" ? modelById(x.activeModelId) : null;
      if (m && m.category === (video ? "video" : "image")) return `${m.label} · ${x.activeHardware || ""}`;
    }
    return "nessun modello acceso";
  }
  async function chooseMaker(target, video) {
    try { data = await invoke("providers_set_media_target", { target, video }); } catch (e) { notify(errText(e)); return; }
    sync();
    window.dispatchEvent(new CustomEvent("maker-chosen", { detail: { target, video } }));
    const m = target && Makers.find(target, video), who = m ? `${m.name} (${m.where})` : target.split("|").pop();
    notify(target ? (video ? `Video con ${who}: anche in chat` : `Immagini con ${who}: anche in chat`) : (video ? "Video con la GPU Colab" : "Immagini con la GPU Colab"), "ok", 2800);
  }
  /** Its name for people, also before the list has arrived. */
  function makerName(video) {
    const t = mediaTarget(video);
    if (!t) return "";
    const m = Makers.find(t, video), p = data.providers.find((x) => x.id === t.split("|")[0]);
    return `${m?.name || shortModel(t.split("|").slice(1).join("|"))} · ${p?.name || ""}`;
  }

  // ------------------------------------------------------------------ the window
  let page = "";      // "" = the list, else the id of the provider being changed, or "new"
  let words = "";
  let found = null;   // providers of the public catalogue
  let working = "";   // what the app is doing
  let result = null;  // { id, error } of the last search
  const BACK = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M15 5l-7 7 7 7"/></svg>';
  const cap = (t) => `<div class="pk-cap">${esc(t)}</div>`;
  const hostOf = (b) => { try { return new URL(/^\w+:\/\//.test(b) ? b : `https://${b}`).host; } catch (_) { return b; } };
  const rootOf = (b) => String(b).replace(/\/+$/, "").replace(/\/v1$/, "");
  /** Is it already connected? Two services of the same house are told apart by their address. */
  const taken = (k) => data.providers.some((p) => hostOf(p.base) === hostOf(k.base) && (KNOWN.filter((x) => hostOf(x.base) === hostOf(k.base)).length === 1 || rootOf(p.base) === rootOf(k.base)));
  const count = (n, one, many) => (n === 1 ? one : many.replace("{0}", n));
  /** What a provider has, in a few words. */
  function sum(p) {
    const video = Makers.of(p) && !Makers.of(p).busy ? Makers.list(p, true).length : (p.vid || []).length, pics = Makers.of(p) && !Makers.of(p).busy ? Makers.list(p, false).length : (p.img || []).length;
    const chat = (p.models || []).filter((m) => !(p.img || []).includes(m)).length;
    return [chat && count(chat, "1 per la chat", "{0} per la chat"), pics && count(pics, "1 per le immagini", "{0} per le immagini"), video && count(video, "1 per i video", "{0} per i video")].filter(Boolean);
  }
  const bits = (l) => l.map((t) => `<span>${esc(t)}</span>`).join(" · ");
  const line = (attr, name, small, plain) => `<button type="button" class="pk-row" ${attr}><span class="pk-main"><b data-no-i18n>${esc(name)}</b><small${plain ? " data-no-i18n" : ""}>${small}</small></span><span class="activity-chev">›</span></button>`;
  const looksAddress = (t) => /^\w+:\/\//.test(t) || /^[\w-]+(\.[\w-]+)+([:/]|$)/.test(t) || /^localhost\b/.test(t);
  function listPage() {
    const t = words.trim(), low = t.toLowerCase();
    if (t) {
      const rows = [];
      if (looksAddress(t)) rows.push(line(`data-base="${esc(t)}"`, hostOf(t), "<span>usa questo indirizzo</span>"));
      const l = (found || []).filter((x) => `${x.name} ${x.base}`.toLowerCase().includes(low)).sort((a, b) => b.name.toLowerCase().startsWith(low) - a.name.toLowerCase().startsWith(low)).slice(0, 40);
      for (const x of [...[...KNOWN, ...DRAWERS].filter((k) => k.name.toLowerCase().includes(low) && !l.some((y) => hostOf(y.base) === hostOf(k.base))), ...l]) rows.push(line(`data-base="${esc(x.base)}" data-name="${esc(x.name)}"`, x.name, esc(hostOf(x.base)), true));
      return rows.length ? `<div class="pk-box">${rows.join("")}</div>` : `<div class="pk-empty"><p>${found ? "Non lo conosco ancora: incolla l'indirizzo che trovi nella sua guida (di solito finisce con /v1)." : "Cerco…"}</p></div>`;
    }
    const mine = data.providers.map((p) => line(`data-edit="${esc(p.id)}"`, p.name, sum(p).length ? bits(sum(p)) : `<span>${p.hasKey ? "aprilo e aggiorna i modelli" : "senza chiave"}</span>`));
    const tiles = KNOWN.filter((k) => !taken(k)).map((k) => `<button type="button" class="pk-tile" data-base="${esc(k.base)}" data-name="${esc(k.name)}"><b data-no-i18n>${esc(k.name)}</b><small>${esc(k.note)}</small></button>`);
    return (mine.length ? cap("Collegati") + `<div class="pk-box">${mine.join("")}</div>` : "") + cap(mine.length ? "Aggiungine un altro" : "Scegli da dove cominciare") + `<div class="pk-tiles">${tiles.join("")}</div>` +
      `<p class="pk-note">Va bene qualsiasi provider: l'app scopre da sola dove risponde, quali modelli ha e che cosa sanno fare.</p><p class="pk-note">Le chiavi restano nell'app e nel tuo Google Drive, per averle anche sugli altri dispositivi. Quello che scrivi va al provider che scegli.</p>`;
  }
  const draft = { name: "", base: "" };
  function formPage() {
    const p = data.providers.find((x) => x.id === page);
    const say = working ? `<div class="prov-say busy" role="status">${esc(working)}</div>` : result?.error ? `<div class="prov-say bad" role="alert">${esc(result.error)}</div>` : result?.id && p ? doneBox(p) : "";
    return `<form class="prov-form" id="provForm" autocomplete="off">
      <label class="prov-field"><span>Chiave API</span><input id="provKey" type="password" autocomplete="off" spellcheck="false" placeholder="${p?.hasKey ? `lascia vuoto per tenere ••••${esc(p.keyEnd)}` : "incolla qui la chiave"}"></label>
      <label class="prov-field"><span>Indirizzo</span><input id="provBase" type="text" inputmode="url" autocapitalize="off" autocorrect="off" spellcheck="false" placeholder="https://…" value="${esc(p?.base ?? draft.base)}"></label>
      <label class="prov-field"><span>Nome</span><input id="provName" type="text" placeholder="come lo chiami tu" value="${esc(p?.name ?? draft.name)}"></label>
      ${say}
      <button type="submit" class="btn-primary" id="provSave"${working ? " disabled" : ""}>${p ? "Salva e cerca di nuovo i modelli" : "Collega"}</button>
      ${p ? '<button type="button" class="btn-chip danger" id="provDel">Rimuovi</button>' : ""}
    </form>`;
  }
  /** What the app found, so that it is clear it worked. */
  function doneBox(p) {
    const chat = (p.models || []).filter((m) => !(p.img || []).includes(m)), sized = chat.filter((m) => ctxOf(p, m)[0]).length, wait = Makers.of(p)?.busy;
    const rows = [...sum(p), chat.length && (sized === chat.length ? "di tutti so quanto contesto tengono" : `di ${sized} so quanto contesto tengono`)].filter(Boolean);
    return `<div class="prov-say ok"><b>Collegato</b><small>${rows.length ? bits(rows) : "<span>non ho trovato modelli</span>"}</small>${wait ? "<small class=\"prov-wait\">Guardo se fa anche immagini e video…</small>" : ""}</div>`;
  }
  function render(way) {
    const box = el("provBody");
    if (!box) return;
    const p = data.providers.find((x) => x.id === page);
    el("provTitle").textContent = page === "new" ? draft.name || "Nuovo provider" : p?.name || "Provider API";
    el("provTitle").toggleAttribute("data-no-i18n", !!(p || (page === "new" && draft.name)));
    el("provBack").hidden = !page;
    el("provFindBox").hidden = !!page;
    const keep = {}; // what is being typed stays
    if (page && !way) for (const id of ["provKey", "provBase", "provName"]) if (el(id)) keep[id] = el(id).value;
    const fresh = document.createElement("div");
    fresh.innerHTML = page ? formPage() : listPage();
    if (way || !box.childElementCount) box.replaceChildren(...fresh.childNodes); else morphChildren(box, fresh);
    for (const [id, v] of Object.entries(keep)) if (el(id)) el(id).value = v;
    if (way) { box.scrollTop = 0; Motion.turn(box, way); if (page === "new" && matchMedia("(pointer: fine)").matches) el(draft.base ? "provKey" : "provBase").focus({ preventScroll: true }); }
  }
  function go(to, o = {}) {
    [page, result, working] = [to, null, ""];
    [draft.name, draft.base] = [o.name || "", o.base || ""];
    words = el("provFind").value = "";
    render(to ? 1 : -1);
  }
  async function save() {
    const p = data.providers.find((x) => x.id === page), v = (id) => el(id).value.trim();
    const provider = { id: p?.id || "", name: v("provName"), base: v("provBase"), key: v("provKey"), ctxManual: p?.ctxManual || 0, models: p?.models || [] };
    if (!provider.base) { result = { error: "Scrivi l'indirizzo del provider." }; render(); el("provBase").focus(); return; }
    const before = new Set(data.providers.map((x) => x.id));
    try { data = await invoke("providers_put", { provider }); } catch (e) { result = { error: errText(e) }; render(); return; }
    page = p?.id || data.providers.find((x) => !before.has(x.id))?.id || page;
    el("provKey").value = "";
    await look(page);
  }
  /** The app finds everything of a provider; the user sees what it is doing. */
  async function look(id) {
    working = "Cerco dove risponde e quali modelli ha…";
    result = null;
    render();
    try {
      await invoke("providers_models", { id });
      data = await invoke("providers_get");
      result = { id };
      localStorage.setItem(`modelsRead:${id}`, String(Date.now()));
    } catch (e) { result = { error: errText(e) }; data = (await invoke("providers_get").catch(() => null)) || data; }
    working = "";
    setTarget();
    sync(1500);
    if (page === id) render();
    window.Picker?.update();
    const p = data.providers.find((x) => x.id === id);
    if (p && !result?.error) { await Makers.load(p, true); data = (await invoke("providers_get").catch(() => null)) || data; if (page === id) render(); }
  }
  async function remove() {
    const p = data.providers.find((x) => x.id === page);
    if (!p || !(await askConfirm(`Rimuovere ${p.name} e la sua chiave da tutti i dispositivi?`, "Rimuovi"))) return;
    try { data = await invoke("providers_delete", { id: p.id }); } catch (e) { notify(errText(e)); return; }
    setTarget();
    sync();
    window.dispatchEvent(new Event("makers-changed"));
    go("");
  }
  const isOpen = () => !!el("provSheet") && !el("provSheet").hidden;
  function close() { if (!isOpen()) return; el("provSheet").hidden = true; page = ""; result = null; }
  function openSheet() {
    build();
    [page, words, result, working] = ["", "", null, ""];
    el("provFind").value = "";
    el("provBody").replaceChildren();
    render();
    el("provSheet").hidden = false;
    if (!found) invoke("providers_catalogue").then((l) => { found = l || []; if (isOpen() && words) render(); }).catch(() => { found = []; });
  }
  function build() {
    if (el("provSheet")) return;
    document.body.insertAdjacentHTML("beforeend", `<div class="pk-layer prov-layer" id="provSheet" hidden><div class="pk prov" role="dialog" aria-modal="true" aria-labelledby="provTitle">
      <div class="pk-head"><button type="button" class="icon-btn" id="provBack" aria-label="Indietro" hidden>${BACK}</button><h2 class="set-title" id="provTitle"></h2><button type="button" class="btn-mini" id="provClose">Chiudi</button></div>
      <label class="set-find" id="provFindBox"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><circle cx="11" cy="11" r="6.5"/><path d="M16 16l4.5 4.5"/></svg><input type="search" id="provFind" placeholder="Cerca un provider o incolla l'indirizzo" autocomplete="off" autocapitalize="off" spellcheck="false"></label>
      <div class="pk-body" id="provBody"></div></div></div>`);
    el("provSheet").addEventListener("click", (e) => {
      if (e.target === el("provSheet")) return close();
      const b = e.target.closest("button");
      if (!b || b.type === "submit") return;
      SoundFX.click();
      if (b.id === "provClose") close();
      else if (b.id === "provBack") go("");
      else if (b.id === "provDel") remove();
      else if (b.dataset.edit) go(b.dataset.edit);
      else if (b.dataset.base != null) go("new", { base: b.dataset.base, name: b.dataset.name });
    });
    el("provSheet").addEventListener("submit", (e) => { e.preventDefault(); if (!working) save(); });
    el("provFind").addEventListener("input", (e) => { words = e.target.value; render(); });
    document.addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || !isOpen() || document.querySelector(".confirm-back")) return;
      e.preventDefault();
      if (page) go(""); else if (words) { words = el("provFind").value = ""; render(); } else close();
    });
    addEventListener("makers-changed", () => { if (isOpen() && !working) render(); });
  }
  window.openProviders = openSheet;
  function wire() {
    load();
    setInterval(() => { if (!document.hidden) load(); }, 60000); // changes synced from the other devices
  }
  window.Providers = { load, openSheet, count: () => data.providers.length, ctxOf, setSize, mediaTarget, chooseMaker, makerName, gpuMaker,
    target, refresh: setTarget, backup: () => data.backup || "", setBackup, chooseBackup, team: () => data.team || { on: false, helpers: [] }, provider: (id) => data.providers.find((p) => p.id === id), setTeam, choose,
    all: () => data.providers };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
