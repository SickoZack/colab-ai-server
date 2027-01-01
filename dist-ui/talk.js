// Talking with the agent: one speaks, it answers aloud, and whoever speaks over it stops it. The ears are the ones of the dictation
// (voice.js), the voice is the one of the system or, on Linux, Piper (tts.rs). A yes to a permission is never taken by voice: who
// talks near the microphone, or the answer itself, could give it.
const Talk = (() => {
  const T = (s) => (window.I18N ? I18N.t(s) : s);
  const lang = () => Voice.lang();
  // what the app itself says aloud, in the languages the app is not written in
  const ALSO = {
    "Il codice è sullo schermo.": { fr: "Le code est à l'écran.", de: "Der Code steht auf dem Bildschirm.", pt: "O código está na tela.", uk: "Код на екрані." },
    "Mi serve un permesso: rispondi dallo schermo.": { fr: "J'ai besoin d'une autorisation : répondez à l'écran.", de: "Ich brauche eine Erlaubnis: Antworte auf dem Bildschirm.", pt: "Preciso de uma permissão: responda na tela.", uk: "Мені потрібен дозвіл: дайте відповідь на екрані." },
    "Qualcosa è andato storto: guarda lo schermo.": { fr: "Quelque chose s'est mal passé : regardez l'écran.", de: "Etwas ist schiefgelaufen: Schau auf den Bildschirm.", pt: "Algo deu errado: olhe a tela.", uk: "Щось пішло не так: подивіться на екран." },
  };
  /** A sentence of the app in the language that is spoken, that may not be the one on the screen. */
  const aloud = (s) => { const l = lang(); return l === "it" ? s : ALSO[s]?.[l] || window.I18N_DATA?.[l]?.[window.I18N_KEYS.indexOf(s)] || T(s); };
  const LOCALE = { it: "it-IT", en: "en-US", es: "es-ES", ru: "ru-RU", zh: "zh-CN", ja: "ja-JP", fr: "fr-FR", de: "de-DE", pt: "pt-BR", uk: "uk-UA" };
  const ICON = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 4H4a1 1 0 0 0-1 1v11a1 1 0 0 0 1 1h4v4l5-4h7a1 1 0 0 0 1-1V5a1 1 0 0 0-1-1z"/><path d="M8.5 9.5v2M12 8v5M15.5 9.5v2"/></svg>';

  let state = "off"; // off | opening | listen | think | speak
  let chat = "", engine = "", run = 0, draft = "";

  // ---------------------------------------------------------------- from what is written to what is said
  /** A piece of an answer without what is only for the eyes. */
  function plain(t) {
    return t.replace(/!\[[^\]]*\]\([^)]*\)/g, " ").replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/https?:\/\/([^\s/)]+)[^\s)]*/g, "$1")
      .replace(/<[^>\n]{1,80}>/g, " ").replace(/^\s*\|?[\s:|-]{5,}\|?\s*$/gm, " ").replace(/^\s{0,3}(#{1,6}|>|[-*+]|\d+[.)])\s+/gm, "").replace(/\|/g, ", ")
      .replace(/[*_`~#]+/g, "").replace(/\p{Extended_Pictographic}|\uFE0F|\u200D/gu, "").replace(/\s+/g, " ").replace(/(\s*,){2,}/g, ",").replace(/^[\s,]+|[\s,]+$/g, "");
  }
  /** Cuts a text that is still being written into sentences. Code is not read: it is told once that it is on the screen. */
  function cutter() {
    let all = "", at = 0, code = false, told = false;
    const sentence = (end) => {
      const out = [], fence = /(^|\n)[ \t]*(```|~~~)[^\n]*(\n|$)/g;
      for (;;) {
        fence.lastIndex = Math.max(0, at - 1);
        const f = fence.exec(all), closed = f && (f[3] === "\n" || end);
        if (code) { if (!closed) { if (end) at = all.length; break; } at = f.index + f[0].length; code = false; continue; }
        const stop = f ? f.index + f[1].length : all.length, piece = all.slice(at, stop);
        // a sentence ends with its sign and a space after it, a paragraph, or a sign of Chinese and Japanese
        const re = /[.!?…]+["»”)]*(?=\s)|[。！？]|\n\s*\n|\n(?=\s*([-*+]|\d+[.)])\s)|:\s*\n/g;
        let from = 0, m;
        while ((m = re.exec(piece))) { const e = m.index + m[0].length; if (e - from < 14 && !/\n|[。！？]/.test(m[0])) continue; if (/\b(\d+|[A-Za-z]|es|ecc|etc|sig|dott|art|pag|n|e\.g|i\.e|Mr|Mrs|Dr|vs)\.$/.test(piece.slice(from, e).trimEnd()) && !/\n/.test(m[0])) continue; out.push(piece.slice(from, e)); from = e; }
        at += from;
        if (f) { if (piece.slice(from).trim()) out.push(piece.slice(from)); at = stop; if (!closed) break; at = f.index + f[0].length; code = true; if (!told) { told = true; out.push(aloud("Il codice è sullo schermo.")); } continue; }
        if (end) { if (piece.slice(from).trim()) out.push(piece.slice(from)); at = all.length; }
        break;
      }
      return out.map(plain).filter((s) => /[\p{L}\p{N}]/u.test(s));
    };
    return {
      add: (t) => { all += t; return sentence(false); },
      /** The text has been written again: what was said stays said. */
      set: (t) => { if (!t.startsWith(all.slice(0, at))) at = Math.min(at, t.length); all = t; return sentence(false); },
      end: () => { const l = sentence(true); all = ""; at = 0; code = false; return l; },
    };
  }

  // ---------------------------------------------------------------- the voice
  const queue = []; // { text, sound }
  let speaking = null, ctx = null, over = true; // over = nothing more is coming from the answer
  const said = []; // the last words that came out of here: the microphone hears them too
  const waits = new Map(); // on a phone: what waits for the end of a sentence
  window.onSpoken = (id, ok) => { waits.get(id)?.(ok); waits.delete(id); };

  function makeSound(text) {
    if (engine !== "piper") return null;
    const p = invoke("tts_speak", { text, lang: lang() }).then((b64) => ctx.decodeAudioData(Uint8Array.from(atob(b64), (c) => c.charCodeAt(0)).buffer));
    p.catch(() => {});
    return p;
  }
  /** Says one sentence; its end comes also when it is stopped. */
  async function utter(item) {
    if (engine === "piper") {
      const buf = await (item.sound ||= makeSound(item.text));
      if (item.dead) return;
      await new Promise((done) => { const n = ctx.createBufferSource(); n.buffer = buf; n.connect(ctx.destination); n.onended = done; item.stop = () => { try { n.stop(); } catch (_) {} done(); }; n.start(); });
    } else if (window.AndroidPowerBridge?.ttsSpeak) {
      await new Promise((done) => {
        const id = `t${Date.now()}${Math.random().toString(36).slice(2, 6)}`;
        waits.set(id, done); item.stop = () => { waits.delete(id); window.AndroidPowerBridge.ttsStop(); done(); };
        if (window.AndroidPowerBridge.ttsSpeak(id, item.text, LOCALE[lang()] || lang()) !== "ok") { waits.delete(id); done(); throw new Error("tts"); }
      });
    } else {
      await new Promise((done) => {
        const u = new SpeechSynthesisUtterance(item.text), l = LOCALE[lang()] || lang(), all = speechSynthesis.getVoices();
        u.lang = l; u.voice = all.find((v) => v.lang.replace("_", "-") === l && v.localService) || all.find((v) => v.lang.toLowerCase().startsWith(lang())) || null;
        u.onend = u.onerror = done; item.stop = () => { speechSynthesis.cancel(); done(); };
        speechSynthesis.speak(u);
      });
    }
  }
  const words = (t) => { const l = t.toLowerCase().normalize("NFKD").replace(/\p{M}/gu, ""); return /[\u3040-\u30ff\u4e00-\u9fff]/.test(l) ? [...l].filter((c) => /\p{L}/u.test(c)) : l.match(/[\p{L}\p{N}]+/gu) || []; };
  async function play() {
    if (speaking) return;
    const mine = run;
    while (queue.length && mine === run) {
      const item = (speaking = queue.shift());
      if (queue[0]) queue[0].sound ||= makeSound(queue[0].text); // the next one is made while this one is said
      said.push(...words(item.text)); if (said.length > 160) said.splice(0, said.length - 160);
      set("speak");
      try { await utter(item); } catch (e) { if (mine === run) { close(); notify(T("La voce non riesce a parlare: la risposta è sullo schermo."), "warn", 5000); } return; }
      speaking = null;
    }
    if (mine !== run) return;
    speaking = null;
    if (over) hear(); else set("think");
  }
  function speak(list) { for (const text of list) queue.push({ text, sound: null }); if (queue.length) play(); }
  /** Silence, at once. */
  function hush() {
    run++;
    for (const q of queue.splice(0)) q.dead = true;
    if (speaking) { speaking.dead = true; speaking.stop?.(); speaking = null; }
  }

  // ---------------------------------------------------------------- the answer, while it is written
  let text = cutter(), answer = "";
  const steps = new Set();
  function onDelta(d) {
    if (state === "off" || state === "opening") return;
    chat ||= currentChatId; // a new chat has its name from the first message
    if (currentChatId !== chat || !chatHistory.some((m) => m.id === d.messageId)) return;
    if (answer !== d.messageId) { answer = d.messageId; text = cutter(); steps.clear(); }
    over = false;
    if (d.replaceContent != null) speak(d.replaceContent === "" ? text.end() : text.set(d.replaceContent));
    else if (d.contentDelta) speak(text.add(d.contentDelta));
    const s = d.toolStep;
    if (s && s.kind !== "user" && !steps.has(s.id) && s.id) {
      steps.add(s.id);
      speak(text.end());
      if (s.kind === "approval" && !s.done) speak([aloud("Mi serve un permesso: rispondi dallo schermo.")]);
      if (s.kind === "question" && !s.done) { speak([plain(s.label), ...askOf(s).options.map(plain)].filter(Boolean)); over = true; }
      if (state === "think") paint(s.label);
    }
    if (d.done) {
      speak(text.end());
      if (d.error) speak([aloud("Qualcosa è andato storto: guarda lo schermo.")]);
      over = true;
      if (!speaking && !queue.length) hear();
    }
  }

  // ---------------------------------------------------------------- the ears
  const STOP = new Set(["stop", "fermati", "ferma", "basta", "zitto", "silenzio", "aspetta", "wait", "quiet", "para", "espera", "silencio", "arrete", "arrête", "attends", "silence", "halt", "stopp", "warte", "ruhe", "pare", "espere", "стій", "чекай", "досить", "стоп", "хватит", "подожди", "停", "停止", "等", "やめて", "止めて", "待って", "ストップ"]);
  let quiet = 0, heardLast = "", over_ = false; // over_ = they spoke over the agent: its words can be at the beginning
  /** What one says over the voice of the agent, without the voice itself that comes back from the speakers. */
  function mine(list) { const s = new Set(said); return list.filter((w) => !s.has(w)); }
  const onlyStop = (t) => { const w = words(t), whole = t.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ""); return STOP.has(whole) || (w.length > 0 && w.length <= 3 && w.every((x) => STOP.has(x))); };
  function onHeard(r) {
    const t = (r.text || "").trim();
    clearTimeout(quiet);
    if (!t) return;
    if (state === "speak") {
      const w = words(t), own = mine(w);
      // one word can be a mistake of the ears; a word that stops is enough by itself, if the agent has not just said it
      if (!(own.length >= 2 && own.length * 2 >= w.length) && !own.some((x) => STOP.has(x))) { if (r.ended) Voice.again(); return; }
      hush();
      over_ = true;
      set("listen");
    }
    if (state !== "listen" && state !== "think") return;
    paint(t, true);
    heardLast = t;
    if (r.ended) send(t); else quiet = setTimeout(() => { if (heardLast === t) send(t); }, 2200);
  }
  async function send(t) {
    clearTimeout(quiet);
    heardLast = "";
    const me = run, cut = over_;
    over_ = false;
    set("think");
    t = ((await Voice.take()) || t).trim();
    if (me !== run || state !== "think" || !t) return;
    if (cut) { const l = t.split(/(?<=[.!?…])\s+/), i = l.findIndex((x) => mine(words(x)).length); if (i > 0) t = l.slice(i).join(" "); }
    if (onlyStop(t)) { if (answering()) { await stopChat(); } over = true; hear(); return; }
    const box = $("chatInput");
    draft ||= box.value.trim() ? box.value : "";
    box.value = t;
    over = false;
    await sendChat();
    if (draft && !box.value) { box.value = draft; draft = ""; box.dispatchEvent(new Event("input", { bubbles: true })); }
    if (!answering() && state === "think" && !speaking && !queue.length) hear(); // it did not leave: the page has said why
  }
  function hear() { said.length = 0; over_ = false; Voice.again(); set("listen"); }

  // ---------------------------------------------------------------- on the screen
  const SAYS = { opening: "Preparo la voce…", listen: "Ti ascolto", think: "Ci lavoro…", speak: "Parlo: tocca per fermarmi" };
  function set(s) {
    if (state === "off") return;
    if (state !== s) { state = s; paint(); }
    updateSendButton();
  }
  function paint(more = "", theirs = false) {
    const bar = $("talkBar");
    bar.hidden = state === "off";
    bar.dataset.state = state;
    const t = $("talkText");
    t.toggleAttribute("data-no-i18n", theirs);
    t.textContent = more || T(SAYS[state] || "");
    // of a long sentence the last words are the ones to look at
    for (let w = more.split(" "); theirs && w.length > 4 && t.scrollHeight > t.clientHeight + 2; ) { w = w.slice(3); t.textContent = `…${w.join(" ")}`; }
  }
  async function open() {
    if (state !== "off") return close();
    if (window.Voice?.active()) await Voice.stop(true); else Voice.abort();
    state = "opening"; chat = currentChatId; run++; over = true; draft = "";
    const me = run;
    try {
      const [ears, voice] = await Promise.all([invoke("asr_status", { lang: lang() }), invoke("tts_status", { lang: lang() })]);
      engine = voice.engine;
      if (engine === "none") throw T("Su questo computer non ho ancora una voce per questa lingua.");
      if (engine === "system" && !window.AndroidPowerBridge?.ttsSpeak && !window.speechSynthesis) throw T("Questo sistema non ha una voce.");
      const mb = (ears.ready ? 0 : ears.sizeMb) + (voice.ready ? 0 : voice.sizeMb);
      if (mb && !(await askConfirm(T("Per parlare con l'agente scarico {0} MB, una volta sola: poi funziona tutto sul tuo dispositivo.").replace("{0}", mb), T("Scarica"), false))) { if (me === run) state = "off"; return; }
      if (me !== run) return;
      // only what starts from a touch may make a sound
      if (engine === "piper") { ctx ||= new (window.AudioContext || window.webkitAudioContext)(); ctx.resume?.(); }
      paint();
      updateSendButton();
      if (!voice.ready) await invoke("tts_prepare", { lang: lang() });
      if (me !== run || state !== "opening") return;
      const on = await Voice.listen(onHeard);
      if (me !== run) return; // closed meanwhile, and maybe opened again: the microphone is not of this one
      if (!on) return close();
      SoundFX?.click?.();
      set("listen");
    } catch (e) { if (me !== run) return; close(); notify(errText(e), "warn", 6000); }
  }
  function close() {
    if (state === "off") return;
    clearTimeout(quiet);
    hush();
    state = "off"; answer = "";
    Voice.hang();
    ctx?.suspend?.(); // the loudspeaker is given back to the system
    paint();
    updateSendButton();
  }
  function tap() { if (state === "speak") { hush(); hear(); } }

  document.addEventListener("DOMContentLoaded", () => {
    $("talkBar").addEventListener("click", (e) => { if (e.target.closest("#talkClose")) { SoundFX.click(); close(); } else tap(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && state !== "off" && !document.querySelector(".confirm-back")) close(); });
    document.querySelector(".bottom-nav")?.addEventListener("click", (e) => { if (e.target.closest?.(".nav-btn")) close(); }, true);
    document.addEventListener("visibilitychange", () => { if (document.hidden) close(); }); // the microphone is not left open where nobody sees it
    listen("tts-progress", (ev) => { if (state === "opening") paint(`${T(SAYS.opening)} ${ev.payload}%`, true); });
    listen("asr-progress", (ev) => { if (state === "opening") paint(`${T(SAYS.opening)} ${ev.payload?.percent ?? 0}%`, true); });
  });
  return {
    open, close, onDelta, ICON, on: () => state !== "off", state: () => state,
    test: { cutter, plain, aloud, onHeard, onlyStop, said, queue },
  };
})();
window.Talk = Talk;
