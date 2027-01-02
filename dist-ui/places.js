// The devices of the user, drawn: the switch over the list of the chats, the choice of where a chat works, and the tab behind
// the message box that says so when it is not here. Who they are is in chat-folders.js, what travels is in chat-remote.js.
const Places = (() => {
  const el = (id) => document.getElementById(id);
  const PATH = {
    phone: '<rect x="7" y="2.75" width="10" height="18.5" rx="2.75"/><path d="M11 18.25h2"/>',
    pc: '<rect x="3" y="4" width="18" height="12.5" rx="2.75"/><path d="M8.5 20h7M12 16.5V20"/>',
    all: '<rect x="2.75" y="4" width="14.5" height="10.5" rx="2.5"/><path d="M6.5 18h4"/><rect x="14.25" y="9.5" width="7" height="11.5" rx="2.25"/>',
    folder: '<path d="M3 7.5a2.5 2.5 0 0 1 2.5-2.5h3.1c.66 0 1.3.26 1.77.73L11.6 7h6.9A2.5 2.5 0 0 1 21 9.5v7a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 16.5z"/>',
    next: '<path d="M9.5 6.5L15 12l-5.5 5.5"/>', back: '<path d="M14.5 6.5L9 12l5.5 5.5"/>', both: '<path d="M8 10l4-4 4 4M8 14l4 4 4-4"/>',
  };
  const glyph = (name, n = 20) => `<svg class="ic" width="${n}" height="${n}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${PATH[name]}</svg>`;
  const kindOf = (d) => (d?.os === "android" ? "phone" : "pc");
  const still = () => document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches;

  /** A line with its tile: a device, all of them, the folder. */
  function row({ icon, name, own = false, sub = "", on = false, live = false, attr = "", end = "" }) {
    return `<button type="button" class="pl-row${on ? " on" : ""}" ${attr}><span class="pl-tile">${glyph(icon)}${live ? `<i class="pl-live"></i>` : ""}</span><span class="pl-words"><b${own ? "" : " data-no-i18n"}>${escapeHtml(name)}</b>${sub ? `<small>${sub}</small>` : ""}</span>${end ? glyph(end, 18) : on ? `<i class="pl-mark"></i>` : ""}</button>`;
  }
  const ago = (t) => {
    const s = Math.max(0, Date.now() - t) / 1000, f = new Intl.RelativeTimeFormat(I18N.locale, { numeric: "auto", style: "short" });
    return s < 3600 ? f.format(-Math.max(1, Math.round(s / 60)), "minute") : s < 86400 ? f.format(-Math.round(s / 3600), "hour") : f.format(-Math.round(s / 86400), "day");
  };

  // ---------------------------------------------------------------- the switch over the list of the chats
  let shelf = null; // { list, on, pick }
  /** `list`: [{ id, name, note, os, chats, last, live }], the first is this device; `on`: the one shown, "" = all. */
  function shelves(list, on, pick) {
    const box = el("chatShelves");
    if (!box) return;
    box.hidden = list.length < 2;
    shelf = { list, on, pick };
    if (box.hidden) { if (box.innerHTML) box.innerHTML = ""; return; }
    const d = list.find((x) => x.id === on);
    const html = row({ icon: d ? kindOf(d) : "all", name: d ? d.name : "Tutti i dispositivi", own: !d, live: d?.live, sub: d ? subOf(d) : `<span>${list.length} dispositivi</span>`, attr: `id="plSwitch" aria-haspopup="listbox" aria-expanded="${open}"`, end: "both" });
    if (box.dataset.html === html) return;
    const old = box.querySelector(".pl-words");
    box.innerHTML = box.dataset.html = html;
    const now = box.querySelector(".pl-words");
    if (old && old.textContent !== now.textContent && !still()) for (const x of [now, box.querySelector(".pl-tile .ic")]) x.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }], { duration: 260, easing: "cubic-bezier(.05, .7, .1, 1)" });
  }
  const subOf = (d) => [d.note ? `<span>${d.note}</span>` : "", d.live ? "<span>al lavoro</span>" : `<span>${d.chats} chat</span>`, !d.note && d.last && !d.live ? `<span data-no-i18n>${escapeHtml(ago(d.last))}</span>` : ""].filter(Boolean).join('<i class="pl-dot"></i>');
  let open = false;
  function openShelf() {
    if (open || !shelf) return;
    open = true;
    const layer = el("plLayer"), pop = el("plPop"), from = el("plSwitch"), r = from.getBoundingClientRect();
    pop.innerHTML = [...shelf.list.map((d) => row({ icon: kindOf(d), name: d.name, sub: subOf(d), on: d.id === shelf.on, live: d.live, attr: `role="option" aria-selected="${d.id === shelf.on}" data-id="${escapeHtml(d.id)}"` })),
      row({ icon: "all", name: "Tutti i dispositivi", own: true, on: !shelf.on, attr: `role="option" aria-selected="${!shelf.on}" data-id=""` })].join("");
    layer.hidden = false;
    layer.classList.remove("closing");
    Object.assign(pop.style, { left: `${r.left}px`, top: `${r.bottom + 8}px`, width: `${r.width}px`, maxHeight: `${Math.max(180, innerHeight - r.bottom - 24)}px` });
    from.setAttribute("aria-expanded", "true");
    window.Drop && Drop.open(pop, from);
    (pop.querySelector(".on") || pop.firstElementChild).focus({ preventScroll: true });
  }
  function closeShelf(back) {
    if (!open) return;
    open = false;
    const layer = el("plLayer");
    el("plSwitch")?.setAttribute("aria-expanded", "false");
    layer.classList.add("closing");
    setTimeout(() => { if (!open) { layer.hidden = true; layer.classList.remove("closing"); } }, still() ? 0 : 140);
    if (back) el("plSwitch")?.focus({ preventScroll: true });
  }
  /** Up and down inside a list of lines. */
  function arrows(e, box) {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const l = [...box.querySelectorAll(".pl-row")], i = l.indexOf(document.activeElement);
    e.preventDefault();
    l[(i + (e.key === "ArrowDown" ? 1 : l.length - 1)) % l.length]?.focus();
  }

  // ---------------------------------------------------------------- the tab behind the message box
  const SAY = { there: ["lavora lì", "Lavora qui"], pass: ["passo il lavoro"], silent: ["non risponde", "Falla qui", "Riprova"], work: ["al lavoro"], wait: ["in coda"], ask: ["chiede permesso"], question: ["ha una domanda"] };
  let gone = 0;
  /** `state`: one of SAY, "" = the chat is of this device and nothing is said. */
  function bar(state, d) {
    const b = el("placeBar");
    if (!b) return;
    const was = b.hidden || b.classList.contains("off") ? "" : b.dataset.state;
    if (!state) {
      if (!was) return;
      b.classList.add("off");
      b.dataset.state = "";
      clearTimeout(gone);
      // it goes back behind the box, and what is over it comes down with it
      const h = b.offsetHeight, end = () => { b.hidden = true; b.classList.remove("off"); };
      if (still()) return end();
      b.firstElementChild.animate([{ transform: "none" }, { transform: "translateY(100%)" }], { duration: 200, easing: "cubic-bezier(.3, 0, .8, .15)", fill: "forwards" }).finished.then((a) => { if (b.classList.contains("off")) { end(); glide(-h); } a.cancel(); }).catch(() => {});
      return;
    }
    const tall = was ? b.offsetHeight : 0;
    const key = `${state}|${d.id}|${d.name}|${I18N.lang}`;
    if (b.dataset.key === key && was) return;
    b.classList.remove("off");
    const [words, act, more] = SAY[state], first = !was;
    b.hidden = false;
    b.dataset.key = key;
    b.dataset.state = state;
    const name = b.querySelector("b"), small = b.querySelector("small"), button = b.querySelector(".pb-act:not(.pb-again)"), again = b.querySelector(".pb-again");
    b.querySelector(".pb-there").innerHTML = glyph(kindOf(d), 20);
    b.querySelector(".pb-here").innerHTML = glyph(window.AndroidFileBridge ? "phone" : "pc", 20);
    name.textContent = d.name;
    if (small.textContent !== words) { small.textContent = words; if (!first && !still()) small.animate([{ opacity: 0, transform: "translateY(5px)" }, { opacity: 1, transform: "none" }], { duration: 220, easing: "cubic-bezier(.05, .7, .1, 1)" }); }
    b.querySelector(".pb-words").disabled = state !== "there"; // at work, its place is not changed
    button.hidden = !act;
    if (act) button.textContent = act;
    again.hidden = !more;
    if (more) again.textContent = more;
    if (first && !still()) {
      b.firstElementChild.getAnimations().forEach((a) => a.cancel());
      b.firstElementChild.animate([{ transform: "translateY(100%)" }, { transform: "none" }], { duration: 340, easing: "cubic-bezier(.05, .7, .1, 1)" });
      glide(b.offsetHeight);
    } else if (!first) glide(b.offsetHeight - tall); // the two buttons take a line more on a phone
  }
  /** The box has just become taller (or shorter) by `h`: what is over it gets there without a jump. */
  function glide(h) {
    if (still() || !h) return;
    const s = el("chatScroll");
    const list = s && s.scrollHeight - s.scrollTop - s.clientHeight < 80 ? el("chatMessages") : null;
    for (const x of [list, el("seatChat")]) x?.animate([{ transform: `translateY(${h}px)` }, { transform: "none" }], { duration: 340, easing: "cubic-bezier(.05, .7, .1, 1)", composite: "add" });
  }

  function wire() {
    document.body.insertAdjacentHTML("beforeend", `<div class="hub-pop-layer over" id="plLayer" hidden><div class="hub-pop pl-pop" id="plPop" role="listbox" aria-label="Chat di quale dispositivo?"></div></div>`);
    el("plLayer").addEventListener("click", (e) => {
      const b = e.target.closest("[data-id]");
      if (!b && e.target !== el("plLayer")) return;
      if (b) { SoundFX.click(); shelf.pick(b.dataset.id); }
      closeShelf(true);
    });
    el("plPop").addEventListener("keydown", (e) => arrows(e, el("plPop")));
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && open) { e.preventDefault(); e.stopPropagation(); closeShelf(true); } }, true);
    window.addEventListener("resize", () => closeShelf());
    document.querySelector(".composer-card")?.insertAdjacentHTML("beforebegin", `<div class="place-bar" id="placeBar" role="status" hidden><div class="pb-in"><span class="pb-way" aria-hidden="true"><span class="pb-here"></span><span class="pb-track"><i></i></span><span class="pb-there"></span><i class="pb-live"></i></span><button type="button" class="pb-words" aria-haspopup="dialog"><b data-no-i18n></b><small></small></button><button type="button" class="pb-act pb-again" hidden></button><button type="button" class="pb-act"></button></div></div>`);
    el("placeBar")?.querySelector(".pb-act:not(.pb-again)").addEventListener("click", () => { SoundFX.click(); workHere(); });
    el("placeBar")?.querySelector(".pb-again").addEventListener("click", () => { SoundFX.click(); askAgain(); });
    el("placeBar")?.querySelector(".pb-words").addEventListener("click", () => ChatStatus.openMenu());
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire); else wire();
  return { glyph, kindOf, row, shelves, openShelf, closeShelf, arrows, bar, isOpen: () => open };
})();
window.Places = Places;
