// The team of the chat: one model leads and gives the work out, others do it, together (chat/team.rs). Here it is chosen, and
// while it works every helper has its line on the card of the answer.
const Team = (() => {
  const state = () => window.Providers?.team() || { on: false, helpers: [] };

  /** A choice of model in words: { name, where, on }. `target`: "" and "gpu" the GPU, "gpu2" the second one, "id|model" an API. */
  function known(target) {
    if (target.includes("|")) {
      const p = window.Providers?.provider(target.split("|")[0]), model = target.split("|").slice(1).join("|");
      return { name: shortModel(model), where: p?.name || "provider tolto", on: !!p, free: /:free$/i.test(model) };
    }
    const llm = (s) => (s?.isRunning && s.activeUrl ? modelById(s.activeModelId) : null);
    const second = target === "gpu2" || !target && llm(snap)?.category !== "llm" && llm(mediaSnap)?.category === "llm";
    const s = second ? mediaSnap : snap, m = llm(s), on = m?.category === "llm";
    return { name: on ? prettyModelLabel(m.badgeTag) : second ? "Seconda sessione GPU" : "GPU Colab", where: on ? `${second ? "Seconda sessione" : "GPU Colab"} · ${s.activeHardware || ""}` : "spenta", on };
  }

  // ---------------------------------------------------------------- the line in the menu of the model
  function tile() {
    const t = state(), lead = known(window.Providers.target());
    const sub = t.on ? `${lead.name} comanda · ${t.helpers.map((h) => known(h).name).join(", ")} ${t.helpers.length > 1 ? "lavorano" : "lavora"}` : "un modello comanda, gli altri lavorano insieme";
    return `<button type="button" class="pk-row team-row" data-team="1"><span class="pk-main"><b>Squadra</b><small>${escapeHtml(sub)}</small></span><span class="activity-chev">›</span></button>`;
  }

  // ---------------------------------------------------------------- the window where it is chosen
  const PERSON = '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>';
  const icon = (d) => `<svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  function seat(target, act, more = "") {
    const k = known(target);
    return `<div class="team-seat"><button type="button" class="team-pick" data-act="${act}" aria-haspopup="listbox">${icon(PERSON)}<span><b data-no-i18n>${escapeHtml(k.name)}</b><small class="${k.on ? "" : "off"}">${escapeHtml(k.where)}${k.free ? " · gratis" : ""}</small></span><em>Cambia</em></button>${more}</div>`;
  }
  function render() {
    const box = $("teamBody");
    if (!box) return;
    const t = state(), target = window.Providers.target();
    const off = t.helpers.filter((h) => !known(h).on);
    box.innerHTML = `<p class="team-intro">Chi comanda divide il lavoro, lo affida, controlla i risultati e fa correggere gli errori. Chi lavora ha gli stessi strumenti: file, comandi, browser. Fino a 12 lavori insieme, ognuno con la sua copia della cartella: alla fine le modifiche si uniscono. Funziona in modalità agente.</p>
      <div class="field-label">Chi comanda</div>${seat(target, "lead")}
      <div class="field-label">Chi lavora</div>${t.helpers.map((h, i) => seat(h, `h${i}`, `<button type="button" class="team-x" data-act="x${i}" aria-label="Togli dalla squadra" title="Togli dalla squadra">${icon('<path d="M6 6l12 12M18 6L6 18"/>')}</button>`)).join("")}
      ${t.helpers.length < 4 ? `<button type="button" class="team-add" data-act="add">${icon('<path d="M12 5v14M5 12h14"/>')}<span>${t.helpers.length ? "Aggiungi un altro" : "Scegli chi lavora"}</span></button>` : ""}
      ${off.length && t.on ? `<div class="team-note">${off.map((h) => escapeHtml(known(h).name)).join(", ")}: ora è spenta. Il suo lavoro passa agli altri finché non la accendi dalla pagina Server.</div>` : ""}
      <label class="hub-ftoggle team-switch"><span class="hub-ftxt"><b>Squadra attiva</b><small>${t.helpers.length ? "vale per tutte le chat, su tutti i tuoi dispositivi" : "scegli prima chi lavora"}</small></span><input type="checkbox" id="teamOn" role="switch"${t.on ? " checked" : ""}${t.helpers.length ? "" : " disabled"}><span class="hub-switch" aria-hidden="true"></span></label>`;
    $("teamOn").addEventListener("change", (e) => save({ on: e.target.checked }));
  }
  async function save(change) {
    const t = { ...state(), ...change };
    await window.Providers.setTeam(t.on, t.helpers);
    SoundFX.click();
    render();
  }
  function onClick(e) {
    const act = e.target.closest("[data-act]")?.dataset.act;
    if (!act) return;
    const t = state(), n = Number(act.slice(1)), at = e.target.closest("[data-act]");
    if (act === "lead") Picker.open({ anchor: at, cur: window.Providers.target() || "gpu", done: async (v) => { await window.Providers.choose(v === "gpu" ? "" : v); render(); } });
    else if (act === "add") Picker.open({ anchor: at, cur: null, done: (v) => (t.helpers.includes(v) ? notify("È già nella squadra.", "info", 2500) : save({ on: true, helpers: [...t.helpers, v] })) });
    else if (act[0] === "x") { const helpers = t.helpers.filter((_, i) => i !== n); save({ helpers, on: t.on && !!helpers.length }); }
    else if (act[0] === "h") Picker.open({ anchor: at, cur: t.helpers[n], done: (v) => save({ helpers: t.helpers.map((h, i) => (i === n ? v : h)).filter((h, i, l) => l.indexOf(h) === i) }) });
  }
  const close = () => { $("teamSheet").hidden = true; };
  function open() {
    if (!$("teamSheet")) {
      document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="teamSheet" hidden><div class="card hub-sheet-card team-card-sheet" role="dialog" aria-modal="true" aria-labelledby="teamTitle"><div class="hub-sheet-head"><div class="hub-sheet-name" id="teamTitle">Squadra</div><button class="btn-mini" id="teamClose">Chiudi</button></div><div id="teamBody"></div></div></div>`);
      $("teamClose").addEventListener("click", close);
      $("teamBody").addEventListener("click", onClick);
      $("teamSheet").addEventListener("click", (e) => { if (e.target === $("teamSheet")) close(); });
      document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !$("teamSheet").hidden && !Picker.isOpen()) close(); });
    }
    render();
    $("teamSheet").hidden = false;
    $("teamClose").focus({ preventScroll: true });
  }

  // ---------------------------------------------------------------- the card in the answer
  /** Who does what, from the step of the leader; null = an old one, only words. */
  const crewOf = (st) => { if (st?.kind !== "agent" || !(st.detail || "").startsWith('{"team"')) return null; try { return JSON.parse(st.detail).team; } catch (_) { return null; } };
  /** The step of a helper: it is told on the card and not among the steps of the leader. */
  function isHelpers(step, steps) {
    const m = /^(.*)-a\d+-/.exec(step.id || "");
    return !!m && !["approval", "question"].includes(step.kind) && !!crewOf(steps.find((s) => s.id === m[1]));
  }
  const secs = (s) => (s < 60 ? `${s} s` : `${Math.floor(s / 60)} min ${s % 60} s`);
  /** What each one is doing: done | error | ask | work | wait. */
  function stateOf(st, h, k, steps) {
    if (h.secs != null) return h.ok ? "done" : "error";
    const mine = steps.filter((s) => (s.id || "").startsWith(`${st.id}-a${k}-`));
    return mine.some((s) => s.kind === "approval" && !s.done) ? "ask" : mine.length || h.on ? "work" : "wait";
  }
  /** "3 al lavoro · 2 in attesa · 1 chiede permesso" */
  function counts(st, steps) {
    const n = {};
    crewOf(st).forEach((h, k) => { const s = stateOf(st, h, k, steps); n[s] = (n[s] || 0) + 1; });
    return [["ask", "chiede permesso", "chiedono permesso"], ["work", "al lavoro", "al lavoro"], ["wait", "in attesa", "in attesa"], ["done", "ha finito", "hanno finito"], ["error", "non è riuscito", "non sono riusciti"]].filter(([s]) => n[s]).map(([s, one, many]) => `${n[s]} ${n[s] === 1 ? one : many}`).join(" · ");
  }
  /** Above the message box, while more than one is at work: where they are, and a tap leads to their card. */
  function strip() {
    const box = $("teamStrip"); if (!box) return;
    const msg = chatHistory.findLast((m) => m.isStreaming), steps = msg?.toolSteps || [], st = steps.findLast((s) => !s.done && (crewOf(s)?.length || 0) > 1);
    box.hidden = !st;
    if (!st) return;
    const text = counts(st, steps);
    box.dataset.ask = /permesso/.test(text) ? "1" : "";
    if (box.lastElementChild.textContent !== text) box.lastElementChild.textContent = text;
  }

  /** `keep(details, key)` opens again what the user had opened: the chat is redrawn at every step. */
  function card(st, steps, keep) {
    const crew = crewOf(st), box = document.createElement("div");
    box.className = `team-card${st.done ? " done" : ""}`;
    box.innerHTML = `<div class="team-head">${icon('<circle cx="12" cy="6" r="3"/><circle cx="5" cy="18" r="3"/><circle cx="19" cy="18" r="3"/><path d="M12 9v3M12 12H5v3M12 12h7v3"/>')}<b>${st.done ? (crew.length > 1 ? `${crew.length} aiutanti hanno finito` : "L'aiutante ha finito") : crew.length > 1 ? `${crew.length} aiutanti` : "Un aiutante al lavoro"}</b>${!st.done && crew.length > 1 ? `<small>${escapeHtml(counts(st, steps))}</small>` : ""}</div>`;
    crew.forEach((h, k) => {
      const mine = mergeRetries(steps.filter((s) => (s.id || "").startsWith(`${st.id}-a${k}-`)).map((s) => ({ ...s }))), last = mine[mine.length - 1];
      const words = (s) => String(s.label || "").replace(/^↳ \[[^\]]*\]\s*/, "");
      const over = h.secs != null, state = stateOf(st, h, k, steps), asks = state === "ask";
      const now = over ? (h.ok ? [secs(h.secs), h.files?.length ? h.files.slice(0, 3).join(", ") + (h.files.length > 3 ? ` e altri ${h.files.length - 3}` : "") : "", h.left?.length ? (h.left.length === 1 ? "1 file da unire a mano" : `${h.left.length} file da unire a mano`) : ""].filter(Boolean).join(" · ") : "non è riuscito") : asks ? "chiede permesso" : last ? words(last) : h.on ? "al lavoro" : "aspetta il suo turno";
      const row = document.createElement("details");
      row.className = "team-line";
      row.dataset.state = state;
      keep(row, `team:${st.id}:${k}`);
      row.innerHTML = `<summary><i class="lc-mark" aria-hidden="true"></i><span class="team-who"><b data-no-i18n>${escapeHtml(h.role)}</b>${h.by ? `<em data-no-i18n>${escapeHtml(h.by)}</em>` : ""}</span><small class="team-now">${escapeHtml(now)}</small></summary><div class="team-more"><p class="team-task" data-no-i18n>${escapeHtml(h.task || "")}</p>${mine.length ? `<ol>${mine.slice(-14).map((s) => `<li class="${s.done ? "" : "now"}"><span>${escapeHtml(words(s))}</span>${timesHtml(s)}</li>`).join("")}</ol>` : ""}${h.report ? `<div class="team-report" data-no-i18n>${escapeHtml(h.report)}</div>` : ""}</div>`;
      box.append(row);
    });
    return box;
  }
  document.addEventListener("click", (e) => { if (e.target.closest?.("#teamStrip")) [...document.querySelectorAll(".team-card")].at(-1)?.scrollIntoView({ block: "center", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" }); });
  return { strip, tile, open, render, crewOf, isHelpers, card, known, state };
})();
window.Team = Team;
