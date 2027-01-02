// New versions of the app. It looks for them on GitHub (update.rs), says when there is one, and when the user wants it
// downloads it, checks it and puts it in its own place. The same card is on the first page of the chat and in the Settings;
// a dot on the gear says it from everywhere else.
const Update = window.Update = (() => {
  let st = null, apk = ""; // `apk`: the name that the new version has among the downloads of the phone
  const mb = (n) => `${(n / 1048576).toFixed(n < 10485760 ? 1 : 0).replace(".", ",")} MB`;
  const PAGE = () => st?.page || "https://github.com/SickoZack/prometio/releases/latest";

  /** What the card says now: title, words under it, buttons, how far it is (0–1). null = no card. */
  function says() {
    const f = st?.found, v = f?.version;
    if (!f) return null;
    if (st.stage === "downloading") return [`Scarico la versione ${v}`, `${mb(st.got)} di ${mb(f.size)}`, [["stop", "Ferma"]], f.size > 0 ? Math.min(1, st.got / f.size) : 0];
    if (st.stage === "error") return ["Aggiornamento non riuscito", st.error, [["get", "Riprova"], ["page", "Apri GitHub"]]];
    if (st.stage === "installed") return [`La versione ${v} è pronta`, "Riavvia Prometio per usarla. Una GPU accesa resta accesa.", [["install", "Riavvia"]]];
    if (st.stage === "ready") return [`La versione ${v} è pronta`, { apk: apk ? `È nei Download del telefono: tocca ${apk}. Chat e impostazioni restano.` : "La trovi nei Download del telefono: toccala per aggiornare. Chat e impostazioni restano.", setup: "Prometio si chiude, si aggiorna e si riapre da solo." }[st.way] || "Si apre il programma di installazione del sistema.", [["install", st.way === "apk" ? "Apri i Download" : "Installa"]]];
    if (!f.here) return [`È uscita la versione ${v}`, `Hai la ${st.current}. Questa si scarica da GitHub.`, [["page", "Scarica"]]];
    return [`È uscita la versione ${v}`, `Hai la ${st.current} · ${mb(f.size)} da GitHub`, [["get", "Aggiorna"], ["news", "Novità"]]];
  }
  const ARROW = '<svg class="ic" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V6M6 11l6-6 6 6"/></svg>';
  function paint() {
    const s = says();
    const html = s ? `<div class="up-card" role="status"><span class="up-ic">${ARROW}</span><div class="up-say"><b>${escapeHtml(s[0])}</b><small>${escapeHtml(s[1])}</small></div><div class="up-do">${s[2].map(([d, n], i) => `<button type="button" class="btn-chip${i || d === "stop" ? "" : " accent"}" data-up="${d}">${n}</button>`).join("")}</div>${s[3] != null ? `<div class="up-bar" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(s[3] * 100)}"><i style="transform:scaleX(${s[3].toFixed(4)})"></i></div>` : ""}</div>` : "";
    for (const slot of document.querySelectorAll(".up-slot")) {
      if (slot.said === html) continue;
      slot.said = html;
      const t = document.createElement("div");
      t.innerHTML = html;
      if (slot.firstElementChild && html) morphChildren(slot, t); else slot.replaceChildren(...t.childNodes);
    }
    $("btnMoreMenu")?.classList.toggle("news", !!s);
    window.Settings?.sync();
  }
  const got = (v) => { if (v?.current) { st = v; paint(); } return v; };

  /** Is there something new? By itself now and then (update.rs says how often), or because the user asks. */
  async function check(force = false) {
    const had = st?.found?.version;
    const v = got(await invoke("update_check", { force }).catch((e) => { if (force) notify(errText(e), "warn"); return null; }));
    const now = v?.found?.version;
    if (force && v && !now) notify("Hai già l'ultima versione.", "ok", 3500);
    // said once, to who is somewhere else in the app
    if (now && now !== had && localStorage.getItem("updateTold") !== now) {
      localStorage.setItem("updateTold", now);
      if (![...document.querySelectorAll(".up-card")].some((c) => c.getClientRects().length && !c.closest(".near"))) notify(`È uscita la versione ${now} di Prometio.`, "info", 9000, { label: "Vedi", run: () => Settings.open("info") });
    }
    return v;
  }
  async function get() {
    if (st?.found) got({ ...st, stage: "downloading", got: 0, error: "" });
    const v = got(await invoke("update_download").catch((e) => ({ ...st, stage: "error", error: errText(e) })));
    if (v?.stage === "ready" && v.way === "apk") install();
  }
  async function install() {
    const doing = snap?.chatRuns?.some((r) => r.message) ? "Una risposta è ancora in corso: aggiornando si interrompe." : snap?.isStarting ? "Un modello si sta avviando: aggiornando non lo segui più." : "";
    if (doing && !(await askConfirm(doing, "Aggiorna lo stesso"))) return;
    try {
      const path = await invoke("update_install");
      if (st?.way !== "apk" || !path) return;
      const name = path.split("/").pop(), words = `Tocca ${name} per aggiornare Prometio`;
      const r = String(window.AndroidFileBridge.showUpdate(path, window.I18N ? I18N.t(words) : words));
      if (r === "page") return DO.page(); // an old Android: its browser does it
      if (!r.startsWith("ok:")) throw new Error(r.replace(/^err:/, ""));
      apk = r.slice(3);
      paint();
    } catch (e) { notify(errText(e)); }
  }
  const DO = { get, install, stop: () => invoke("update_stop"), page: () => openExternal(PAGE()), news: () => openExternal(PAGE()) };

  function wire() {
    document.addEventListener("click", (e) => { const b = e.target.closest("[data-up]"); if (b) { SoundFX.click(); DO[b.dataset.up]?.(); } });
    listen("update", (ev) => got(ev.payload));
    invoke("update_state").then((v) => { got(v); if (v && !v.found) window.AndroidFileBridge?.forgetUpdates?.(); }).catch(() => {});
    setTimeout(() => check(), 4000);
    setInterval(() => check(), 3_600_000);
    document.addEventListener("visibilitychange", () => { if (!document.hidden) check(); });
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
  return { paint, check, state: () => st, set: (on) => { if (st) st.on = on; } };
})();
