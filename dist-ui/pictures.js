// The pictures and the films of the gallery wherever they are shown: where they are, and how they look inside an answer of the
// chat. Big and always in view there: not folded away with the steps that made them. A touch opens them (viewer.js).
const Pics = (() => {
  const isFilm = (n) => /\.(mp4|webm|mov)$/i.test(n || "");
  // The files have an address of their own (media/shown.rs), with a word that is another one at every start. Without it
  // (an engine that does not give it) they come as text, as they used to
  let word = "", known = false;
  const ready = invoke("gallery_word").then((w) => { word = w || ""; }, () => {}).then(() => { known = true; });
  const url = (name, small = false) => (word ? window.__TAURI__.core.convertFileSrc(`${word}/${small ? "small/" : ""}${name}`, "gallery") : "");

  // ---------- the files themselves ----------
  const linux = () => /^gallery:/.test(url("x"));
  const films = new Map(); // name → its address, for as long as it can be played
  /** What a <video> plays. WebKit on Linux does not play a film from an address of the app: there it is read whole first. */
  async function film(name) {
    if (films.has(name)) return films.get(name);
    await ready;
    let u = url(name);
    if (!u) u = Studio.mediaUrl(name, await invoke("media_local_read", { name, thumb: false }));
    else if (linux()) {
      const r = await fetch(u);
      if (!r.ok) throw new Error("Video non trovato sul dispositivo.");
      u = URL.createObjectURL(await r.blob());
    }
    films.set(name, u);
    while (films.size > (linux() ? 2 : 6)) { // the oldest that nobody is watching (on Linux they are in memory, whole)
      const old = [...films].find(([n, a]) => n !== name && ![...document.querySelectorAll("video")].some((v) => v.src === a));
      if (!old) break;
      films.delete(old[0]); playing.delete(old[0]); // in a chat it begins again from its first picture
      if (/^blob:/.test(old[1])) URL.revokeObjectURL(old[1]);
    }
    return u;
  }
  /** The whole picture, as an address for an <img>. */
  async function picture(name) {
    await ready;
    return url(name) || Studio.mediaUrl(name, await invoke("media_local_read", { name, thumb: false }));
  }

  // ---------- inside an answer ----------
  const seen = new Set();    // whole pictures already on the screen once: drawn again, they are there at once
  const ratios = new Map();  // name → width / height, when the gallery does not say
  const small = new Map();   // name → address of the small copy
  const away = new Map();    // it cannot be shown: name → "gone" from the gallery, "coming" from another device
  const playing = new Map(); // films started inside the chat: name → address

  /** What was made in this answer, in the order it came. */
  const made = (msg) => [...new Set((msg.toolSteps || []).filter((s) => s.done && (s.kind === "image" || s.kind === "video"))
    .flatMap((s) => [...String(s.detail || "").matchAll(/\[gallery:([^\]]+)\]/g)].map((m) => m[1])))];

  const PLAY = '<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5.5v13l10.5-6.5z"/></svg>';
  function one(name) {
    const it = Studio.entry(name) || {}, r = it.width && it.height ? it.width / it.height : ratios.get(name) || 1, n = escapeHtml(name), isV = isFilm(name);
    if (away.has(name)) {
      const says = away.get(name) === "gone" ? (isV ? "Video eliminato dalla galleria" : "Immagine eliminata dalla galleria") : isV ? "Il video è su un altro dispositivo: arriva con Google Drive" : "L'immagine è su un altro dispositivo: arriva con Google Drive";
      return `<div class="cm-gone"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS[isV ? "video" : "image"]}</svg><span>${says}</span></div>`;
    }
    const attrs = `data-pic="${n}" style="--r:${r.toFixed(4)}"`, cover = small.get(name) || (isV ? "" : url(name, true));
    const low = cover ? `<img class="cm-s" src="${escapeHtml(cover)}" alt="" data-of="${n}">` : "";
    if (isV && playing.has(name)) return `<div class="cm-one cm-film" ${attrs}><video controls playsinline loop autoplay src="${escapeHtml(playing.get(name))}"${cover ? ` poster="${escapeHtml(cover)}"` : ""}></video><button class="cm-big" data-big="${n}" aria-label="A tutto schermo" title="A tutto schermo"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 4H4v5M15 4h5v5M9 20H4v-5M15 20h5v-5"/></svg></button></div>`;
    if (isV) { const s = it.opts?.seconds || it.length; return `<button type="button" class="cm-one cm-film" ${attrs} aria-label="Guarda il video">${low}<span class="cm-play">${PLAY}${s ? `<b data-no-i18n>${String(Math.round(s * 10) / 10).replace(".", ",")} s</b>` : ""}</span></button>`; }
    const whole = url(name);
    // the small copy is there at once; the whole one comes over it when that part of the chat is looked at
    return `<button type="button" class="cm-one" ${attrs} aria-label="Apri l'immagine">${low}${whole ? `<img class="cm-l${seen.has(name) ? " on" : ""}" src="${escapeHtml(whole)}" alt="${escapeHtml(String(it.prompt || "").slice(0, 160))}" data-of="${n}" loading="lazy" decoding="async">` : ""}</button>`;
  }
  /** The part of the answer with what was made: "" when there is nothing. */
  function html(msg) {
    const l = made(msg);
    if (l.length) { need(l); learn(l); }
    return l.length ? `<div class="cm n${Math.min(l.length, 4)}">${l.map(one).join("")}</div>` : "";
  }

  /** Just made, by the agent or on another device: its size and its words are in a list of the gallery that is read again. */
  const looked = new Set();
  function learn(names) {
    const l = names.filter((n) => !looked.has(n) && !Studio.entry(n));
    l.forEach((n) => looked.add(n));
    if (l.length) setTimeout(() => Studio.refreshGallery(), 0);
  }
  /** The small copies that have no address: those of the films, and all of them for an engine that gives none. */
  const asked = new Set();
  function need(names) {
    const l = names.filter((n) => !asked.has(n) && !small.has(n) && !away.has(n) && !(known && word && !isFilm(n)));
    if (!l.length) return;
    l.forEach((n) => asked.add(n));
    ready.then(async () => {
      for (const n of l) {
        if (word && !isFilm(n)) continue;
        try { small.set(n, await Studio.thumbUrl(n)); } catch (_) { await where([n]); }
      }
      redraw(l);
    });
  }
  /** Why it cannot be shown. True = something has changed. */
  async function where(names) {
    const l = await invoke("gallery_where", { names }).catch(() => null) || [];
    let news = false;
    names.forEach((n, i) => {
      const is = l[i] === "gone" || l[i] === "coming" ? l[i] : "";
      if ((away.get(n) || "") === is) return;
      news = true;
      if (is) away.set(n, is); else away.delete(n);
      asked.delete(n);
    });
    return news;
  }
  const missing = (name) => where([name]).then((news) => { if (news) redraw([name]); });
  /** The answers on the screen that show one of these. */
  function redraw(names) {
    const want = new Set(names);
    for (const box of document.querySelectorAll("#chatMessages .cm")) {
      const id = box.closest("[data-msg-id]")?.dataset.msgId, msg = chatHistory.find((m) => m.id === id);
      if (!msg || !made(msg).some((n) => want.has(n))) continue;
      const t = document.createElement("div");
      t.innerHTML = html(msg);
      if (t.firstElementChild) { box.className = t.firstElementChild.className; morphChildren(box, t.firstElementChild); }
    }
    const s = $("chatScroll");
    if (s) chatStickToBottom(s);
  }

  /** How tall a picture can be: a part of the screen, not of the page, that the keyboard of the phone makes shorter. */
  const tall = () => document.documentElement.style.setProperty("--cm-tall", `${Math.round(Math.min(540, Math.max(screen.height, 480) * 0.58))}px`);
  function wire() {
    const list = $("chatMessages");
    if (!list) return;
    tall();
    const shownFirst = new Set();
    window.addEventListener("orientationchange", () => setTimeout(tall, 300));
    list.addEventListener("click", async (e) => {
      const big = e.target.closest(".cm-big"), it = e.target.closest(".cm-one");
      if (!it || (!big && e.target.closest("video"))) return;
      const name = it.dataset.pic;
      SoundFX.click();
      if (isFilm(name) && !big) {
        try { playing.set(name, await film(name)); redraw([name]); } catch (err) { notify(errText(err)); }
        return;
      }
      it.querySelector("video")?.pause();
      // the others of this chat are a swipe away
      Viewer.open([...new Set(chatHistory.flatMap(made))].filter((n) => !away.has(n)), name, it);
    });
    // a load does not go up the page: it is caught on its way down
    list.addEventListener("load", (e) => {
      const name = e.target.dataset?.of;
      if (!name) return;
      const fresh = !seen.has(name) && !shownFirst.has(name) && answering(); // made just now, before one's eyes: it is born from squares
      shownFirst.add(name);
      if (fresh) Details.reveal(e.target);
      if (e.target.classList.contains("cm-l")) { seen.add(name); e.target.classList.add("on"); }
      const box = e.target.closest(".cm-one"), r = e.target.naturalWidth / e.target.naturalHeight, was = parseFloat(box?.style.getPropertyValue("--r"));
      if (box && r && Math.abs(r / was - 1) > 0.02) { ratios.set(name, r); if (!Studio.entry(name)?.width) { box.style.setProperty("--r", r.toFixed(4)); chatStickToBottom($("chatScroll")); } }
    }, true);
    list.addEventListener("error", (e) => { if (e.target.dataset?.of) missing(e.target.dataset.of); }, true);
    // made, deleted or arrived, here or on another device
    window.addEventListener("gallery-changed", async () => {
      const here = [...new Set(chatHistory.flatMap(made))];
      if (!here.length) return;
      for (const n of here) if (!small.has(n)) asked.delete(n);
      await where(here);
      redraw(here);
    });
    ready.then(() => { const l = [...new Set(chatHistory.flatMap(made))]; if (l.length) redraw(l); });
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
  return { isFilm, url, ready, film, picture, made, html };
})();
