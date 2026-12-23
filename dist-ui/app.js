const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let catalog = { models: [], gpus: [], apiKey: "" };
let snap = null;
let appVersion = "";
window.__TAURI__.core.invoke("app_version").then((v) => { if (!v) return; appVersion = v; const b = document.getElementById("platformBadge"); if (b && !b.textContent.includes(v)) b.textContent += ` · ${v}`; }).catch(() => {});
let savedChats = []; // [{ id, title, updatedAt, messages }]
let currentChatId = null;
let chatHistory = []; // messages of active chat
let pendingAttachments = []; // { kind: "image"|"text", name, dataUrl?, textContent?, localPath? }
let webSearchEnabled = true;
let deepResearchEnabled = localStorage.getItem("deepResearchEnabled") === "true";
let searchFocus = localStorage.getItem("searchFocus") || "all";
const FOCUS_LABELS = { all: "Tutti", academic: "Accademico", coding: "Coding", social: "Social", news: "News" };
let agentModeEnabled = localStorage.getItem("agentModeEnabled") !== "false";
let activeWorkspaceDir = "";
let currentOauthUrl = "";
let loadedMediaUrl = "";
let dshLoaded = false;
let dshSyncedUrl = "";
let dshProxyUrl = "http://127.0.0.1:3081/";
let streamRafId = null;
let pendingStreamMsgId = null;

const PROFILE_PRESETS = {
  assistant: "Sei un assistente AI esperto, chiaro e preciso (stile ChatGPT/Claude). Rispondi in italiano in modo strutturato e diretto.",
  coder: "Sei un Senior Software Engineer. Scrivi codice pulito, completo, pronto da eseguire e ben strutturato. Spiega in modo tecnico e preciso senza giri di parole.",
  researcher: "Sei un ricercatore analitico. Verifica sempre i fatti recenti usando web_search e fetch_url, confronta più fonti, usa tabelle comparative quando utile e cita sempre i link.",
  creative: "Sei un assistente creativo, diretto e senza formalismi superflui. Segui fedelmente lo stile e le richieste dell'utente.",
  custom: "",
};

let chatProfile = localStorage.getItem("chatProfile") || "assistant";
let customSystemPrompt = localStorage.getItem("customSystemPrompt") || PROFILE_PRESETS.assistant;
let chatTemperature = parseFloat(localStorage.getItem("chatTemperature") || "0.7");
let appTheme = localStorage.getItem("appTheme") || "dark";
let soundEnabled = localStorage.getItem("soundEnabled") !== "false";
let lastRealContextTokens = 0;
let prevIsRunning = false;
let isCompacting = false;
// While the user is choosing (or just chose) a model/GPU, stale backend snapshots (emitted every
// second while a model runs) must not overwrite the dropdowns.
let selectionLockUntil = 0;
function lockSelection(ms = 4000) {
  selectionLockUntil = Date.now() + ms;
}

const $ = (id) => document.getElementById(id);

// --- Theme Engine: warm dark | cream light (old oled/classic choices map to dark) ---
function applyTheme(theme) {
  const valid = theme === "light" ? "light" : "dark";
  const root = document.documentElement;
  appTheme = valid;
  root.classList.add("theme-now"); // every colour at once: no element fades by itself
  root.dataset.theme = valid;
  void root.offsetWidth;
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove("theme-now")));
  try { localStorage.setItem("appTheme", valid); } catch (_) {}
  const b = $("btnThemeToggle");
  if (b) b.setAttribute("aria-label", valid === "dark" ? "Passa al tema chiaro" : "Passa al tema scuro");
}
/** Android paints the camera cut-out and the gesture bar: same colour as the page, so no frame shows.
 *  `ms` = how long they take to get there, together with the page. */
function paintSystemBars(ms = 0) {
  const valid = appTheme;
  try {
    const pb = window.AndroidPowerBridge;
    if (pb?.setThemeColor) {
      const v = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim();
      const m = v.startsWith("#") ? null : v.match(/\d+/g);
      const hex = v.startsWith("#") ? (v.length === 4 ? "#" + [...v.slice(1)].map((c) => c + c).join("") : v.slice(0, 7))
        : m && m.length >= 3 ? "#" + m.slice(0, 3).map((n) => (+n).toString(16).padStart(2, "0")).join("") : "";
      pb.setThemeColor(valid, hex, ms);
    } else pb?.setTheme?.(valid);
  } catch (_) {}
}
const THEME_MS = 300;
let themeWanted = appTheme, themeTurn = 0;
/** Light ↔ dark with one cross-fade of page and system bars. Resolves when the page has the new theme. */
function switchTheme(theme) {
  const turn = ++themeTurn;
  themeWanted = theme; // known at once: the page changes a moment later, and a quick second tap must go back
  const still = document.hidden || !document.startViewTransition || matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (still) { applyTheme(theme); paintSystemBars(); return Promise.resolve(); }
  const t = document.startViewTransition(() => applyTheme(theme));
  const changed = t.updateCallbackDone.catch(() => {});
  const bars = (ms) => { if (turn === themeTurn) paintSystemBars(ms); }; // only the last tap moves the bars
  // the page starts to fade now: the bars start with it. No fade (app in the background): they change with the page
  t.ready.then(() => bars(THEME_MS), () => changed.then(() => bars(0)));
  return changed;
}
window.switchTheme = switchTheme;

// --- Animated dropdowns: one open at a time, closed by outside tap / Escape / choosing ---
// Mouse wheel on an open list: it scrolls the list only. At its top or bottom the page behind stays still
// (also where the browser engine ignores overscroll-behavior).
document.addEventListener("wheel", (e) => {
  const m = e.target.closest?.(".dd-menu.open, .hub-pop");
  if (!m) return;
  const up = e.deltaY < 0;
  if (m.scrollHeight <= m.clientHeight || (up && m.scrollTop <= 0) || (!up && m.scrollTop + m.clientHeight >= m.scrollHeight - 1)) e.preventDefault();
}, { passive: false });
// a list wider than its button must never stick out of the screen (it would be cut on the left or right)
function keepOnScreen(menu) {
  menu.style.translate = "";
  menu.style.maxWidth = `${window.innerWidth - 16}px`;
  // layout box, not the drawn one: the opening animation scales the list
  const op = menu.offsetParent;
  if (!op) return;
  const left = op.getBoundingClientRect().left + menu.offsetLeft;
  const right = left + menu.offsetWidth;
  const shift = left < 8 ? 8 - left : right > window.innerWidth - 8 ? window.innerWidth - 8 - right : 0;
  if (shift) menu.style.translate = `${Math.round(shift)}px 0`;
}
let openDropdown = null;
function closeDropdown() {
  if (!openDropdown) return;
  openDropdown.menu.classList.remove("open");
  openDropdown.btn.setAttribute("aria-expanded", "false");
  openDropdown.btn.classList.remove("is-open");
  openDropdown = null;
}
function setupDropdown(btnId, menuId, onOpen) {
  const btn = $(btnId);
  const menu = $(menuId);
  if (!btn || !menu) return;
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    const wasOpen = openDropdown && openDropdown.menu === menu;
    closeDropdown();
    if (wasOpen) return;
    if (onOpen) onOpen();
    menu.classList.add("open");
    keepOnScreen(menu);
    btn.setAttribute("aria-expanded", "true");
    btn.classList.add("is-open");
    openDropdown = { btn, menu };
    const sel = menu.querySelector(".dd-item.selected") || menu.querySelector(".dd-item");
    if (sel && menu.scrollHeight > menu.clientHeight) sel.scrollIntoView({ block: "nearest" });
  });
  menu.addEventListener("click", (e) => e.stopPropagation());
}
document.addEventListener("click", () => closeDropdown());
document.addEventListener("keydown", (e) => { if (e.key === "Escape") closeDropdown(); });

// Every other native <select> (also those created later by hub.js / model-settings.js) gets the app's own
// dropdown: the native one stays hidden in the DOM, so all existing code (value, change events) keeps working.
const ddChevron = '<svg class="ic" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg>';
const valueDesc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
const indexDesc = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "selectedIndex");
function enhanceSelect(sel) {
  if (sel.dataset.dd || sel.classList.contains("native-hidden") || sel.multiple) return;
  sel.dataset.dd = "1";
  const wrap = document.createElement("div");
  wrap.className = "dd-wrap auto-dd";
  if (sel.id) wrap.dataset.for = sel.id;
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "select-btn select-btn-sm";
  btn.setAttribute("aria-haspopup", "listbox");
  btn.setAttribute("aria-expanded", "false");
  const label = sel.getAttribute("aria-label") || sel.closest("label")?.querySelector("span")?.textContent || "";
  if (label) btn.setAttribute("aria-label", label);
  btn.innerHTML = `<span class="select-txt"></span>${ddChevron}`;
  const menu = document.createElement("div");
  menu.className = "dd-menu dd-full";
  menu.setAttribute("role", "listbox");
  wrap.append(btn, menu);
  sel.after(wrap);
  sel.classList.add("native-hidden");
  sel.setAttribute("tabindex", "-1");
  const refresh = () => {
    const o = sel.options[sel.selectedIndex];
    btn.querySelector(".select-txt").textContent = o ? o.textContent : "—";
    btn.disabled = sel.disabled;
    wrap.hidden = sel.hidden;
  };
  const build = () => {
    menu.innerHTML = "";
    for (const node of sel.children) {
      const opts = node.tagName === "OPTGROUP" ? [...node.children] : [node];
      if (node.tagName === "OPTGROUP") {
        const h = document.createElement("div");
        h.className = "dd-title";
        h.textContent = node.label;
        menu.appendChild(h);
      }
      for (const o of opts) {
        if (o.hidden) continue;
        const it = document.createElement("button");
        it.type = "button";
        it.className = "dd-item" + (o.selected ? " selected" : "");
        it.setAttribute("role", "option");
        it.disabled = o.disabled;
        it.textContent = o.textContent;
        it.addEventListener("click", () => {
          closeDropdown();
          if (sel.value === o.value) return;
          valueDesc.set.call(sel, o.value);
          refresh();
          sel.dispatchEvent(new Event("input", { bubbles: true }));
          sel.dispatchEvent(new Event("change", { bubbles: true }));
          try { SoundFX.click(); } catch (_) {}
        });
        menu.appendChild(it);
      }
    }
  };
  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    const wasOpen = openDropdown && openDropdown.menu === menu;
    closeDropdown();
    if (wasOpen || sel.disabled) return;
    build();
    // open upwards when there is no room below (e.g. at the bottom of a sheet)
    const r = btn.getBoundingClientRect();
    menu.classList.toggle("dd-flip", window.innerHeight - r.bottom < 240 && r.top > window.innerHeight - r.bottom);
    menu.classList.add("open");
    keepOnScreen(menu);
    btn.setAttribute("aria-expanded", "true");
    btn.classList.add("is-open");
    openDropdown = { btn, menu };
    menu.querySelector(".dd-item.selected")?.scrollIntoView({ block: "nearest" });
  });
  menu.addEventListener("click", (e) => e.stopPropagation());
  // code that sets .value / .selectedIndex directly must update the visible label too
  Object.defineProperty(sel, "value", { configurable: true, get() { return valueDesc.get.call(this); }, set(v) { valueDesc.set.call(this, v); refresh(); } });
  Object.defineProperty(sel, "selectedIndex", { configurable: true, get() { return indexDesc.get.call(this); }, set(v) { indexDesc.set.call(this, v); refresh(); } });
  sel.addEventListener("change", refresh);
  new MutationObserver(refresh).observe(sel, { childList: true, subtree: true, attributes: true, attributeFilter: ["disabled", "hidden", "selected"] });
  refresh();
}
function enhanceSelects(root = document) {
  root.querySelectorAll?.("select").forEach(enhanceSelect);
}
let selChatBox = null;
new MutationObserver((muts) => {
  selChatBox = selChatBox?.isConnected ? selChatBox : document.getElementById("chatMessages");
  for (const m of muts) for (const n of (selChatBox && selChatBox.contains(m.target) ? [] : m.addedNodes)) {
    if (n.nodeType !== 1) continue;
    if (n.tagName === "SELECT") enhanceSelect(n); else enhanceSelects(n);
  }
}).observe(document.documentElement, { childList: true, subtree: true });
document.addEventListener("DOMContentLoaded", () => enhanceSelects());

// Custom list for a native <select> kept hidden (the app logic keeps using the select and its change event)
function splitModelLabel(label) {
  const m = String(label).match(/^(LLM|Immagini|Video)\s*·\s*(.*)$/);
  return m ? { tag: m[1], name: m[2] } : { tag: "", name: String(label) };
}
// models the user took out of "I miei modelli" (still selectable again from the Modelli tab)
function hiddenModels() {
  try { return new Set(JSON.parse(localStorage.getItem("hiddenModels") || "[]")); } catch (_) { return new Set(); }
}
// In-app confirmation: the webview has no native confirm() (it blocks or answers "no" without showing anything).
function askConfirm(message, okLabel = "Conferma", danger = true) {
  return new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<div class="confirm-card" role="alertdialog" aria-modal="true"><div class="confirm-msg"></div><div class="confirm-actions"><button class="btn-chip" data-r="0">Annulla</button><button class="btn-chip ${danger ? "st-danger" : "accent"}" data-r="1"></button></div></div>`;
    back.querySelector(".confirm-msg").textContent = message;
    back.querySelector('[data-r="1"]').textContent = okLabel;
    const done = (v) => { document.removeEventListener("keydown", onKey, true); back.remove(); resolve(v); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(false); } else if (e.key === "Enter") { e.stopPropagation(); done(true); } };
    back.addEventListener("click", (e) => { if (e.target === back) done(false); });
    back.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => done(b.dataset.r === "1")));
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(back);
    back.querySelector('[data-r="0"]').focus();
  });
}
window.askConfirm = askConfirm;
/** One line of text in the same small window: null = cancelled or empty. */
function askText(message, value = "", okLabel = "Salva", max = 80) {
  return new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<form class="confirm-card" role="dialog" aria-modal="true"><label class="confirm-msg" for="askTextIn"></label><input type="text" id="askTextIn" maxlength="${max}" autocomplete="off" /><div class="confirm-actions"><button type="button" class="btn-chip" data-r="0">Annulla</button><button type="submit" class="btn-chip accent"></button></div></form>`;
    back.querySelector(".confirm-msg").textContent = message;
    back.querySelector('[type="submit"]').textContent = okLabel;
    const input = back.querySelector("input");
    input.value = value;
    const done = (v) => { document.removeEventListener("keydown", onKey, true); back.remove(); resolve(v); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(null); } };
    back.addEventListener("click", (e) => { if (e.target === back || e.target.closest('[data-r="0"]')) done(null); });
    back.querySelector("form").addEventListener("submit", (e) => { e.preventDefault(); done(input.value.trim() || null); });
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(back);
    input.focus();
    input.select();
  });
}
// LoRA ↔ model compatibility (same rule as media_meta::lora_compatible in Rust)
const LORA_BASE_LABELS = { qwen_image: "Qwen-Image", ltx2: "LTX-2", minimax_h3: "MiniMax H3", ltxv1: "LTX-Video 0.9", wan14: "Wan 2.x 14B", wan5b: "Wan 2.2 5B", wan1_3b: "Wan 2.1 1.3B", hunyuan_video: "HunyuanVideo", chroma: "Chroma", flux: "Flux", sd3: "SD 3.5", lumina2: "Lumina 2", sdxl: "SDXL / Pony / Illustrious", sd15: "SD 1.5", sd20: "SD 2.x", qwen_image21: "Qwen-Image 2.1", z_image: "Z-Image", flux2_klein4b: "Flux.2 Klein 4B", flux2_klein9b: "Flux.2 Klein 9B", flux2_dev: "Flux.2 Dev", flux3: "Flux 3 Klein", krea2: "Krea 2", anima: "Anima", moss_image: "MOSS-Image", ideogram46: "Ideogram 4.6", ernie_image: "ERNIE-Image", longcat_image: "LongCat-Image", chroma_radiance: "Chroma Radiance", minimax_h3_image: "MiniMax H3 Image", hunyuan_video15: "HunyuanVideo 1.5" };
function loraFits(loraBase, modelBase) { return !!loraBase && !!modelBase && (loraBase === modelBase || (modelBase === "chroma" && loraBase === "flux")); }
window.loraFits = loraFits;
window.LORA_BASE_LABELS = LORA_BASE_LABELS;

// In-app list picker: resolves with the chosen index, or -1 when cancelled.
function askChoice(title, hint, options) {
  return new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<div class="confirm-card" role="dialog" aria-modal="true"><div class="confirm-msg"></div><div class="choice-list"></div><div class="confirm-actions"><button class="btn-chip" data-r="x">Annulla</button></div></div>`;
    back.querySelector(".confirm-msg").innerHTML = "";
    const t = document.createElement("b"); t.textContent = title;
    back.querySelector(".confirm-msg").append(t);
    if (hint) { const h = document.createElement("div"); h.className = "choice-hint"; h.textContent = hint; back.querySelector(".confirm-msg").append(h); }
    const list = back.querySelector(".choice-list");
    options.forEach((o, i) => {
      const b = document.createElement("button");
      b.className = "choice-item";
      b.innerHTML = '<span class="choice-name"></span><small></small>';
      b.querySelector(".choice-name").textContent = o.label;
      b.querySelector("small").textContent = o.note || "";
      b.addEventListener("click", () => done(i));
      list.appendChild(b);
    });
    const done = (v) => { document.removeEventListener("keydown", onKey, true); back.remove(); resolve(v); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(-1); } };
    back.addEventListener("click", (e) => { if (e.target === back) done(-1); });
    back.querySelector('[data-r="x"]').addEventListener("click", () => done(-1));
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(back);
  });
}
window.askChoice = askChoice;

// agent permissions (Chiedi / Auto / Accesso completo): one choice for all devices, synced with the other preferences
const PERM_LABELS = { plan: "Plan", ask: "Chiedi", auto: "Auto", full: "Completo" };
function currentPerm() { const v = localStorage.getItem("agentPermission"); return PERM_LABELS[v] ? v : "auto"; }
function syncPermUi() {
  const p = currentPerm();
  if ($("permTxt")) $("permTxt").textContent = PERM_LABELS[p];
  $("permBtn")?.classList.toggle("perm-full", p === "full");
  $("permBtn")?.classList.toggle("perm-plan", p === "plan");
  document.querySelectorAll("#permMenu .dd-item[data-perm]").forEach((c) => c.classList.toggle("selected", c.dataset.perm === p));
  invoke("permission_set", { mode: p }).catch(() => {});
}
function syncSearchModeUi() {
  // searchFocus may hold several modes: "coding,social,news" ("all" stands alone)
  const fl = String(searchFocus || "").split(",").filter((f) => FOCUS_LABELS[f]);
  searchFocus = fl.length && !fl.includes("all") ? [...new Set(fl)].join(",") : "all";
  const chosen = searchFocus.split(",");
  if ($("btnDeepResearch")) {
    $("btnDeepResearch").classList.toggle("deep-on", deepResearchEnabled);
    $("btnDeepResearch").setAttribute("aria-pressed", String(deepResearchEnabled));
  }
  if ($("focusTxt")) $("focusTxt").textContent = chosen.map((f) => FOCUS_LABELS[f]).join(" + ");
  if ($("focusWrap")) $("focusWrap").hidden = !(webSearchEnabled || deepResearchEnabled);
  document.querySelectorAll("#focusMenu .dd-item[data-focus]").forEach((c) => c.classList.toggle("selected", chosen.includes(c.dataset.focus)));
}
// tap on a category: "Tutti" is alone; the others add up (Coding + Social + News), removing the last one goes back to "Tutti"
function toggleSearchFocus(f) {
  let cur = searchFocus === "all" ? [] : searchFocus.split(",");
  if (f === "all") cur = [];
  else cur = cur.includes(f) ? cur.filter((x) => x !== f) : [...cur, f];
  searchFocus = cur.length ? cur.join(",") : "all";
  localStorage.setItem("searchFocus", searchFocus);
  syncSearchModeUi();
}
async function refreshUndoBtn() {
  try {
    const n = await invoke("get_undo_count");
    const b = $("btnUndoEdit");
    if (!b) return;
    b.hidden = !(n > 0);
    if (n > 0) b.textContent = n > 1 ? `↶ Annulla (${n})` : "↶ Annulla edit";
  } catch (_) {}
}
function setPerm(p, save = true) {
  localStorage.setItem("agentPermission", p);
  syncPermUi();
  if (save) invoke("prefs_put", { entry: { id: "permission", mode: p } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(800); }).catch(() => {});
}
function setModelHidden(id, hide) {
  const h = hiddenModels();
  if (hide) h.add(id); else h.delete(id);
  localStorage.setItem("hiddenModels", JSON.stringify([...h]));
  invoke("prefs_put", { entry: { id: "hidden:" + id, hidden: !!hide } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(1500); }).catch(() => {});
  const sel = $("selectModel");
  if (hide && sel && sel.value === id) {
    const next = (catalog?.models || []).find((m) => !h.has(m.id));
    if (next) {
      sel.value = next.id;
      sel.dispatchEvent(new Event("change"));
    }
  }
  buildSelectMenu("selectModel", "ddModelMenu", true);
  if (typeof fillMediaSelectors === "function") fillMediaSelectors();
}
// after a sync: the models hidden on any device, and the custom models added elsewhere
async function applySyncedPrefs() {
  try {
    const prefs = await invoke("prefs_get");
    const h = new Set();
    for (const p of prefs || []) if (p.id?.startsWith("hidden:") && p.hidden) h.add(p.id.slice(7));
    if (prefs?.length) localStorage.setItem("hiddenModels", JSON.stringify([...h]));
    const perm = (prefs || []).find((p) => p.id === "permission");
    if (perm && PERM_LABELS[perm.mode] && perm.mode !== currentPerm()) { localStorage.setItem("agentPermission", perm.mode); syncPermUi(); }
    const ts = (prefs || []).find((p) => p.id === "tailscale");
    if (ts) { tsPref = tsFrom(ts); renderTsUi(); }
    const lp = (prefs || []).find((p) => p.id === "lang");
    if (lp?.lang && window.I18N && lp.lang !== I18N.lang) { I18N.setLang(lp.lang); renderLangUi(); }
    const idle = (prefs || []).find((p) => p.id === "idle_shutdown");
    const idleSel = $("selectIdleShutdown");
    if (idle && idleSel) {
      const m = String(Number(idle.minutes || 0));
      if ([...idleSel.options].some((o) => o.value === m)) idleSel.value = m;
    }
    const fresh = await invoke("get_catalog");
    if (fresh?.models && JSON.stringify(fresh.models) !== JSON.stringify(catalog?.models || [])) applyCatalogModels(fresh.models);
    else buildSelectMenu("selectModel", "ddModelMenu", true);
  } catch (_) {}
}
window.applySyncedPrefs = applySyncedPrefs;

// ---------------------------------------------------------------- Tailscale link (synced via prefs, id "tailscale")
// Card in the Server tab: switch + guided steps (device, auth key, use). Cloudflare always stays as fallback.
// The key itself never comes here: only whether one is saved and its last characters.
const tsFrom = (p) => ({ enabled: !!p.enabled, hasKey: !!p.hasKey, keyEnd: p.keyEnd || "" });
let tsPref = tsFrom({});
let tsDevice = null; // tailscale_local_status result for THIS device
let tsSetupBusy = false, tsSetupMsg = "";
const TS_KEYS_URL = "https://login.tailscale.com/admin/settings/keys";
function tsDeviceOk() { return tsDevice && (tsDevice.platform === "android" || tsDevice.online); }
function renderTsUi() {
  const chk = $("chkTailscale");
  if (!chk) return;
  chk.checked = !!tsPref.enabled;
  $("tsSteps").hidden = !tsPref.enabled;
  const inp = $("tsKeyInput");
  inp.placeholder = tsPref.hasKey ? `Chiave salvata: …${tsPref.keyEnd}` : "tskey-auth-…";
  const inUse = typeof snap !== "undefined" && snap?.isRunning && /^http:\/\/100\./.test(snap?.activeUrl || "");
  const st = $("tsState");
  st.textContent = !tsPref.enabled ? "Spento" : inUse ? "In uso" : "Attivo";
  st.classList.toggle("on", !!tsPref.enabled);
  // step 1: this device
  const dev = $("tsDeviceInfo"), devBtn = $("btnTsDevice");
  devBtn.hidden = true;
  $("tsStepDevice").classList.toggle("done", tsDeviceOk());
  if (tsSetupBusy) {
    dev.textContent = tsSetupMsg || "Configurazione in corso…";
  } else if (!tsDevice) dev.textContent = "Controllo…";
  else if (tsDevice.platform === "android") {
    dev.textContent = "Installa l'app Tailscale, accedi con il tuo account e tienila accesa. Senza, questo telefono usa Cloudflare.";
    devBtn.hidden = false; devBtn.textContent = "Apri Play Store"; devBtn.dataset.url = "https://play.google.com/store/apps/details?id=com.tailscale.ipn";
  } else if (!tsDevice.installed && tsDevice.platform === "windows") {
    dev.textContent = "Non installato: scarica l'app ufficiale, accedi con il tuo account e tienila accesa.";
    devBtn.hidden = false; devBtn.textContent = "Scarica Tailscale"; devBtn.dataset.url = "https://tailscale.com/download/windows";
  } else if (!tsDevice.installed) {
    dev.textContent = "Non installato: lo installo io (ti chiedo la password di sistema), poi accedi nella pagina che si apre.";
    devBtn.hidden = false; devBtn.textContent = "Installa e collega"; devBtn.dataset.url = "";
  } else if (!tsDevice.online) {
    dev.textContent = `Installato ma non collegato${tsDevice.state ? ` (${tsDevice.state})` : ""}.`;
    devBtn.hidden = false; devBtn.textContent = "Collega"; devBtn.dataset.url = "";
  } else {
    dev.textContent = `Collegato ✓ ${tsDevice.ip || ""}${tsDevice.peers ? ` · ${tsDevice.peers} altri dispositivi nella rete` : ""}`;
  }
  // step 2: key
  $("tsStepKey").classList.toggle("done", tsPref.hasKey);
  $("tsKeyInfo").innerHTML = tsPref.hasKey
    ? "Chiave salvata ✓: le GPU si collegano da sole. È sincronizzata sugli altri dispositivi."
    : "Facoltativa. Senza chiave, a ogni avvio si apre una pagina Tailscale dove approvi la GPU con un clic. Con la chiave (“Generate auth key” con <b>Reusable</b> ed <b>Ephemeral</b>) si collega da sola.";
  // step 3: use
  const ready = $("tsStepReady");
  ready.classList.toggle("done", tsDeviceOk());
  $("tsReadyInfo").textContent = inUse
      ? `La GPU è collegata via Tailscale (${snap.activeUrl}).`
      : snap?.isRunning
        ? "Il server acceso passa a Tailscale entro ~30 secondi, senza ricaricare il modello."
        : "Al prossimo avvio la GPU si collega anche via Tailscale.";
}
/** Saves the switch; `key` only when the user changed it ("" = remove the saved one). True when saved. */
async function saveTsPref(key) {
  let ok = false;
  try {
    await invoke("prefs_put", { entry: { id: "tailscale", enabled: !!tsPref.enabled, ...(key === undefined ? {} : { key }) } });
    if (key !== undefined) tsPref = { ...tsPref, hasKey: !!key, keyEnd: key.slice(-4) };
    if (typeof scheduleSync === "function") scheduleSync(800);
    ok = true;
  } catch (e) { notify(errText(e)); }
  renderTsUi();
  return ok;
}
async function refreshTsDevice() {
  try { tsDevice = await invoke("tailscale_local_status"); } catch (_) { tsDevice = { platform: "linux", installed: false }; }
  renderTsUi();
}
async function runTsSetup() {
  if (tsSetupBusy) return;
  tsSetupBusy = true; tsSetupMsg = "Avvio configurazione…";
  $("btnTsDevice").disabled = true;
  renderTsUi();
  try {
    tsDevice = await invoke("tailscale_local_setup");
    notify("Tailscale collegato su questo PC.", "ok");
  } catch (e) {
    notify(errText(e), "warn");
    try { tsDevice = await invoke("tailscale_local_status"); } catch (_) {}
  } finally {
    tsSetupBusy = false; tsSetupMsg = "";
    $("btnTsDevice").disabled = false;
    renderTsUi();
  }
}
async function loadTsPref() {
  try {
    const all = (await invoke("prefs_get")) || [];
    const p = all.find((x) => x.id === "tailscale");
    if (p) tsPref = tsFrom(p);
    const idle = all.find((x) => x.id === "idle_shutdown");
    const idleSel = $("selectIdleShutdown");
    if (idle && idleSel) {
      const m = String(Number(idle.minutes || 0));
      if ([...idleSel.options].some((o) => o.value === m)) idleSel.value = m;
    }
  } catch (_) {}
  renderTsUi();
}
window.loadTsPref = loadTsPref;
window.renderTsUi = renderTsUi;
function wireTailscale() {
  const chk = $("chkTailscale");
  if (!chk) return;
  chk.addEventListener("change", () => {
    tsPref.enabled = chk.checked;
    saveTsPref();
    if (chk.checked) refreshTsDevice().then(() => {
      // switched on with Tailscale missing / offline on this PC: install and connect it right away
      if (tsDevice && tsDevice.platform !== "android" && !tsDevice.online) runTsSetup();
    });
  });
  const save = async () => {
    const v = $("tsKeyInput").value.trim();
    if (v && !v.startsWith("tskey-")) { notify("La chiave Tailscale inizia con \"tskey-\": copia quella mostrata dopo “Generate key”."); return; }
    if (!v) {
      if (!tsPref.hasKey) { $("tsKeyInput").focus(); return; }
      if (!(await askConfirm("Togliere la chiave Tailscale salvata? Senza, approvi ogni GPU con un clic.", "Togli"))) return;
      if (await saveTsPref("")) notify("Chiave Tailscale tolta.", "ok");
      return;
    }
    if (await saveTsPref(v)) { $("tsKeyInput").value = ""; notify("Chiave Tailscale salvata.", "ok"); }
  };
  $("btnTsKeySave").addEventListener("click", save);
  $("tsKeyInput").addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
  $("btnTsPaste").addEventListener("click", async () => {
    try {
      const t = (await navigator.clipboard.readText()).trim();
      if (!t) { notify("Gli appunti sono vuoti: copia prima la chiave da Tailscale.", "warn"); return; }
      $("tsKeyInput").value = t;
      save();
    } catch (_) { notify("Non riesco a leggere gli appunti: incolla la chiave nel campo (Ctrl+V) e premi Salva.", "warn"); $("tsKeyInput").focus(); }
  });
  $("btnTsKeys").addEventListener("click", () => openExternal(TS_KEYS_URL));
  $("btnTsDevice").addEventListener("click", (e) => { const u = e.currentTarget.dataset.url; if (u) openExternal(u); else runTsSetup(); });
  listen("ts-setup", (ev) => { tsSetupMsg = String(ev.payload || ""); renderTsUi(); });
  // coming back from the browser / terminal: re-check this device
  document.addEventListener("visibilitychange", () => { if (!document.hidden && tsPref.enabled) refreshTsDevice(); });
  loadTsPref().then(() => { if (tsPref.enabled) refreshTsDevice(); });
}
function buildSelectMenu(selectId, menuId, grouped) {
  const sel = $(selectId);
  const menu = $(menuId);
  if (!sel || !menu) return;
  menu.innerHTML = "";
  let lastTag = null;
  const hidden = grouped ? hiddenModels() : new Set();
  for (const opt of sel.options) {
    if (hidden.has(opt.value) && opt.value !== sel.value) continue;
    const { tag, name } = grouped ? splitModelLabel(opt.textContent) : { tag: "", name: opt.textContent };
    if (grouped && tag !== lastTag) {
      const h = document.createElement("div");
      h.className = "dd-title";
      h.textContent = tag === "LLM" ? "Chat (LLM)" : tag || "Altro";
      menu.appendChild(h);
      lastTag = tag;
    }
    const it = document.createElement("button");
    it.className = "dd-item";
    it.setAttribute("role", "option");
    it.dataset.value = opt.value;
    const disabled = !!opt.disabled;
    if (disabled) {
      it.disabled = true;
      it.classList.add("dd-disabled");
      it.setAttribute("aria-disabled", "true");
    }
    // "… · ⚠ LoRA per X, non avviabile": the warning goes on its own line, in amber
    const [plain, warnTxt] = String(name).split(" · ⚠ ");
    const t = document.createElement("span");
    t.textContent = plain;
    it.appendChild(t);
    if (warnTxt) {
      it.classList.add("is-warn");
      const w = document.createElement("small");
      w.className = "dd-warn";
      w.textContent = `⚠ ${warnTxt}`;
      t.appendChild(document.createElement("br"));
      t.appendChild(w);
    }
    if (disabled && opt.dataset.planBadge) {
      const b = document.createElement("small");
      b.className = "dd-plan-badge";
      b.textContent = opt.dataset.planBadge;
      it.appendChild(b);
    }
    it.addEventListener("click", () => {
      if (it.disabled) return;
      closeDropdown();
      if (sel.value !== opt.value) {
        sel.value = opt.value;
        sel.dispatchEvent(new Event("change"));
      }
      syncCustomSelects();
      SoundFX.click();
    });
    menu.appendChild(it);
  }
  syncCustomSelects();
}
// Called by hub.js when the user adds or removes a model: rebuilds the model menu, keeping the selection.
function applyCatalogModels(models) {
  catalog.models = models;
  const sel = $("selectModel");
  const cur = sel.value;
  sel.innerHTML = "";
  for (const m of models) {
    const opt = document.createElement("option");
    opt.value = m.id;
    opt.textContent = m.label;
    sel.appendChild(opt);
  }
  const hidden = hiddenModels();
  const fallback = models.find((m) => !hidden.has(m.id)) || models[0];
  sel.value = models.some((m) => m.id === cur) ? cur : (fallback?.id || "");
  buildSelectMenu("selectModel", "ddModelMenu", true);
  if (typeof fillMediaSelectors === "function") fillMediaSelectors();
}
let lastGpuEligKey = "";
function applyGpuEligibility(eligibleList) {
  if (!catalog?.gpus?.length) return;
  const elig = Array.isArray(eligibleList) && eligibleList.length
    ? new Set(eligibleList.map((g) => String(g).toUpperCase()))
    : null;
  const key = elig ? [...elig].sort().join(",") : "";
  if (key === lastGpuEligKey && $("selectGpu")?.options.length === catalog.gpus.length) return;
  lastGpuEligKey = key;

  const sg = $("selectGpu");
  if (!sg) return;
  const cur = sg.value;
  catalog.gpus.forEach((g, idx) => {
    const opt = sg.options[idx];
    if (!opt) return;
    const gpus = Array.isArray(g.gpus) ? g.gpus : [];
    const availGpus = elig ? gpus.filter((x) => elig.has(String(x).toUpperCase())) : gpus;
    const available = !elig || availGpus.length > 0;
    opt.disabled = !available;
    opt.dataset.planBadge = available ? "" : "Non nel piano";
    if (idx === 0 && elig && availGpus.length > 0) {
      opt.textContent = `Auto (${availGpus.join(" → ")})`;
    } else {
      opt.textContent = g.label;
    }
  });
  // If the currently selected GPU is not available in this plan, fall back to Auto (index 0)
  const curOpt = sg.options[Number(cur)];
  if (curOpt && curOpt.disabled) {
    sg.value = "0";
    invoke("set_selected_gpu", { index: 0 }).catch((e) => notify(errText(e), "warn"));
  }
  buildSelectMenu("selectGpu", "ddGpuMenu", false);
  if (typeof updateMediaGpuEligibility === "function") updateMediaGpuEligibility(elig);
}
window.applyGpuEligibility = applyGpuEligibility;

function syncCustomSelects() {
  const sm = $("selectModel");
  if (sm && sm.selectedIndex >= 0) {
    const { tag, name } = splitModelLabel(sm.options[sm.selectedIndex].textContent);
    if ($("ddModelTxt")) $("ddModelTxt").textContent = name;
    $("ddModelBtn")?.classList.toggle("is-warn", name.includes(" · ⚠ "));
    if ($("ddModelTag")) { $("ddModelTag").textContent = tag || "—"; $("ddModelTag").style.display = tag ? "" : "none"; }
    document.querySelectorAll("#ddModelMenu .dd-item").forEach((it) => it.classList.toggle("selected", it.dataset.value === sm.value));
  }
  const sp = $("selectProfile");
  if (sp && sp.selectedIndex >= 0) {
    if ($("ddProfileTxt")) $("ddProfileTxt").textContent = sp.options[sp.selectedIndex].textContent;
    document.querySelectorAll("#ddProfileMenu .dd-item").forEach((it) => it.classList.toggle("selected", it.dataset.value === sp.value));
  }
  const sg = $("selectGpu");
  if (sg && sg.selectedIndex >= 0) {
    if ($("ddGpuTxt")) $("ddGpuTxt").textContent = sg.options[sg.selectedIndex].textContent;
    document.querySelectorAll("#ddGpuMenu .dd-item").forEach((it) => it.classList.toggle("selected", it.dataset.value === sg.value));
  }
}

const EFFORT_LABELS = { off: "Spento", minimal: "Minimo", low: "Basso", medium: "Medio", high: "Alto", xhigh: "Molto alto", max: "Massimo" };
const EFFORT_RANK = { minimal: 0, low: 1, medium: 2, high: 3, xhigh: 4, max: 5 };
const EFFORT_DEFAULT = ["off", "low", "medium", "high", "xhigh"];
// How the chat model reasons: { levels, off, reasons }, from its chat template (GPU) or its provider's list (API).
// null = not known yet → classic menu.
let effortInfo = null;
let effortInfoKey = "";
// Nearest level the model supports (ties go to the stronger one); "off" stays when the model allows it.
function nearestEffort(effort, info) {
  const levels = info.levels.length ? info.levels : EFFORT_DEFAULT.slice(1);
  if (levels.includes(effort) || (effort === "off" && info.off)) return effort;
  const want = effort === "off" ? -1 : EFFORT_RANK[effort] ?? 2;
  let best = null;
  for (const l of levels) {
    const r = EFFORT_RANK[l];
    if (r == null) continue;
    if (!best || Math.abs(r - want) < Math.abs(best.r - want) || (Math.abs(r - want) === Math.abs(best.r - want) && r > best.r)) best = { l, r };
  }
  return best ? best.l : levels[0];
}
function renderEffortMenu() {
  const info = effortInfo || { levels: [], off: true, reasons: true };
  const shown = info.levels.length ? info.levels : EFFORT_DEFAULT;
  document.querySelectorAll("#effortMenu .dd-item[data-effort]").forEach((c) => {
    const e = c.dataset.effort;
    c.hidden = !(e === "off" ? info.off : shown.includes(e));
  });
  const btn = $("effortBtn");
  if (btn) {
    btn.disabled = !info.reasons;
    btn.title = info.reasons ? "Livello di ragionamento" : "Questo modello risponde senza ragionare: non ha livelli da scegliere";
  }
  if (!snap) return;
  const cur = snap.reasoningEffort || "medium";
  const fit = effortInfo && info.reasons ? nearestEffort(cur, info) : cur;
  if (fit !== cur) {
    snap.reasoningEffort = fit;
    invoke("set_reasoning_effort", { effort: fit }).catch(() => {});
  }
  syncEffort(fit);
}
// Asks which reasoning levels the chat model supports, once per model (again when its provider's list changes).
function refreshEffortLevels(cs, llmReady) {
  const at = window.apiTarget;
  const key = at ? `api|${at.pid}|${at.model}|${at.think ?? "?"}` : llmReady ? `${cs.activeUrl}|${cs.activeModelId}` : "";
  if (key === effortInfoKey) {
    if (effortInfo) renderEffortMenu(); // a fresh snapshot may carry a level this model rejects
    return;
  }
  effortInfoKey = key;
  effortInfo = null;
  renderEffortMenu();
  if (!key) return;
  invoke("model_reasoning_levels").then((r) => {
    if (effortInfoKey !== key) return;
    effortInfo = r && Array.isArray(r.levels) ? r : null;
    renderEffortMenu();
  }).catch(() => { effortInfoKey = ""; });
}
function syncEffort(effort) {
  if ($("effortTxt")) $("effortTxt").textContent = effortInfo?.reasons === false ? "Non ragiona" : EFFORT_LABELS[effort] || "Medio";
  document.querySelectorAll("#effortMenu .dd-item[data-effort]").forEach((c) => c.classList.toggle("selected", c.dataset.effort === effort));
}

// ---- name of the model that answers, kept with each answer
const shortModel = (id) => String(id || "").split("/").pop().replace(/:free$/i, "");
function chatModelName() {
  const at = window.apiTarget;
  if (at) return `${shortModel(at.model)} · ${at.provider}`;
  const s = chatSnap();
  const m = s ? modelById(s.activeModelId) : null;
  return m?.badgeTag ? prettyModelLabel(m.badgeTag) : "";
}
// "openrouter/free" and the other routers choose a model each time: the real one is known at the end
async function noteRealModel(msg) {
  if (!msg.routed) return;
  const real = await invoke("answer_model", { messageId: msg.id }).catch(() => null);
  if (!real || real.startsWith("openrouter/")) return;
  msg.model = `${shortModel(real)} · ${msg.routed}`;
  if (Array.isArray(msg.versions) && msg.versions[msg.versionIdx]) msg.versions[msg.versionIdx].model = msg.model;
}

// --- Synthesized Web Audio UI Sound Engine (zero external files) ---
// "Goccia" sound set: soft, round water drops (a short upward glide with a light overtone) in a small synthesized
// room. Everything is generated with Web Audio: no files.
const SoundFX = (() => {
  let ctx = null;
  let bus = null; // dry + room
  let quietAt = 0, quietTimer = null;
  // The audio engine works even in silence (5-6% of a processor core): it sleeps when the last sound has faded
  function sleepAfter(seconds) {
    quietAt = Math.max(quietAt, performance.now() + seconds * 1000 + 1700); // the room's tail
    clearTimeout(quietTimer);
    quietTimer = setTimeout(() => { if (ctx?.state === "running") ctx.suspend().catch(() => {}); }, quietAt - performance.now());
  }
  function getCtx() {
    if (!soundEnabled) return null;
    try {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return null;
      if (!ctx) {
        ctx = new AC();
        const comp = ctx.createDynamicsCompressor();
        comp.threshold.value = -14; comp.ratio.value = 3; comp.attack.value = 0.003; comp.release.value = 0.15;
        comp.connect(ctx.destination);
        const master = ctx.createGain();
        master.gain.value = 0.94;
        master.connect(comp);
        // small room: a short decaying stereo noise impulse
        const len = Math.floor(ctx.sampleRate * 1.6);
        const ir = ctx.createBuffer(2, len, ctx.sampleRate);
        for (let ch = 0; ch < 2; ch++) {
          const d = ir.getChannelData(ch);
          for (let i = 0; i < len; i++) {
            const t = i / ctx.sampleRate;
            d[i] = (Math.random() * 2 - 1) * Math.exp(-t * 4.5) * Math.min(1, t / 0.012);
          }
        }
        const room = ctx.createConvolver(); room.buffer = ir;
        const lp = ctx.createBiquadFilter(); lp.type = "lowpass"; lp.frequency.value = 4200;
        const wet = ctx.createGain(); wet.gain.value = 0.22;
        room.connect(lp); lp.connect(wet); wet.connect(master);
        bus = ctx.createGain();
        bus.connect(master); bus.connect(room);
      }
      if (ctx.state === "suspended") ctx.resume().catch(() => {});
      return ctx;
    } catch (_) {
      return null;
    }
  }
  // one note: from f to `to` within `glide` seconds, then it fades out in `dur`
  function tone(f, ms, dur, vol, { to, glide = dur, a = 0.004 } = {}) {
    const c = getCtx();
    if (!c) return;
    const t = c.currentTime + 0.02 + ms / 1000;
    const x = c.createOscillator();
    const g = c.createGain();
    x.frequency.setValueAtTime(f, t);
    if (to) x.frequency.exponentialRampToValueAtTime(to, t + glide);
    g.gain.setValueAtTime(0, t);
    g.gain.linearRampToValueAtTime(vol, t + a);
    g.gain.exponentialRampToValueAtTime(0.0001, t + a + dur);
    g.gain.linearRampToValueAtTime(0, t + a + dur + 0.01);
    x.connect(g); g.connect(bus);
    x.start(t); x.stop(t + a + dur + 0.03);
    sleepAfter(ms / 1000 + a + dur + 0.1);
  }
  function drop(f, ms, vol, dur = 0.12) {
    tone(f * 0.62, ms, dur, vol, { to: f, glide: 0.035, a: 0.002 });
    tone(f * 2.01, ms + 18, dur * 0.5, vol * 0.12, { a: 0.002 });
  }
  return {
    click() { drop(760, 0, 0.158, 0.07); },
    send() { drop(620, 0, 0.178, 0.1); drop(1100, 85, 0.142, 0.16); },
    search() { drop(1250, 0, 0.085, 0.06); drop(1560, 90, 0.078, 0.07); },
    done() { drop(784, 0, 0.158, 0.4); drop(1175, 130, 0.134, 0.7); },
    ready() { [523, 659, 784, 1047].forEach((f, i) => drop(f, i * 105, 0.134, 0.5 + i * 0.15)); },
    compact() { [1100, 820, 600].forEach((f, i) => drop(f, i * 75, 0.114, 0.1 + i * 0.05)); },
    error() { tone(420, 0, 0.16, 0.17, { to: 250, glide: 0.12 }); tone(330, 170, 0.26, 0.17, { to: 175, glide: 0.2 }); },
  };
})();

// Haptic feedback on the phone (Android system vibration, light like the keyboard's). Switch in Settings →
// Aspetto. Buttons tap, sending and finishing confirm, errors buzz; while an answer streams, every piece of
// text that arrives gives a tiny tick, so the rhythm follows the model's speed (at most ~22 ticks a second).
const Haptic = (() => {
  const bridge = () => (typeof window.AndroidPowerBridge?.haptic === "function" ? window.AndroidPowerBridge : null);
  const on = () => localStorage.getItem("haptics") !== "0";
  let lastTick = 0;
  function fire(kind) {
    if (!on() || document.hidden) return;
    try { bridge()?.haptic(kind); } catch (_) {}
  }
  return {
    available: () => !!bridge(),
    fire,
    tick() {
      const t = performance.now();
      if (t - lastTick < 45) return;
      lastTick = t;
      fire("tick");
    },
  };
})();
window.Haptic = Haptic;
// every interface sound also gives its touch (also with the sounds off)
for (const [k, kind] of Object.entries({ click: "tap", send: "send", search: "tap", done: "done", ready: "done", compact: "tap", error: "error" })) {
  const play = SoundFX[k];
  SoundFX[k] = (...a) => { Haptic.fire(kind); return play(...a); };
}

function updateSoundButton() {
  const b = $("btnSoundToggle");
  if (!b) return;
  const l = $("soundLabel");
  if (l) l.textContent = soundEnabled ? "Suoni attivi" : "Suoni disattivati";
  b.classList.toggle("off", !soundEnabled);
}

function fmtTok(n) {
  if (!n || n <= 0) return "0";
  if (n >= 1e6) return `${+(n / 1e6).toFixed(2)}M`; // 1048576 → "1.05M", 2000000 → "2M"
  if (n >= 1000) return `${(n / 1000).toFixed(n >= 10000 ? 0 : 1)}k`;
  return String(Math.round(n));
}

function estimateHistoryTokens() {
  let chars = (customSystemPrompt || "").length + 400;
  let imgs = 0;
  for (const m of chatHistory) {
    chars += (m.content || "").length + (m.reasoning || "").length;
    if (m.files) {
      for (const f of m.files) chars += (f.textContent || "").length;
    }
    if (m.images) imgs += m.images.length;
  }
  const draft = $("chatInput")?.value || "";
  chars += draft.length;
  return Math.ceil(chars / 3.8) + imgs * 1024 + pendingAttachments.reduce((t, a) => t + attachmentTokens(a), 0);
}

// Compaction starts by itself above this share of the window (like Claude): leaves room for the summary + the next turn
const AUTO_COMPACT_PCT = 80;
let autoCompactOn = localStorage.getItem("autoCompact") !== "false";

// How the window is used (Claude style): instructions + tools, conversation, attachments, free
function contextBreakdown() {
  const sys = Math.ceil(((customSystemPrompt || "").length + 1600) / 3.8) + (agentModeEnabled ? 2600 : 900);
  let att = 0, conv = 0, imgs = 0;
  for (const m of chatHistory) {
    conv += (m.content || "").length;
    for (const it of m.timeline || []) if (it.t === "note" || it.t === "user") conv += (it.text || "").length;
    for (const f of m.files || []) att += (f.textContent || "").length;
    imgs += (m.images || []).length;
  }
  conv += ($("chatInput")?.value || "").length;
  const attTok = Math.ceil(att / 3.8) + imgs * 1024 + pendingAttachments.reduce((t, a) => t + attachmentTokens(a), 0);
  let convTok = Math.ceil(conv / 3.8);
  // real count from the server: what is not instructions or attachments is conversation + tool results
  const real = chatHistory.length ? lastRealContextTokens : 0;
  if (real > sys + attTok + convTok) convTok = real - sys - attTok;
  return { sys, conv: convTok, att: attTok };
}

// The session that runs the chat LLM: main one, or the second session when only that one has an LLM
function chatSnap() {
  const m = typeof mediaSnap !== "undefined" ? mediaSnap : null;
  const isLlm = (x) => x && x.isRunning && x.activeUrl && catalog.models.find((mm) => mm.id === x.activeModelId)?.category === "llm";
  if (!isLlm(snap) && isLlm(m)) return { ...m, isChatStreaming: !!snap?.isChatStreaming, isSignedIn: snap?.isSignedIn };
  return snap;
}

// The context window of the chat model: the API model's (from its provider's list, or typed by the user),
// else the one llama.cpp reports for the GPU model. `known` false = an estimate (shown with "~").
function chatCtxInfo() {
  const at = window.apiTarget;
  if (at) return at.ctx > 0 ? { max: at.ctx, known: true } : { max: 131072, known: false };
  const s = chatSnap();
  return s?.activeCtx > 0 ? { max: s.activeCtx, known: true } : { max: 131072, known: false };
}

let ctxMeterTimer = 0;
/** During an answer: at most twice a second. */
function liveContextMeter() {
  if (!ctxMeterTimer) ctxMeterTimer = setTimeout(() => { ctxMeterTimer = 0; updateContextMeter(); }, 500);
}
function updateContextMeter(hintText = null) {
  const snap = chatSnap();
  const lbl = $("ctxLabel");
  const bar = $("ctxBarFill");
  const hint = $("ctxHint");
  const btnCompact = $("btnCompactChat");
  if (!lbl || !bar) return;

  const est = chatHistory.length === 0 && !($("chatInput")?.value) && pendingAttachments.length === 0
    ? 0
    : estimateHistoryTokens();
  const used = Math.max(est, chatHistory.length > 0 ? lastRealContextTokens : 0);
  const ci = chatCtxInfo();
  const maxCtx = ci.max;
  const maxStr = ci.known ? fmtTok(maxCtx) : `~${fmtTok(maxCtx)}`;
  const pct = Math.min(100, Math.round((used / maxCtx) * 100));

  lbl.textContent = `${fmtTok(used)} / ${maxStr} token usati (${pct}%)`;
  bar.style.width = `${pct}%`;
  const bd = $("ctxBreakdown");
  if (bd) {
    const b = chatHistory.length || pendingAttachments.length ? contextBreakdown() : { sys: 0, conv: 0, att: 0 };
    const tot = Math.max(1, b.sys + b.conv + b.att);
    const scale = used / tot; // keep the parts consistent with the total shown
    const rows = [
      ["sys", "Istruzioni e strumenti", b.sys * scale],
      ["conv", "Conversazione e risultati", b.conv * scale],
      ["att", "Allegati", b.att * scale],
      ["free", "Libero", Math.max(0, maxCtx - used)],
    ];
    $("ctxSeg").innerHTML = rows.slice(0, 3).map(([k, , v]) => `<i class="seg-${k}" style="width:${(v / maxCtx) * 100}%"></i>`).join("") +
      `<b class="seg-mark" style="left:${AUTO_COMPACT_PCT}%" title="Compattazione automatica"></b>`;
    bd.innerHTML = rows.map(([k, name, v]) => `<div class="ctx-row"><i class="dot seg-${k}"></i><span>${name}</span><span class="ctx-num">${fmtTok(Math.round(v))} · ${((v / maxCtx) * 100).toFixed(1)}%</span></div>`).join("") +
      `<label class="ctx-auto"><input type="checkbox" id="ctxAutoChk" ${autoCompactOn ? "checked" : ""}/> Compatta da sola al ${AUTO_COMPACT_PCT}%</label>`;
    $("ctxAutoChk")?.addEventListener("change", (e) => { autoCompactOn = e.target.checked; localStorage.setItem("autoCompact", String(autoCompactOn)); });
  }
  const ring = $("ctxRingFg");
  if (ring) {
    ring.setAttribute("stroke-dasharray", `${Math.max(pct, 1)} 100`);
    ring.classList.toggle("warn", pct >= 70 && pct < 88);
    ring.classList.toggle("danger", pct >= 88);
  }
  if ($("ctxPillTxt")) $("ctxPillTxt").textContent = `${pct}%`;
  window.ChatStatus?.sync();
  $("ctxPill")?.classList.toggle("pulse-warn", pct >= 70);
  bar.classList.remove("warn", "danger");
  if (pct >= 88) bar.classList.add("danger");
  else if (pct >= 70) bar.classList.add("warn");

  if (hint && hintText !== null) {
    hint.textContent = hintText;
  }
  if (btnCompact) {
    const activeModel = snap ? modelById(snap.activeModelId) : null;
    const llmReady = (snap?.isRunning && activeModel?.category === "llm") || !!window.apiTarget;
    btnCompact.disabled = isCompacting || !llmReady || !!snap?.isChatStreaming || chatHistory.length < 2;
    btnCompact.classList.toggle("pulse-warn", pct >= 70 && !btnCompact.disabled);
  }
}

function contextPct() {
  const maxCtx = chatCtxInfo().max;
  const used = Math.max(estimateHistoryTokens(), chatHistory.length > 0 ? lastRealContextTokens : 0);
  return (used / maxCtx) * 100;
}

async function maybeAutoCompact() {
  if (!autoCompactOn || isCompacting || snap?.isChatStreaming || chatHistory.length < 4) return false;
  if (contextPct() < AUTO_COMPACT_PCT) return false;
  await compactChat(true);
  return true;
}

async function compactChat(auto = false) {
  const snap = chatSnap();
  if (isCompacting || snap?.isChatStreaming || chatHistory.length < 2) return;
  const beforeTokens = Math.max(estimateHistoryTokens(), lastRealContextTokens);
  isCompacting = true;
  const btn = $("btnCompactChat");
  if (btn) {
    btn.disabled = true;
    btn.textContent = "Compattazione…";
  }
  updateContextMeter("Compattazione AI in corso...");

  try {
    // Keep last 2 messages verbatim when conversation has >= 4 messages, otherwise compact everything
    const keepTail = chatHistory.length >= 4 ? 2 : 0;
    const toCompact = keepTail > 0 ? chatHistory.slice(0, -keepTail) : chatHistory.slice();
    const tail = keepTail > 0 ? chatHistory.slice(-keepTail) : [];

    // the last summary is updated, not summarised again; the user's messages are kept word for word by the
    // app; a long transcript is read in chunks on the Rust side (nothing is cut here)
    const previous = toCompact.filter((m) => m.role === "compacted").map((m) => m.content || "").pop() || "";
    const lastCmp = toCompact.map((m) => m.role).lastIndexOf("compacted");
    const fresh = toCompact.slice(lastCmp + 1);
    const userMessages = fresh.filter((m) => m.role === "user" && (m.content || "").trim()).map((m) => m.content.trim());
    const transcript = fresh
      .filter((m) => m.role === "user" || m.role === "assistant")
      .map((m) => {
        const who = m.role === "user" ? "Utente" : "Assistente";
        const files = (m.files || []).map((f) => f.name || f.path).filter(Boolean);
        return `[${who}]${files.length ? ` (allegati: ${files.join(", ")})` : ""}\n${m.role === "assistant" && condensedSteps(m) ? `(passi fatti)\n${condensedSteps(m)}\n` : ""}${m.content || ""}`;
      })
      .join("\n\n");

    const summary = await invoke("compact_chat_context", { transcript, previous, userMessages });
    chatHistory = [
      {
        id: `cmp-${Date.now()}`,
        role: "compacted",
        content: summary,
        images: [],
        files: [],
        reasoning: "",
        isStreaming: false,
        auto,
      },
      ...tail,
    ];
    lastRealContextTokens = 0;
    const afterTokens = estimateHistoryTokens();
    chatHistory[0].beforeTokens = beforeTokens;
    chatHistory[0].afterTokens = afterTokens;
    const savedPct = beforeTokens > 0 ? Math.max(0, Math.round((1 - afterTokens / beforeTokens) * 100)) : 0;
    SoundFX.compact();
    renderChat();
    persistChats();
    updateContextMeter(`✓ Compattato: ${fmtTok(beforeTokens)} → ${fmtTok(afterTokens)} (-${savedPct}%)`);
  } catch (e) {
    SoundFX.error();
    updateContextMeter(`⚠ ${e}`);
    notify(`Compattazione contesto fallita: ${errText(e)}`);
  } finally {
    isCompacting = false;
    if (btn) btn.textContent = "Compatta con riassunto";
    updateContextMeter();
  }
}

function openExternal(url) {
  if (!url) return;
  if (window.__TAURI__?.opener?.openUrl) {
    window.__TAURI__.opener.openUrl(url).catch(() => window.open(url, "_blank"));
  } else {
    window.open(url, "_blank");
  }
}

// --- File actions: Android uses the native FileProvider bridge (MainActivity.kt), Linux uses xdg-open ---
function androidBridge() {
  const b = window.AndroidFileBridge;
  return b && typeof b.openFile === "function" ? b : null;
}

async function openLocalPath(path) {
  const br = androidBridge();
  if (br) {
    const r = String(br.openFile(path));
    if (r === "ok") return;
    throw new Error(r.replace(/^err:/, ""));
  }
  await invoke("open_local_file", { path });
}

function saveToDownloads(path) {
  const br = androidBridge();
  if (!br) return;
  const r = String(br.saveToDownloads(path));
  if (r.startsWith("ok:")) {
    notify(`Salvato in ${r.slice(3)}`, "ok");
    SoundFX.done();
  } else {
    notify(`Salvataggio in Download fallito: ${r.replace(/^err:/, "")}`);
  }
  return r;
}

// "● GPU ATTIVA: A100 · PREMI AVVIA SERVER" -> "GPU attiva: A100 · premi avvia server" (keeps acronyms)
const KEEP_UPPER = /^(GPU|LLM|VRAM|RAM|CPU|API|URL|AI|DSH|HF|T4|L4|A100|H100|G4|MTP|MOE|GB|TB|LTX|UD|Q\d\w*|\d+(?:[KMB]|GB)?|\d+x)$/i;
const PROPER = { colab: "Colab", google: "Google", qwen4: "Qwen4", qwen: "Qwen", gemma: "Gemma", wan: "Wan", chroma: "Chroma", civitai: "CivitAI", deepseek: "DeepSeek", comfyui: "ComfyUI" };
function prettyModelLabel(t) { return prettyStatus(String(t || "").replace(/^LLM · /, "")); }
function prettyStatus(t) {
  const raw = String(t || "").replace(/^●\s*/, "").trim();
  const up = (raw.match(/[A-ZÀ-Ù]/g) || []).length, low = (raw.match(/[a-zà-ù]/g) || []).length;
  if (!raw || up <= low) return raw.replace(/\.\.\.$/, "…");
  const words = raw.split(/(\s+|·|:|\(|\)|\/)/);
  let first = true;
  return words.map((w) => {
    if (!/[a-zà-ù0-9]/i.test(w)) return w;
    const lw = w.toLowerCase().replace(/\.\.\.$/, "");
    const tail = w.endsWith("...") ? "…" : "";
    let out;
    if (PROPER[lw]) out = PROPER[lw];
    else if (KEEP_UPPER.test(lw)) out = lw.toUpperCase();
    else if (/\d/.test(lw)) out = lw[0].toUpperCase() + lw.slice(1);
    else out = first ? lw[0].toUpperCase() + lw.slice(1) : lw;
    first = false;
    return out + tail;
  }).join("").replace(/(\d+)K CTX/i, "$1k ctx").replace(/\.\.\.$/, "…");
}

function modelById(id) {
  return catalog.models.find((m) => m.id === id) || catalog.models[0];
}

// A new line is added at the end, without rewriting the whole log. It follows the newest line only while
// you are already at the bottom: scrolled up to read, it stays where you are (and so does the page).
const LOG_MAX_LINES = 2000;
function appendLogLine(line) {
  const box = $("logBox");
  if (!box) return;
  const atEnd = box.scrollHeight - box.scrollTop - box.clientHeight < 24;
  box.appendChild(document.createTextNode((box.firstChild ? "\n" : "") + line));
  while (box.childNodes.length > LOG_MAX_LINES) box.firstChild.remove();
  if (atEnd) box.scrollTop = box.scrollHeight;
}

// Visible notices: errors used to land only in the Server tab console (invisible from the chat) or be
// swallowed silently. notify() shows a toast wherever the user is and also keeps the console line.
function errText(e) {
  const t = e && e.message ? e.message : String(e ?? "errore sconosciuto");
  return t.replace(/^Error:\s*/, "").replace(/^err:/, "").trim() || "errore sconosciuto";
}

// Notices sit in the content column: right edge on the open tab's content, just under the top bar
function placeToastHost() {
  const host = $("toastHost");
  if (!host) return;
  if (window.innerWidth <= 600) { host.style.right = ""; host.style.top = ""; return; }
  const panel = document.querySelector(".tab-panel.active");
  if (!panel) return;
  const vis = (e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.height > 0 && b.top < window.innerHeight; };
  const bar = document.querySelector(".topbar");
  let floor = (bar ? bar.getBoundingClientRect().bottom : 56) - 12; // the top bar has inner padding: tiles may start a bit above its box
  let right = 0, top = Infinity;
  const col = panel.querySelector(".composer-card"); // chat: the message column, under the chat header
  if (col && vis(col)) {
    right = col.getBoundingClientRect().right;
    const head = panel.querySelector(".chat-header");
    if (head && vis(head)) floor = head.getBoundingClientRect().bottom + 8;
    top = floor;
  } else {
    for (const c of panel.children) {
      if (!vis(c)) continue;
      const b = c.getBoundingClientRect();
      right = Math.max(right, b.right);
      top = Math.min(top, b.top);
    }
  }
  if (!right) right = window.innerWidth - 12;
  host.style.right = `${Math.max(12, Math.round(window.innerWidth - right))}px`;
  host.style.top = `${Math.round(Math.max(floor, Math.min(top, floor + 40)))}px`;
}
window.addEventListener("resize", () => placeToastHost());

function notify(message, level = "error", ms = null) {
  const icon = { error: "⚠", warn: "⚠", info: "ℹ", ok: "✓" }[level] || "ℹ";
  appendLogLine(`${icon} ${message}`);
  // a sign-in is needed: a window that offers to do it, instead of a notice that goes away
  if ((level === "error" || level === "warn") && Access.fromMessage(message, /^Avvio non riuscito/.test(message) ? () => $("btnStart").click() : null)) return;
  let host = $("toastHost");
  if (!host) {
    host = document.createElement("div");
    host.id = "toastHost";
    host.className = "toast-host";
    document.body.appendChild(host);
  }
  placeToastHost();
  // the same message twice in a row only refreshes the existing toast
  const last = host.lastElementChild;
  if (last && last.dataset.msg === message) {
    clearTimeout(Number(last.dataset.timer));
    last.dataset.timer = String(setTimeout(() => last.remove(), ms ?? 7000));
    return;
  }
  const el = document.createElement("div");
  el.className = `toast toast-${level}`;
  el.dataset.msg = message;
  el.setAttribute("role", level === "error" ? "alert" : "status");
  el.innerHTML = `<span class="toast-icon">${icon}</span><span class="toast-text"></span><button class="toast-x" aria-label="Chiudi">×</button>`;
  el.querySelector(".toast-text").textContent = message;
  el.addEventListener("click", () => el.remove());
  host.appendChild(el);
  while (host.children.length > 4) host.firstElementChild.remove();
  el.dataset.timer = String(setTimeout(() => el.remove(), ms ?? (level === "error" ? 9000 : 6000)));
  if (level === "error" && typeof SoundFX !== "undefined") SoundFX.error();
}

// Safety net: anything that still throws without a handler becomes a visible notice instead of nothing
window.addEventListener("unhandledrejection", (ev) => {
  notify(errText(ev.reason), "error");
});

// Android: keep the app alive (foreground service + CPU/Wi-Fi locks) while something is working,
// so turning the screen off never freezes the app or drops its connection mid-generation.
let keepAliveState = "";
function updateKeepAlive(s) {
  const br = window.AndroidPowerBridge;
  if (!br || typeof br.setBusy !== "function") return;
  const gen = !!s.metrics?.genActive;
  let label = "";
  if (s.isStarting) label = "Avvio del modello sulla GPU in corso";
  else if (s.isChatStreaming) label = "Risposta della chat in corso";
  else if (gen) label = `Generazione in corso · ${s.metrics.genPct || 0}%`;
  const key = label ? label.replace(/ · \d+%$/, "") : "";
  if (key === keepAliveState) return;
  keepAliveState = key;
  try {
    br.setBusy(!!label, label || "");
  } catch (_) {}
}

function renderSnapshot(s) {
  updateKeepAlive(s);
  if (!prevIsRunning && s.isRunning) {
    SoundFX.ready();
  }
  prevIsRunning = !!s.isRunning;
  snap = s;
  try { renderTsUi(); } catch (_) {}
  $("platformBadge").textContent = ((s.platform || "linux") === "android" ? "Android" : s.platform === "windows" ? "Windows" : "Linux") + (appVersion ? ` · ${appVersion}` : "");

  // Auth button
  const btnAuth = $("btnAuth");
  if (s.isSignedIn) {
    btnAuth.textContent = "Esci Google";
    btnAuth.classList.remove("accent");
  } else {
    btnAuth.textContent = "Login Google";
    btnAuth.classList.add("accent");
  }

  // CivitAI indicator
  const civ = $("btnCivitai")?.querySelector("span");
  if (civ) civ.textContent = s.hasCivitaiToken ? "CivitAI · token salvato" : "CivitAI · aggiungi token";
  const hf = $("btnHf")?.querySelector("span");
  if (hf) hf.textContent = s.hasHfToken ? "Hugging Face · token salvato" : "Hugging Face · aggiungi token";

  // DeepSeek Harness button & embedded tab (Linux PCs with ~/.local/bin/dsh only)
  $("dshRowServer").style.display = s.hasDsh ? "flex" : "none";
  if ($("dshInstallRow")) $("dshInstallRow").style.display = !s.hasDsh && (s.platform || "linux") === "linux" ? "flex" : "none";
  $("btnOpenDshChat").style.display = s.hasDsh ? "inline-block" : "none";
  $("navDsh").style.display = s.hasDsh ? "inline-block" : "none";

  // Status badge
  const badge = $("statusBadge");
  badge.textContent = prettyStatus(s.badgeText);
  badge.className = `badge ${s.badgeStyle}`;
  // the whole status tile changes colour when the server is ready, so it is noticed at a glance
  const stCard = badge.closest(".status-card, .card");
  if (stCard) {
    const ready = String(s.badgeStyle).toLowerCase() === "running";
    if (ready && !stCard.classList.contains("is-ready") && stCard.dataset.wasReady === "0") stCard.classList.add("just-ready");
    stCard.classList.toggle("is-ready", ready);
    stCard.classList.toggle("is-warn", String(s.badgeStyle).toLowerCase() === "warn");
    stCard.dataset.wasReady = ready ? "1" : "0";
    if (ready) setTimeout(() => stCard.classList.remove("just-ready"), 1600);
  }
  $("usageText").textContent = s.usageSummary || "N/D";

  // Session row
  if (s.sessionCostText || s.activeHardware) {
    $("sessionRow").style.display = "flex";
    $("sessionCostText").textContent = s.sessionCostText || "";
    $("activeHwText").textContent = s.activeHardware || "";
  } else {
    $("sessionRow").style.display = "none";
  }

  // URL row
  if (s.activeUrl) {
    $("urlRow").style.display = "flex";
    $("activeUrlText").textContent = s.activeUrl;
  } else {
    $("urlRow").style.display = "none";
  }

  // Selectors (never fight the user while a dropdown is open or a choice is being sent)
  const selBusy = Date.now() < selectionLockUntil
    || document.activeElement === $("selectModel")
    || document.activeElement === $("selectGpu");
  if (!selBusy) {
    if ($("selectModel").value !== s.selectedModelId) {
      $("selectModel").value = s.selectedModelId;
    }
    if (String($("selectGpu").value) !== String(s.selectedGpuIndex)) {
      $("selectGpu").value = String(s.selectedGpuIndex);
    }
  }
  if (s.isSignedIn && Array.isArray(s.eligibleGpus) && s.eligibleGpus.length) {
    applyGpuEligibility(s.eligibleGpus);
  } else if (!s.isSignedIn && lastGpuEligKey) {
    applyGpuEligibility([]);
  }
  if (!openDropdown) syncCustomSelects();
  const uiModelId = $("selectModel").value || s.selectedModelId;

  // Buttons
  const btnStart = $("btnStart");
  const btnStop = $("btnStop");
  btnStart.disabled = !s.isSignedIn || s.isStarting || s.isStopping;
  if (s.isStarting) {
    btnStart.textContent = "Avvio in corso…";
  } else if (s.isRunning && uiModelId !== s.activeModelId) {
    btnStart.textContent = "Cambia modello";
    btnStart.title = "Cambia modello (stessa GPU)";
  } else if (s.isRunning) {
    btnStart.textContent = "Riavvia modello";
  } else {
    btnStart.textContent = "Avvia server";
  }
  btnStart.classList.toggle("busy", !!s.isStarting);

  btnStop.textContent = s.isStopping ? "Spegnimento…" : "Spegni";
  btnStop.title = s.stopBtnLabel || "Spegni la GPU (0 crediti)";
  btnStop.disabled = s.isStopping || (!s.isRunning && !s.isStarting && !s.activeEndpoint);

  // Metrics: percentage in large, the detail on its own fixed line, so the tiles never change height
  const m = s.metrics || {};
  const gauge = (id, pct, sub = "") => {
    const p = pct == null ? null : Math.max(0, Math.min(100, Math.round(pct)));
    $(`${id}Text`).textContent = p == null ? "—" : `${p}%`;
    $(`${id}Sub`).textContent = p == null ? "" : sub;
    $(`${id}Bar`).style.width = `${p || 0}%`;
  };
  const vram = m.vramUsedMb != null && m.vramTotalMb;
  gauge("mVram", vram ? (m.vramUsedMb / m.vramTotalMb) * 100 : null, vram ? `${(m.vramUsedMb / 1024).toFixed(1)} / ${(m.vramTotalMb / 1024).toFixed(1)} GB` : "");
  gauge("mGpu", m.gpuUtil, m.gpuTempC != null ? `${m.gpuTempC} °C` : "");
  gauge("mCpu", m.cpuPct);
  const ram = m.ramUsedGb != null && m.ramTotalGb;
  gauge("mRam", ram ? (m.ramUsedGb / m.ramTotalGb) * 100 : null, ram ? `${m.ramUsedGb.toFixed(1)} / ${m.ramTotalGb.toFixed(0)} GB` : "");
  // disk activity: how busy the disk is + read/write speed (not the free space)
  const mbs = (v) => (v == null ? "—" : v >= 100 ? `${Math.round(v)}` : v.toFixed(1));
  gauge("mIo", m.diskBusyPct, `↓ ${mbs(m.diskReadMbs)}  ↑ ${mbs(m.diskWriteMbs)} MB/s`);
  const ssd = m.diskUsedGb != null && m.diskTotalGb != null;
  gauge("mSsd", ssd ? (m.diskPct != null ? m.diskPct : (m.diskUsedGb / m.diskTotalGb) * 100) : null, ssd ? `${m.diskUsedGb.toFixed(1)} / ${m.diskTotalGb.toFixed(0)} GB` : "");

  const eta = m.genEtaSec != null ? ` · ETA ${m.genEtaSec}s` : "";
  $("mGenText").textContent = m.genActive ? `${m.genStage && m.genStage !== "Generazione" ? `${m.genStage} ` : ""}${m.genPct}%${eta}` : (m.genStage || "In attesa");
  $("mGenBar").style.width = m.genActive ? `${Math.min(100, m.genPct)}%` : "0%";
  // resource bars take a colour from how full they are: calm, then amber from 70%, red from 90%
  for (const id of ["mVramBar", "mGpuBar", "mCpuBar", "mRamBar", "mIoBar", "mSsdBar"]) {
    const b = $(id);
    if (!b) continue;
    const p = parseFloat(b.style.width) || 0;
    b.dataset.level = p >= 90 ? "hot" : p >= 70 ? "warm" : p > 0 ? "ok" : "";
  }

  // Chat tab state
  const activeModel = modelById(s.activeModelId);
  const cs = chatSnap() || s;
  const chatModel = modelById(cs.activeModelId);
  const gpuReady = cs.isRunning && chatModel && chatModel.category === "llm" && !!cs.activeUrl;
  const api = window.apiTarget; // a model from an API provider chosen in the chat (providers.js)
  const llmReady = gpuReady || !!api;
  const infoTxt = api ? `${String(api.model).split("/").pop().replace(/:free$/i, "")}${window.innerWidth > 600 ? ` · ${api.provider}` : ""}`
    : gpuReady ? `${prettyModelLabel(chatModel.badgeTag)} · ${cs.activeHardware}`
    : "Nessun LLM attivo (avvialo in Server GPU o scegli un modello API)";
  if ($("chatModelTxt")) $("chatModelTxt").textContent = infoTxt; else $("chatModelInfo").textContent = infoTxt;
  updateSendButton(llmReady);

  syncEffort(s.reasoningEffort);
  refreshEffortLevels(cs, llmReady);
  updateContextMeter();
}

function updateSendButton(llmReadyArg) {
  const s = chatSnap() || {};
  const am = modelById(s.activeModelId);
  const llmReady = llmReadyArg ?? ((s.isRunning && am && am.category === "llm" && !!s.activeUrl) || !!window.apiTarget);
  const sendBtn = $("btnSendChat");
  if (!sendBtn) return;
  const typed = !!($("chatInput")?.value || "").trim();
  const ci = $("chatInput");
  if (ci) ci.placeholder = s.isChatStreaming ? "Aggiungi istruzioni mentre lavora… (invio vuoto = ferma)" : "Scrivi un messaggio…";
  const wantStop = !!s.isChatStreaming && !typed;
  if (sendBtn.dataset.mode !== (wantStop ? "stop" : "send")) {
    sendBtn.dataset.mode = wantStop ? "stop" : "send";
    sendBtn.innerHTML = wantStop
      ? '<svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="3" fill="currentColor"/></svg>'
      : '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7"/></svg>';
    sendBtn.setAttribute("aria-label", wantStop ? "Ferma la risposta" : "Invia");
  }
  sendBtn.classList.toggle("stop", wantStop);
  sendBtn.disabled = !llmReady && !s.isChatStreaming;

  renderMediaTab();
}

// The Immagini e video tab follows the second session when it runs a media model, else the main one
function renderMediaTab() {
  const ms = typeof mediaSnap !== "undefined" ? mediaSnap : null;
  const msModel = ms ? modelById(ms.activeModelId) : null;
  const useSecond = ms && ms.isRunning && ms.activeUrl && msModel && msModel.category !== "llm";
  const s = useSecond ? ms : snap;
  if (!s) return;
  const activeModel = useSecond ? msModel : modelById(s.activeModelId);
  const mediaReady = s.isRunning && activeModel && activeModel.category !== "llm" && !!s.activeUrl;
  const nativeStudio = typeof Studio !== "undefined" && Studio.onSnapshot(s, activeModel, mediaReady);
  if (mediaReady && nativeStudio) {
    $("mediaEmpty").style.display = "none";
  } else if (mediaReady) {
    $("mediaStatus").textContent = `${activeModel.badgeTag} · ${s.activeUrl}`;
    $("mediaEmpty").style.display = "none";
    $("mediaFrame").style.display = "block";
    if (loadedMediaUrl !== s.activeUrl) {
      loadedMediaUrl = s.activeUrl;
      $("mediaFrame").src = s.activeUrl;
    }
  } else {
    $("mediaStatus").textContent = "Nessun generatore Immagini/Video attivo";
    $("mediaEmpty").style.display = "";
    $("mediaFrame").style.display = "none";
    if (loadedMediaUrl) {
      loadedMediaUrl = "";
      $("mediaFrame").src = "about:blank";
    }
  }
}

function activeMediaUrl() {
  const ms = typeof mediaSnap !== "undefined" ? mediaSnap : null;
  const msModel = ms ? modelById(ms.activeModelId) : null;
  if (ms && ms.isRunning && ms.activeUrl && msModel && msModel.category !== "llm") return ms.activeUrl;
  const sModel = snap ? modelById(snap.activeModelId) : null;
  if (snap && snap.isRunning && snap.activeUrl && sModel && sModel.category !== "llm") return snap.activeUrl;
  return "";
}

const VISION_MODELS = new Set(["qwen4"]);
function activeModelHasVision() {
  const s = chatSnap();
  const m = modelById(s?.activeModelId);
  if (m && typeof m.supportsVision === "boolean") return m.supportsVision;
  return VISION_MODELS.has(s?.activeModelId || "");
}

// Vision encoders turn ~28x28 px into one token (Qwen-VL style): used to keep attachments inside the context
function imageTokens(w, h) {
  return Math.ceil(w / 28) * Math.ceil(h / 28);
}

function attachmentTokens(a) {
  if (!a || a.status === "error") return 0;
  let t = Math.ceil((a.textContent || "").length / 3.8);
  if (a.kind === "image" && a.dataUrl) t += a.tokens || 1024;
  if (a.images) t += a.images.reduce((sum, im) => sum + (im.tokens || 1024), 0);
  return t;
}

// Tokens an attachment may still use: at most ~45% of the model context for all attachments together,
// and always leaving room for the conversation and the answer. Bigger GPUs (bigger context) read more pages.
function attachmentBudgetLeft(self) {
  const maxCtx = chatCtxInfo().max;
  const others = pendingAttachments.filter((a) => a !== self).reduce((t, a) => t + attachmentTokens(a), 0);
  const mine = attachmentTokens(self);
  const historyAndDraft = estimateHistoryTokens() - others - mine;
  const cap = Math.floor(maxCtx * 0.45) - others - mine;
  const hard = maxCtx - historyAndDraft - others - mine - 8000;
  return Math.max(0, Math.min(cap, hard));
}

function fmtSecs(ms) {
  const s = Math.max(0, ms) / 1000;
  return s < 60 ? `${s < 10 ? s.toFixed(1) : Math.round(s)} s` : `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
}

let attachTicker = null;
function attachmentsBusy() {
  return pendingAttachments.some((a) => a.status === "processing");
}

function ringSvg(progress) {
  const known = typeof progress === "number";
  const pct = known ? Math.max(0, Math.min(1, progress)) : 0.28;
  const len = (pct * 100).toFixed(1);
  return `<svg class="att-ring-svg${known ? "" : " spin"}" viewBox="0 0 36 36" aria-hidden="true">
    <circle class="att-ring-bg" cx="18" cy="18" r="15.9155" />
    <circle class="att-ring-fg" cx="18" cy="18" r="15.9155" stroke-dasharray="${len} 100" />
  </svg>`;
}

function attachmentDetail(a) {
  if (a.status === "processing") {
    const t = fmtSecs(Date.now() - a.t0);
    return a.detail ? `${a.detail} · ${t}` : `In elaborazione · ${t}`;
  }
  if (a.status === "error") return a.error || "Errore";
  const parts = [];
  if (a.summary) parts.push(a.summary);
  if (a.t1) parts.push(`pronto in ${fmtSecs(a.t1 - a.t0)}`);
  return parts.join(" · ");
}

function renderAttachments() {
  const bar = $("attachPreview");
  if (pendingAttachments.length === 0) {
    bar.style.display = "none";
    bar.innerHTML = "";
    if (attachTicker) { clearInterval(attachTicker); attachTicker = null; }
    updateContextMeter();
    return;
  }
  bar.style.display = "flex";
  bar.innerHTML = "";
  pendingAttachments.forEach((att) => {
    const item = document.createElement("div");
    item.className = `attach-item att-${att.status || "ready"}`;
    item.dataset.attId = att.id;
    const lead = document.createElement("div");
    lead.className = "att-lead";
    if (att.status === "processing") {
      const pctTxt = typeof att.progress === "number" ? `${Math.round(att.progress * 100)}%` : "";
      lead.innerHTML = `${ringSvg(att.progress)}<span class="att-ring-txt">${pctTxt}</span>`;
    } else if (att.kind === "image" && att.dataUrl) {
      const img = document.createElement("img");
      img.src = att.dataUrl;
      lead.appendChild(img);
    } else if (att.images && att.images.length) {
      const img = document.createElement("img");
      img.src = att.images[0].dataUrl;
      lead.appendChild(img);
      const badge = document.createElement("span");
      badge.className = "att-badge";
      badge.textContent = String(att.images.length);
      lead.appendChild(badge);
    } else {
      lead.innerHTML = att.status === "error"
        ? '<svg class="att-svg err" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M12 3l10 18H2z"/><path d="M12 10v5M12 18h.01"/></svg>'
        : '<svg class="att-svg" width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/></svg>';
    }
    item.appendChild(lead);
    const meta = document.createElement("div");
    meta.className = "att-meta";
    const nm = document.createElement("span");
    nm.className = "att-name";
    nm.textContent = att.name.length > 26 ? att.name.slice(0, 23) + "…" : att.name;
    nm.title = att.name;
    const det = document.createElement("span");
    det.className = "att-detail";
    det.textContent = attachmentDetail(att);
    if (att.note) det.title = att.note;
    meta.appendChild(nm);
    meta.appendChild(det);
    item.appendChild(meta);
    const rm = document.createElement("button");
    rm.className = "attach-remove";
    rm.textContent = "×";
    rm.title = att.status === "processing" ? "Annulla" : "Rimuovi";
    rm.addEventListener("click", () => {
      att.cancelled = true;
      pendingAttachments = pendingAttachments.filter((x) => x !== att);
      renderAttachments();
    });
    item.appendChild(rm);
    bar.appendChild(item);
  });
  // live elapsed time while something is being prepared
  if (attachmentsBusy() && !attachTicker) {
    attachTicker = setInterval(() => {
      if (!attachmentsBusy()) { clearInterval(attachTicker); attachTicker = null; }
      for (const a of pendingAttachments) {
        const el = document.querySelector(`[data-att-id="${a.id}"] .att-detail`);
        if (el) el.textContent = attachmentDetail(a);
      }
    }, 250);
  }
  updateContextMeter();
}

function resizeDataUrl(dataUrl, maxDim = 1280) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onerror = reject;
    img.onload = () => {
      let { width, height } = img;
      if (width > maxDim || height > maxDim) {
        const scale = maxDim / Math.max(width, height);
        width = Math.round(width * scale);
        height = Math.round(height * scale);
      }
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      ctx.drawImage(img, 0, 0, width, height);
      resolve(canvas.toDataURL("image/jpeg", 0.85));
    };
    img.src = dataUrl;
  });
}

async function setWorkspace(path) {
  try {
    activeWorkspaceDir = await invoke("set_workspace_dir", { path });
    if ($("workspaceDirInput")) $("workspaceDirInput").value = activeWorkspaceDir;
    if (path) window.ChatStatus?.remember(activeWorkspaceDir);
    window.ChatStatus?.sync();
    notify("Cartella di lavoro dell'agente cambiata.", "ok", 3000);
  } catch (e) { notify(`Cartella di lavoro non valida: ${errText(e)}`); }
}
async function pickPhoneFolder() {
  if (!window.AndroidFileBridge.hasFolderAccess() &&
    !(await askConfirm("Per lavorare in una cartella del telefono, Android vuole l'\u201cAccesso a tutti i file\u201d: si apre la sua pagina, attivalo per Daemon e torna qui. Fuori dalla cartella scelta l'agente ti chiede sempre il permesso, anche solo per leggere.", "Continua", false))) return;
  window.AndroidFileBridge.pickFolder();
}
// Android "Share with Daemon": the text goes in the message box, the files among the attachments
async function takeShared() {
  let s = null;
  try { s = JSON.parse(window.AndroidFileBridge.takeShared()); } catch (_) {}
  if (!s || (!s.text && !s.files?.length)) return;
  switchToTab("chat");
  if (s.text) {
    const input = $("chatInput");
    input.value = [input.value.trim(), s.text].filter(Boolean).join("\n");
    input.dispatchEvent(new Event("input"));
  }
  if (s.files?.length) await handleNativeDroppedPaths(s.files);
}
async function handleNativeDroppedPaths(paths) {
  if (!Array.isArray(paths) || paths.length === 0) return;
  // A file dropped on the image/video tab belongs to that page's own "start image" field, never to the chat
  if (document.querySelector(".tab-panel.active")?.id !== "tab-chat") return;
  try {
    const items = await invoke("read_local_files", { paths });
    for (const item of items || []) {
      if (item.kind === "image" && item.dataUrl) {
        try {
          const resized = await resizeDataUrl(item.dataUrl, 1280);
          pendingAttachments.push({ kind: "image", name: item.name || "immagine.jpg", dataUrl: resized });
        } catch (_) {
          pendingAttachments.push({ kind: "image", name: item.name || "immagine.jpg", dataUrl: item.dataUrl });
        }
      } else if (item.textContent != null) {
        pendingAttachments.push({
          kind: "text",
          name: item.name || "file.txt",
          textContent: item.textContent,
          localPath: item.path || "",
        });
      }
    }
    if (items && items.length > 0) {
      const activeTab = document.querySelector(".tab-panel.active")?.id;
      if (activeTab !== "tab-chat") {
        switchToTab("chat");
      }
      renderAttachments();
    }
  } catch (e) {
    notify(`Impossibile caricare i file trascinati: ${errText(e)}`);
  }
}

function arrayBufferToBase64(buffer) {
  const bytes = new Uint8Array(buffer);
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

let attSeq = 0;
let pdfjsPromise = null;
function loadPdfJs() {
  if (!pdfjsPromise) {
    pdfjsPromise = import("./vendor/pdfjs.min.js").then((m) => {
      m.GlobalWorkerOptions.workerSrc = new URL("./vendor/pdfjs.worker.min.js", location.href).href;
      return m;
    }).catch((e) => {
      pdfjsPromise = null;
      throw new Error(`lettore PDF non caricato (${errText(e)})`);
    });
  }
  return pdfjsPromise;
}

// Draws any image source into a JPEG no larger than maxDim; returns its token cost too
function fitImage(src, maxDim) {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onerror = () => reject(new Error("formato immagine non leggibile"));
    img.onload = () => {
      let { width, height } = img;
      if (!width || !height) return reject(new Error("immagine vuota"));
      const scale = Math.min(1, maxDim / Math.max(width, height));
      width = Math.max(1, Math.round(width * scale));
      height = Math.max(1, Math.round(height * scale));
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, width, height);
      ctx.drawImage(img, 0, 0, width, height);
      resolve({ dataUrl: canvas.toDataURL("image/jpeg", 0.85), tokens: imageTokens(width, height) });
    };
    img.src = src;
  });
}

const ATT_MAX_BYTES = 30 * 1024 * 1024;
const OFFICE_RE = /\.(docx|xlsx|pptx|odt|ods|odp|rtf)$/i;
const ARCHIVE_RE = /\.(zip|apk|apks|xapk|aab|aar|jar|war|ear|ipa|whl|epub|crx|vsix|nupkg)$/i;
const UNSUPPORTED = [
  [/\.(rar|7z|tar|gz|tgz|bz2|xz|zst)$/i, "archivio non supportato: si possono allegare solo .zip (anche .apk, .jar, .epub). Estrailo o ricomprimilo in .zip."],
  [/\.doc$/i, "il vecchio formato Word .doc non è leggibile: salvalo come .docx o .pdf."],
  [/\.(xls|ppt)$/i, "vecchio formato Office non leggibile: salvalo come .xlsx / .pptx o .pdf."],
  [/\.(heic|heif|avif|tiff?|svg|raw|cr2|nef|psd)$/i, "formato immagine non supportato qui: convertilo in JPG o PNG."],
  [/\.(exe|msi|dll|so|bin|iso|img|dmg|deb|rpm|appimage)$/i, "programmi e immagini disco non si possono leggere: allega il codice sorgente o la documentazione."],
  [/\.(mp4|mov|mkv|avi|webm|mp3|wav|flac|ogg|m4a)$/i, "audio e video non sono supportati dai modelli di chat."],
];

function failAttachment(a, msg) {
  a.status = "error";
  a.error = msg;
  a.t1 = Date.now();
  renderAttachments();
  notify(`${a.name}: ${msg}`);
}

async function saveCopyFor(a, file, buf) {
  try {
    a.localPath = await invoke("save_attachment_copy", { name: file.name, dataBase64: arrayBufferToBase64(buf) });
  } catch (e) {
    a.note = `Copia per l'agente non salvata: ${errText(e)}`;
  }
}

async function processImageAttachment(file, a) {
  a.icon = "🖼";
  a.detail = "Preparazione immagine";
  renderAttachments();
  const url = URL.createObjectURL(file);
  try {
    const { dataUrl, tokens } = await fitImage(url, 1280);
    if (tokens > attachmentBudgetLeft(a)) throw new Error("non entra nel contesto rimasto: apri una nuova chat o compatta il contesto.");
    a.dataUrl = dataUrl;
    a.tokens = tokens;
    a.kind = "image";
    a.summary = `~${fmtTok(tokens)} token`;
    if (!activeModelHasVision()) {
      a.note = "Il modello attivo non legge le immagini.";
      notify(`${a.name}: il modello attivo non legge le immagini, verrà ignorata.`, "warn");
    }
  } finally {
    URL.revokeObjectURL(url);
  }
}

async function processPdfAttachment(file, a, buf) {
  a.icon = "📕";
  a.detail = "Apertura PDF";
  renderAttachments();
  const copy = saveCopyFor(a, file, buf.slice(0));
  const pdfjs = await loadPdfJs();
  let doc;
  try {
    doc = await pdfjs.getDocument({ data: new Uint8Array(buf), isEvalSupported: false }).promise;
  } catch (e) {
    if (e && e.name === "PasswordException") throw new Error("PDF protetto da password: toglila e riprova.");
    throw new Error(`PDF non leggibile o danneggiato (${errText(e)}).`);
  }
  const vision = activeModelHasVision();
  const n = doc.numPages;
  const parts = [`=== Documento PDF: ${file.name} (${n} pagine) ===`];
  a.images = [];
  let textPages = 0;
  let scanPages = 0;
  let unreadScans = 0;
  let read = 0;
  let stoppedAt = 0;
  for (let p = 1; p <= n; p++) {
    if (a.cancelled) return;
    a.detail = `Pagina ${p}/${n}`;
    a.progress = (p - 1) / n;
    renderAttachments();
    const page = await doc.getPage(p);
    const tc = await page.getTextContent();
    const txt = tc.items.map((it) => (it.str || "") + (it.hasEOL ? "\n" : " ")).join("").replace(/[ \t]+\n/g, "\n").trim();
    let hasPictures = false;
    if (vision && txt.length < 2500) {
      try {
        const ops = await page.getOperatorList();
        const pic = new Set([pdfjs.OPS.paintImageXObject, pdfjs.OPS.paintInlineImageXObject, pdfjs.OPS.paintImageMaskXObject]);
        hasPictures = ops.fnArray.some((f) => pic.has(f));
      } catch (_) { /* no operator list: rely on the text length only */ }
    }
    // a page goes to the model as a picture only if it has scans/figures, or (almost) no text at all
    // (vector drawings); plain text pages stay text, which costs a fraction of the context
    const asImage = vision && (hasPictures || txt.length < 40);
    if (asImage) {
      const vp0 = page.getViewport({ scale: 1 });
      const scale = 1100 / Math.max(vp0.width, vp0.height);
      const vp = page.getViewport({ scale });
      const canvas = document.createElement("canvas");
      canvas.width = Math.round(vp.width);
      canvas.height = Math.round(vp.height);
      const ctx = canvas.getContext("2d");
      ctx.fillStyle = "#fff";
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      await page.render({ canvasContext: ctx, viewport: vp }).promise;
      const tokens = imageTokens(canvas.width, canvas.height) + Math.ceil(txt.length / 3.8);
      if (tokens > attachmentBudgetLeft(a)) { stoppedAt = p; page.cleanup(); break; }
      a.images.push({ dataUrl: canvas.toDataURL("image/jpeg", 0.85), tokens: imageTokens(canvas.width, canvas.height), label: `p.${p}` });
      parts.push(`\n--- Pagina ${p} (allegata come immagine n.${a.images.length}${txt ? ", testo estratto sotto" : ""}) ---${txt ? "\n" + txt : ""}`);
      scanPages++;
    } else {
      if (!txt) { unreadScans++; parts.push(`\n--- Pagina ${p}: solo immagine, non letta (il modello non vede le immagini) ---`); }
      else {
        if (Math.ceil(txt.length / 3.8) > attachmentBudgetLeft(a)) { stoppedAt = p; page.cleanup(); break; }
        parts.push(`\n--- Pagina ${p} ---\n${txt}`);
        textPages++;
      }
      a.textContent = parts.join("\n");
    }
    a.textContent = parts.join("\n");
    read = p;
    page.cleanup();
  }
  await doc.destroy();
  await copy;
  if (stoppedAt && read === 0) {
    throw new Error("nemmeno la prima pagina entra nel contesto rimasto: apri una nuova chat o compatta il contesto.");
  }
  const bits = [`${read}/${n} pag.`];
  if (scanPages) bits.push(`${scanPages} come immagine`);
  a.summary = bits.join(", ");
  if (stoppedAt) {
    parts.push(`\n[Lette le pagine 1-${read} di ${n}: le successive non entrano nel contesto del modello.]`);
    a.textContent = parts.join("\n");
    a.note = `Lette ${read} pagine su ${n}: il resto non entra nel contesto.`;
    notify(`${file.name}: lette ${read} pagine su ${n}, il resto non entra nel contesto. Per le altre apri una nuova chat o dividi il PDF.`, "warn");
  }
  if (unreadScans) {
    notify(`${file.name}: ${unreadScans} pagine sono scansioni e il modello attivo non legge immagini (usa Qwen4 o un modello che legge le immagini).`, "warn");
  }
}

async function processDocAttachment(file, a, buf) {
  a.icon = ARCHIVE_RE.test(file.name) ? "📦" : "📄";
  a.detail = ARCHIVE_RE.test(file.name) ? "Apertura archivio" : "Estrazione testo";
  renderAttachments();
  const res = await invoke("extract_zip_attachment", { name: file.name, dataBase64: arrayBufferToBase64(buf) });
  if (a.cancelled) return;
  a.localPath = res.savedPath || "";
  let text = res.textContent || "";
  const textTok = Math.ceil(text.length / 3.8);
  const room = attachmentBudgetLeft(a);
  if (textTok > room) {
    if (room < 500) throw new Error("non entra nel contesto rimasto: apri una nuova chat o compatta il contesto.");
    text = text.slice(0, Math.floor(room * 3.8)) + "\n...[troncato: il resto non entra nel contesto]";
    notify(`${file.name}: testo troppo lungo, ne ho incluso solo una parte per non riempire il contesto.`, "warn");
  }
  a.textContent = text;
  const imgs = res.images || [];
  a.images = [];
  let skippedForBudget = 0;
  if (imgs.length && activeModelHasVision()) {
    for (let k = 0; k < imgs.length; k++) {
      if (a.cancelled) return;
      a.detail = `Immagine ${k + 1}/${imgs.length}`;
      a.progress = k / imgs.length;
      renderAttachments();
      try {
        const fit = await fitImage(`data:${imgs[k].mime};base64,${imgs[k].dataBase64}`, 1024);
        if (fit.tokens > attachmentBudgetLeft(a)) { skippedForBudget = imgs.length - k; break; }
        a.images.push({ ...fit, label: imgs[k].name.split("/").pop() });
      } catch (_) { /* unreadable picture: skip it */ }
    }
    if (a.images.length) {
      a.textContent += `\n\n[Il documento contiene ${a.images.length} immagini, allegate in ordine come immagini separate: ${a.images.map((im, i) => `${i + 1}) ${im.label}`).join(", ")}]`;
    }
  } else if (imgs.length) {
    notify(`${file.name}: contiene ${imgs.length} immagini che il modello attivo non può leggere (usa Qwen4 o un modello che legge le immagini).`, "warn");
  }
  if (skippedForBudget) notify(`${file.name}: ${skippedForBudget} immagini escluse perché non entrano nel contesto.`, "warn");
  if (res.skippedImages) a.note = `${res.skippedImages} immagini vettoriali/TIFF non leggibili.`;
  const bits = [];
  if (text) bits.push(`~${fmtTok(Math.ceil(text.length / 3.8))} token di testo`);
  if (a.images.length) bits.push(`${a.images.length} immagini`);
  a.summary = bits.join(", ") || "nessun contenuto leggibile";
  if (!text.trim() && !a.images.length) notify(`${file.name}: nessun testo o immagine leggibile trovato.`, "warn");
}

async function processTextAttachment(file, a) {
  a.icon = "📝";
  a.detail = "Lettura";
  renderAttachments();
  const headBuf = new Uint8Array(await file.slice(0, 8192).arrayBuffer());
  if (headBuf.includes(0)) {
    throw new Error("file binario non leggibile. Formati supportati: immagini, PDF, Word/Excel/PowerPoint/ODF, .zip (anche .apk/.jar) e file di testo o codice.");
  }
  let txt = await file.text();
  const room = attachmentBudgetLeft(a);
  const maxChars = Math.min(200000, Math.floor(room * 3.8));
  if (maxChars < 400) throw new Error("non entra nel contesto rimasto: apri una nuova chat o compatta il contesto.");
  if (txt.length > maxChars) {
    txt = txt.slice(0, maxChars) + "\n...[troncato: il resto non entra nel contesto]";
    notify(`${file.name}: file lungo, incluso solo in parte per non riempire il contesto.`, "warn");
  }
  a.textContent = txt;
  a.summary = `~${fmtTok(Math.ceil(txt.length / 3.8))} token`;
}

async function handleSelectedFiles(fileList) {
  const jobs = [];
  for (const file of Array.from(fileList || [])) {
    const name = file.name || "file";
    const a = { id: `att-${++attSeq}`, kind: "doc", name, status: "processing", progress: null, t0: Date.now(), detail: "" };
    pendingAttachments.push(a);
    renderAttachments();
    jobs.push((async () => {
      try {
        const bad = UNSUPPORTED.find(([re]) => re.test(name));
        if (bad) throw new Error(bad[1]);
        if (file.size > ATT_MAX_BYTES) throw new Error(`troppo grande (${(file.size / 1048576).toFixed(1)} MB, limite 30 MB).`);
        if (file.size === 0) throw new Error("il file è vuoto.");
        const isImage = (file.type && file.type.startsWith("image/") && !/heic|heif|tiff|svg/i.test(file.type)) || /\.(png|jpe?g|webp|gif|bmp)$/i.test(name);
        if (isImage) await processImageAttachment(file, a);
        else if (/\.pdf$/i.test(name) || file.type === "application/pdf") await processPdfAttachment(file, a, await file.arrayBuffer());
        else if (OFFICE_RE.test(name) || ARCHIVE_RE.test(name) || /officedocument|opendocument|zip/.test(file.type || "")) await processDocAttachment(file, a, await file.arrayBuffer());
        else await processTextAttachment(file, a);
        if (a.cancelled) return;
        a.status = "ready";
        a.progress = 1;
        a.t1 = Date.now();
        renderAttachments();
        SoundFX.click();
      } catch (e) {
        if (!a.cancelled) failAttachment(a, errText(e));
      }
    })());
  }
  await Promise.all(jobs);
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function formatInlineMarkdown(text) {
  let s = escapeHtml(text);
  // Inline code
  s = s.replace(/`([^`\n]+)`/g, '<code class="inline-code">$1</code>');
  // Markdown links [label](https://...)
  s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g, (_, lbl, url) => {
    return `<a href="#" data-ext-url="${url}">${lbl}</a>`;
  });
  // Bold & italic
  s = s.replace(/\*\*\*([^*]+)\*\*\*/g, "<strong><em>$1</em></strong>");
  s = s.replace(/\*\*([^*\n]+)\*\*/g, "<strong>$1</strong>");
  s = s.replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");
  s = s.replace(/~~([^~\n]+)~~/g, "<del>$1</del>");
  return s;
}

function renderMarkdownInto(container, rawText) {
  container.innerHTML = "";
  const text = rawText || "";
  // Split fenced code blocks first
  const parts = text.split(/(```[\s\S]*?```)/g);
  for (const part of parts) {
    if (!part) continue;
    if (part.startsWith("```")) {
      const inner = part.slice(3, part.endsWith("```") ? -3 : undefined);
      const nl = inner.indexOf("\n");
      const lang = nl >= 0 ? inner.slice(0, nl).trim() : "";
      const code = nl >= 0 ? inner.slice(nl + 1) : inner;

      if (lang === "visual" && typeof renderVisualBlock === "function" && part.endsWith("```")) {
        container.appendChild(renderVisualBlock(code));
        continue;
      }
      const wrap = document.createElement("div");
      wrap.className = "code-block";
      const head = document.createElement("div");
      head.className = "code-head";
      const langEl = document.createElement("span");
      langEl.textContent = lang || "codice";
      const actionsBox = document.createElement("div");
      actionsBox.className = "code-head-actions";
      const lowLang = lang.toLowerCase();
      const canPreview = part.endsWith("```") && (lowLang === "html" || lowLang === "svg" || (lowLang === "xml" && code.trim().startsWith("<svg")));
      let previewFrame = null;
      if (canPreview) {
        const pvBtn = document.createElement("button");
        pvBtn.className = "btn-mini";
        pvBtn.textContent = "▶ Anteprima";
        pvBtn.addEventListener("click", () => {
          if (previewFrame) {
            const show = previewFrame.hidden;
            previewFrame.hidden = !show;
            pre.hidden = show;
            pvBtn.textContent = show ? "Codice" : "▶ Anteprima";
            return;
          }
          previewFrame = document.createElement("iframe");
          previewFrame.className = "code-preview-frame";
          previewFrame.setAttribute("sandbox", "allow-scripts");
          previewFrame.setAttribute("referrerpolicy", "no-referrer");
          const isDoc = /<!doctype|<html/i.test(code);
          const sizer = `<script>(function(){function s(){var b=document.body;if(b)parent.postMessage({__visualH:Math.ceil(b.getBoundingClientRect().height)+20},"*")}new ResizeObserver(s).observe(document.documentElement);addEventListener("load",s);setTimeout(s,250)})();<\/script>`;
          previewFrame.srcdoc = isDoc
            ? code.replace(/<\/body>/i, sizer + "</body>")
            : `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;padding:10px;background:#fff;color:#111;font:14px/1.5 system-ui,sans-serif}svg{max-width:100%;height:auto}</style></head><body>${code}${sizer}</body></html>`;
          wrap.appendChild(previewFrame);
          pre.hidden = true;
          pvBtn.textContent = "Codice";
        });
        actionsBox.appendChild(pvBtn);
      }
      const copyBtn = document.createElement("button");
      copyBtn.className = "btn-mini";
      copyBtn.textContent = "Copia";
      copyBtn.addEventListener("click", () => {
        navigator.clipboard?.writeText(code);
        copyBtn.textContent = "Copiato";
        setTimeout(() => { copyBtn.textContent = "Copia"; }, 1400);
      });
      actionsBox.appendChild(copyBtn);
      head.appendChild(langEl);
      head.appendChild(actionsBox);
      const pre = document.createElement("pre");
      if (lowLang === "diff") {
        pre.className = "diff-pre";
        pre.innerHTML = renderDiffLinesHtml(code);
      } else {
        pre.textContent = code;
      }
      wrap.appendChild(head);
      wrap.appendChild(pre);
      container.appendChild(wrap);
      continue;
    }

    // Parse block-level markdown (headings, lists, blockquotes, tables, paragraphs)
    const lines = part.split("\n");
    let html = "";
    let inUl = false;
    let inOl = false;
    let tableRows = [];

    const flushLists = () => {
      if (inUl) { html += "</ul>"; inUl = false; }
      if (inOl) { html += "</ol>"; inOl = false; }
    };
    const flushTable = () => {
      if (tableRows.length === 0) return;
      html += "<table>";
      tableRows.forEach((row, rIdx) => {
        const cells = row.split("|").map((c) => c.trim()).filter((_, idx, arr) => !(idx === 0 && arr[0] === "") && !(idx === arr.length - 1 && arr[arr.length - 1] === ""));
        if (rIdx === 1 && cells.every((c) => /^[-:]+$/.test(c))) return;
        const tag = rIdx === 0 ? "th" : "td";
        html += "<tr>" + cells.map((c) => `<${tag}>${formatInlineMarkdown(c)}</${tag}>`).join("") + "</tr>";
      });
      html += "</table>";
      tableRows = [];
    };

    for (const rawLine of lines) {
      const line = rawLine.trimEnd();
      const trimmed = line.trim();

      if (trimmed.startsWith("|") && trimmed.endsWith("|")) {
        flushLists();
        tableRows.push(trimmed);
        continue;
      } else {
        flushTable();
      }

      if (!trimmed) {
        flushLists();
        continue;
      }
      if (/^---+$/.test(trimmed)) {
        flushLists();
        html += "<hr />";
        continue;
      }
      const hMatch = trimmed.match(/^(#{1,4})\s+(.*)$/);
      if (hMatch) {
        flushLists();
        const lvl = hMatch[1].length;
        html += `<h${lvl}>${formatInlineMarkdown(hMatch[2])}</h${lvl}>`;
        continue;
      }
      if (trimmed.startsWith("> ")) {
        flushLists();
        html += `<blockquote>${formatInlineMarkdown(trimmed.slice(2))}</blockquote>`;
        continue;
      }
      const ulMatch = trimmed.match(/^[-*•]\s+(.*)$/);
      if (ulMatch) {
        if (inOl) { html += "</ol>"; inOl = false; }
        if (!inUl) { html += "<ul>"; inUl = true; }
        html += `<li>${formatInlineMarkdown(ulMatch[1])}</li>`;
        continue;
      }
      const olMatch = trimmed.match(/^\d+\.\s+(.*)$/);
      if (olMatch) {
        if (inUl) { html += "</ul>"; inUl = false; }
        if (!inOl) { html += "<ol>"; inOl = true; }
        html += `<li>${formatInlineMarkdown(olMatch[1])}</li>`;
        continue;
      }

      flushLists();
      html += `<p>${formatInlineMarkdown(trimmed)}</p>`;
    }
    flushLists();
    flushTable();

    if (html) {
      const frag = document.createElement("div");
      frag.innerHTML = html;
      frag.querySelectorAll("a[data-ext-url]").forEach((a) => {
        a.addEventListener("click", (e) => {
          e.preventDefault();
          openExternal(a.dataset.extUrl);
        });
      });
      container.appendChild(frag);
    }
  }
}

function isNearBottom(scroller, px = 120) {
  if (!scroller) return true;
  return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < px;
}

// Auto-scroll while a reply streams, but only while the user wants it. On Android the old "near the bottom"
// check kept snapping the view back down every frame, so a finger could never scroll up during generation.
let chatAutoStick = true;
let chatTouching = false;
let chatLastScrollTop = 0;
let chatExpectedTop = -1; // scrollTop we set ourselves: a scroll event landing there is not the user

function chatStickToBottom(scroller, force = false) {
  if (!scroller) return;
  if (force) chatAutoStick = true;
  if (!chatAutoStick || chatTouching) return;
  scroller.scrollTop = scroller.scrollHeight;
  chatExpectedTop = scroller.scrollTop;
  chatLastScrollTop = scroller.scrollTop;
}

function updateJumpButton() {
  const btn = $("btnChatJump");
  if (!btn) return;
  const scroller = $("chatScroll");
  btn.style.display = !chatAutoStick && scroller && !isNearBottom(scroller, 40) ? "flex" : "none";
}

function setupChatScrollTracking() {
  const scroller = $("chatScroll");
  if (!scroller || scroller.dataset.tracking) return;
  scroller.dataset.tracking = "1";
  const releaseIfAtBottom = () => {
    if (isNearBottom(scroller, 40)) chatAutoStick = true;
    updateJumpButton();
  };
  scroller.addEventListener("touchstart", () => { chatTouching = true; }, { passive: true });
  scroller.addEventListener("touchend", () => { chatTouching = false; releaseIfAtBottom(); }, { passive: true });
  scroller.addEventListener("touchcancel", () => { chatTouching = false; releaseIfAtBottom(); }, { passive: true });
  scroller.addEventListener("wheel", (e) => { if (e.deltaY < 0) chatAutoStick = false; updateJumpButton(); }, { passive: true });
  scroller.addEventListener("scroll", () => {
    const top = scroller.scrollTop;
    if (Math.abs(top - chatExpectedTop) < 2) {
      // our own auto-scroll
    } else if (top < chatLastScrollTop - 2) {
      chatAutoStick = false; // the user moved up: stop following the stream
    } else if (!chatTouching && isNearBottom(scroller, 40)) {
      chatAutoStick = true; // back at the bottom: follow again
    }
    chatLastScrollTop = top;
    updateJumpButton();
  }, { passive: true });
  const jump = $("btnChatJump");
  if (jump) jump.addEventListener("click", () => { chatStickToBottom(scroller, true); updateJumpButton(); });
}

function cancelPendingStreamFrame() {
  if (streamRafId != null) {
    cancelAnimationFrame(streamRafId);
    streamRafId = null;
  }
  if (streamTimer != null) {
    clearTimeout(streamTimer);
    streamTimer = null;
  }
  pendingStreamMsgId = null;
}

const TOOL_ICONS = {
  fetch: '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>',
  fs: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  read: '<path d="M2 5h7a3 3 0 0 1 3 3v12a2 2 0 0 0-2-2H2zM22 5h-7a3 3 0 0 0-3 3v12a2 2 0 0 1 2-2h8z"/>',
  write: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  edit: '<path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  zip: '<path d="M21 8v13H3V8M1 3h22v5H1zM10 12h4"/>',
  shell: '<path d="M4 17l6-6-6-6M12 19h8"/>',
  net: '<path d="M21 12a9 9 0 1 1-2.6-6.4L21 8"/><path d="M21 3v5h-5"/>',
  approval: '<path d="M12 3l8 3v6c0 4.5-3.2 8-8 9-4.8-1-8-4.5-8-9V6z"/><path d="M9 12l2 2 4-4"/>',
  skill: '<path d="M5 4h10l4 4v12H5zM15 4v4h4M9 13h6M9 16.5h4"/>',
  plugin: '<path d="M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4"/>',
  browser: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  image: '<rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="9" cy="10" r="2"/><path d="M21 16l-5-5-9 9"/>',
  video: '<rect x="3" y="6" width="13" height="12" rx="2"/><path d="M16 10l5-3v10l-5-3z"/>',
  agent: '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>',
  memory: '<path d="M12 2a7 7 0 0 0-4 12.7V17a2 2 0 0 0 2 2h4a2 2 0 0 0 2-2v-2.3A7 7 0 0 0 12 2z"/><path d="M9 22h6"/>',
  compact: '<path d="M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7"/>',
  verify: '<path d="M9 12l2 2 4-4"/><circle cx="12" cy="12" r="9"/>',
  plan: '<path d="M9 6h11M9 12h11M9 18h11M4 6h.01M4 12h.01M4 18h.01"/>',
};

function renderDiffLinesHtml(text) {
  return String(text || "").split("\n").map((ln) => {
    const e = escapeHtml(ln);
    if (ln.startsWith("+++") || ln.startsWith("---") || ln.startsWith("@@")) return `<span class="diff-hunk">${e}</span>`;
    if (ln.startsWith("+")) return `<span class="diff-add">${e}</span>`;
    if (ln.startsWith("-")) return `<span class="diff-del">${e}</span>`;
    return e;
  }).join("\n");
}

// "Ha lavorato per 18 s · 2 ricerche · 3 pagine · 1 file"
// prompt reading is technical: it only shows in the live line, never as a step
function isPrefillStep(st) {
  return !!st && st.kind === "read" && (String(st.id || "").startsWith("prefill") || /^(Prompt letto|Lettura del prompt|Il modello sta ancora leggendo)/.test(st.label || ""));
}
function activitySummary(msg) {
  const steps = (msg.toolSteps || []).filter((st) => !isPrefillStep(st) && st.kind !== "todo");
  const secs = msg.workMs ? Math.max(1, Math.round(msg.workMs / 1000)) : null;
  const dur = secs == null ? "" : secs < 60 ? ` ${secs} s` : ` ${Math.floor(secs / 60)} min ${secs % 60} s`;
  if (!steps.length) return `Ha ragionato${dur}`;
  const n = (kinds) => steps.filter((st) => kinds.includes(st.kind)).length;
  const parts = [];
  const plural = (k, one, many) => (k === 1 ? `1 ${one}` : `${k} ${many}`);
  if (n(["search"])) parts.push(plural(n(["search"]), "ricerca", "ricerche"));
  if (n(["fetch"])) parts.push(plural(n(["fetch"]), "pagina aperta", "pagine aperte"));
  if (n(["read", "fs", "zip"])) parts.push(plural(n(["read", "fs", "zip"]), "file letto", "file letti"));
  if (n(["write", "edit"])) parts.push(plural(n(["write", "edit"]), "file scritto", "file scritti"));
  if (n(["shell"])) parts.push(plural(n(["shell"]), "comando", "comandi"));
  if (n(["agent"])) parts.push(plural(n(["agent"]), "sotto-agente", "sotto-agenti"));
  if (n(["image", "video"])) parts.push(plural(n(["image", "video"]), "immagine", "immagini"));
  if (n(["verify"]) && n(["read", "fs", "shell"])) parts.push("controllato");
  return `Ha lavorato${dur}${parts.length ? " · " + parts.join(" · ") : ""}`;
}

// The last block element of the rendered answer (paragraph, list item, ...), to put the streaming dot after the text.
function deepestLastBlock(root) {
  let node = root.lastElementChild;
  while (node && node.lastElementChild && !["PRE", "TABLE", "CODE"].includes(node.tagName) && !node.classList.contains("code-block")) {
    node = node.lastElementChild;
  }
  if (node && (node.classList.contains("code-block") || node.tagName === "TABLE" || node.tagName === "PRE")) return root;
  return node;
}

// "[2]" or "[2, 3]" in the answer -> small chips with the source domain, clickable (like ChatGPT citations).
function linkCitations(root, sources) {
  if (!sources.length) return;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => (n.parentElement.closest("pre, code, a, .code-block") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  const nodes = [];
  while (walker.nextNode()) if (/\[\d{1,3}(?:\s*[,;]\s*\d{1,3})*\]/.test(walker.currentNode.nodeValue)) nodes.push(walker.currentNode);
  for (const tn of nodes) {
    const frag = document.createDocumentFragment();
    let last = 0;
    const text = tn.nodeValue;
    const re = /\s?\[(\d{1,3}(?:\s*[,;]\s*\d{1,3})*)\](?!\()/g;
    let m;
    while ((m = re.exec(text))) {
      const nums = m[1].split(/[,;]/).map((x) => parseInt(x.trim(), 10)).filter((k) => k >= 1 && k <= sources.length);
      if (!nums.length) continue;
      frag.appendChild(document.createTextNode(text.slice(last, m.index)));
      for (const k of [...new Set(nums)]) {
        const src = sources[k - 1];
        const a = document.createElement("button");
        a.className = "cite";
        a.title = `${src.title}\n${src.url}`;
        a.textContent = src.domain.replace(/^(www|m|en|it)\./, "").split(".").slice(-2, -1)[0] || src.domain;
        a.addEventListener("click", () => openExternal(src.url));
        frag.appendChild(a);
      }
      last = m.index + m[0].length;
    }
    if (last === 0) continue;
    frag.appendChild(document.createTextNode(text.slice(last)));
    tn.parentNode.replaceChild(frag, tn);
  }
}

// Timeline of a message; older saved messages get one built from reasoning + steps
function timelineOf(msg) {
  const steps = msg.toolSteps || [];
  let tl = msg.timeline;
  if (!tl || !tl.length) {
    tl = [];
    if (msg.reasoning) tl.push({ t: "think", text: msg.reasoning });
    for (const st of steps) tl.push({ t: "step", id: st.id });
    return tl;
  }
  // steps restored by a resync that the timeline missed go at the end
  const known = new Set(tl.filter((x) => x.t === "step").map((x) => x.id));
  const missing = steps.filter((st) => !known.has(st.id)).map((st) => ({ t: "step", id: st.id }));
  return missing.length ? [...tl, ...missing] : tl;
}

function patchOrRender(msg, el, idx) {
  buildAssistantInner(el, msg, idx, label, null);
  persistChats();
}

// ---- Messages written while the agent works (sent to it between tool rounds, like Claude Code)
let steerQueue = [];
function renderSteerQueue() {
  const box = $("steerQueue");
  if (!box) return;
  box.innerHTML = "";
  box.style.display = steerQueue.length ? "flex" : "none";
  for (const q of steerQueue) {
    const chip = document.createElement("div");
    chip.className = "steer-chip";
    chip.innerHTML = `<span class="steer-tag">In coda</span><span class="steer-text">${escapeHtml(q.text)}</span>`;
    const x = document.createElement("button");
    x.className = "steer-x";
    x.textContent = "×";
    x.title = "Togli dalla coda";
    x.addEventListener("click", () => { steerQueue = steerQueue.filter((o) => o !== q); renderSteerQueue(); });
    chip.appendChild(x);
    box.appendChild(chip);
  }
}
// what the agent did not get to read is sent as the next normal message
function flushSteerQueue() {
  if (!steerQueue.length) return;
  const rest = steerQueue.map((q) => q.text).join("\n\n");
  steerQueue = [];
  renderSteerQueue();
  setTimeout(() => {
    const input = $("chatInput");
    const draft = input.value;
    input.value = rest;
    sendChat().finally(() => { if (draft) input.value = draft; });
  }, 400);
}

// Updates `oldEl` to look like `newEl` touching only what changed, so a streaming answer does not
// flash (animations restarting, charts and images reloading) on every token.
function morphChildren(oldEl, newEl) {
  const o = [...oldEl.childNodes];
  const n = [...newEl.childNodes];
  for (let i = 0; i < n.length; i++) {
    const a = o[i];
    const b = n[i];
    if (!a) { oldEl.appendChild(b); continue; }
    if (a.nodeType !== b.nodeType || a.nodeName !== b.nodeName) { oldEl.replaceChild(b, a); continue; }
    if (a.nodeType !== 1) { if (a.nodeValue !== b.nodeValue) a.nodeValue = b.nodeValue; continue; }
    if (a.tagName === "IFRAME") {
      if (a.getAttribute("srcdoc") !== b.getAttribute("srcdoc") || a.getAttribute("src") !== b.getAttribute("src")) oldEl.replaceChild(b, a);
      continue;
    }
    if (a.isEqualNode(b)) continue;
    for (const at of [...a.attributes]) if (!b.hasAttribute(at.name)) a.removeAttribute(at.name);
    for (const at of [...b.attributes]) if (a.getAttribute(at.name) !== at.value) a.setAttribute(at.name, at.value);
    morphChildren(a, b);
  }
  while (oldEl.childNodes.length > n.length) oldEl.removeChild(oldEl.lastChild);
}

function buildAssistantInner(el, msg, idx, prevThinkingState, host = el) {
  el.innerHTML = "";
  const head = document.createElement("div");
  head.className = "assistant-head";
  head.innerHTML = `<svg class="assistant-spark" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 2c.6 4.6 2.8 6.8 7.4 7.4-4.6.6-6.8 2.8-7.4 7.4-.6-4.6-2.8-6.8-7.4-7.4C9.2 8.8 11.4 6.6 12 2z"/></svg><span class="assistant-name" data-no-i18n>${escapeHtml(msg.model || "Daemon")}</span>`;
  el.appendChild(head);

  // Work timeline, in the order it happened (Claude style): thoughts, tools, progress notes, user add-ons
  const steps = msg.toolSteps || [];
  const tl = timelineOf(msg);
  const working = !!msg.isStreaming;
  const collapsed = msg.timelineCollapsed !== false; // a finished answer shows its work in one line
  if (tl.length && !working && steps.length) {
    const sum = document.createElement("button");
    sum.className = "activity-summary" + (collapsed ? " collapsed" : "");
    sum.innerHTML = `<span>${escapeHtml(activitySummary(msg))}</span><span class="activity-chev">›</span>`;
    sum.addEventListener("click", () => {
      msg.timelineCollapsed = !collapsed;
      patchOrRender(msg, host, idx);
    });
    el.appendChild(sum);
  }
  if (tl.length && !(collapsed && !working)) {
    const wrap = document.createElement("div");
    wrap.className = "work-timeline" + (working ? " live" : "");
    if (!msg.openThinks) msg.openThinks = {};
    if (!msg.openSteps) msg.openSteps = {};
    // the chat is redrawn at every token while the agent works (and the redraw only patches what changed,
    // copying the "open" attribute too): what the user opened is kept in the message and drawn open again.
    // Taps are caught once on the chat list (see wireChatFolds), since patched nodes lose their listeners.
    const keepOpen = (det, key, def = false) => {
      det.open = key in msg.openSteps ? msg.openSteps[key] : def;
      det.dataset.openKey = key;
    };
    // what is drawn: no prompt-reading steps; while working only the latest thought and the last 4 steps
    const stepOf = (item) => item.t === "step" ? steps.find((x) => x.id === item.id) : null;
    let shown = tl.map((item, i) => ({ item, i })).filter(({ item }) => {
      const st = stepOf(item);
      if (item.t === "step" && (!st || isPrefillStep(st))) return false;
      if (item.t === "step" && st.kind === "todo" && working) return false; // pinned above the composer instead
      return true;
    });
    if (working) {
      const lastThink = shown.map((x) => x.item.t).lastIndexOf("think");
      shown = shown.filter((x, k) => x.item.t !== "think" || k === lastThink);
      const stepIdx = shown.map((x, k) => (x.item.t === "step" && stepOf(x.item).kind !== "approval" ? k : -1)).filter((k) => k >= 0);
      const hidden = stepIdx.slice(0, Math.max(0, stepIdx.length - 4)).length;
      const hide = new Set(msg.showAllSteps ? [] : stepIdx.slice(0, Math.max(0, stepIdx.length - 4)));
      if (hidden) {
        const more = document.createElement("button");
        more.type = "button";
        more.className = "work-more";
        more.textContent = msg.showAllSteps ? "Mostra solo gli ultimi passi" : (hidden === 1 ? "1 passo precedente · mostra" : `${hidden} passi precedenti · mostra`);
        more.dataset.action = "more-steps";
        wrap.appendChild(more);
      }
      shown = shown.filter((_, k) => !hide.has(k));
    }
    // consecutive finished steps of the same kind become one row ("Salvati 3 file: a · b · c")
    const GROUP = { write: ["Salvati {0} file", "file"], edit: ["Modificati {0} file", "file"], read: ["Letti {0} file", "file"], fs: ["Esplorate {0} cartelle", "dir"], fetch: ["Aperte {0} pagine", "page"], search: ["{0} ricerche", "q"] };
    const groups = [];
    for (const x of shown) {
      const st = stepOf(x.item);
      const prev = groups[groups.length - 1];
      if (st && st.done && GROUP[st.kind] && prev && prev.kind === st.kind && prev.items.every((y) => stepOf(y.item).done)) prev.items.push(x);
      else groups.push({ kind: st && GROUP[st.kind] ? st.kind : null, items: [x] });
    }
    const shortName = (label) => { const t = String(label || "").replace(/^[^:]*:\s*/, ""); return t.split("/").filter(Boolean).pop() || t; };
    const flat = [];
    for (const g of groups) {
      if (g.items.length < 2) { flat.push(g.items[0]); continue; }
      const sts = g.items.map((y) => stepOf(y.item));
      const names = sts.map((st) => shortName(st.label));
      const det = document.createElement("details");
      det.className = "tool-step tool-group done";
      const icon = `<svg class="ic" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS[g.kind] || TOOL_ICONS.shell}</svg>`;
      const list = names.length > 4 ? names.slice(0, 4).join(" · ") + ` · +${names.length - 4}` : names.join(" · ");
      det.innerHTML = `<summary>${icon}<span>${escapeHtml(GROUP[g.kind][0].replace("{0}", sts.length))}</span><span class="tool-group-names">${escapeHtml(list)}</span></summary>` +
        `<div class="tool-group-body">${sts.map((st) => `<div class="tool-group-item">${escapeHtml(st.label)}</div>`).join("")}</div>`;
      keepOpen(det, "g:" + g.items[0].item.id);
      flat.push({ node: det });
    }
    flat.forEach(({ item, i, node }) => {
      if (node) { wrap.appendChild(node); return; }
      const isLast = i === tl.length - 1;
      if (item.t === "think") {
        const det = document.createElement("details");
        const live = working && isLast && !msg.content;
        det.className = "think-block" + (live ? " live" : "");
        keepOpen(det, "t:" + i, !!msg.openThinks[i]);
        const first = (item.text || "").trim().split("\n").find((x) => x.trim()) || "";
        det.innerHTML = `<summary><span class="think-label${live ? " activity-live" : ""}">${live ? "Sto ragionando…" : "Ragionamento"}</span><span class="think-preview">${escapeHtml(first.slice(0, 110))}</span>${live ? `<button type="button" class="answer-now" data-action="answer-now"${msg.answerAsked ? " disabled" : ""}>${msg.answerAsked ? "Un attimo…" : "Rispondi subito"}</button>` : ""}<span class="activity-chev">›</span></summary>`;
        const body = document.createElement("div");
        body.className = "thinking-body";
        body.textContent = item.text;
        det.appendChild(body);
        wrap.appendChild(det);
      } else if (item.t === "step") {
        const st = steps.find((x) => x.id === item.id);
        if (!st) return;
        if (st.kind === "todo") {
          // the plan is shown once, at its latest state, where it was first written
          const card = document.createElement("div");
          card.className = working ? "todo-card" : "todo-card stopped";
          card.innerHTML = todoHtml(parseTodo(st), !!msg.todoOpen);
          card.classList.toggle("collapsed", !msg.todoOpen);
          wrap.appendChild(card);
          return;
        }
        if (st.kind === "approval" && !st.done) {
          // the agent waits for a yes / no
          const [askId, ...rest] = String(st.detail || "").split("\u0001");
          const card = document.createElement("div");
          card.className = "perm-card";
          card.innerHTML = `<div class="perm-head"><svg class="ic" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS.approval}</svg><span>${escapeHtml(st.label)}</span></div>` +
            (rest.join("\u0001") ? `<pre class="perm-detail">${escapeHtml(rest.join("\u0001"))}</pre>` : "") +
            `<div class="perm-actions"><button class="btn-chip accent" data-allow="1">Consenti</button><button class="btn-chip" data-allow="0">Rifiuta</button></div>`;
          card.querySelectorAll("button[data-allow]").forEach((b) => b.addEventListener("click", () => {
            card.querySelectorAll("button").forEach((x) => (x.disabled = true));
            SoundFX.click();
            invoke("tool_approval_answer", { id: askId, allow: b.dataset.allow === "1" }).catch(() => {});
          }));
          wrap.appendChild(card);
          return;
        }
        const row = document.createElement("details");
        row.className = `tool-step tool-row ${st.done ? "done" : "running"}`;
        const icon = `<svg class="ic" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS[st.kind] || TOOL_ICONS.shell}</svg>`;
        // pictures and videos are shown as thumbnails: their gallery tags are not repeated as text
        const stDetail = st.kind === "image" || st.kind === "video" ? (st.detail || "").replace(/\s*·?\s*\[gallery:[^\]]+\]/g, "").trim() : st.detail;
        const detClipped = stDetail && stDetail.length > 6000 ? stDetail.slice(0, 6000) + `\n… (${Math.round(stDetail.length / 1000)}k caratteri, mostrati i primi 6k)` : stDetail;
        const detHtml = detClipped
          ? (st.kind === "edit"
            ? `<div class="tool-detail-wrap"><pre class="tool-detail-pre diff-pre">${renderDiffLinesHtml(detClipped)}</pre></div>`
            : `<div class="tool-detail-wrap"><pre class="tool-detail-pre">${escapeHtml(detClipped)}</pre></div>`)
          : "";
        row.innerHTML = `<summary>${icon}<span class="${st.done ? "" : "activity-live"}">${escapeHtml(st.label)}</span>${detHtml ? `<span class="activity-chev">›</span>` : ""}</summary>` + detHtml;
        if ((st.kind === "write" || st.kind === "edit") && st.done) refreshUndoBtn();
        const isMedia = (st.kind === "image" || st.kind === "video") && st.done;
        if (detHtml || isMedia) keepOpen(row, "s:" + st.id, isMedia);
        if (isMedia) {
          row.insertAdjacentHTML("beforeend", galleryThumbsHtml(st.detail));
          fillGalleryThumbs(row);
        }
        wrap.appendChild(row);
      } else if (item.t === "note") {
        const note = document.createElement("div");
        note.className = "md-body work-note";
        renderMarkdownInto(note, item.text);
        linkCitations(note, msg.sources || []);
        wrap.appendChild(note);
      } else if (item.t === "user") {
        const u = document.createElement("div");
        u.className = "steer-bubble";
        u.innerHTML = `<span class="steer-tag">Hai aggiunto</span>${escapeHtml(item.text)}`;
        wrap.appendChild(u);
      }
    });
    el.appendChild(wrap);
  }
  if (typeof renderPinnedTodo === "function") renderPinnedTodo();
  if (msg.isStreaming) window.noteBrowserSteps?.(msg); // the globe shows when the agent is browsing
  // live status while nothing is being written yet
  if (working && !msg.content) {
    const last = tl[tl.length - 1];
    // a running step is already on screen as its own live row: no second line saying the same
    const runningShown = steps.some((st) => !st.done && st.kind !== "approval" && !isPrefillStep(st));
    if ((!last || last.t !== "think") && !runningShown) {
      const running = [...steps].reverse().find((st) => !st.done && st.kind !== "approval");
      const todo = steps.find((st) => st.kind === "todo");
      const items = todo ? parseTodo(todo) : [];
      const prog = items.length ? ` · ${items.filter((x) => x.status === "completed").length}/${items.length}` : "";
      const live = document.createElement("div");
      live.className = "activity-live live-line";
      live.textContent = (running ? `${String(running.label).replace(/…$/, "")}…` : "Sto pensando…") + prog;
      el.appendChild(live);
    }
  }

  // Rich Markdown Body, with [n] citations turned into source chips and a soft pulsing dot while streaming
  const mdDiv = document.createElement("div");
  mdDiv.className = "md-body";
  if (msg.content) {
    renderMarkdownInto(mdDiv, shownContent(msg));
    linkCitations(mdDiv, msg.sources || []);
  }
  if (msg.isStreaming && msg.content) {
    const dot = document.createElement("span");
    dot.className = "stream-dot";
    const last = deepestLastBlock(mdDiv);
    (last || mdDiv).appendChild(dot);
  }
  el.appendChild(mdDiv);
  // an empty answer never stays without a reason: closed app, or still being written on another device
  const cut = !working && !msg.content && !msg.statusNote && !(msg.timeline || []).some((x) => x.t === "note");
  if (!working && !msg.content && (msg.statusNote || cut)) {
    const note = document.createElement("div");
    note.className = "msg-note";
    note.textContent = msg.statusNote || "Risposta interrotta: l'app si è chiusa prima della fine. Premi Rigenera per riprovare.";
    el.appendChild(note);
  }

  // Sources: one compact row at the end ("Fonti"), expandable into the full list
  if (msg.sources && msg.sources.length > 0 && !working) {
    const box = document.createElement("details");
    box.className = "sources-box";
    if (msg.sourcesOpen) box.open = true;
    box.addEventListener("toggle", () => { if (box.dataset.built) msg.sourcesOpen = box.open; });
    requestAnimationFrame(() => { box.dataset.built = "1"; });
    const sm = document.createElement("summary");
    const doms = [...new Set(msg.sources.map((x) => x.domain))].slice(0, 4);
    sm.innerHTML = `<span class="src-bubbles">${doms.map((d) => `<span class="src-bubble" title="${escapeHtml(d)}">${escapeHtml((d || "?")[0].toUpperCase())}</span>`).join("")}</span><span>Fonti · ${msg.sources.length}</span>`;
    box.appendChild(sm);
    const strip = document.createElement("div");
    strip.className = "sources-strip";
    msg.sources.forEach((src, sIdx) => {
      const card = document.createElement("button");
      card.className = "source-card";
      card.title = src.url;
      card.innerHTML = `<div class="source-domain">[${sIdx + 1}] ${escapeHtml(src.domain)}</div><div class="source-title">${escapeHtml(src.title)}</div>`;
      card.addEventListener("click", () => openExternal(src.url));
      strip.appendChild(card);
    });
    box.appendChild(strip);
    el.appendChild(box);
  }

  // Clickable Created / Edited Files Chips (Word .docx, code, extracted docs)
  if (msg.createdFiles && msg.createdFiles.length > 0) {
    const fstrip = document.createElement("div");
    fstrip.className = "created-files-strip";
    for (const f of msg.createdFiles) {
      const grp = document.createElement("div");
      grp.className = "file-chip-group";
      const pv = document.createElement("button");
      pv.className = "file-preview-btn";
      pv.textContent = "Anteprima";
      pv.addEventListener("click", () => showFilePreview(f));
      const chip = document.createElement("button");
      chip.className = "file-action-chip";
      chip.title = f.path;
      chip.textContent = `Apri ${f.name}`;
      chip.addEventListener("click", async () => {
        try {
          await openLocalPath(f.path);
        } catch (e) {
          appendLogLine(`ℹ Nessuna app ha aperto ${f.name} (${e.message || e}): mostro l'anteprima. Percorso: ${f.path}`);
          showFilePreview(f);
        }
      });
      grp.appendChild(pv);
      grp.appendChild(chip);
      if (androidBridge()) {
        const dl = document.createElement("button");
        dl.className = "file-preview-btn";
        dl.textContent = "Salva";
        dl.title = "Copia in Download/ColabAI";
        dl.addEventListener("click", () => {
          const r = saveToDownloads(f.path);
          if (r && r.startsWith("ok:")) dl.textContent = "Salvato";
        });
        grp.appendChild(dl);
      }
      fstrip.appendChild(grp);
    }
    el.appendChild(fstrip);
  }

  // Action Bar + Live tok/s
  if (!msg.isStreaming || msg.tps != null || msg.totalTokens != null) {
    const footer = document.createElement("div");
    footer.className = "msg-footer";

    const actions = document.createElement("div");
    actions.className = "msg-actions";
    if (msg.content) {
      const copyBtn = document.createElement("button");
      copyBtn.className = "msg-action-btn";
      copyBtn.textContent = "Copia";
      copyBtn.addEventListener("click", () => {
        navigator.clipboard?.writeText(msg.content);
        copyBtn.textContent = "Copiato";
        setTimeout(() => { copyBtn.textContent = "Copia"; }, 1400);
      });
      actions.appendChild(copyBtn);
    }
    if (!msg.isStreaming && Array.isArray(msg.versions) && msg.versions.length > 1) {
      const curV = typeof msg.versionIdx === "number" ? msg.versionIdx : msg.versions.length - 1;
      const nav = document.createElement("span");
      nav.className = "version-nav";
      const prevB = document.createElement("button");
      prevB.className = "msg-action-btn ver-btn";
      prevB.textContent = "‹";
      prevB.disabled = curV <= 0;
      prevB.title = "Versione precedente";
      const lbl = document.createElement("span");
      lbl.className = "ver-lbl";
      lbl.textContent = `${curV + 1}/${msg.versions.length}`;
      const nextB = document.createElement("button");
      nextB.className = "msg-action-btn ver-btn";
      nextB.textContent = "›";
      nextB.disabled = curV >= msg.versions.length - 1;
      nextB.title = "Versione successiva";
      const pickVer = (vIdx) => {
        const snapV = msg.versions[vIdx];
        if (!snapV) return;
        msg.versionIdx = vIdx;
        msg.content = snapV.content || "";
        msg.reasoning = snapV.reasoning || "";
        msg.sources = snapV.sources || [];
        msg.toolSteps = snapV.toolSteps || [];
        msg.timeline = snapV.timeline || [];
        msg.createdFiles = snapV.createdFiles || [];
        msg.tps = snapV.tps ?? null;
        msg.totalTokens = snapV.totalTokens ?? null;
        msg.workMs = snapV.workMs ?? null;
        msg.model = snapV.model || msg.model;
        patchOrRender(msg, host, idx);
      };
      prevB.addEventListener("click", () => pickVer(curV - 1));
      nextB.addEventListener("click", () => pickVer(curV + 1));
      nav.append(prevB, lbl, nextB);
      actions.appendChild(nav);
    }
    if (!msg.isStreaming && idx === chatHistory.length - 1) {
      const regenBtn = document.createElement("button");
      regenBtn.className = "msg-action-btn";
      regenBtn.textContent = "↻ Rigenera";
      regenBtn.addEventListener("click", regenerateLast);
      actions.appendChild(regenBtn);
    }
    footer.appendChild(actions);

    if (msg.tps != null || msg.totalTokens != null) {
      const meta = document.createElement("div");
      meta.className = "msg-meta";
      const parts = [];
      if (msg.tps != null) parts.push(`${msg.tps.toFixed(1)} token/s`);
      if (msg.totalTokens != null) parts.push(`${msg.totalTokens} token`);
      meta.innerHTML = parts.join(" · ");
      footer.appendChild(meta);
    }
    el.appendChild(footer);
  }
}

// One listener on the chat list for the folds inside answers (steps, thoughts, to-do, "N passi precedenti"):
// it survives the patch-only redraws of a streaming answer, where per-node listeners get lost.
function wireChatFolds() {
  const list = $("chatMessages");
  if (!list || list.dataset.folds) return;
  list.dataset.folds = "1";
  list.addEventListener("click", (e) => {
    const host = e.target.closest("[data-msg-id]");
    const msg = host && chatHistory.find((m) => m.id === host.dataset.msgId);
    if (!msg) return;
    const det = e.target.closest("summary")?.parentElement;
    if (det?.dataset.openKey) {
      if (!msg.openSteps) msg.openSteps = {};
      msg.openSteps[det.dataset.openKey] = !det.open; // read before the browser flips it
      if (!det.open && msg.isStreaming) requestAnimationFrame(() => followThinking(det));
      return;
    }
    const head = e.target.closest(".todo-card .todo-head");
    if (head) {
      const card = head.closest(".todo-card");
      msg.todoOpen = card.classList.contains("collapsed");
      card.classList.toggle("collapsed", !msg.todoOpen);
      head.setAttribute("aria-expanded", String(msg.todoOpen));
      head.title = msg.todoOpen ? "Comprimi" : "Mostra tutto";
      try { SoundFX.click(); } catch (_) {}
      return;
    }
    if (e.target.closest('[data-action="more-steps"]')) {
      msg.showAllSteps = !msg.showAllSteps;
      if (msg.isStreaming) patchStreamingMessage(msg.id); else renderChat(true);
    }
  });
}

// Open thought boxes follow the text as it streams, like the chat itself. Touching, scrolling or clicking
// inside one pauses it so it can be read; it starts following again a few seconds after the last touch
// (or at once when scrolled back to the end). State lives in a WeakMap: the patch-only redraw keeps the
// same box element but rewrites its attributes.
const THINK_RESUME_MS = 4000;
const thinkPause = new WeakMap(); // box -> { until, holding }
function wireThinkFollow() {
  const list = $("chatMessages");
  if (!list || list.dataset.thinkFollow) return;
  list.dataset.thinkFollow = "1";
  const boxOf = (e) => e.target.closest?.(".think-block .thinking-body");
  const pause = (box, holding) => {
    const p = thinkPause.get(box) || {};
    p.until = Date.now() + THINK_RESUME_MS;
    if (holding !== undefined) p.holding = holding;
    thinkPause.set(box, p);
  };
  for (const ev of ["wheel", "pointerdown", "keydown"]) list.addEventListener(ev, (e) => { const b = boxOf(e); if (b) pause(b); }, { passive: true });
  list.addEventListener("touchstart", (e) => { const b = boxOf(e); if (b) pause(b, true); }, { passive: true });
  list.addEventListener("touchmove", (e) => { const b = boxOf(e); if (b) pause(b, true); }, { passive: true });
  for (const ev of ["touchend", "touchcancel"]) list.addEventListener(ev, (e) => { const b = boxOf(e); if (b) pause(b, false); }, { passive: true });
  // scrolled by hand back to the end: follow again right away
  list.addEventListener("scroll", (e) => {
    const b = e.target.closest?.(".think-block .thinking-body");
    const p = b && thinkPause.get(b);
    if (p && !p.holding && b.scrollHeight - b.scrollTop - b.clientHeight < 6) p.until = 0;
  }, { capture: true, passive: true });
}
function followThinking(el) {
  const now = Date.now();
  el.querySelectorAll(".think-block[open] .thinking-body").forEach((b) => {
    const p = thinkPause.get(b);
    if (p && (p.holding || p.until > now)) return;
    if (b.scrollHeight > b.clientHeight) b.scrollTop = b.scrollHeight;
  });
}

function patchStreamingMessage(msgId) {
  const snap = chatSnap();
  const idx = chatHistory.findIndex((m) => m.id === msgId);
  if (idx < 0) return;
  const msg = chatHistory[idx];
  const container = $("chatMessages");
  const el = container?.querySelector(`[data-msg-id="${msgId}"]`);
  if (!el) {
    renderChat(true);
    return;
  }
  const scroller = $("chatScroll");
  const existingDet = null;
  const prevThinkingState = existingDet
    ? { userToggled: existingDet.dataset.userToggled === "1", open: existingDet.open }
    : null;
  const fresh = el.cloneNode(false);
  buildAssistantInner(fresh, msg, idx, prevThinkingState, el);
  morphChildren(el, fresh);
  wireThinkFollow();
  followThinking(el);
  chatStickToBottom(scroller);
  updateJumpButton();
  updateContextMeter();
}

// Fluid (every frame) while redraws are cheap; when a long agent answer makes each redraw slow,
// the pause grows with it so the page never stops responding.
let lastStreamPatch = 0;
let lastPatchCost = 0;
let streamTimer = null;
// Smooth writing: the model sends text in bursts (several words per packet, uneven gaps); the chat shows it
// letter by letter at the screen's frame rate (60/120/144 Hz) catching up with a short delay, so it flows
// instead of jumping. Off in the Settings ("Testo fluido"); "Frequenza fissa" draws at most 60 times a second.
const SMOOTH_CATCHUP_MS = 160;
let smoothRaf = null, smoothLast = 0;
const smoothOn = () => localStorage.getItem("smoothText") !== "0";
function shownContent(msg) {
  const c = msg.content || "";
  if (!msg.isStreaming || msg._shown == null || msg._shown >= c.length || !smoothOn()) return c;
  let n = msg._shown;
  const code = c.charCodeAt(n - 1);
  if (code >= 0xd800 && code <= 0xdbff) n++; // never split an emoji
  return c.slice(0, n);
}
function smoothText(msg) {
  if (!smoothOn()) { msg._shown = null; return; }
  if (smoothRaf != null) return;
  const tick = (now) => {
    smoothRaf = null;
    const fixed = localStorage.getItem("refreshMode") === "60";
    if (fixed && now - smoothLast < 15.5) { smoothRaf = requestAnimationFrame(tick); return; }
    const dt = smoothLast ? Math.min(100, now - smoothLast) : 16.7;
    smoothLast = now;
    const m = chatHistory.find((x) => x.isStreaming && x._shown != null && x._shown < (x.content || "").length);
    if (!m) { smoothLast = 0; return; }
    const backlog = m.content.length - m._shown;
    m._shown += Math.max(1, Math.ceil(backlog * dt / SMOOTH_CATCHUP_MS));
    if (m.id) scheduleStreamingRender(m.id);
    smoothRaf = requestAnimationFrame(tick);
  };
  smoothRaf = requestAnimationFrame(tick);
}

function scheduleStreamingRender(msgId) {
  pendingStreamMsgId = msgId;
  if (streamRafId != null || streamTimer != null) return;
  const gap = lastPatchCost > 8 ? Math.min(250, lastPatchCost * 3) : 0;
  const wait = Math.max(0, gap - (performance.now() - lastStreamPatch));
  streamTimer = setTimeout(() => {
    streamTimer = null;
    streamRafId = requestAnimationFrame(() => {
      streamRafId = null;
      const t0 = performance.now();
      const id = pendingStreamMsgId;
      pendingStreamMsgId = null;
      if (id) patchStreamingMessage(id);
      lastStreamPatch = performance.now();
      lastPatchCost = lastStreamPatch - t0;
    });
  }, wait);
}

function renderChat(preserveScroll = false) {
  const snap = chatSnap();
  if (typeof renderGoalBar === "function") renderGoalBar();
  const container = $("chatMessages");
  const scroller = $("chatScroll");
  setupChatScrollTracking();
  if (!preserveScroll) chatAutoStick = true; // opening / switching a chat starts at its end
  if (chatHistory.length === 0) {
    const activeModel = snap ? modelById(snap.activeModelId) : null;
    const subtitle = window.apiTarget
      ? `Connesso a ${chatModelName()}. Ricerca web multi-sito e lettura pagine attive.`
      : snap?.isRunning && activeModel?.category === "llm"
      ? `Connesso a ${activeModel.badgeTag} su ${snap.activeHardware}. Ricerca web multi-sito e lettura pagine attive.`
      : "Avvia un modello LLM nella tab Server GPU per iniziare a chattare qui con ricerca web, lettura siti e allegati.";
    container.innerHTML = `
      <div class="chat-welcome">
        <div class="welcome-top">
          <div class="logo" data-logo aria-hidden="true"></div>
          <div><h2>Come posso aiutarti oggi?</h2><p>${escapeHtml(subtitle)}</p></div>
        </div>
        <div class="starter-grid">
          <button class="starter-card" data-prompt="Cerca le ultime notizie AI e tech di oggi sul web e riassumile con le fonti"><i data-px="news"></i>Ultime notizie AI di oggi<span>Ricerca live multi-sito</span></button>
          <button class="starter-card" data-prompt="Cerca su X (Twitter) le discussioni tech più recenti di oggi"><i data-px="search"></i>Cerca novità su X<span>Ricerca mirata su siti</span></button>
          <button class="starter-card" data-prompt="Scrivimi uno script Python pulito ed efficiente per organizzare file per estensione"><i data-px="code"></i>Aiuto programmazione<span>Codice con copia rapida</span></button>
          <button class="starter-card" data-prompt="Spiegami in modo semplice e chiaro la differenza tra quantizzazione Q4 e Q8 negli LLM"><i data-px="bulb"></i>Spiegazione chiara<span>Ragionamento strutturato</span></button>
        </div>
      </div>
    `;
    window.Pixel?.fill(container);
    container.querySelectorAll(".starter-card").forEach((btn) => {
      btn.addEventListener("click", () => {
        $("chatInput").value = btn.dataset.prompt;
        sendChat();
      });
    });
    return;
  }

  container.innerHTML = "";
  wireChatFolds();

  chatHistory.forEach((msg, idx) => {
    const el = document.createElement("div");
    el.className = `msg ${msg.role}`;
    if (!msg.id && msg.role === "assistant") msg.id = `old-${idx}-${Date.now().toString(36)}`; // chats saved before ids existed
    if (msg.id) el.dataset.msgId = msg.id;

    if (msg.role === "assistant") {
      buildAssistantInner(el, msg, idx, null);
    } else if (msg.role === "compacted") {
      const det = document.createElement("details");
      const sum = document.createElement("summary");
      det.className = "compact-notice";
      const saved = (msg.beforeTokens || 0) - (msg.afterTokens || 0);
      sum.innerHTML = msg.beforeTokens
        ? `<span class="cn-line"></span><span class="cn-text">${msg.auto ? "Compattata automaticamente" : "Conversazione compattata"} · ${fmtTok(msg.beforeTokens)} → ${fmtTok(msg.afterTokens)} token · <b>${fmtTok(saved)} risparmiati</b> (−${Math.round((saved / msg.beforeTokens) * 100)}%)</span><span class="cn-line"></span>`
        : `<span class="cn-line"></span><span class="cn-text">Contesto precedente compattato · leggi il riassunto</span><span class="cn-line"></span>`;
      const body = document.createElement("div");
      body.className = "compacted-body";
      body.textContent = msg.content || "";
      det.appendChild(sum);
      det.appendChild(body);
      el.appendChild(det);
    } else {
      // User bubble
      if (msg.statusNote) {
        const note = document.createElement("div");
        note.className = "msg-note";
        note.textContent = msg.statusNote;
        el.appendChild(note);
      }
      if (msg.images && msg.images.length > 0) {
        const imgsDiv = document.createElement("div");
        imgsDiv.className = "msg-images";
        msg.images.slice(0, 6).forEach((src) => {
          const im = document.createElement("img");
          im.src = src;
          imgsDiv.appendChild(im);
        });
        if (msg.images.length > 6) {
          const more = document.createElement("span");
          more.className = "msg-images-more";
          more.textContent = `+${msg.images.length - 6}`;
          imgsDiv.appendChild(more);
        }
        el.appendChild(imgsDiv);
      }
      const textNode = document.createElement("div");
      textNode.textContent = msg.content || "";
      el.appendChild(textNode);
      container.appendChild(el);
      if (!snap?.isChatStreaming) container.appendChild(userTools(msg, idx, el));
      return;
    }

    container.appendChild(el);
  });
  chatStickToBottom(scroller);
  updateJumpButton();
  updateContextMeter();
}

function buildWireContent(msg) {
  let fullText = msg.content || "";
  if (msg.files && msg.files.length > 0) {
    const fileBlocks = msg.files
      .map((f) => {
        const pathInfo = f.localPath ? ` (Percorso locale modificabile: ${f.localPath})` : "";
        return `\n\n--- File: ${f.name}${pathInfo} ---\n${f.textContent}`;
      })
      .join("");
    fullText = fullText ? fullText + fileBlocks : fileBlocks.trim();
  }
  if (msg.images && msg.images.length > 0) {
    const parts = [];
    if (fullText) parts.push({ type: "text", text: fullText });
    for (const url of msg.images) {
      parts.push({ type: "image_url", image_url: { url } });
    }
    return parts;
  }
  return fullText;
}

function snapshotAssistantVersion(m) {
  return {
    content: m.content || "",
    reasoning: m.reasoning || "",
    sources: m.sources || [],
    toolSteps: m.toolSteps || [],
    timeline: m.timeline || [],
    createdFiles: m.createdFiles || [],
    tps: m.tps ?? null,
    totalTokens: m.totalTokens ?? null,
    workMs: m.workMs ?? null,
    model: m.model || "",
  };
}

let pendingPrevVersions = null;
async function regenerateLast() {
  if (snap?.isChatStreaming) return;
  if (chatHistory.length < 2) return;
  pendingPrevVersions = null;
  if (chatHistory[chatHistory.length - 1].role === "assistant") {
    const prev = chatHistory.pop();
    const existing = Array.isArray(prev.versions) && prev.versions.length ? [...prev.versions] : [snapshotAssistantVersion(prev)];
    // Keep the current active version synced in the list before appending the new regeneration
    if (typeof prev.versionIdx === "number" && existing[prev.versionIdx]) {
      existing[prev.versionIdx] = snapshotAssistantVersion(prev);
    }
    pendingPrevVersions = existing.slice(-8);
  }
  // picture model in chat: a new picture from the same request (the old one stays in the gallery)
  if (window.apiTarget?.isImage) {
    pendingPrevVersions = null;
    const lastUser = [...chatHistory].reverse().find((m) => m.role === "user");
    if (lastUser) { await imageTurn(lastUser.content || ""); return; }
  }
  await triggerAssistantTurn();
}

function switchToTab(tabName) {
  document.querySelectorAll(".nav-btn").forEach((b) => {
    b.classList.toggle("active", b.dataset.tab === tabName);
  });
  document.querySelectorAll(".tab-panel").forEach((p) => {
    p.classList.toggle("active", p.id === `tab-${tabName}`);
  });
  if (tabName === "dsh") {
    const curLlmUrl = (snap?.isRunning && snap?.activeUrl) ? snap.activeUrl : "";
    if (!dshLoaded || (curLlmUrl && dshSyncedUrl && curLlmUrl !== dshSyncedUrl)) {
      loadEmbeddedDsh(dshLoaded);
    }
  }
}

// One launch at a time: re-entering the tab (or pressing Riavvia) while DeepSeek Harness is still starting
// must not start a second launch, which would kill the first one and report a false "non ha risposto".
let dshLaunching = null;
function loadEmbeddedDsh(forceRestart) {
  if (dshLaunching) return dshLaunching;
  dshLaunching = runEmbeddedDsh(forceRestart).finally(() => { dshLaunching = null; });
  return dshLaunching;
}

async function runEmbeddedDsh(forceRestart) {
  $("dshLoading").style.display = "block";
  $("dshFrame").style.display = "none";
  $("dshStatus").textContent = forceRestart
    ? "Riavvio DeepSeek Harness in corso..."
    : "Avvio DeepSeek Harness in locale...";
  try {
    const url = await invoke("open_deepseek_harness");
    dshLoaded = true;
    dshSyncedUrl = snap?.activeUrl || "";
    dshProxyUrl = url;
    $("dshStatus").textContent = `DeepSeek Harness · ${url}`;
    $("dshLoading").style.display = "none";
    $("dshFrame").style.display = "block";
    $("dshFrame").src = `${url}?t=${Date.now()}`;
  } catch (e) {
    $("dshStatus").textContent = `Errore DeepSeek Harness: ${e}`;
    notify(`DeepSeek Harness: ${errText(e)}`);
  }
}

async function persistChats() {
  if (!currentChatId && chatHistory.length === 0) return;
  if (!currentChatId) {
    currentChatId = `chat-${Date.now()}`;
    if (typeof pendingGoal !== "undefined" && pendingGoal) { localStorage.setItem(`goal:${currentChatId}`, pendingGoal); pendingGoal = ""; }
  }
  const firstUser = chatHistory.find((m) => m.role === "user") || rewound?.list[rewound.cur]?.[0];
  const title = (firstUser?.content || "Nuova chat").trim().slice(0, 48);
  const slimMsgs = chatHistory.map((m) => slimMessage(m));
  const existingIdx = savedChats.findIndex((c) => c.id === currentChatId);
  const entry = { id: currentChatId, title, updatedAt: Date.now(), messages: slimMsgs };
  if (rewound) entry.rewound = { at: rewound.at, cur: rewound.cur, list: rewound.list.map((t) => (t ? t.map((m) => slimMessage(m, 1)) : null)) };
  if (existingIdx >= 0) {
    savedChats[existingIdx] = entry;
  } else {
    savedChats.unshift(entry);
  }
  if (window.ChatFolders) savedChats = ChatFolders.trim(savedChats);
  renderChatDrawer();
  try {
    await invoke("save_chats", { jsonData: JSON.stringify(savedChats) });
    if (typeof scheduleSync === "function") scheduleSync();
  } catch (e) {
    notify(`Le chat non sono state salvate su disco: ${errText(e)}`, "warn");
  }
}

// Slide-in/out chat history: display toggles around a CSS transition on the .open class
let drawerHideTimer = null;
function openChatDrawer() {
  const bd = $("chatDrawerBackdrop");
  clearTimeout(drawerHideTimer);
  bd.style.display = "flex";
  void bd.offsetWidth;
  bd.classList.add("open");
}
function closeChatDrawer() {
  const bd = $("chatDrawerBackdrop");
  if (bd.style.display === "none") return;
  bd.classList.remove("open");
  clearTimeout(drawerHideTimer);
  drawerHideTimer = setTimeout(() => { bd.style.display = "none"; }, 260);
}

function renderChatDrawer() { window.ChatFolders?.render(); }

function startNewChat() {
  if (snap?.isChatStreaming) {
    invoke("stop_chat_stream").catch(() => {});
    const streaming = chatHistory.find((m) => m.isStreaming);
    if (streaming) streaming.isStreaming = false;
    persistChats();
  }
  cancelPendingStreamFrame();
  currentChatId = null;
  chatHistory = [];
  setRewound(null);
  lastRealContextTokens = 0;
  pendingAttachments = [];
  renderAttachments();
  renderChatDrawer();
  renderChat();
  updateContextMeter("");
}

async function triggerAssistantTurn() {
  const wireHistory = chatHistory.map((m) => ({
    role: m.role === "compacted" ? "user" : m.role,
    content:
      m.role === "compacted"
        ? `[Contesto precedente compattato della conversazione]\n${m.content || ""}`
        : buildWireContent(m),
    id: m.id,
    sent: m.role === "user" ? sentAt(m) : undefined,
    steps: m.role === "assistant" ? condensedSteps(m) : undefined,
  }));
  const assistantId = `a-${Date.now()}`;
  const inheritedVersions = pendingPrevVersions ? [...pendingPrevVersions] : null;
  pendingPrevVersions = null;
  chatHistory.push({
    id: assistantId,
    role: "assistant",
    content: "",
    images: [],
    files: [],
    toolSteps: [],
    sources: [],
    createdFiles: [],
    reasoning: "",
    tps: null,
    totalTokens: null,
    isStreaming: true,
    startedAt: Date.now(),
    workMs: null,
    versions: inheritedVersions || undefined,
    versionIdx: inheritedVersions ? inheritedVersions.length : undefined,
    model: chatModelName(),
    routed: window.apiTarget?.model.startsWith("openrouter/") ? window.apiTarget.provider : undefined,
  });
  renderChat();
  persistChats();

  try {
    await invoke("send_chat_message", {
      history: wireHistory,
      messageId: assistantId,
      webSearch: webSearchEnabled || deepResearchEnabled,
      agentMode: agentModeEnabled,
      systemPrompt: withReplyLanguage(customSystemPrompt),
      temperature: chatTemperature,
      goal: typeof currentGoal === "function" ? currentGoal() : "",
      subagents: typeof subagentsEnabled !== "undefined" ? subagentsEnabled : false,
      deepResearch: deepResearchEnabled,
      searchFocus,
    });
  } catch (err) {
    const target = chatHistory.find((m) => m.id === assistantId);
    if (target) {
      target.content = `Errore: ${err}`;
      target.isStreaming = false;
    }
    renderChat();
  }
}

async function sendChat() {
  const snap = chatSnap();
  chatAutoStick = true; // a new message always follows its reply
  if (snap?.isChatStreaming) {
    const t = $("chatInput").value.trim();
    if (!t) {
      await invoke("stop_chat_stream");
      return;
    }
    // writing while it works adds to the queue instead of stopping it
    $("chatInput").value = "";
    steerQueue.push({ text: t });
    renderSteerQueue();
    SoundFX.send();
    try { await invoke("queue_chat_message", { text: t }); } catch (_) {}
    updateSendButton();
    return;
  }
  const input = $("chatInput");
  if (typeof handleSlash === "function" && input.value.trim().startsWith("/") && handleSlash(input.value.trim())) return;
  const text = input.value.trim();
  if (!text && pendingAttachments.length === 0) return;
  if (attachmentsBusy()) {
    notify("Attendi che gli allegati siano pronti (cerchio completato), poi invia.", "info", 4000);
    return;
  }
  const activeLlm = snap ? modelById(snap.activeModelId) : null;
  if (!(snap?.isRunning && activeLlm?.category === "llm" && snap?.activeUrl) && !window.apiTarget) {
    updateContextMeter("⚠ Nessun LLM attivo: avvialo nella tab Server GPU o scegli un modello API (il messaggio resta nella casella).");
    SoundFX.error();
    return;
  }
  if (autoCompactOn && contextPct() >= AUTO_COMPACT_PCT && chatHistory.length >= 4) {
    await maybeAutoCompact();
  }
  input.value = "";
  SoundFX.send();

  const usable = pendingAttachments.filter((a) => a.status !== "error");
  const vision = activeModelHasVision();
  const images = vision
    ? usable.flatMap((a) => (a.kind === "image" && a.dataUrl ? [a.dataUrl] : (a.images || []).map((im) => im.dataUrl)))
    : [];
  const files = usable
    .filter((a) => a.kind !== "image" && (a.textContent || "").trim())
    .map((a) => ({ name: a.name, textContent: a.textContent, localPath: a.localPath || "" }));
  pendingAttachments = [];
  renderAttachments();

  const fileNote = files.length > 0 ? `Allegati: ${files.map((f) => f.name).join(", ")}` : "";
  chatHistory.push(adoptRewound({
    id: `u-${Date.now()}`,
    role: "user",
    content: text || (images.length > 0 ? "Analizza questa immagine." : ""),
    images,
    files,
    statusNote: fileNote,
    reasoning: "",
    isStreaming: false,
  }));

  // an API picture model is the chat model: the message is the prompt, the answer is the picture
  if (window.apiTarget?.isImage) { await imageTurn(text); return; }
  await triggerAssistantTurn();
}

// One picture made by the API picture model chosen as chat model (image_api.rs), shown like the GPU ones
// and saved in the gallery (so it reaches the other devices too).
async function imageTurn(prompt) {
  const at = window.apiTarget;
  const msg = {
    id: `a-${Date.now()}`, role: "assistant", content: "", images: [], files: [], reasoning: "", isStreaming: true, model: chatModelName(),
    startedAt: Date.now(), timelineCollapsed: false,
    toolSteps: [{ id: "img1", kind: "image", label: `Genero l'immagine con ${at.model}…`, done: false }],
  };
  chatHistory.push(msg);
  renderChat(true);
  try {
    const r = await invoke("api_image_generate", { prompt, width: null, height: null });
    const names = r?.names || [];
    msg.toolSteps[0] = { id: "img1", kind: "image", label: `Immagine creata con ${r.model} (${r.provider})`, done: true, detail: names.map((n) => `[gallery:${n}]`).join("\n") };
    msg.content = names.length > 1 ? `Ecco ${names.length} immagini. Le trovi anche nella Galleria.` : "Ecco l'immagine. La trovi anche nella Galleria.";
    if (typeof Studio !== "undefined") Studio.refreshGallery?.();
    SoundFX.done();
  } catch (e) {
    msg.toolSteps[0] = { id: "img1", kind: "image", label: "Immagine non creata", done: true };
    msg.content = `⚠ ${errText(e)}`;
    SoundFX.error();
  }
  msg.isStreaming = false;
  msg.workMs = Date.now() - msg.startedAt;
  renderChat(true);
  persistChats();
}

async function init() {
  catalog = await invoke("get_catalog");
  // image/video models added before the LoRA/MLX check: verify them once, then refresh the menus
  invoke("hub_check_media").then((n) => { if (n > 0) invoke("get_catalog").then((c) => c?.models && applyCatalogModels(c.models)).catch(() => {}); }).catch(() => {});

  const selModel = $("selectModel");
  for (const m of catalog.models) {
    const opt = document.createElement("option");
    opt.value = m.id;
    opt.textContent = m.label;
    selModel.appendChild(opt);
  }

  const selGpu = $("selectGpu");
  catalog.gpus.forEach((g, idx) => {
    const opt = document.createElement("option");
    opt.value = String(idx);
    opt.textContent = g.label;
    selGpu.appendChild(opt);
  });

  // Listeners
  await listen("log", (ev) => {
    const line = String(ev.payload ?? "");
    // failures of the server start must be seen from any tab, not only in the Server console
    // the line starts with the time ("[10:16:13] ") and, for the second session, with "[2ª sessione] "
    const m = line.match(/^(\[2ª sessione\] )?(?:\[[\d:]+\] )?(Errore avvio|Controllo stato Colab fallito)(.*)$/s);
    if (m) {
      const what = m[2] === "Errore avvio" ? "Avvio non riuscito" : m[2];
      notify(`${m[1] ? "Seconda sessione · " : ""}${what}${m[3].replace(/^:\s*/, ": ")}`, m[2].startsWith("Errore") ? "error" : "warn", 9000);
      if (m[1]) window.mediaStartFailed?.();
    }
    appendLogLine(line); // the log keeps it too
  });
  await listen("access-request", (ev) => Access.ask(ev.payload));
  await listen("state-update", (ev) => renderSnapshot(ev.payload));
  await listen("internal-error", (ev) => notify(String(ev.payload || "")));
  await listen("confirm-close", () => {
    $("modalCloseConfirm").style.display = "flex";
  });
  await listen("native-file-hover", (ev) => {
    const card = document.querySelector(".composer-card");
    if (card) card.classList.toggle("drop-active", !!ev.payload);
  });
  await listen("native-file-drop", (ev) => {
    const card = document.querySelector(".composer-card");
    if (card) card.classList.remove("drop-active");
    handleNativeDroppedPaths(ev.payload);
  });
  await listen("chat-delta", (ev) => {
    const d = ev.payload;
    lastDeltaAt = Date.now();
    const msg = chatHistory.find((m) => m.id === d.messageId);
    if (!msg) return;
    if (!msg.timeline) msg.timeline = [];
    const tl = msg.timeline;
    if (d.reasoningDelta) {
      const last = tl[tl.length - 1];
      if (last && last.t === "think") last.text += d.reasoningDelta;
      else tl.push({ t: "think", text: d.reasoningDelta });
    }
    if (d.toolStep && d.toolStep.kind === "user") {
      // a message the user added while the agent worked, now read by the model
      tl.push({ t: "user", text: d.toolStep.label });
      const qi = steerQueue.findIndex((q) => q.text === d.toolStep.label);
      if (qi >= 0) steerQueue.splice(qi, 1);
      renderSteerQueue();
    } else if (d.toolStep) {
      if (d.toolStep.kind === "approval") permissionWaiting(d.toolStep);
      if (d.toolStep.kind === "shell") { clearTimeout(jobsTimer); jobsTimer = setTimeout(refreshJobs, 1500); }
      if (!tl.some((x) => x.t === "step" && x.id === d.toolStep.id)) {
        // text written before the tools ran is a progress note: it stays visible, in order
        if ((msg.content || "").trim()) tl.push({ t: "note", text: msg.content });
        msg.content = "";
        tl.push({ t: "step", id: d.toolStep.id });
      }
      if (!msg.toolSteps) msg.toolSteps = [];
      const existing = msg.toolSteps.find((s) => s.id === d.toolStep.id);
      if (existing) {
        existing.label = d.toolStep.label;
        existing.done = d.toolStep.done;
        if (d.toolStep.detail != null) existing.detail = d.toolStep.detail;
      } else {
        msg.toolSteps.push(d.toolStep);
        SoundFX.search();
      }
    }
    if (d.sources && d.sources.length > 0) {
      msg.sources = d.sources;
    }
    if (d.createdFiles && d.createdFiles.length > 0) {
      msg.createdFiles = d.createdFiles;
    }
    if (d.reasoningDelta) msg.reasoning += d.reasoningDelta;
    if (d.replaceContent != null) {
      if (d.keepAsNote && (msg.content || "").trim()) tl.push({ t: "note", text: msg.content });
      msg.content = d.replaceContent;
      msg._shown = Math.min(msg._shown ?? 0, msg.content.length);
    } else if (d.contentDelta) {
      if (msg._shown == null) msg._shown = (msg.content || "").length;
      msg.content += d.contentDelta;
      smoothText(msg);
      if (msg.id === chatHistory[chatHistory.length - 1]?.id) Haptic.tick(); // the answer being watched
    }
    // time spent working before the answer started (shown as "Ha lavorato per X s")
    if (msg.workMs == null && msg.startedAt && (msg.content || d.done)) msg.workMs = Date.now() - msg.startedAt;
    if (d.tokensPerSec != null) msg.tps = d.tokensPerSec;
    if (d.totalTokens != null) msg.totalTokens = d.totalTokens;
    if (d.cacheUse) msg.cacheUse = d.cacheUse;
    if (d.promptTokens != null) msg.promptTokens = d.promptTokens;
    if (d.promptTokens != null) {
      lastRealContextTokens = d.promptTokens + (d.totalTokens || 0);
      if (!d.done) liveContextMeter(); // it follows the agent's steps, not only the end of the answer
    }
    if (d.error) msg.content += (msg.content ? "\n\n" : "") + `⚠ ${d.error}`;
    if (d.done) {
      cancelPendingStreamFrame();
      msg.isStreaming = false;
      msg._shown = null; // the whole answer at once
      // nothing keeps spinning once the answer is over (stopped, failed or finished)
      for (const st of msg.toolSteps || []) if (!st.done && st.kind !== "approval") st.done = true;
      if (!d.error && !(msg.content || "").trim() && !(msg.timeline || []).some((x) => x.t === "note")) msg.statusNote = "Fermata prima della risposta: premi Rigenera per riprovare.";
      if (Array.isArray(msg.versions)) {
        const vi = typeof msg.versionIdx === "number" ? msg.versionIdx : msg.versions.length;
        msg.versions[vi] = snapshotAssistantVersion(msg);
        msg.versionIdx = vi;
      }
      if (d.error) { SoundFX.error(); Access.fromMessage(d.error); }
      else SoundFX.done();
      persistChats();
      patchStreamingMessage(d.messageId);
      if (msg.routed) noteRealModel(msg).then(() => { persistChats(); patchStreamingMessage(d.messageId); });
      updateContextMeter();
      refreshUndoBtn();
      refreshJobs();
      if (steerQueue.length) flushSteerQueue();
      else setTimeout(() => { if (!snap?.isChatStreaming) maybeAutoCompact(); }, 1200);
    } else {
      scheduleStreamingRender(d.messageId);
    }
  });

  // Theme, sound and dropdown menus
  applyTheme(appTheme);
  paintSystemBars();
  updateSoundButton();
  $("btnThemeToggle")?.addEventListener("click", () => {
    switchTheme(themeWanted === "dark" ? "light" : "dark");
    SoundFX.click();
  });
  setupDropdown("btnMoreMenu", "moreMenu");
  setupDropdown("ddModelBtn", "ddModelMenu");
  setupDropdown("ddGpuBtn", "ddGpuMenu");
  setupDropdown("effortBtn", "effortMenu");
  setupDropdown("permBtn", "permMenu");
  document.querySelectorAll("#permMenu .dd-item[data-perm]").forEach((c) => c.addEventListener("click", () => { setPerm(c.dataset.perm); closeDropdown(); SoundFX.click(); }));
  syncPermUi();
  setupDropdown("focusBtn", "focusMenu");
  document.querySelectorAll("#focusMenu .dd-item[data-focus]").forEach((c) => c.addEventListener("click", () => {
    toggleSearchFocus(c.dataset.focus);
    SoundFX.click();
  }));
  $("btnDeepResearch")?.addEventListener("click", () => {
    deepResearchEnabled = !deepResearchEnabled;
    localStorage.setItem("deepResearchEnabled", String(deepResearchEnabled));
    if (deepResearchEnabled && !webSearchEnabled) {
      webSearchEnabled = true;
      $("btnWebSearch").classList.toggle("web-on", true);
      $("btnWebSearch").setAttribute("aria-pressed", "true");
    }
    syncSearchModeUi();
    SoundFX.click();
  });
  $("btnUndoEdit")?.addEventListener("click", async () => {
    try {
      const msg = await invoke("undo_last_agent_edit");
      notify(msg, "ok", 4000);
      SoundFX.click();
    } catch (e) {
      notify(errText(e), "warn", 4000);
    }
    refreshUndoBtn();
  });
  syncSearchModeUi();
  refreshUndoBtn();
  wireTailscale();
  setupDropdown("ctxPill", "ctxPop", () => updateContextMeter());
  for (const id of ["btnRefresh", "btnCivitai", "btnHf", "btnSearchKey"]) $(id)?.addEventListener("click", () => closeDropdown());
  buildSelectMenu("selectModel", "ddModelMenu", true);
  buildSelectMenu("selectGpu", "ddGpuMenu", false);
  setupDropdown("ddProfileBtn", "ddProfileMenu");
  buildSelectMenu("selectProfile", "ddProfileMenu", false);
  $("btnSoundToggle")?.addEventListener("click", () => {
    soundEnabled = !soundEnabled;
    localStorage.setItem("soundEnabled", String(soundEnabled));
    updateSoundButton();
    if (soundEnabled) SoundFX.click();
  });
  $("btnCompactChat")?.addEventListener("click", () => { closeDropdown(); compactChat(); });
  $("chatInput")?.addEventListener("input", () => { updateContextMeter(); updateSendButton(); fitChatInput(); });
  // the message box starts at one line and grows with the text (up to a third of the screen), then scrolls
  window.fitChatInput = () => {
    const ta = $("chatInput");
    if (!ta) return;
    // hidden (app opened on another tab): measuring now would give 0 and squash the box until the next key
    if (!ta.clientWidth) { ta.style.height = ""; return; }
    ta.style.height = "auto";
    const max = Math.round(window.innerHeight * 0.33);
    ta.style.height = `${Math.min(max, ta.scrollHeight)}px`;
    ta.style.overflowY = ta.scrollHeight > max ? "auto" : "hidden";
  };
  // text set from code (send clears it, starters and slash commands fill it) resizes the box too
  {
    const ta = $("chatInput");
    const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
    if (ta && desc) Object.defineProperty(ta, "value", { get() { return desc.get.call(this); }, set(v) { desc.set.call(this, v); requestAnimationFrame(fitChatInput); }, configurable: true });
  }
  window.addEventListener("resize", () => fitChatInput());
  // re-measure when the box gets a width: tab shown, window resized, side panels opened
  if (window.ResizeObserver && $("chatInput")) {
    let lastW = -1;
    new ResizeObserver(([e]) => {
      const w = Math.round(e.contentRect.width);
      if (w !== lastW) { lastW = w; fitChatInput(); }
    }).observe($("chatInput"));
  }
  fitChatInput();

  // Navigation
  document.querySelectorAll(".nav-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      SoundFX.click();
      switchToTab(btn.dataset.tab);
    });
  });
  document.querySelectorAll("[data-go]").forEach((btn) => {
    btn.addEventListener("click", () => { SoundFX.click(); switchToTab(btn.dataset.go); });
  });

  for (const sel of [selModel, selGpu]) {
    sel.addEventListener("focus", () => lockSelection(60000));
    sel.addEventListener("blur", () => lockSelection(1500));
  }
  selModel.addEventListener("change", async () => {
    lockSelection();
    try {
      await invoke("set_selected_model", { modelId: selModel.value });
    } catch (e) {
      notify(errText(e));
    }
    if (snap) renderSnapshot(snap);
  });
  selGpu.addEventListener("change", async () => {
    lockSelection();
    try {
      await invoke("set_selected_gpu", { index: Number(selGpu.value) });
    } catch (e) {
      notify(errText(e));
    }
  });

  $("btnStart").addEventListener("click", async () => {
    // Send exactly what the user sees in the selectors: the backend must never start a stale model
    const modelId = selModel.value;
    const gpuIndex = Number(selGpu.value);
    lockSelection();
    const m = modelById(modelId);
    appendLogLine(`▶ Avvio richiesto: ${m ? m.label : modelId}`);
    try {
      await invoke("start_or_switch_server", { modelId, gpuIndex });
    } catch (e) {
      notify(`Avvio non riuscito: ${errText(e)}`);
    }
  });
  $("btnStop").addEventListener("click", () =>
    invoke("stop_server").catch((e) => notify(`Spegnimento non riuscito: ${errText(e)}`)));
  $("btnRefresh").addEventListener("click", () =>
    invoke("refresh_status").catch((e) => notify(`Aggiornamento stato non riuscito: ${errText(e)}`)));
  $("btnClearLogs").addEventListener("click", () => { $("logBox").textContent = ""; });
  $("btnCopyDiagLogs")?.addEventListener("click", async () => {
    try {
      const diag = await invoke("read_diagnostic_logs", { maxLines: 400 });
      const text = (diag && String(diag).trim()) ? String(diag) : ($("logBox")?.textContent || "");
      if (!text) { notify("Nessun log da copiare."); return; }
      await navigator.clipboard.writeText(text);
      notify("Log diagnostico copiato negli appunti.");
    } catch (e) {
      try {
        await navigator.clipboard.writeText($("logBox")?.textContent || "");
        notify("Log copiato negli appunti.");
      } catch (_) {
        notify(`Impossibile copiare i log: ${errText(e)}`);
      }
    }
  });
  $("selectIdleShutdown")?.addEventListener("change", async () => {
    const minutes = parseInt($("selectIdleShutdown").value || "0", 10) || 0;
    try {
      await invoke("prefs_put", { entry: { id: "idle_shutdown", minutes } });
      if (typeof scheduleSync === "function") scheduleSync(800);
      appendLogLine(minutes > 0
        ? `Spegnimento automatico per inattività impostato a ${minutes} min (salva crediti GPU).`
        : "Spegnimento automatico per inattività disattivato.");
    } catch (e) {
      notify(`Impostazione non salvata: ${errText(e)}`);
    }
  });

  $("btnCopyUrl").addEventListener("click", () => {
    if (snap?.activeUrl && navigator.clipboard) {
      navigator.clipboard.writeText(snap.activeUrl)
        .then(() => appendLogLine("URL copiato negli appunti."))
        .catch((e) => notify(String(e?.message || e)));
    }
  });
  $("btnOpenUrl").addEventListener("click", () => openExternal(snap?.activeUrl));
  const openEmbeddedDshTab = () => {
    switchToTab("dsh");
    loadEmbeddedDsh(true);
  };
  $("btnOpenDshServer").addEventListener("click", openEmbeddedDshTab);
  $("btnOpenDshChat").addEventListener("click", openEmbeddedDshTab);
  $("btnRestartDsh").addEventListener("click", () => loadEmbeddedDsh(true));
  $("btnOpenDshExt").addEventListener("click", () => openExternal(dshProxyUrl));
  $("btnOpenMediaExt").addEventListener("click", () => {
    const u = activeMediaUrl();
    if (u) openExternal(u);
  });
  $("btnReloadMedia").addEventListener("click", () => {
    if (!$("imgStudio").hidden) { Studio.reload(); return; }
    const u = activeMediaUrl();
    if (u) $("mediaFrame").src = u;
  });

  // OAuth Modal
  $("btnAuth").addEventListener("click", async () => {
    if (snap?.isSignedIn) {
      try { await invoke("sign_out"); } catch (e) { notify(`Uscita non riuscita: ${errText(e)}`); }
      return;
    }
    try {
      currentOauthUrl = await invoke("start_oauth");
    } catch (e) {
      notify(`Accesso Google non avviabile: ${errText(e)}`);
      return;
    }
    $("oauthUrlReadonly").value = currentOauthUrl;
    $("oauthCodeInput").value = "";
    $("oauthError").textContent = "";
    $("modalOauth").style.display = "flex";
  });
  $("btnOpenOauthUrl").addEventListener("click", () => openExternal(currentOauthUrl));
  $("btnCloseOauth").addEventListener("click", () => { $("modalOauth").style.display = "none"; });
  $("btnConfirmOauth").addEventListener("click", async () => {
    const code = $("oauthCodeInput").value.trim();
    $("oauthError").textContent = "";
    try {
      await invoke("finish_oauth", { code });
      $("modalOauth").style.display = "none";
    } catch (e) {
      $("oauthError").textContent = String(e);
    }
  });

  // CivitAI Modal
  $("btnHf").addEventListener("click", () => {
    $("hfInput").value = "";
    $("modalHf").style.display = "flex";
  });
  const closeHf = () => { $("modalHf").style.display = "none"; window.dispatchEvent(new Event("hf-modal-closed")); };
  $("btnCloseHf").addEventListener("click", closeHf);
  $("btnHfPage").addEventListener("click", () => openExternal("https://huggingface.co/settings/tokens"));
  $("btnCivitaiPage").addEventListener("click", () => openExternal("https://civitai.com/user/account"));
  $("btnSaveHf").addEventListener("click", async () => {
    try { await invoke("set_hf_token", { token: $("hfInput").value }); }
    catch (e) { notify(`Token Hugging Face non salvato: ${errText(e)}`); return; }
    closeHf();
  });
  $("btnSearchKey").addEventListener("click", async () => {
    $("searchKeyInput").value = "";
    let has = false;
    try { has = await invoke("has_search_api_key"); } catch (_) {}
    $("searchKeyState").textContent = has ? "✓ Chiave attiva: la chat usa la ricerca ufficiale Brave." : "Nessuna chiave: la chat usa le fonti gratuite.";
    $("modalSearchKey").style.display = "flex";
  });
  $("btnCloseSearchKey").addEventListener("click", () => { $("modalSearchKey").style.display = "none"; });
  $("btnOpenBraveApi").addEventListener("click", () => openExternal("https://brave.com/search/api/"));
  $("btnSaveSearchKey").addEventListener("click", async () => {
    try {
      const has = await invoke("set_search_api_key", { key: $("searchKeyInput").value });
      notify(has ? "Chiave salvata: la chat usa la ricerca Brave." : "Chiave rimossa: la chat usa le fonti gratuite.", "ok", 3000);
    } catch (e) { notify(`Chiave non salvata: ${errText(e)}`); return; }
    $("modalSearchKey").style.display = "none";
  });
  $("btnCivitai").addEventListener("click", () => {
    $("civitaiInput").value = "";
    $("modalCivitai").style.display = "flex";
  });
  $("btnCloseCivitai").addEventListener("click", () => { $("modalCivitai").style.display = "none"; });
  $("btnSaveCivitai").addEventListener("click", async () => {
    try { await invoke("set_civitai_token", { token: $("civitaiInput").value }); }
    catch (e) { notify(`Token CivitAI non salvato: ${errText(e)}`); return; }
    $("modalCivitai").style.display = "none";
  });

  // Confirm close modal
  $("btnCloseStopGpu").addEventListener("click", async () => {
    const stopLabel = $("btnCloseStopGpu").textContent;
    $("btnCloseStopGpu").disabled = true;
    $("btnCloseStopGpu").textContent = "Spegnimento GPU in corso...";
    try { await invoke("force_close_app", { stopGpu: true }); } catch (e) {
      notify(errText(e));
      $("btnCloseStopGpu").disabled = false;
      $("btnCloseStopGpu").textContent = stopLabel;
    }
  });
  $("btnCloseKeepGpu").addEventListener("click", () => invoke("force_close_app", { stopGpu: false }).catch((e) => notify(errText(e))));
  $("btnCloseCancel").addEventListener("click", () => { $("modalCloseConfirm").style.display = "none"; });

  // Chat
  $("btnSendChat").addEventListener("click", sendChat);
  $("btnAttach").addEventListener("click", () => $("fileAttach").click());
  $("fileAttach").addEventListener("change", (e) => {
    handleSelectedFiles(e.target.files);
    e.target.value = "";
  });
  // A file dropped anywhere that is not a drop zone must never make the webview navigate to that file
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => e.preventDefault());
  // HTML5 Drag & Drop fallback (in addition to native Tauri DragDrop)
  const chatTabEl = $("tab-chat");
  if (chatTabEl) {
    chatTabEl.addEventListener("dragover", (e) => {
      e.preventDefault();
      document.querySelector(".composer-card")?.classList.add("drop-active");
    });
    chatTabEl.addEventListener("dragleave", (e) => {
      if (!chatTabEl.contains(e.relatedTarget)) {
        document.querySelector(".composer-card")?.classList.remove("drop-active");
      }
    });
    chatTabEl.addEventListener("drop", (e) => {
      e.preventDefault();
      document.querySelector(".composer-card")?.classList.remove("drop-active");
      if (e.dataTransfer?.files && e.dataTransfer.files.length > 0) {
        handleSelectedFiles(e.dataTransfer.files);
      }
    });
  }
  $("chatInput").addEventListener("paste", (e) => {
    const items = e.clipboardData?.items;
    if (!items) return;
    const imgs = [];
    for (const item of items) {
      if (item.type && item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) imgs.push(f);
      }
    }
    if (imgs.length > 0) {
      handleSelectedFiles(imgs);
    }
  });
  const syncAgentBtn = () => {
    const b = $("btnAgentMode");
    if (!b) return;
    b.classList.toggle("agent-on", agentModeEnabled);
    b.setAttribute("aria-pressed", String(agentModeEnabled));
  };
  syncAgentBtn();
  $("btnAgentMode")?.addEventListener("click", () => {
    agentModeEnabled = !agentModeEnabled;
    localStorage.setItem("agentModeEnabled", String(agentModeEnabled));
    syncAgentBtn();
    SoundFX.click();
  });
  $("btnWebSearch").addEventListener("click", () => {
    webSearchEnabled = !webSearchEnabled;
    $("btnWebSearch").classList.toggle("web-on", webSearchEnabled);
    $("btnWebSearch").setAttribute("aria-pressed", String(webSearchEnabled));
    if (!webSearchEnabled && deepResearchEnabled) {
      deepResearchEnabled = false;
      localStorage.setItem("deepResearchEnabled", "false");
    }
    syncSearchModeUi();
    SoundFX.click();
  });
  $("chatInput").addEventListener("keydown", (e) => {
    if (typeof slashKeydown === "function" && slashKeydown(e)) return;
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      sendChat();
    }
  });
  $("btnClearChat").addEventListener("click", startNewChat);
  $("btnToggleDrawer").addEventListener("click", () => {
    renderChatDrawer();
    openChatDrawer();
  });
  $("btnCloseDrawer").addEventListener("click", closeChatDrawer);
  $("chatDrawerBackdrop").addEventListener("click", (e) => {
    if (e.target === $("chatDrawerBackdrop")) closeChatDrawer();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && $("chatDrawerBackdrop").classList.contains("open")) closeChatDrawer();
  });
  $("btnDrawerNewChat").addEventListener("click", () => {
    closeChatDrawer();
    startNewChat();
  });

  // Profile & Settings modal
  $("btnChatSettings").addEventListener("click", async () => {
    $("selectProfile").value = chatProfile;
    syncCustomSelects();
    $("systemPromptInput").value = customSystemPrompt;
    $("tempRange").value = String(chatTemperature);
    $("tempValue").textContent = chatTemperature.toFixed(1);
    try {
      activeWorkspaceDir = await invoke("get_workspace_dir");
      if ($("workspaceDirInput")) $("workspaceDirInput").value = activeWorkspaceDir;
    } catch (_) {}
    $("modalChatSettings").style.display = "flex";
  });
  if (typeof window.AndroidFileBridge?.pickFolder === "function") {
    $("phoneFolderRow").hidden = false;
    $("btnOpenWorkspace").hidden = true;
    $("btnPickFolder").addEventListener("click", pickPhoneFolder);
    $("btnAppFolder").addEventListener("click", () => setWorkspace(""));
    window.onFolderPicked = (path, error) => { if (path) setWorkspace(path); else if (error) notify(error, "warn"); };
    window.onSharedToDaemon = (lost) => { takeShared(); if (lost > 0) notify(lost === 1 ? "1 file condiviso non si può leggere (massimo 60 MB)." : `${lost} file condivisi non si possono leggere (massimo 60 MB).`, "warn"); };
    takeShared();
  }
  $("btnOpenWorkspace")?.addEventListener("click", async () => {
    const p = $("workspaceDirInput")?.value.trim() || activeWorkspaceDir;
    if (p) {
      try {
        await openLocalPath(p);
      } catch (e) {
        notify(`Impossibile aprire la cartella: ${errText(e)}`, "warn");
      }
    }
  });
  $("selectProfile").addEventListener("change", () => {
    chatProfile = $("selectProfile").value;
    if (chatProfile !== "custom" && PROFILE_PRESETS[chatProfile]) {
      $("systemPromptInput").value = PROFILE_PRESETS[chatProfile];
    }
  });
  $("tempRange").addEventListener("input", () => {
    $("tempValue").textContent = parseFloat($("tempRange").value).toFixed(1);
  });
  $("btnSaveChatSettings").addEventListener("click", async () => {
    chatProfile = $("selectProfile").value;
    customSystemPrompt = $("systemPromptInput").value.trim();
    chatTemperature = parseFloat($("tempRange").value) || 0.7;
    localStorage.setItem("chatProfile", chatProfile);
    localStorage.setItem("customSystemPrompt", customSystemPrompt);
    localStorage.setItem("chatTemperature", String(chatTemperature));
    const wsVal = $("workspaceDirInput")?.value.trim();
    if (wsVal) {
      try {
        activeWorkspaceDir = await invoke("set_workspace_dir", { path: wsVal });
        window.ChatStatus?.remember(activeWorkspaceDir);
        window.ChatStatus?.sync();
      } catch (e) {
        notify(`Cartella di lavoro non valida: ${errText(e)}`);
      }
    }
    $("modalChatSettings").style.display = "none";
  });
  $("btnExportChat").addEventListener("click", () => {
    const md = chatHistory
      .map((m) => `### ${m.role === "user" ? "Utente" : "Assistente"}\n\n${m.content}`)
      .join("\n\n---\n\n");
    navigator.clipboard?.writeText(md || "(chat vuota)");
    $("btnExportChat").textContent = "Copiato negli appunti";
    setTimeout(() => { $("btnExportChat").textContent = "Esporta chat (.md)"; }, 1600);
  });
  document.querySelectorAll("#effortMenu .dd-item[data-effort]").forEach((c) => {
    c.addEventListener("click", () => {
      const effort = c.dataset.effort;
      syncEffort(effort);
      closeDropdown();
      SoundFX.click();
      if (snap) snap.reasoningEffort = effort;
      invoke("set_reasoning_effort", { effort }).catch((e) => notify(`Ragionamento non impostato: ${errText(e)}`));
    });
  });

  // Load initial state, saved chats & refresh Colab status
  try {
    const initRes = await invoke("get_initial_state");
    for (const l of initRes.logs || []) appendLogLine(l);
    renderSnapshot(initRes.snapshot);
  } catch (e) { notify(`Stato del server non letto: ${errText(e)}`); } // the rest of the app must start anyway
  try {
    const rawChats = await invoke("load_chats");
    const parsed = JSON.parse(rawChats);
    if (Array.isArray(parsed)) savedChats = parsed;
  } catch (_) {}
  await window.ChatFolders?.load();
  renderChatDrawer();
  renderChat();
  invoke("refresh_status").catch(() => {});
  resyncAfterResume();
}

// --- Resync after the app was in background (Android screen off, network change, WebView recreated) ---
let resyncRunning = false;
async function resyncAfterResume() {
  if (resyncRunning) return;
  resyncRunning = true;
  try {
    try {
      const st = await invoke("get_initial_state");
      if (st?.snapshot) renderSnapshot(st.snapshot);
      const ms = await invoke("get_media_state");
      if (ms && typeof renderMediaSession === "function") renderMediaSession(ms);
    } catch (_) {}
    const cs = await invoke("get_chat_stream_state");
    if (!cs || !cs.messageId) return;
    let msg = chatHistory.find((m) => m.id === cs.messageId);
    if (!msg) {
      // The page was reloaded while answering: reopen the chat that owns this answer
      const chat = savedChats.find((c) => (c.messages || []).some((m) => m.id === cs.messageId));
      if (!chat) return;
      cancelPendingStreamFrame();
      currentChatId = chat.id;
      chatHistory = (chat.messages || []).map((m) => ({ ...m }));
      msg = chatHistory.find((m) => m.id === cs.messageId);
      renderChatDrawer();
      if (!msg) return;
    }
    const errTxt = cs.error ? `${cs.content ? "\n\n" : ""}⚠ ${cs.error}` : "";
    const fresh = (cs.content || "") + errTxt;
    const changed = msg.content !== fresh
      || msg.isStreaming !== !cs.done
      || (msg.reasoning || "") !== (cs.reasoning || "")
      || JSON.stringify(msg.toolSteps || []) !== JSON.stringify(cs.toolSteps || []);
    msg.content = fresh;
    msg.reasoning = cs.reasoning || "";
    msg.toolSteps = cs.toolSteps || [];
    if (cs.sources?.length) msg.sources = cs.sources;
    if (cs.createdFiles?.length) msg.createdFiles = cs.createdFiles;
    if (cs.tokensPerSec != null) msg.tps = cs.tokensPerSec;
    if (cs.totalTokens != null) msg.totalTokens = cs.totalTokens;
    if (cs.promptTokens != null) {
      msg.promptTokens = cs.promptTokens;
      lastRealContextTokens = cs.promptTokens + (cs.totalTokens || 0);
      liveContextMeter();
    }
    if (cs.cacheUse) msg.cacheUse = cs.cacheUse;
    msg.isStreaming = !cs.done;
    if (changed) {
      if (cs.done) { msg._shown = null; persistChats(); renderChat(true); }
      else { // still answering: only its own message is updated
        if (msg._shown != null) msg._shown = Math.min(msg._shown, msg.content.length);
        patchStreamingMessage(msg.id);
      }
    }
  } catch (_) {
  } finally {
    resyncRunning = false;
  }
}

document.addEventListener("visibilitychange", () => {
  if (!document.hidden) resyncAfterResume();
});
window.addEventListener("focus", () => resyncAfterResume());
window.addEventListener("online", () => resyncAfterResume());
// Safety net: a message still marked as streaming must never stay stuck if its final event was lost.
// Only when nothing arrived for a while: while the answer flows, a full check would redraw the chat.
let lastDeltaAt = 0;
setInterval(() => {
  if (!document.hidden && Date.now() - lastDeltaAt > 8000 && chatHistory.some((m) => m.isStreaming)) resyncAfterResume();
}, 4000);

applyTheme(appTheme);
paintSystemBars();
window.addEventListener("DOMContentLoaded", init);

async function showFilePreview(f) {
  const $ = (id) => document.getElementById(id);
  $("filePreviewTitle").textContent = f.name;
  $("filePreviewPath").textContent = f.path;
  $("filePreviewBody").textContent = "Caricamento...";
  $("modalFilePreview").classList.remove("hidden");
  $("modalFilePreview").style.display = "flex";
  try {
    $("filePreviewBody").textContent = await invoke("read_file_preview", { path: f.path });
  } catch (e) {
    $("filePreviewBody").textContent = "Impossibile leggere: " + e;
  }
  $("btnCopyPreview").onclick = () => navigator.clipboard.writeText($("filePreviewBody").textContent);
  $("btnOpenPreviewExt").onclick = () => openLocalPath(f.path).catch((e) => notify(`Impossibile aprire il file: ${errText(e)}`));
  $("btnClosePreview").onclick = () => {
    $("modalFilePreview").classList.add("hidden");
    $("modalFilePreview").style.display = "none";
  };
}

// ---------------------------------------------------------------- interface language (synced via prefs, id "lang")
function renderLangUi() {
  if (!window.I18N) return;
  const cur = $("langLabel");
  if (cur) cur.textContent = I18N.LANGS[I18N.lang] || "";
  const list = $("langList");
  if (!list) return;
  list.innerHTML = "";
  for (const [code, name] of Object.entries(I18N.LANGS)) {
    const b = document.createElement("button");
    b.className = "btn-chip full-w lang-opt" + (code === I18N.lang ? " on" : "");
    b.textContent = name;
    b.addEventListener("click", async () => {
      I18N.setLang(code);
      renderLangUi();
      $("modalLang").style.display = "none";
      try {
        await invoke("prefs_put", { entry: { id: "lang", lang: code } });
        if (typeof scheduleSync === "function") scheduleSync(800);
      } catch (_) {}
    });
    list.appendChild(b);
  }
}
$("btnLang")?.addEventListener("click", () => {
  renderLangUi();
  $("modalLang").style.display = "flex";
});
$("btnLangClose")?.addEventListener("click", () => { $("modalLang").style.display = "none"; });
$("modalLang")?.addEventListener("click", (e) => { if (e.target.id === "modalLang") $("modalLang").style.display = "none"; });
renderLangUi();

// The model answers in the interface language (unless the user writes in another one)
const REPLY_LANG = { en: "English", es: "Spanish", ru: "Russian", zh: "Simplified Chinese", ja: "Japanese" };
function withReplyLanguage(sp) {
  const l = window.I18N?.lang;
  if (!l || l === "it" || !REPLY_LANG[l]) return sp;
  return `${(sp || "").replace(/Rispondi in italiano/gi, "Rispondi")}\n\nAlways reply in ${REPLY_LANG[l]}, unless the user writes in another language: then reply in theirs.`.trim();
}
