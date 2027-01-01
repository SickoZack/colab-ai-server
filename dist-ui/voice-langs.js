// The languages to talk in: each one is downloaded when it is wanted and taken away when it is not. The one chosen is for the
// dictation and for talking with the agent, on every device; the files are of each device.
const VoiceLangs = (() => {
  const el = (id) => document.getElementById(id);
  const T = (s) => (window.I18N ? I18N.t(s) : s);
  const NAMES = { it: "Italiano", en: "English", es: "Español", fr: "Français", de: "Deutsch", pt: "Português", ru: "Русский", uk: "Українська", zh: "中文", ja: "日本語" };
  const BIN = '<svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 13h10l1-13M9 7V4h6v3"/></svg>';
  let list = [], now = null, line = Promise.resolve(); // now = { lang, pct } while it downloads
  const waiting = new Set();

  const chosen = () => localStorage.getItem("voiceLang") || "";
  const name = () => NAMES[Voice.lang()] || Voice.lang();
  const isOpen = () => el("vlSheet")?.hidden === false;

  /** How a language is, in a few words. */
  function state(x) {
    if (now?.lang === x.lang) return T("Scarico… {0}%").replace("{0}", now.pct);
    if (waiting.has(x.lang)) return T("In attesa…");
    if (x.sizeMb) return T(x.ears ? "Manca la voce: {0} MB" : "Da scaricare: {0} MB").replace("{0}", x.sizeMb);
    return T(x.engine === "none" ? "Pronta, solo per dettare" : "Pronta");
  }
  function row(id, title, text, on, side = "") {
    return `<div class="ad-row vl-row${on ? " on" : ""}"><button type="button" class="ad-main" role="radio" aria-checked="${on}" data-pick="${id}"><b${id ? " data-no-i18n" : ""}>${title}</b><small data-no-i18n>${escapeHtml(text)}</small></button>${side}</div>`;
  }
  function render() {
    if (!isOpen()) return;
    const app = window.I18N?.lang || "it", mine = chosen(), box = el("vlList"), at = document.activeElement?.closest?.("#vlList") && document.activeElement.dataset;
    box.innerHTML = row("", "Come l'app", NAMES[app] || app, !mine) + list.map((x) => {
      const busy = now?.lang === x.lang || waiting.has(x.lang);
      const side = busy ? "" : x.sizeMb ? `<button type="button" class="btn-chip" data-get="${x.lang}">Scarica</button>` : "";
      // what came only for the dictation can be taken away too, from the language one speaks
      const bin = !busy && x.removable && (!x.sizeMb || x.lang === Voice.lang()) ? `<button type="button" class="icon-btn" data-drop="${x.lang}" aria-label="${escapeHtml(`${T("Togli")} ${NAMES[x.lang]}`)}" data-no-i18n>${BIN}</button>` : "";
      return row(x.lang, NAMES[x.lang], state(x), mine === x.lang, side + bin);
    }).join("");
    const key = at && ["pick", "get", "drop"].find((k) => at[k] != null);
    if (key) (box.querySelector(`[data-${key}="${at[key]}"]`) || box.querySelector(`[data-pick="${at[key]}"]`))?.focus({ preventScroll: true });
  }
  /** Only the words of the one that is coming: the rest stays still. */
  function progress(pct) {
    pct = Math.min(99, pct); // the whole is said by «Pronta»
    if (!now || pct <= now.pct) return;
    now.pct = pct;
    const s = el("vlList")?.querySelector(`[data-pick="${now.lang}"] small`), x = list.find((y) => y.lang === now.lang);
    if (s && x) s.textContent = state(x);
  }
  async function look() {
    try { list = await invoke("voice_langs"); } catch (e) { notify(errText(e), "warn"); }
    render();
  }

  function get(lang) {
    if (now?.lang === lang || waiting.has(lang)) return line;
    waiting.add(lang);
    render();
    line = line.then(async () => {
      waiting.delete(lang);
      await look(); // the one before may have brought a part of this
      const x = list.find((y) => y.lang === lang);
      now = { lang, pct: 0, ears: x?.earsMb || 0, all: x?.sizeMb || 1 };
      render();
      try {
        await invoke("asr_prepare", { lang, load: false });
        now.heard = true;
        await invoke("tts_prepare", { lang });
      } catch (e) { notify(errText(e), "warn", 6000); }
      now = null;
      await look();
    });
    return line;
  }
  async function drop(lang) {
    const x = list.find((y) => y.lang === lang), also = (x?.with || []).map((l) => NAMES[l]).join(", ");
    const ask = T("Togliere {0} da questo dispositivo? Puoi riscaricarla quando vuoi.").replace("{0}", NAMES[lang]) + (also ? `\n${T("Usano lo stesso file, e si tolgono anche: {0}.").replace("{0}", also)}` : "");
    if (!(await askConfirm(ask, T("Togli")))) return;
    if (Talk.on()) Talk.close();
    if (Voice.active()) await Voice.stop(true);
    try { list = await invoke("voice_lang_remove", { lang }); } catch (e) { notify(errText(e), "warn"); }
    look();
  }
  function pick(lang) {
    if (lang === chosen()) return;
    if (Talk.on()) Talk.close(); // it was listening in another one
    SoundFX.click();
    setChoice("voiceLang", lang);
    window.Settings?.sync();
    render();
  }

  const onPhone = () => !!window.AndroidPowerBridge?.ttsVoices;
  function note() {
    const phone = onPhone(), windows = !phone && navigator.userAgent.includes("Windows");
    el("vlNote").textContent = T(phone ? "A parlare è la voce del telefono: qui si scarica quello che serve per capirti." : windows ? "A parlare è la voce di Windows: se una lingua manca, aggiungila nelle impostazioni vocali di Windows." : "Tocca la lingua che parli. Quelle scaricate funzionano anche senza internet.");
  }
  function open() {
    note();
    el("vlPhone").hidden = !onPhone();
    el("vlSheet").hidden = false;
    render();
    return look();
  }
  const close = () => { el("vlSheet").hidden = true; };

  document.addEventListener("DOMContentLoaded", () => {
    document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="vlSheet" hidden><div class="card hub-sheet-card ad-card" role="dialog" aria-modal="true" aria-labelledby="vlTitle">
      <div class="hub-sheet-head"><div class="hub-sheet-name" id="vlTitle">Lingue della voce</div><button type="button" class="btn-mini" id="vlClose">Chiudi</button></div>
      <p class="ad-note" id="vlNote" data-no-i18n></p>
      <div class="ad-body" id="vlList" role="radiogroup" aria-labelledby="vlTitle"></div>
      <button type="button" class="btn-chip vl-phone" id="vlPhone" hidden>Voci del telefono</button></div></div>`);
    el("vlClose").addEventListener("click", close);
    el("vlPhone").addEventListener("click", () => window.AndroidPowerBridge.ttsVoices());
    el("vlSheet").addEventListener("click", (e) => {
      if (e.target === el("vlSheet")) return close();
      const d = e.target.closest("button")?.dataset;
      if (d?.pick != null) pick(d.pick); else if (d?.get) get(d.get); else if (d?.drop) drop(d.drop);
    });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && isOpen() && !document.querySelector(".confirm-back")) { e.preventDefault(); e.stopImmediatePropagation(); close(); } }, true); // the settings under it stay
    // the ears come first, then the voice: one percentage for the two, by their weight
    listen("asr-progress", (ev) => { if (now && !now.heard && now.ears) progress(Math.floor((ev.payload?.percent ?? 0) * now.ears / now.all)); });
    listen("tts-progress", (ev) => { if (now?.heard) progress(Math.floor((now.ears * 100 + ev.payload * (now.all - now.ears)) / now.all)); });
    addEventListener("langchange", () => { note(); render(); });
  });
  return { open, look, name };
})();
window.VoiceLangs = VoiceLangs;
