// The browser of the agent: the globe of the chat, the panel beside it (on Android a view of its own, in MainActivity.kt),
// and the apps tried in it.

// ---------------------------------------------------------------- browser status on the globe button
// "live": the agent used the browser in the last seconds of a running answer (orange, pulsing);
// "idle": a browser is open but nobody is using it now (grey dot); nothing: no browser yet.
// So the browser can stay hidden and the globe still tells whether the agent is browsing.
const BR_HOLD_MS = 7000; // the model thinks between two browser actions: stay "live" across those pauses
let brOpened = false, brShown = false, brLastAct = 0, brLive = null, brTimer = null;
const chatRunning = () => [currentChatId, ...aside.keys()].some((id) => unfinished(id));
/** An answer is running and has already used the browser: the agent may need the page again. */
const agentBrowsing = () => chatRunning() && brOpened;
function updateBrowserBtn() {
  const btn = $("btnBrowser");
  if (!btn) return;
  const live = chatRunning() && Date.now() - brLastAct < BR_HOLD_MS;
  const open = brShown || bpOpen || bpDetached;
  btn.classList.toggle("br-live", live);
  btn.classList.toggle("br-idle", !live && brOpened);
  btn.classList.toggle("br-shown", open);
  btn.title = live ? (open ? "L'agente sta navigando: tocca per nascondere il browser" : "L'agente sta navigando: tocca per guardare")
    : brOpened ? (open ? "Browser in pausa: tocca per nasconderlo" : "Browser in pausa: tocca per aprirlo")
    : "Browser integrato (l'agente lo usa per siti dinamici e per provare le app)";
  btn.setAttribute("aria-label", btn.title);
  if (live !== brLive) {
    brLive = live;
    try { window.AndroidAgentBrowser?.setBusy?.(live); } catch (_) {}
  }
  clearTimeout(brTimer);
  if (live) brTimer = setTimeout(updateBrowserBtn, BR_HOLD_MS - (Date.now() - brLastAct) + 50);
}
function noteBrowserUse(open) {
  brLastAct = Date.now();
  if (open) brOpened = true;
  updateBrowserBtn();
}
// called on every streaming redraw: a running browser step means the agent is browsing
window.noteBrowserSteps = (msg) => {
  const st = (msg?.toolSteps || []).filter((x) => x.kind === "browser");
  if (!st.length) { if (brLive) updateBrowserBtn(); return; }
  if (st.some((x) => !x.done)) noteBrowserUse(true);
  else { brOpened = true; updateBrowserBtn(); }
};
// straight from the agent's events too, so the globe reacts even before the chat is redrawn
if (typeof listen === "function") listen("chat-delta", (ev) => {
  const st = ev?.payload?.toolStep;
  if (st?.kind !== "browser") return;
  brOpened = true;
  brLastAct = Date.now();
  setTimeout(updateBrowserBtn, 0); // after the app has marked the answer as running
});
window.__abShown = (v) => {
  brShown = !!v;
  if (v) brOpened = true;
  updateBrowserBtn();
  invoke("agent_browser_seen", { on: brShown }).catch(() => {}); // the mouse moves slowly only for who is looking
};
// the bar of the Android browser: what was written in it, the page it is on, "Chiedi"
window.__abTyped = (text) => { invoke("agent_browser_type", { text, open: false }).then((u) => window.AndroidAgentBrowser.load(u), (e) => notify(errText(e), "warn")); };
window.__abAt = (url) => { bpAt = String(url || ""); };
window.__abAsk = () => askAboutPage();
// "2 errori" in the bar of the Android browser
window.__abErrors = () => { askToRepair(); };
// ... and speaks the language of the app
const BAR_WORDS = ["Nascondi", "Chiedi all'agente", "Cerca o scrivi un indirizzo", "Pagina precedente", "Pagina successiva", "Chiedi all'agente di questa pagina", "Scrivi un indirizzo", "Ferma il caricamento", "Ricarica la pagina", "L'agente sta navigando", "1 errore", "{0} errori"];
function syncBrowserWords() {
  try { window.AndroidAgentBrowser?.setWords?.(JSON.stringify(Object.fromEntries(BAR_WORDS.map((w) => [w, I18N.t(w)])))); } catch (_) {}
}
// the native Android browser follows the app's light / dark theme
function syncBrowserTheme() {
  try { window.AndroidAgentBrowser?.setTheme?.(document.documentElement.dataset.theme !== "light"); } catch (_) {}
}

// ---------------------------------------------------------------- in-app browser bridge (Android)
window.__abDone = (req, ok, data) => { invoke("agent_browser_reply", { req, ok: !!ok, data: String(data ?? "") }).catch(() => {}); };
function wireAgentBrowser() {
  listen("agent-browser", (ev) => {
    const { req, op, arg } = ev.payload || {};
    const br = window.AndroidAgentBrowser;
    if (br && op !== "downloads") noteBrowserUse(op === "open");
    if (!br) { window.__abDone(req, false, "Browser non disponibile su questo dispositivo"); return; }
    try {
      if (op === "open") br.open(req, arg);
      else if (op === "eval") br.eval(req, arg);
      // screenshot, real touches, keys, downloads: same (req, arg) shape in MainActivity.kt
      else if (["shot", "click", "scroll", "drag", "key", "downloads", "view", "go"].includes(op) && typeof br[op] === "function") br[op](req, String(arg ?? ""));
      else window.__abDone(req, false, "operazione non disponibile: aggiorna l'app");
    } catch (e) { window.__abDone(req, false, String(e)); }
  });
  $("btnBrowser")?.addEventListener("click", async () => {
    const br = window.AndroidAgentBrowser;
    if (br) { // the globe shows the browser, or hides it when it is in front; the first time it has a page to begin from
      if (!brOpened && !brShown) br.load("https://duckduckgo.com/");
      br.show(!brShown);
      return;
    }
    try {
      if (bpOpen) await invoke("agent_browser_dock", { action: "hide" }); // the page stays: the globe brings it back
      else if (bpDetached) { bpDetached = false; await invoke("agent_browser_dock", { action: "attach" }); }
      else await invoke("open_agent_browser", { url: null });
    } catch (e) { notify(errText(e)); }
  });
  wireBrowserPanel();
  if (window.AndroidAgentBrowser?.setHook) invoke("agent_page_hook").then((js) => window.AndroidAgentBrowser.setHook(js)).catch(() => {});
  syncBrowserTheme();
  syncBrowserWords();
  window.addEventListener("langchange", syncBrowserWords);
  new MutationObserver(syncBrowserTheme).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
  updateBrowserBtn();
}

// ---------------------------------------------------------------- docked browser panel (Linux)
// The page is a native webview that Rust lays over #bpSlot: the UI only reports where the slot is.
let bpOpen = false, bpDetached = false, bpCovered = false, bpWatch = null, bpSize = "", bpWaiting = false;
function bpReport() {
  const panel = $("browserPanel"), slot = $("bpSlot");
  if (!panel || !slot) return;
  const r = slot.getBoundingClientRect(), edge = bpSize ? 14 : 7; // the corners of the page stay inside those of the tile
  const w = r.width - edge * 2, h = r.height - edge * 2;
  const visible = bpOpen && !panel.hidden && !bpCovered && !document.hidden && w > 20 && h > 20;
  bpDrawFrame(edge, w, h);
  const z = window.uiNativeZoom || 1; // page zoom (interface size): CSS pixels → window pixels
  invoke("agent_browser_bounds", { x: (r.left + edge) * z, y: (r.top + edge) * z, w: w * z, h: h * z, visible })
    .then((there) => { bpWaiting = visible && !there; }).catch(() => {});
}
// little room left beside the browser: the Server page goes to one column
function bpNarrow() {
  const main = document.querySelector(".main-area");
  document.querySelector(".app-shell")?.classList.toggle("main-narrow", bpOpen && !!main && main.clientWidth < 720);
}
function setBrowserOpen(open, url) {
  if (open) AgentScreen.hide(); // one panel at a time
  bpOpen = open;
  if (open) brOpened = true;
  clearInterval(bpWatch);
  if (open) bpWatch = setInterval(bpCheckCovered, 400);
  setTimeout(bpWatchPage, 0);
  setTimeout(updateBrowserBtn, 0);
  $("browserPanel").hidden = !open;
  document.querySelector(".app-shell")?.classList.toggle("browser-open", open || AgentScreen.open);
  bpNarrow();
  if (url) bpAddress(url);
  bpFollow();
  requestAnimationFrame(() => requestAnimationFrame(bpReport));
}
// a menu, dialog or popup of the app drawn over the panel would end up under the native page:
// hide the page while something covers it
function bpCheckCovered() {
  if (!bpOpen || document.hidden) return;
  const r = $("bpSlot").getBoundingClientRect();
  const pts = [[0.5, 0.5], [0.08, 0.06], [0.92, 0.06], [0.08, 0.94], [0.92, 0.94], [0.5, 0.1]];
  const panel = $("browserPanel");
  let covered = false;
  for (const [fx, fy] of pts) {
    const top = document.elementFromPoint(r.left + r.width * fx, r.top + r.height * fy);
    if (top && !panel.contains(top) && !top.closest("#toastHost")) { covered = true; break; }
  }
  // the page is not on the panel yet: it is said again where it goes, until it is
  if (covered !== bpCovered || bpWaiting) { bpCovered = covered; bpReport(); }
}
function wireBrowserPanel() {
  const panel = $("browserPanel");
  if (!panel || window.AndroidAgentBrowser) return;
  const shell = document.querySelector(".app-shell");
  const saved = Number(localStorage.getItem("browserWidth") || 0);
  if (saved > 0) shell.style.setProperty("--bw", `${saved}px`);
  listen("agent-browser-dock", (ev) => {
    const p = ev.payload || {};
    if (p.detached) {
      bpDetached = true;
      setBrowserOpen(false);
      notify("Browser aperto in una finestra separata. Premi il globo nella chat per riagganciarlo.", "info", 6000);
      return;
    }
    if (p.open || p.hidden) bpDetached = false;
    if (p.hidden) brOpened = true;
    setBrowserOpen(!!p.open, p.url);
  });
  listen("agent-browser-url", (ev) => { if (ev.payload) bpAddress(ev.payload); });
  listen("agent-browser-view", (ev) => bpShowSize(String(ev.payload || "")));
  wireTry();
  const dock = (action) => invoke("agent_browser_dock", { action }).catch((e) => notify(errText(e)));
  $("bpHide").addEventListener("click", () => dock("hide"));
  // closing would take the page away from the agent: while it works, × only hides
  $("bpClose").addEventListener("click", () => {
    if (!agentBrowsing()) { brOpened = false; dock("close"); return; }
    dock("hide");
    notify("Browser nascosto: l'agente continua a usarlo. Per rivederlo premi il globo nella chat.", "info", 5000);
  });
  $("bpDetach").addEventListener("click", () => dock("detach"));
  new ResizeObserver(() => bpReport()).observe($("bpSlot"));
  new ResizeObserver(() => requestAnimationFrame(bpNarrow)).observe(document.querySelector(".main-area"));
  window.addEventListener("resize", bpReport);
  document.addEventListener("visibilitychange", bpReport);
  // drag the left edge to change the width
  const grip = $("bpResize");
  grip.addEventListener("pointerdown", (e) => {
    e.preventDefault();
    grip.setPointerCapture(e.pointerId);
    grip.classList.add("drag");
    bpCovered = true; bpReport(); // the native page would swallow the drag
    const move = (ev) => {
      const w = Math.max(320, Math.min(window.innerWidth - 480, window.innerWidth - ev.clientX));
      shell.style.setProperty("--bw", `${w}px`);
    };
    const up = () => {
      grip.classList.remove("drag");
      grip.removeEventListener("pointermove", move);
      grip.removeEventListener("pointerup", up);
      grip.removeEventListener("pointercancel", up);
      const w = parseInt(getComputedStyle($("browserPanel")).width, 10);
      if (w) localStorage.setItem("browserWidth", String(w));
      bpCovered = false; bpReport();
    };
    grip.addEventListener("pointermove", move);
    grip.addEventListener("pointerup", up);
    grip.addEventListener("pointercancel", up);
  });
}

// ---------------------------------------------------------------- trying an app
// A page of this same device is an app being made: under the address there are the size to try it at and what its console
// says. preview.rs shows the files, page/hook.js keeps the console.
const TRY_SIZE = { phone: [390, 844], tablet: [820, 1180], desktop: [1280, 800] }; // the same as set_view in agent_tools.rs
const ofThisDevice = (url) => /^https?:\/\/(127\.0\.0\.1|localhost|[\w-]+\.localhost|\[::1\])(:\d+)?(\/|$)/i.test(url || "");
let bpPage = null, bpTimer = null, bpPicking = false, bpLastPickKey = ""; // {url, file, log} of the page being tried

let bpAt = "", bpWhere = null; // the page of now, and the clock that follows it
/** An address as people read it. */
function bpShown(url) {
  if (!/^https?:/.test(url)) return "";
  const show = url.replace(/^https?:\/\//, "").replace(/\/$/, "");
  try { return decodeURIComponent(show); } catch (_) { return show; }
}
/** The bar follows the pages, also the ones that change address without being loaded again. */
function bpWatchPage() {
  clearTimeout(bpWhere);
  if (!bpOpen) return;
  bpWhere = setTimeout(async () => {
    const p = document.hidden || bpCovered ? null : await invoke("agent_browser_where").catch(() => null);
    if (p && bpOpen) {
      if (/^https?:/.test(p.url) && p.url !== bpAt) bpAddress(p.url);
      bpLoading(p.loading);
    }
    bpWatchPage();
  }, 700);
}
function bpLoading(on) {
  const bar = $("bpBar"), again = $("bpReload"), say = on ? "Ferma il caricamento" : "Ricarica la pagina";
  bar.dataset.state = on ? "work" : "";
  if (again.dataset.now === say) return;
  again.dataset.now = say; again.title = say; again.setAttribute("aria-label", say); again.classList.toggle("stops", !!on);
  again.querySelector("svg").innerHTML = on ? '<path d="M7 7l10 10M17 7L7 17"/>' : '<path d="M20 11a8 8 0 1 0-2.3 6.2"/><path d="M20 4v7h-7"/>';
}
/** What the user writes in the bar: an address or words to look for (asked_for in agent_tools.rs). */
async function bpGo(text) {
  try {
    bpLoading(true);
    bpAddress(await invoke("agent_browser_type", { text, open: true }));
  } catch (e) { bpLoading(false); notify(errText(e), "warn"); }
}
/** The page goes with the message: the agent sees the same one, and can use it (sentAt in chat-branches.js). */
let bpAsked = false; // "Chiedi": the next message is about it, also if the browser has gone behind meanwhile
function pageInView() {
  const there = bpAsked || bpOpen || bpDetached || brShown;
  bpAsked = false;
  return there && /^https?:/.test(bpAt) ? bpAt.slice(0, 300) : undefined;
}
function askAboutPage() {
  bpAsked = true;
  switchToTab("chat");
  const box = $("chatInput");
  if (!agentModeEnabled && !webSearchEnabled) $("btnWebSearch").click(); // without it the browser is not among its tools
  if (!box.value.trim()) { box.value = I18N.t("Su questa pagina: "); box.dispatchEvent(new Event("input", { bubbles: true })); }
  box.focus(); box.setSelectionRange(box.value.length, box.value.length);
}

function bpAddress(url) {
  const at = $("bpUrl"), mine = ofThisDevice(url);
  if (bpPage?.url !== url) bpPage = { url, file: "", log: [] };
  bpAt = url;
  if (document.activeElement !== at) at.value = bpShown(url); // not under the fingers of who is writing
  at.title = url;
  $("bpTry").hidden = !mine;
  if (!mine) { $("bpLog").hidden = true; bpSetPick(false); }
  bpDrawLog();
  bpFollow();
}
function bpSetPick(on) {
  bpPicking = !!on;
  const b = $("bpPick");
  if (b) b.setAttribute("aria-pressed", String(bpPicking));
}
/** While the panel shows a page of this device its console (and element picker) is read now and then. */
function bpFollow() {
  clearTimeout(bpTimer);
  if (!bpOpen || !ofThisDevice(bpPage?.url)) return;
  bpTimer = setTimeout(async () => {
    if (!document.hidden) {
      const page = await invoke("agent_browser_console").catch(() => null);
      if (page && bpPage && ofThisDevice(page.url)) {
        bpPage = page;
        if (typeof page.picking === "boolean" && page.picking !== bpPicking) bpSetPick(page.picking);
        if (page.picked && page.picked.seq) {
          const pickKey = `${page.url || ""}#${page.picked.seq}`;
          if (pickKey !== bpLastPickKey) {
            bpLastPickKey = pickKey;
            bpSetPick(false);
            askAboutPicked(page);
          }
        }
        bpDrawLog();
      }
    }
    bpFollow();
  }, bpPicking ? 350 : 1200);
}
const bpErrorCount = () => (bpPage?.log || []).reduce((n, x) => n + (x.kind === "error" ? 1 : 0), 0);
function bpDrawLog() {
  const n = bpErrorCount(), box = $("bpLogList"), log = bpPage?.log || [];
  $("bpErrors").hidden = !n;
  $("bpErrors").textContent = n;
  $("bpConsole").title = n ? `La pagina segnala ${n} errori` : "Che cosa dice la pagina";
  $("bpConsole").setAttribute("aria-expanded", String(!$("bpLog").hidden));
  $("bpFix").disabled = !n;
  if (bpPage?.file) { // the name of the file says more than the port of a small server
    const name = bpPage.file.split(/[\\/]/).slice(-2).join("/");
    if (document.activeElement !== $("bpUrl") && $("bpUrl").value !== name) { $("bpUrl").value = name; $("bpUrl").title = bpPage.file; }
  }
  if ($("bpLog").hidden) return;
  const now = log.map((x) => `${x.n}`).join();
  if (box.dataset.now === now && box.childElementCount) return;
  box.dataset.now = now;
  const end = box.scrollTop + box.clientHeight > box.scrollHeight - 30;
  box.replaceChildren(...(log.length ? log.map((x) => {
    const line = document.createElement("div"), text = document.createElement("span");
    line.className = `bp-line ${x.kind}`;
    text.textContent = x.text;
    text.setAttribute("data-no-i18n", "");
    line.append(text);
    if (x.times > 1) { const t = document.createElement("small"); t.textContent = `×${x.times}`; line.append(t); }
    return line;
  }) : [Object.assign(document.createElement("div"), { className: "bp-none", textContent: "La pagina non ha segnalato niente." })]));
  if (end) box.scrollTop = box.scrollHeight;
}
function bpShowSize(kind) {
  bpSize = TRY_SIZE[kind] ? kind : "";
  for (const b of $("bpSizes").children) {
    const on = b.dataset.size === bpSize;
    b.classList.toggle("selected", on);
    b.setAttribute("aria-pressed", String(on));
  }
  bpReport();
}
/** The edge drawn around a phone or a tablet, under the page (the same sums as `placed` in agent_tools.rs). */
function bpDrawFrame(edge, w, h) {
  const f = $("bpFrame"), v = TRY_SIZE[bpSize];
  f.hidden = !v;
  if (!v) return;
  const z = Math.min(1, w / v[0]), pw = v[0] * z, ph = Math.min(v[1] * z, h);
  Object.assign(f.style, { left: `${edge + Math.floor((w - pw) / 2)}px`, top: `${edge + Math.floor((h - ph) / 2)}px`, width: `${pw}px`, height: `${ph}px` });
}
/** The errors of the page go to the message box: the agent finds what is behind them and repairs it. */
async function askToRepair() {
  const page = (await invoke("agent_browser_console").catch(() => null)) || bpPage;
  if (!page) return;
  const errors = (page.log || []).filter((x) => x.kind === "error").slice(-12).map((x) => `- ${x.text.trim().split("\n").slice(0, 4).join("\n  ")}`);
  const say = `${I18N.t("Ho provato questa pagina e segnala degli errori: trova la causa, correggi e riprovala.")}\n${page.file || page.url}\n\n${errors.join("\n")}`;
  const box = $("chatInput");
  switchToTab("chat");
  if (!agentModeEnabled) $("btnAgentMode").click(); // without it the files cannot be touched
  box.value = box.value.trim() ? `${box.value.trim()}\n\n${say}` : say;
  box.dispatchEvent(new Event("input", { bubbles: true }));
  box.focus();
}
/** The element clicked with "Punta" goes straight to the message box so the user can describe the edit or bug. */
function askAboutPicked(page) {
  const p = page?.picked;
  if (!p) return;
  const where = page.file || page.url || "";
  const lines = [
    `${I18N.t("Elemento puntato nella pagina")}${where ? ` (${where})` : ""}:`,
    `- Selettore: \`${p.selector}\` (${p.w}×${p.h} px)`,
    p.text ? `- Testo: "${p.text}"` : "",
    p.html ? `- HTML: \`${p.html}\`` : "",
    "",
    `${I18N.t("Cosa cambiare o bug riscontrato")}: `,
  ].filter((x, i, a) => x !== "" || a[i - 1] !== "");
  const say = lines.join("\n");
  const box = $("chatInput");
  switchToTab("chat");
  if (page.file && !/preview_snippets[\\/]/.test(page.file) && !agentModeEnabled) $("btnAgentMode").click();
  box.value = box.value.trim() ? `${box.value.trim()}\n\n${say}` : say;
  box.dispatchEvent(new Event("input", { bubbles: true }));
  box.focus();
  box.setSelectionRange(box.value.length, box.value.length);
  SoundFX?.click?.();
}
/** "Prova": a page the agent has made (its file), an HTML/JSX snippet from chat, or the one served by a command (its address), in the browser of the app. */
async function tryApp({ path, url, html, kind }) {
  try {
    if (html != null) await invoke("try_html", { html, kind: kind || null });
    else if (url) await invoke("open_agent_browser", { url });
    else await invoke("try_page", { path });
    window.AndroidAgentBrowser?.show(true);
  } catch (e) { notify(errText(e)); }
}
const canTry = (name) => /\.x?html?$/i.test(name || "");
function wireTry() {
  const go = (what) => invoke("agent_browser_go", { what }).catch(() => {});
  $("bpBack").addEventListener("click", () => go("back"));
  $("bpNext").addEventListener("click", () => go("forward"));
  $("bpReload").addEventListener("click", () => go($("bpReload").classList.contains("stops") ? "stop" : "reload"));
  $("bpAsk").addEventListener("click", askAboutPage);
  const at = $("bpUrl");
  at.addEventListener("focus", () => { at.value = bpAt || at.value; requestAnimationFrame(() => at.select()); }); // the whole address, ready to be copied or written over
  at.addEventListener("blur", () => { if (bpAt) at.value = bpShown(bpAt); });
  at.addEventListener("keydown", (e) => { if (e.key === "Escape") { e.stopPropagation(); at.value = bpAt; at.blur(); } });
  $("bpBar").addEventListener("submit", (e) => { e.preventDefault(); const t = at.value.trim(); at.blur(); if (t) bpGo(t); });
  $("bpSizes").addEventListener("click", (e) => {
    const b = e.target.closest("[data-size]");
    if (b) invoke("agent_browser_view", { kind: b.dataset.size === bpSize ? "" : b.dataset.size }).catch((x) => notify(errText(x)));
  });
  $("bpConsole").addEventListener("click", () => { $("bpLog").hidden = !$("bpLog").hidden; $("bpLogList").dataset.now = ""; bpDrawLog(); });
  $("bpPick")?.addEventListener("click", async () => {
    try {
      const on = await invoke("agent_browser_pick", { on: !bpPicking });
      bpSetPick(on);
      bpFollow();
      if (on) notify("Clicca un elemento nella pagina del browser per puntarlo (Esc per annullare).", "info", 3500);
    } catch (e) { notify(errText(e), "warn"); }
  });
  $("bpFix").addEventListener("click", askToRepair);
  $("bpCopy").addEventListener("click", () => {
    const text = (bpPage?.log || []).map((x) => `[${x.kind}] ${x.text}`).join("\n");
    navigator.clipboard?.writeText(text).then(() => notify("Copiato", "ok", 1500)).catch(() => {});
  });
}

// ---------------------------------------------------------------- ad blocking in the agent's browser (adblock.rs)
function wireAdblock() {
  const chk = $("chkAdblock");
  const apply = (st) => {
    if (!st) return;
    if (chk) chk.checked = !!st.enabled;
    if ($("adblockCount")) $("adblockCount").textContent = st.count ? `${st.count.toLocaleString(I18N.locale)} domini bloccati.` : "";
    // Android: the browser is a native WebView, it reads the list itself
    try { window.AndroidAgentBrowser?.setAdblock?.(st.path || "", !!st.enabled); } catch (_) {}
  };
  const load = () => invoke("adblock_state").then(apply).catch(() => {});
  load();
  setTimeout(load, 90000); // the list is downloaded in the background the first time
  chk?.addEventListener("change", () => {
    invoke("adblock_set", { enabled: chk.checked }).then((st) => {
      apply(st);
      if (typeof scheduleSync === "function") scheduleSync(800);
      notify(chk.checked ? "Pubblicità bloccata nel browser dell'agente (vale dalla prossima pagina aperta)" : "Blocco pubblicità spento", "ok", 3000);
    }).catch((e) => notify(errText(e)));
  });
}
