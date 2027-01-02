const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

let catalog = { models: [], gpus: [], apiKey: "" };
let snap = null;
let appVersion = "";
window.__TAURI__.core.invoke("app_version").then((v) => { if (!v) return; appVersion = v; const b = document.getElementById("platformBadge"); if (b && !b.textContent.includes(v)) b.textContent = v; }).catch(() => {});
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

const PROFILE_PRESETS_BY_LANG = {
  it: {
    assistant: "Sei un assistente AI esperto, chiaro e preciso (stile ChatGPT/Claude). Rispondi in italiano in modo strutturato e diretto.",
    coder: "Sei un Senior Software Engineer. Scrivi codice pulito, completo, pronto da eseguire e ben strutturato. Spiega in modo tecnico e preciso senza giri di parole.",
    researcher: "Sei un ricercatore analitico. Verifica sempre i fatti recenti usando web_search e fetch_url, confronta più fonti, usa tabelle comparative quando utile e cita sempre i link.",
    creative: "Sei un assistente creativo, diretto e senza formalismi superflui. Segui fedelmente lo stile e le richieste dell'utente.",
  },
  en: {
    assistant: "You are an expert, clear and precise AI assistant (ChatGPT/Claude style). Reply in English in a structured and direct way.",
    coder: "You are a Senior Software Engineer. Write clean, complete, ready-to-run and well-structured code. Explain technically and precisely without filler.",
    researcher: "You are an analytical researcher. Always verify recent facts using web_search and fetch_url, compare multiple sources, use comparison tables when helpful and always cite links.",
    creative: "You are a creative, direct assistant without unnecessary formality. Faithfully follow the user's style and requests.",
  },
  es: {
    assistant: "Eres un asistente de IA experto, claro y preciso (estilo ChatGPT/Claude). Responde en español de forma estructurada y directa.",
    coder: "Eres un Senior Software Engineer. Escribe código limpio, completo, listo para ejecutar y bien estructurado. Explica de forma técnica y precisa sin rodeos.",
    researcher: "Eres un investigador analítico. Verifica siempre los datos recientes usando web_search y fetch_url, compara varias fuentes, usa tablas comparativas cuando sea útil y cita siempre los enlaces.",
    creative: "Eres un asistente creativo, directo y sin formalismos innecesarios. Sigue fielmente el estilo y las peticiones del usuario.",
  },
  ru: {
    assistant: "Ты опытный, ясный и точный ИИ-ассистент (в стиле ChatGPT/Claude). Отвечай на русском языке структурированно и по делу.",
    coder: "Ты Senior Software Engineer. Пиши чистый, полный, готовый к запуску и хорошо структурированный код. Объясняй технически точно и без лишних слов.",
    researcher: "Ты аналитический исследователь. Всегда проверяй свежие факты с помощью web_search и fetch_url, сравнивай несколько источников, используй сравнительные таблицы, когда это полезно, и всегда приводи ссылки.",
    creative: "Ты креативный и прямолинейный ассистент без лишних формальностей. Точно следуй стилю и запросам пользователя.",
  },
  zh: {
    assistant: "你是一位专业、清晰且精准的 AI 助手（ChatGPT/Claude 风格）。请用简体中文以结构化、直接的方式回答。",
    coder: "你是一位资深软件工程师（Senior Software Engineer）。请编写干净、完整、可直接运行且结构良好的代码，解释要专业精准、直奔主题。",
    researcher: "你是一位分析型研究员。请始终使用 web_search 和 fetch_url 核实最新事实，对比多个来源，在有帮助时使用对比表格，并始终附上链接引用。",
    creative: "你是一位富有创造力、直接且不拘泥于繁文缛节的助手。请忠实遵循用户的风格与要求。",
  },
  ja: {
    assistant: "あなたは経験豊富で明快かつ正確な AI アシスタントです（ChatGPT/Claude スタイル）。日本語で構造的かつ簡潔に回答してください。",
    coder: "あなたはシニアソフトウェアエンジニアです。クリーンで完全、すぐに実行でき構造化されたコードを書いてください。前置きなしで技術的かつ正確に説明してください。",
    researcher: "あなたは分析的なリサーチャーです。最新の事実は必ず web_search と fetch_url で確認し、複数の情報源を比較し、有効な場合は比較表を使い、常にリンクを引用してください。",
    creative: "あなたは創造的で率直、不要な形式張らないアシスタントです。ユーザーのスタイルと要望に忠実に従ってください。",
  },
};
const ALL_PRESET_TEXTS = new Set(Object.values(PROFILE_PRESETS_BY_LANG).flatMap((m) => Object.values(m)).filter(Boolean));
const PROFILE_PRESETS = new Proxy({ assistant: "", coder: "", researcher: "", creative: "", custom: "" }, {
  get(_, k) {
    if (k === "custom") return "";
    const cur = PROFILE_PRESETS_BY_LANG[window.I18N?.lang] || PROFILE_PRESETS_BY_LANG.it;
    return cur[k] ?? "";
  },
});

let chatProfile = localStorage.getItem("chatProfile") || "assistant";
let customSystemPrompt = localStorage.getItem("customSystemPrompt") || PROFILE_PRESETS.assistant;
function syncPresetLanguage({ persist = false } = {}) {
  if (chatProfile !== "custom" && PROFILE_PRESETS[chatProfile]) {
    const cur = (customSystemPrompt || "").trim();
    if (!cur || ALL_PRESET_TEXTS.has(cur)) {
      const next = PROFILE_PRESETS[chatProfile];
      if (customSystemPrompt !== next) {
        customSystemPrompt = next;
        localStorage.setItem("customSystemPrompt", customSystemPrompt);
        if (persist && typeof setChoice === "function") setChoice("customSystemPrompt", customSystemPrompt);
      }
      const inp = document.getElementById("systemPromptInput");
      if (inp && document.activeElement !== inp && inp.value !== customSystemPrompt) inp.value = customSystemPrompt;
      window.Settings?.sync?.();
    }
  }
}
syncPresetLanguage();
window.addEventListener("langchange", () => syncPresetLanguage({ persist: true }));
/** null = automatic, the one the model is made for. "0.7" was the old fixed one, never a choice. */
const temperatureFrom = (v) => (parseFloat(v) > 0 && v !== "0.7" ? parseFloat(v) : null);
let chatTemperature = temperatureFrom(localStorage.getItem("chatTemperature"));
let appTheme = localStorage.getItem("appTheme") || "dark";
let soundEnabled = localStorage.getItem("soundEnabled") !== "false";
let lastRealContextTokens = 0;
let prevIsRunning = false;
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
  const scheme = document.querySelector('meta[name="color-scheme"]'); // fields, bars and the page before it is drawn
  if (scheme) scheme.content = valid;
  void root.offsetWidth;
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove("theme-now")));
  try { localStorage.setItem("appTheme", valid); } catch (_) {}
  const b = $("btnThemeToggle");
  if (b) b.setAttribute("aria-label", valid === "dark" ? "Passa al tema chiaro" : "Passa al tema scuro");
}
/** Android: the signs of the phone (the clock, the battery, the line of the gestures) follow the theme of the page. */
const paintSystemBars = () => window.Bars?.look();
let themeWanted = appTheme, themeTurn = 0;
/** Light ↔ dark: the dark comes out of the button that was touched and goes back into it (details.js). Resolves when the page has the new theme. */
function switchTheme(theme) {
  const turn = ++themeTurn;
  themeWanted = theme; // known at once: the page changes a moment later, and a quick second tap must go back
  const still = document.hidden || !document.startViewTransition || matchMedia("(prefers-reduced-motion: reduce)").matches;
  if (still) { applyTheme(theme); paintSystemBars(); return Promise.resolve(); }
  const spread = Details.theme(theme === "dark"), t = document.startViewTransition(() => applyTheme(theme));
  spread(t);
  const changed = t.updateCallbackDone.catch(() => {});
  const bars = () => { if (turn === themeTurn) paintSystemBars(); }; // only the last tap counts
  // when the edge of the colour passes there, at the top: soon for the dark, last for the light. App in the background: with the page
  t.ready.then(() => setTimeout(bars, theme === "dark" ? 170 : 400), () => changed.then(bars));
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
/** As tall as the room there is, over or under its button: the end of a list is never beyond the screen. */
function fitInHeight(menu, btn) {
  if (menu.matches(".dd-up")) return;
  menu.style.maxHeight = ""; menu.classList.remove("dd-flip");
  const r = btn.getBoundingClientRect(), k = r.width / btn.offsetWidth || 1, nav = document.querySelector(".bottom-nav")?.getBoundingClientRect();
  const foot = nav?.width > window.innerWidth / 2 && nav.top > r.top ? nav.top : window.innerHeight, head = document.querySelector(".topbar")?.getBoundingClientRect().bottom || 0;
  const under = foot - r.bottom - 16, over = r.top - head - 16, want = Math.min(menu.scrollHeight * k, parseFloat(getComputedStyle(menu).maxHeight) * k || Infinity);
  const flip = under < want && over > under;
  menu.classList.toggle("dd-flip", flip);
  if ((flip ? over : under) < want) menu.style.maxHeight = `${Math.max(150, Math.floor((flip ? over : under) / k))}px`;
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
    keepOnScreen(menu); fitInHeight(menu, btn);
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
    const done = (v) => { document.removeEventListener("keydown", onKey, true); Motion.leave(back); resolve(v); };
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
function askText(message, value = "", okLabel = "Salva", max = 80, empty = false) { // `empty`: nothing written is an answer too
  return new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<form class="confirm-card" role="dialog" aria-modal="true"><label class="confirm-msg" for="askTextIn"></label><input type="text" id="askTextIn" maxlength="${max}" autocomplete="off" /><div class="confirm-actions"><button type="button" class="btn-chip" data-r="0">Annulla</button><button type="submit" class="btn-chip accent"></button></div></form>`;
    back.querySelector(".confirm-msg").textContent = message;
    back.querySelector('[type="submit"]').textContent = okLabel;
    const input = back.querySelector("input");
    input.value = value;
    const done = (v) => { document.removeEventListener("keydown", onKey, true); Motion.leave(back); resolve(v); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); done(null); } };
    back.addEventListener("click", (e) => { if (e.target === back || e.target.closest('[data-r="0"]')) done(null); });
    back.querySelector("form").addEventListener("submit", (e) => { e.preventDefault(); done(input.value.trim() || (empty ? "" : null)); });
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
    const done = (v) => { document.removeEventListener("keydown", onKey, true); Motion.leave(back); resolve(v); };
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
  invoke("agent_sites", { all: agentSitesAll() }).catch(() => {});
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
    const n = await invoke("get_undo_count", { messageIds: answerIds() });
    const b = $("btnUndoEdit");
    if (!b) return;
    b.hidden = !(n > 0);
    if (n > 0) b.textContent = n > 1 ? `↶ Annulla (${n})` : "↶ Annulla edit";
  } catch (_) {}
}
// one tap would open everything, on every device: it is said first
async function pickPerm(p) {
  if (p === "full" && currentPerm() !== "full") {
    await window.ChatStatus?.readSafety?.();
    const what = window.ChatStatus?.safety?.()?.system === "android" ? "Con «Accesso completo» l'agente usa tutti i file che l'app può vedere e agisce nelle pagine senza chiederti nulla." : "Con «Accesso completo» l'agente può leggere e cambiare tutto quello che puoi tu su questo computer, documenti e chiavi comprese, senza recinto e senza chiedere.";
    if (!(await askConfirm(`${what}\nVale per tutti i tuoi dispositivi. Per quasi tutto basta «Auto».`, "Attiva lo stesso"))) return;
  }
  setPerm(p);
  document.dispatchEvent(new Event("permchange"));
}
function setPerm(p, save = true) {
  localStorage.setItem("agentPermission", p);
  syncPermUi();
  if (save) invoke("prefs_put", { entry: { id: "permission", mode: p } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(800); }).catch(() => {});
}
// may the programs of the agent connect to a new site without asking? One choice for all devices
function agentSitesAll() { return localStorage.getItem("agentSitesAll") === "1"; }
function setAgentSites(all, save = true) {
  localStorage.setItem("agentSitesAll", all ? "1" : "0");
  invoke("agent_sites", { all: !!all }).catch(() => {});
  if (save) invoke("prefs_put", { entry: { id: "agentsites", all: !!all } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(800); }).catch(() => {});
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
  syncCustomSelects();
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
    const sites = (prefs || []).find((p) => p.id === "agentsites");
    if (sites && !!sites.all !== agentSitesAll()) setAgentSites(sites.all, false);
    applyChoices(prefs);
    const ts = (prefs || []).find((p) => p.id === "tailscale");
    if (ts) { tsPref = tsFrom(ts); renderTsUi(); }
    const lp = (prefs || []).find((p) => p.id === "lang");
    if (lp?.lang && window.I18N && lp.lang !== I18N.lang) { I18N.setLang(lp.lang); window.Settings?.sync(); }
    syncPresetLanguage();
    const idle = (prefs || []).find((p) => p.id === "idle_shutdown");
    const idleSel = $("selectIdleShutdown");
    if (idle && idleSel) {
      const m = String(Number(idle.minutes || 0));
      if ([...idleSel.options].some((o) => o.value === m)) { idleSel.value = m; ServerPage.idle(); }
    }
    const fresh = await invoke("get_catalog");
    if (fresh?.models && JSON.stringify(fresh.models) !== JSON.stringify(catalog?.models || [])) applyCatalogModels(fresh.models);
    else syncCustomSelects();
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
  const tsKeyHtml = tsPref.hasKey
    ? "Chiave salvata ✓: le GPU si collegano da sole. È sincronizzata sugli altri dispositivi."
    : "Facoltativa. Senza chiave, a ogni avvio si apre una pagina Tailscale dove approvi la GPU con un clic. Con la chiave (“Generate auth key” con <b>Reusable</b> ed <b>Ephemeral</b>) si collega da sola.";
  const tsKeyEl = $("tsKeyInfo");
  if (tsKeyEl && tsKeyEl.dataset.drawn !== tsKeyHtml) {
    tsKeyEl.dataset.drawn = tsKeyHtml;
    tsKeyEl.innerHTML = tsKeyHtml;
  }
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
    window.gpusOffFromPrefs(all.find((x) => x.id === "gpus_off")?.gpus);
    const idle = all.find((x) => x.id === "idle_shutdown");
    const idleSel = $("selectIdleShutdown");
    if (idle && idleSel) {
      const m = String(Number(idle.minutes || 0));
      if ([...idleSel.options].some((o) => o.value === m)) { idleSel.value = m; ServerPage.idle(); }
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
// Called by hub.js when the user adds or removes a model: the list again, keeping the selection.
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
  syncCustomSelects();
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
      opt.textContent = `Auto (${acceptedGpus(g).join(" → ")})`;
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
  syncCustomSelects();
  if (typeof updateMediaGpuEligibility === "function") updateMediaGpuEligibility(elig);
}
window.applyGpuEligibility = applyGpuEligibility;

function syncCustomSelects() {
  const sm = $("selectModel");
  if (sm && sm.selectedIndex >= 0) {
    const { name } = splitModelLabel(sm.options[sm.selectedIndex].textContent);
    $("ddModelTxt").textContent = ServerPage.title(sm.options[sm.selectedIndex].textContent).name;
    $("ddModelBtn").classList.toggle("is-warn", name.includes(" · ⚠ "));
  }
  const sg = $("selectGpu");
  if (sg && sg.selectedIndex >= 0) {
    $("ddGpuTxt").textContent = gpuSaid(snap);
    renderGpuChoice();
  }
}

// ---- how much the model thinks: the menu has only what the one in use really takes
const EFFORT_LABELS = { off: "Spento", on: "Acceso", minimal: "Minimo", low: "Basso", medium: "Medio", high: "Alto", xhigh: "Molto alto", max: "Massimo" };
const EFFORT_HINTS = { off: "risponde subito", on: "quanto, lo decide lui", minimal: "velocissimo", low: "veloce", medium: "bilanciato", high: "più accurato", xhigh: "lento", max: "il più lento" };
const EFFORT_LIMITS = { off: "risponde subito", low: "fino a 1.000 token", medium: "fino a 3.000 token", high: "fino a 8.000 token", max: "senza limite" };
const EFFORT_RANK = { minimal: 0, low: 1, medium: 2, high: 3, xhigh: 4, max: 5 };
// { levels, off, reasons, limits }: what the server or the provider says of the chat model (Thinking in providers.rs).
// null = not known yet → the usual levels.
let effortInfo = null;
let effortInfoKey = "";
/** The level the user wants, the same for every model and on every device. */
const effortChosen = () => localStorage.getItem("reasoningEffort") || "medium";
/** What can be chosen for this model, weakest first. */
function effortChoices() {
  const i = effortInfo;
  if (!i) return ["off", "low", "medium", "high", "xhigh"];
  if (!i.reasons) return [];
  return [...(i.off ? ["off"] : []), ...(i.levels.length ? i.levels : i.off ? ["on"] : [])];
}
/** The choice as this model takes it: the nearest level, the stronger of two. The request does the same (Thinking::fit). */
function effortHere() {
  const want = effortChosen(), has = effortChoices(), levels = has.filter((l) => l !== "off");
  if (has.includes(want) || want === "off") return has.includes(want) ? want : levels[0] || "";
  const far = (l) => Math.abs(EFFORT_RANK[l] - (EFFORT_RANK[want] ?? 2));
  return levels.reduce((a, l) => (far(l) <= far(a) ? l : a), levels[0]) || "";
}
function renderEffortMenu() {
  const i = effortInfo, has = effortChoices(), cur = effortHere();
  const note = !i ? "" : !i.reasons ? "Questo modello risponde senza ragionare: non ha livelli." : !has.length ? "Questo modello ragiona sempre e decide da solo quanto: non ha livelli."
    : i.limits ? "Non ha livelli suoi: sono limiti a quanto può pensare." : has.includes("on") ? "Ha solo acceso e spento." : "";
  const name = chatModelName();
  paint($("effortMenu"), `<div class="dd-title">Ragionamento</div>${name ? `<div class="effort-for" data-no-i18n>${escapeHtml(name)}</div>` : ""}` +
    has.map((l) => `<button class="dd-item${l === cur ? " selected" : ""}" data-effort="${l}" role="option" aria-selected="${l === cur}"><span>${EFFORT_LABELS[l]}</span><small>${(i?.limits ? EFFORT_LIMITS : EFFORT_HINTS)[l] || ""}</small></button>`).join("") +
    (note ? `<div class="effort-note">${note}</div>` : ""));
  paint($("effortTxt"), has.length ? EFFORT_LABELS[cur] : i.reasons ? "Sempre" : "Non ragiona");
  $("effortBtn").classList.toggle("fixed", !has.length);
}
/** After a restart the app has forgotten the level: it is told again. */
function tellEffort() {
  const effort = effortChosen();
  renderEffortMenu();
  if (!snap || snap.reasoningEffort === effort) return;
  snap.reasoningEffort = effort;
  invoke("set_reasoning_effort", { effort }).catch((e) => notify(`Ragionamento non impostato: ${errText(e)}`));
}
function chooseEffort(effort) {
  if (effort === "on") effort = localStorage.getItem("effortOn") || "medium"; // the level it had, for the models that have levels
  if (effort !== "off") localStorage.setItem("effortOn", effort);
  setChoice("reasoningEffort", effort);
  tellEffort();
}
/** Asks what the chat model takes, once per model (again when something new is known of it). */
function refreshEffortLevels(cs, llmReady) {
  const at = window.apiTarget;
  const key = at ? `api|${at.pid}|${at.model}|${at.think ?? "?"}` : llmReady ? `${cs.activeUrl}|${cs.activeModelId}` : "";
  if (key === effortInfoKey) return;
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

// ---- name of the model that answers, kept with each answer
// "anthropic/claude-opus-5.6" → "Claude Opus 5.6"
const SPELT = Object.fromEntries("GPT GLM LFM OSS VL AI TTS IT HY QwQ DeepSeek MiniMax OpenAI MiMo ERNIE".split(" ").map((w) => [w.toLowerCase(), w]));
function shortModel(id) {
  const [name, kind] = String(id || "").replace(/^~/, "").split("/").pop().replace(/:free$/i, "").split(":");
  const word = (w) => SPELT[w.toLowerCase()] || (/^(\d[\d.]*[bkm]|[ae]\d+b|v\d[\d.]*)$/i.test(w) ? w.toUpperCase() : /^o\d/.test(w) ? w : w[0].toUpperCase() + w.slice(1));
  return (/^openrouter\//.test(id) ? "OpenRouter " : "") + name.split(/[-_\s]+/).filter(Boolean).map(word).join(" ") + (kind ? ` (${kind})` : "");
}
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

// How the window is used (Claude style): instructions + tools, conversation, attachments, free
function contextBreakdown() {
  const sys = instructionTokens();
  let att = 0, conv = 0, imgs = 0;
  for (const m of sentPart()) {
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
  if ((!isLlm(snap) || window.Providers?.target() === "gpu2") && isLlm(m)) return { ...m, isSignedIn: snap?.isSignedIn };
  return snap;
}

// The context window of the chat model: the API model's (from its provider's list, or typed by the user),
// else the one llama.cpp reports for the GPU model. `known` false = an estimate (shown with "~").
function chatCtxInfo() {
  const at = window.apiTarget;
  if (at) return at.ctx > 0 ? { max: at.ctx, known: true, from: at.ctxFrom } : { max: 131072, known: false, from: "" };
  const s = chatSnap();
  return s?.activeCtx > 0 ? { max: s.activeCtx, known: true } : { max: 131072, known: false };
}

const CTX_FROM = { mine: "l'hai scritto tu", seen: "lo dice il provider", list: "lo dice il provider", typed: "l'hai scritto tu per questo provider", known: "dall'elenco pubblico dei modelli", "": "stima: nessuno dice quanto tiene" };
/** How much the API model holds, who says it, and the way to correct it. */
async function changeCtx() {
  const at = window.apiTarget;
  if (!at) return;
  const t = await askText(`Quanto contesto tiene ${shortModel(at.model)}? Per esempio 1M o 262144. Vuoto = come lo trova l'app.`, at.ctxFrom === "mine" ? String(at.ctx) : "", "Salva", 20, true);
  if (t == null) return;
  const m = /^([\d.,]+)\s*([kKmM]?)$/.exec(t.trim()), n = !t.trim() ? 0 : m ? Math.round(m[2] ? parseFloat(m[1].replace(",", ".")) * (/k/i.test(m[2]) ? 1e3 : 1e6) : +m[1].replace(/[.,]/g, "")) : NaN;
  if (Number.isNaN(n)) return notify("Scrivi un numero, per esempio 1M, 262k o 262144.", "warn");
  if (await Providers.setSize(n)) updateContextMeter();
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

  const used = usedTokens();
  const ci = chatCtxInfo();
  const maxCtx = ci.max;
  const maxStr = ci.known ? fmtTok(maxCtx) : `~${fmtTok(maxCtx)}`;
  const pct = Math.min(100, Math.round((used / maxCtx) * 100));

  lbl.textContent = `${fmtTok(used)} / ${maxStr} token usati (${pct}%)`;
  bar.style.width = `${pct}%`;
  $("ctxFrom").hidden = !window.apiTarget;
  if (window.apiTarget) $("ctxFromTxt").textContent = CTX_FROM[ci.from ?? ""];
  const bd = $("ctxBreakdown");
  const ctxOpen = !!$("ctxPop")?.classList.contains("open");
  if (bd && ctxOpen) {
    const b = chatHistory.length || pendingAttachments.length ? contextBreakdown() : { sys: 0, conv: 0, att: 0 };
    const tot = Math.max(1, b.sys + b.conv + b.att);
    const scale = used / tot; // keep the parts consistent with the total shown
    const rows = [
      ["sys", "Istruzioni e strumenti", b.sys * scale],
      ["conv", "Conversazione e risultati", b.conv * scale],
      ["att", "Allegati", b.att * scale],
      ["free", "Libero", Math.max(0, maxCtx - used)],
    ];
    paint($("ctxSeg"), rows.slice(0, 3).map(([k, , v]) => `<i class="seg-${k}" style="width:${(v / maxCtx) * 100}%"></i>`).join("") +
      `<b class="seg-mark" style="left:${AUTO_COMPACT_PCT}%" title="Compattazione automatica"></b>`);
    const fresh = paint(bd, rows.map(([k, name, v]) => `<div class="ctx-row"><i class="dot seg-${k}"></i><span>${name}</span><span class="ctx-num">${fmtTok(Math.round(v))} · ${v > 0 ? figures(((v / maxCtx) * 100).toFixed(1)) : 0}%</span></div>`).join("") +
      `<label class="ctx-auto"><input type="checkbox" id="ctxAutoChk" ${autoCompactOn ? "checked" : ""}/> Compatta da sola al ${AUTO_COMPACT_PCT}%</label>`);
    if (fresh) $("ctxAutoChk").addEventListener("change", (e) => { autoCompactOn = e.target.checked; setChoice("autoCompact", autoCompactOn); });
  }
  const ring = $("ctxRingFg");
  if (ring) {
    ring.setAttribute("stroke-dasharray", `${Math.max(pct, 1)} 100`);
    ring.classList.toggle("warn", pct >= 70 && pct < 88);
    ring.classList.toggle("danger", pct >= 88);
  }
  Details.say($("ctxPillTxt"), `${pct}%`);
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
    btnCompact.disabled = !llmReady || chatBusy() || !chatHistory.some((m) => m.role === "assistant");
    btnCompact.classList.toggle("pulse-warn", pct >= 70 && !btnCompact.disabled);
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
// the links of the answers, of the sources, of the pages of the app: they open outside, never in its place
document.addEventListener("click", (e) => {
  const a = e.defaultPrevented || e.button ? null : e.target.closest?.("a[href]");
  if (!a || !/^(https?|mailto):/i.test(a.getAttribute("href"))) return;
  e.preventDefault();
  openExternal(a.href);
});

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
const KEEP_UPPER = /^(GPU|LLM|VRAM|RAM|CPU|API|URL|AI|DSH|HF|T4|L4|A100|H100|G4|MTP|MOE|GB|TB|LTX|RTX|PRO|SXM\d|UD|[AE]\d+B|Q\d\w*|\d+(?:[KMB]|GB)?|\d+x)$/i;
const PROPER = { colab: "Colab", google: "Google", qwen4: "Qwen4", qwen: "Qwen", gemma: "Gemma", wan: "Wan", chroma: "Chroma", civitai: "CivitAI", deepseek: "DeepSeek", comfyui: "ComfyUI", tailscale: "Tailscale", cloudflare: "Cloudflare", nvidia: "NVIDIA" };
function prettyModelLabel(t) { return prettyStatus(String(t || "").replace(/^LLM · /, "")); }
function prettyStatus(t) {
  const raw = String(t || "").replace(/^●\s*/, "").trim();
  const up = (raw.match(/\p{Lu}/gu) || []).length, low = (raw.match(/\p{Ll}/gu) || []).length;
  if (!raw || up <= low) return raw.replace(/\.\.\.$/, "…");
  const words = raw.split(/(\s+|·|:|\(|\)|\/|-)/);
  let first = true;
  return words.map((w) => {
    if (!/[\p{L}0-9]/u.test(w)) return w;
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

const roomy = matchMedia("(min-width: 601px)"); // not innerWidth: on a phone asking for it makes the browser order the whole page
/** 199.46 as it is written in the language of the app: 199,46. */
const figures = (t) => (/^(it|es|ru)$/.test(I18N.lang) ? String(t).replace(/(\d)\.(\d)/g, "$1,$2") : String(t));

/** The state of the server in two: what it is, in the big letters, and all the rest (which model, which GPU, what to do) below. */
const STATES = [
  [/^GPU ATTIVA: (.+?) · (.+)$/, (g, x) => ["GPU attiva", g, x]],
  [/^(.+?) ATTIVO CON (CONFIGURAZIONE VECCHIA) · (RIAVVIA IL MODELLO)$/, (m, why, what) => [what, m, why]],
  [/^(.+?) ATTIVO(?: SU| ·) (.+)$/, (m, x) => ["Server attivo", m, ...x.split(" · ")]],
  [/^AVVIO MODELLO(.*?) IN CORSO SU (.+?)\.*$/, (m, g) => ["Avvio in corso…", m.replace(/^[\s:·]+/, ""), g]],
  [/^AVVIO (.+) SU (.+?)\.*$/, (m, g) => ["Avvio in corso…", m, g]],
  [/^CAMBIO MODELLO → (.+?)\.*$/, (m) => ["Cambio modello…", m]],
  [/^IN CODA (.+?) \(#(\d+)\)\.*$/, (g, n) => ["In coda…", g, `tentativo ${n}`]],
  [/^SERVER SPENTO.*INATTIVIT.*$/i, () => ["Server spento", "Per inattività"]],
  [/^(?:SERVER SPENTO|LOGIN GOOGLE).*$/i, () => ["Server spento"]],
  [/^MODELLO TERMINATO.*$/, () => ["Modello fermo", "Premi «Avvia»"]],
  [/^SPEGNIMENTO.*$/, () => ["Spegnimento…"]],
  [/^CONTROLLO.*$/, () => ["Controllo…"]],
  [/^RICHIESTA GPU.*$/, () => ["Cerco una GPU…"]],
  [/^È ARRIVATA UNA (.+?): SCEGLI$/, (g) => ["Scegli la GPU", `È arrivata una ${g}`]],
  [/^CERCO UNA GPU \(GIRO (\d+)\)\.*$/, (n) => ["Cerco una GPU…", `Giro ${n}`]],
];
function stateOf(badge) {
  const raw = String(badge || "").replace(/^●\s*/, "").trim(), hit = STATES.find(([re]) => re.test(raw));
  const said = (x) => { const it = x === "PREMI AVVIA SERVER" ? "Premi «Avvia»" : prettyStatus(x), t = I18N.t(it); if (t !== it || I18N.lang === "it") return t; const all = I18N.t(`● ${x}`); return all.startsWith("● " + x) ? it : prettyStatus(all); };
  const [title, ...rest] = (hit ? hit[1](...raw.match(hit[0]).slice(1)) : raw.split(" · ")).filter(Boolean).map((x) => said(x.replace(/^LLM · /, "")));
  return [title || "", rest.join(" · ")];
}

function modelById(id) {
  return catalog.models.find((m) => m.id === id) || catalog.models[0];
}

// A new line is added at the end, without rewriting the whole log. It follows the newest line only while
// you are already at the bottom: scrolled up to read, it stays where you are (and so does the page).
const LOG_MAX_LINES = 2000;
let logStick = true;
const seenServerLogs = [];
function stickLogToEnd() {
  const box = $("logBox");
  if (!box) return;
  logStick = true;
  box.scrollTop = box.scrollHeight;
  requestAnimationFrame(() => { if (logStick) box.scrollTop = box.scrollHeight; });
}
window.stickLogToEnd = stickLogToEnd;
function rememberServerLog(line) {
  if (!line || /^\[2ª sessione\]/.test(line)) return;
  seenServerLogs.push(line);
  if (seenServerLogs.length > 500) seenServerLogs.splice(0, seenServerLogs.length - 500);
}
function syncServerLogs(logs) {
  if (!Array.isArray(logs) || !logs.length) return;
  if (!seenServerLogs.length) {
    for (const l of logs) appendLogLine(l);
    return;
  }
  let match = 0;
  for (let k = Math.min(seenServerLogs.length, logs.length); k >= 1; k--) {
    let ok = true;
    for (let i = 0; i < k; i++) {
      if (seenServerLogs[seenServerLogs.length - k + i] !== logs[i]) { ok = false; break; }
    }
    if (ok) { match = k; break; }
  }
  if (!match) {
    const tail = seenServerLogs[seenServerLogs.length - 1];
    for (let j = logs.length - 1; j >= 0; j--) {
      if (logs[j] !== tail) continue;
      const ctx = Math.min(seenServerLogs.length, j + 1, 5);
      let ok = true;
      for (let i = 0; i < ctx; i++) {
        if (seenServerLogs[seenServerLogs.length - ctx + i] !== logs[j - ctx + 1 + i]) { ok = false; break; }
      }
      if (ok) { match = j + 1; break; }
    }
  }
  for (let i = match; i < logs.length; i++) appendLogLine(logs[i]);
}
window.syncServerLogs = syncServerLogs;
/** `aside`: a notice of the app, not what the server is doing. */
function appendLogLine(line, aside = false) {
  const box = $("logBox");
  if (!box) return;
  if (!aside) rememberServerLog(line);
  const sheet = $("svLog");
  if (!sheet || sheet.hidden) logStick = true;
  box.appendChild(document.createTextNode((box.firstChild ? "\n" : "") + line));
  while (box.childNodes.length > LOG_MAX_LINES) box.firstChild.remove();
  if (logStick) {
    box.scrollTop = box.scrollHeight;
    queueMicrotask(() => { if (logStick && (!$("svLog") || !$("svLog").hidden)) box.scrollTop = box.scrollHeight; });
  }
  ServerPage.note(line, aside);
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
  const rectOf = (e) => { const b = e.getBoundingClientRect(); return b.width > 0 && b.height > 0 && b.top < window.innerHeight ? b : null; };
  const bar = document.querySelector(".topbar");
  let floor = (bar ? bar.getBoundingClientRect().bottom : 56) - 12; // the top bar has inner padding: tiles may start a bit above its box
  let right = 0, top = Infinity;
  const col = panel.querySelector(".composer-card"); // chat: the message column, under the chat header
  const colRect = col && rectOf(col);
  if (colRect) {
    right = colRect.right;
    const head = panel.querySelector(".chat-header");
    const headRect = head && rectOf(head);
    if (headRect) floor = headRect.bottom + 8;
    top = floor;
  } else {
    for (const c of panel.children) {
      const b = rectOf(c);
      if (!b) continue;
      right = Math.max(right, b.right);
      top = Math.min(top, b.top);
    }
  }
  if (!right) right = window.innerWidth - 12;
  host.style.right = `${Math.max(12, Math.round(window.innerWidth - right))}px`;
  host.style.top = `${Math.round(Math.max(floor, Math.min(top, floor + 40)))}px`;
}
let toastResizeRaf = 0;
window.addEventListener("resize", () => { if (!toastResizeRaf) toastResizeRaf = requestAnimationFrame(() => { toastResizeRaf = 0; placeToastHost(); }); });

/** `act`: what a tap on it does, or { label, run } for a button of its own. */
function notify(message, level = "error", ms = null, act = null) {
  const icon = { error: "⚠", warn: "⚠", info: "ℹ", ok: "✓" }[level] || "ℹ";
  appendLogLine(`${icon} ${message}`, true);
  // a sign-in is needed: a window that offers to do it, instead of a notice that goes away
  if ((level === "error" || level === "warn") && Access.fromMessage(message, /^Avvio non riuscito/.test(message) ? () => $("btnStart").click() : null)) return;
  let host = $("toastHost");
  if (!host) {
    host = document.createElement("div");
    host.id = "toastHost";
    host.className = "toast-host";
    // read aloud by the screen readers, without taking the focus
    host.setAttribute("role", "region"); host.setAttribute("aria-label", "Avvisi"); host.setAttribute("aria-live", "polite");
    document.body.appendChild(host);
  }
  placeToastHost();
  // the same message twice in a row only refreshes the existing toast
  const last = host.lastElementChild;
  if (last && last.dataset.msg === message && act?.run) last.remove(); // it would take back the one before
  else if (last && last.dataset.msg === message) {
    clearTimeout(Number(last.dataset.timer));
    last.dataset.timer = String(setTimeout(() => Motion.leave(last), ms ?? 7000));
    return;
  }
  const el = document.createElement("div");
  el.className = `toast toast-${level}`;
  el.dataset.msg = message;
  el.setAttribute("role", level === "error" ? "alert" : "status");
  el.innerHTML = `<span class="toast-icon">${icon}</span><span class="toast-text"></span>${act?.run ? '<button class="toast-do"></button>' : ""}<button class="toast-x" aria-label="Chiudi">×</button>`;
  el.querySelector(".toast-text").textContent = message;
  if (act?.run) el.querySelector(".toast-do").textContent = act.label;
  el.addEventListener("click", (e) => { Motion.leave(el); if (e.target.closest(".toast-x")) return; if (!act?.run) act?.(); else if (e.target.closest(".toast-do")) act.run(); });
  host.appendChild(el);
  while (host.children.length > 4) host.firstElementChild.remove();
  el.dataset.timer = String(setTimeout(() => Motion.leave(el), ms ?? (level === "error" ? 9000 : 6000)));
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
  const gen = !!s.metrics?.genActive;
  let label = "";
  if (s.isStarting && s.gpuSearch) label = s.gpuSearch.arrived ? `È arrivata una ${s.gpuSearch.arrived}: scegli entro 2 minuti` : "Cerco una GPU libera";
  else if (s.isStarting) label = "Avvio del modello sulla GPU in corso";
  else if (s.chatRuns?.length > 1) label = `${s.chatRuns.length} chat al lavoro`;
  else if (s.chatRuns?.some((r) => r.message)) label = "Risposta della chat in corso";
  else if (window.Bot?.waiting()) label = "Il bot lavora su un altro dispositivo";
  else if (compactions.size) label = "Compatto la conversazione";
  else if (window.Studio?.busy?.()) label = Studio.busy();
  else if (gen) label = `Generazione in corso · ${s.metrics.genPct || 0}%`;
  document.body.classList.toggle("at-work", !!label); // the logo looks around
  const br = window.AndroidPowerBridge;
  if (!br || typeof br.setBusy !== "function") return;
  const key = label ? label.replace(/ · \d+%$/, "") : "";
  if (key === keepAliveState) return;
  keepAliveState = key;
  try {
    br.setBusy(!!label, I18N.t(label) || "");
  } catch (_) {}
}

function renderSnapshot(s) {
  ServerPage.around(s, () => drawSnapshot(s));
}
function drawSnapshot(s) {
  updateKeepAlive(s);
  if (!prevIsRunning && s.isRunning) {
    SoundFX.ready();
  }
  prevIsRunning = !!s.isRunning;
  snap = s;
  chatRunsChanged(s);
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
  $("dshRowServer").hidden = !s.hasDsh;
  $("dshInstallRow").hidden = !!s.hasDsh || (s.platform || "linux") !== "linux";
  $("btnOpenDshChat").style.display = s.hasDsh ? "inline-block" : "none";
  $("navDsh").style.display = s.hasDsh ? "inline-block" : "none";

  // Status badge
  const badge = $("statusBadge");
  const [state, more] = stateOf(s.badgeText);
  Details.say(badge, state, true);
  $("statusMore").hidden = !more; $("statusMore").textContent = more.replace(/ · /g, "\u00a0· ");
  badge.className = `badge ${s.badgeStyle}`;
  $("usageText").textContent = figures(s.usageSummary || "N/D");

  $("sessionCostText").textContent = figures((s.sessionCostText || "").replace(/^[^:]*:\s*/, ""));
  $("activeHwText").textContent = s.activeHardware || "";
  $("activeUrlText").textContent = s.activeUrl || "";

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
  renderGpuSearch();
  ServerPage.paint(s);

  // Metrics: percentage in large, the detail on its own fixed line, so the tiles never change height
  const m = s.metrics || {};
  const gauge = (id, pct, sub = "") => {
    const p = pct == null ? null : Math.max(0, Math.min(100, Math.round(pct))), bar = $(`${id}Bar`);
    $(`${id}Text`).textContent = p == null ? "—" : `${p}%`;
    $(`${id}Sub`).textContent = p == null ? "" : figures(sub);
    Cells.set(bar.parentNode, (p || 0) / 100);
    bar.dataset.level = p >= 90 ? "hot" : p >= 70 ? "warm" : ""; // orange from 70%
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
  Cells.set($("mGenBar").parentNode, m.genActive ? Math.min(100, m.genPct) / 100 : 0);

  // Chat tab state
  const activeModel = modelById(s.activeModelId);
  const cs = chatSnap() || s;
  const chatModel = modelById(cs.activeModelId);
  const gpuReady = cs.isRunning && chatModel && chatModel.category === "llm" && !!cs.activeUrl;
  const api = window.apiTarget; // a model from an API provider chosen in the chat (providers.js)
  const llmReady = gpuReady || !!api;
  const infoTxt = api ? `${shortModel(api.model)}${roomy.matches ? ` · ${api.provider}` : ""}`
    : gpuReady ? `${prettyModelLabel(chatModel.badgeTag)} · ${cs.activeHardware}`
    : "Nessun modello";
  if ($("chatModelTxt")) $("chatModelTxt").textContent = infoTxt; else $("chatModelInfo").textContent = infoTxt;
  updateSendButton(llmReady);

  tellEffort();
  refreshEffortLevels(cs, llmReady);
  updateContextMeter();
  if (!chatHistory.length) renderChat(true); // who answers may be another one, or somebody at last
}

let sendTyped = false; // the button as it is now: with words in the box, or without
function updateSendButton(llmReadyArg) {
  const s = chatSnap() || {};
  const am = modelById(s.activeModelId);
  const llmReady = window.Bot?.here() || (llmReadyArg ?? ((s.isRunning && am && am.category === "llm" && !!s.activeUrl) || !!window.apiTarget));
  const sendBtn = $("btnSendChat");
  if (!sendBtn) return;
  const typed = sendTyped = !!($("chatInput")?.value || "").trim();
  const ci = $("chatInput");
  const atWork = answering();
  if (ci) window.ChatTools?.hint();
  if (typeof markCommand === "function") markCommand();
  const wantStop = atWork && !typed;
  // with nothing written there is nothing to send: one can talk
  const wantTalk = !wantStop && !typed && llmReady && !pendingAttachments.length && !remoteOpen() && !workPlace() && !!window.Talk, mode = wantStop ? "stop" : wantTalk ? "talk" : "send";
  sendBtn.classList.toggle("live", wantTalk && Talk.on());
  if (sendBtn.dataset.mode !== mode) {
    const old = sendBtn.dataset.mode ? sendBtn.firstElementChild : null;
    sendBtn.dataset.mode = mode;
    sendBtn.innerHTML = wantStop
      ? '<svg width="16" height="16" viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="3" fill="currentColor"/></svg>'
      : wantTalk ? Talk.ICON : '<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 19V5M5 12l7-7 7 7"/></svg>';
    Details.swap(sendBtn, old, wantStop);
    sendBtn.setAttribute("aria-label", wantStop ? "Ferma la risposta" : wantTalk ? "Parla con l'agente" : "Invia");
    sendBtn.title = wantStop ? "Ferma" : wantTalk ? "Parla con l'agente" : "Invia";
  }
  sendBtn.classList.toggle("stop", wantStop);
  sendBtn.disabled = !llmReady && !atWork && !workPlace(); // the other device has a model of its own
  $("chatMessages").classList.toggle("busy", chatBusy()); // no "Modifica" and "Riavvolgi" under an answer being written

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
  // the studio is made here or by a model with a key; only an old server has a page of its own to show
  const web = Studio.onSnapshot(s, activeModel, mediaReady);
  $("mediaFrame").style.display = web ? "block" : "none";
  const at = web ? s.activeUrl : "";
  if (loadedMediaUrl !== at) {
    loadedMediaUrl = at;
    $("mediaFrame").src = at || "about:blank";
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
  const historyAndDraft = usedTokens() - others - mine;
  const cap = Math.floor(maxCtx * 0.45) - others - mine;
  const hard = maxCtx - historyAndDraft - others - mine - 8000;
  return Math.max(0, Math.min(cap, hard));
}

function fmtSecs(ms) {
  const s = Math.max(0, ms) / 1000;
  return s < 60 ? `${s < 10 ? figures(s.toFixed(1)) : Math.round(s)} s` : `${Math.floor(s / 60)} min ${Math.round(s % 60)} s`;
}

let attachTicker = null;
function attachmentsBusy() {
  return pendingAttachments.some((a) => a.status === "processing");
}

function ringSvg(progress) {
  const len = (Math.max(0, Math.min(1, progress)) * 100).toFixed(1);
  return `<svg class="att-ring-svg" viewBox="0 0 36 36" aria-hidden="true">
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
  updateSendButton();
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
      // how far it is, when it is known; else only that it is at work
      if (typeof att.progress === "number") lead.innerHTML = `${ringSvg(att.progress)}<span class="att-ring-txt">${Math.round(att.progress * 100)}%</span>`;
      else { lead.dataset.state = "work"; lead.innerHTML = '<i class="lc-mark" aria-hidden="true"></i>'; }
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
    window.Settings?.sync();
    if (path) window.ChatStatus?.remember(activeWorkspaceDir);
    window.ChatStatus?.sync();
    notify("Cartella di lavoro dell'agente cambiata.", "ok", 3000);
  } catch (e) { notify(`Cartella di lavoro non valida: ${errText(e)}`); }
}
async function pickPhoneFolder() {
  if (!window.AndroidFileBridge.hasFolderAccess() &&
    !(await askConfirm("Per lavorare in una cartella del telefono, Android vuole l'\u201cAccesso a tutti i file\u201d: si apre la sua pagina, attivalo per Prometio e torna qui. Fuori dalla cartella scelta l'agente ti chiede sempre il permesso, anche solo per leggere.", "Continua", false))) return;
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
          pendingAttachments.push({ id: `att-${++attSeq}`, status: "ready", kind: "image", name: item.name || "immagine.jpg", dataUrl: resized });
        } catch (_) {
          pendingAttachments.push({ id: `att-${++attSeq}`, status: "ready", kind: "image", name: item.name || "immagine.jpg", dataUrl: item.dataUrl });
        }
      } else if (item.textContent != null) {
        pendingAttachments.push({
          id: `att-${++attSeq}`,
          status: "ready",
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
  try {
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
  } finally {
    await doc.destroy().catch(() => {});
  }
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
        if (file.size > ATT_MAX_BYTES) throw new Error(`troppo grande (${figures((file.size / 1048576).toFixed(1))} MB, limite 30 MB).`);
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

/** Draws only what is not there already: an open menu drawn again at every reading of the GPU (one a second) flickers, and a
 *  tap on something being replaced is lost. True = it was drawn. */
function paint(el, html) {
  if (!el || el.drawnHtml === html) return false;
  el.innerHTML = el.drawnHtml = html;
  return true;
}

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function isNearBottom(scroller, px = 120) {
  if (!scroller) return true;
  return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < px;
}

// Auto-scroll while a reply streams, but only while the user wants it. On Android the old "near the bottom"
// check kept snapping the view back down every frame, so a finger could never scroll up during generation.
// Messages out of view have an estimated height (theme.css) and take the real one when they come near: the end of the
// chat then moves by itself, and that must be told from the user going up.
let chatAutoStick = true;
let chatTouching = false;
let chatHandAt = -1e9; // when a finger last dragged the chat, or the mouse held its scrollbar
let chatLastScrollTop = 0;
let chatLastMax = 0;
let chatExpectedTop = -1; // scrollTop we set ourselves: a scroll event landing there is not the user
let chatSettleUntil = 0; // just taken to the end: the messages around it are still changing height
let chatGlide = 0; // on its way to the end (glideToEnd): the frame that will move it next

function chatStickToBottom(scroller, force = false) {
  if (!scroller) return;
  if (force) chatAutoStick = true;
  if (!chatAutoStick || chatTouching || chatGlide) return;
  chatMoveTo(scroller, scroller.scrollHeight);
  chatSettleUntil = performance.now() + 500;
}
/** The finger on the chat is moving the pages (pages.js), not the chat: the one that opens starts at its end as always. */
function chatLetGo() { chatTouching = false; chatHandAt = -1e9; }
/** Moved by the app, not by the user. */
function chatMoveTo(scroller, top) {
  scroller.scrollTop = top;
  chatExpectedTop = chatLastScrollTop = scroller.scrollTop;
  chatLastMax = scroller.scrollHeight - scroller.clientHeight;
}

/** The arrow: down to the end of the chat, seen scrolling, in about half a second whatever the distance. The end is looked for
 *  at every frame (an answer being written moves it, and messages take their height when they come near). Of a long way only
 *  the first and the last screens are gone through: in between it goes too fast to be read. A finger stops it. */
function glideToEnd(scroller) {
  chatAutoStick = true;
  updateJumpButton();
  const start = scroller.scrollTop, screen = scroller.clientHeight, end = () => scroller.scrollHeight - screen;
  const far = end() - start;
  if (far < 2 || document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches) return chatStickToBottom(scroller, true);
  const head = 3 * screen, seen = 8 * screen, long = far > seen;
  const time = Math.min(620, 280 + 110 * Math.log2(1 + far / screen));
  const ease = (t) => (t < 0.5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2);
  let since = 0;
  const step = (now) => {
    since ||= now;
    const t = Math.min(1, (now - since) / time), way = ease(t) * (long ? seen : end() - start);
    if (chatTouching || !chatAutoStick) { chatGlide = 0; chatAutoStick = false; drawWhatWaits(); updateJumpButton(); return; }
    if (t === 1) { chatGlide = 0; drawWhatWaits(); chatStickToBottom(scroller, true); updateJumpButton(); return; }
    chatMoveTo(scroller, long && way > head ? end() - (seen - way) : start + way);
    chatGlide = requestAnimationFrame(step);
  };
  chatGlide = requestAnimationFrame(step);
}

function updateJumpButton() {
  const btn = $("btnChatJump");
  if (!btn) return;
  const scroller = $("chatScroll");
  const editing = document.getElementsByClassName("edit-box").length > 0; // it would lie on the buttons of the edited message
  btn.style.display = !editing && !chatAutoStick && scroller && !isNearBottom(scroller, 40) ? "flex" : "none";
}

function setupChatScrollTracking() {
  const scroller = $("chatScroll");
  if (!scroller || scroller.dataset.tracking) return;
  scroller.dataset.tracking = "1";
  const releaseIfAtBottom = () => {
    if (isNearBottom(scroller, 40)) chatAutoStick = true;
    updateJumpButton();
  };
  let holding = false; // the mouse button is down: scrollbar, or text being selected
  scroller.addEventListener("pointerdown", (e) => { holding = e.pointerType === "mouse"; });
  for (const ev of ["pointerup", "pointercancel"]) window.addEventListener(ev, () => { holding = false; });
  window.addEventListener("pointermove", (e) => { if (holding && !e.buttons) holding = false; }, { passive: true });
  scroller.addEventListener("touchstart", (e) => {
    chatTouching = true;
    // what is under the finger may be drawn again while the answer arrives: the end of the touch is told to it, and to nobody else
    for (const ev of ["touchend", "touchcancel"]) e.target.addEventListener(ev, () => { if (!e.target.isConnected) { chatTouching = false; releaseIfAtBottom(); } }, { passive: true, once: true });
  }, { passive: true });
  scroller.addEventListener("touchmove", () => { if (!window.Pages?.moving) chatHandAt = performance.now(); }, { passive: true });
  scroller.addEventListener("touchend", () => { chatTouching = false; releaseIfAtBottom(); }, { passive: true });
  scroller.addEventListener("touchcancel", () => { chatTouching = false; releaseIfAtBottom(); }, { passive: true });
  scroller.addEventListener("wheel", (e) => { if (e.deltaY < 0) chatAutoStick = false; updateJumpButton(); }, { passive: true });
  document.addEventListener("keydown", (e) => {
    if (["PageUp", "Home", "ArrowUp"].includes(e.key) && !e.target.closest?.("input, textarea, select, [contenteditable]")) chatHandAt = performance.now();
  }, true);
  scroller.addEventListener("scroll", () => {
    const top = scroller.scrollTop, max = scroller.scrollHeight - scroller.clientHeight, now = performance.now();
    if (Math.abs(top - chatExpectedTop) < 2) {
      // our own auto-scroll
    } else if (top < chatLastScrollTop - 2) {
      if (holding) chatHandAt = now;
      const byHand = chatTouching || now - chatHandAt < 1000;
      if (byHand) chatHandAt = now; // a flick goes on by itself after the finger has left
      const shorter = chatLastMax - max; // the messages above took less room than estimated: the browser moved the chat
      if (!byHand && shorter > 2 && chatLastScrollTop - top <= shorter + 100) chatStickToBottom(scroller);
      else chatAutoStick = false; // the user moved up: stop following the stream
    } else if (!chatTouching && isNearBottom(scroller, 40)) {
      chatAutoStick = true; // back at the bottom: follow again
    }
    chatLastScrollTop = scroller.scrollTop;
    chatLastMax = max;
    updateJumpButton();
  }, { passive: true });
  // opening something in the chat makes it taller too, and it must stay in front of who opened it
  scroller.addEventListener("click", () => { chatSettleUntil = 0; }, true);
  // who was at the end stays there when the messages take their real height, the keyboard opens or the box below grows
  if (window.ResizeObserver) {
    let seen = scroller.clientHeight;
    const ro = new ResizeObserver(() => {
      const h = scroller.clientHeight, atEnd = scroller.scrollHeight - scroller.scrollTop - seen < 40;
      if (performance.now() < chatSettleUntil || (h !== seen && atEnd)) chatStickToBottom(scroller);
      seen = h;
      updateJumpButton();
      // the message box stays in line with the messages, that leave room for the scrollbar
      const bar = `${scroller.offsetWidth - scroller.clientWidth}px`, wrap = document.querySelector(".composer-wrap");
      if (wrap.style.getPropertyValue("--chat-bar") !== bar) wrap.style.setProperty("--chat-bar", bar);
    });
    ro.observe(scroller);
    ro.observe($("chatMessages"));
  }
  const jump = $("btnChatJump");
  if (jump) jump.addEventListener("click", () => glideToEnd(scroller));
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
  bot: '<rect x="4" y="8" width="16" height="12" rx="4"/><path d="M12 8V4M9 13v2M15 13v2"/>',
  switch: '<path d="M4 8h13l-3-3M20 16H7l3 3"/>',
  less: '<path d="M12 8v5M12 16.5v.01"/><circle cx="12" cy="12" r="9"/>',
  fetch: '<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/>',
  fs: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  read: '<path d="M2 5h7a3 3 0 0 1 3 3v12a2 2 0 0 0-2-2H2zM22 5h-7a3 3 0 0 0-3 3v12a2 2 0 0 1 2-2h8z"/>',
  write: '<path d="M12 20h9"/><path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  edit: '<path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  zip: '<path d="M21 8v13H3V8M1 3h22v5H1zM10 12h4"/>',
  shell: '<path d="M4 17l6-6-6-6M12 19h8"/>',
  net: '<path d="M21 12a9 9 0 1 1-2.6-6.4L21 8"/><path d="M21 3v5h-5"/>',
  question: '<path d="M20.5 11.5a8 8 0 0 1-11.7 7.1L4 20l1.4-4.6A8 8 0 1 1 20.5 11.5z"/><path d="M10.2 9.6a2.3 2.3 0 1 1 3.3 2.3c-.7.4-1 .8-1 1.5"/><path d="M12.5 15.6h.01"/>',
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
  wait: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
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
/** As HTML: the number and its word are pieces of their own, each word is translated by itself (i18n.js). */
const NOT_TOOLS = new Set(["todo", "verify", "approval", "question", "net", "wait", "plan", "compact", "switch", "less", "user"]);
/** The tools among these steps: what the app does by itself and its questions are not. */
const toolsOf = (steps) => steps.filter((st) => !isPrefillStep(st) && !NOT_TOOLS.has(st.kind));
/** A stretch of work in one line: how long, how many tools and which. While it goes on: how many until now, here and in all. */
function workSummary(steps, secs, live, all) {
  const tools = toolsOf(steps), n = (kinds) => tools.filter((st) => kinds.includes(st.kind)).length;
  const whole = (t) => `<span class="as-part">${t}</span>`, plural = (k, one, many) => whole(`${k} <span>${k === 1 ? one : many}</span>`);
  const dur = !secs ? "" : secs < 60 ? ` ${secs} s` : ` ${Math.floor(secs / 60)} min ${secs % 60} s`;
  const kinds = [];
  for (const [k, one, many] of [[["search"], "ricerca", "ricerche"], [["fetch"], "pagina aperta", "pagine aperte"], [["read", "fs", "zip"], "file letto", "file letti"],
    [["write", "edit"], "file scritto", "file scritti"], [["shell"], "comando", "comandi"], [["browser"], "azione nel browser", "azioni nel browser"], [["image", "video"], "immagine", "immagini"]]) if (n(k)) kinds.push(plural(n(k), one, many));
  const crew = steps.filter((st) => st.kind === "agent").reduce((k, st) => k + (Team.crewOf(st)?.length || 1), 0);
  if (crew) kinds.push(plural(crew, "aiutante", "aiutanti"));
  const parts = [plural(tools.length, "strumento", "strumenti"), ...kinds];
  if (live) { if (all > tools.length) parts.splice(1, 0, whole(`${all} <span>in tutto</span>`)); return parts.join(" · "); }
  if (!tools.length) return `<span>${steps.length ? "Ha lavorato" : "Ha ragionato"}${dur}</span>`;
  if (kinds.length === 1 && n(["read", "fs", "zip", "shell", "search", "fetch", "write", "edit"]) === tools.length) parts.shift(); // one kind only: its number says it all
  if (steps.some((st) => st.kind === "verify") && n(["read", "fs", "shell"])) parts.push("<span>controllato</span>");
  return [`<span>Ha lavorato${dur}</span>`, ...parts].join(" · ");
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
        a.dataset.url = src.url;
        a.title = `${src.title}\n${src.url}`;
        a.textContent = src.domain.replace(/^(www|m|en|it)\./, "").split(".").slice(-2, -1)[0] || src.domain;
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
  buildAssistantInner(el, msg, idx, el);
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

// Updates `oldEl` to look like `newEl` touching only what changed, so a streaming answer does not
// flash (animations restarting, charts and images reloading) on every token.
function morphChildren(oldEl, newEl) {
  const o = [...oldEl.childNodes];
  const n = [...newEl.childNodes];
  if (n[0]?.nodeName === "MD-SAME") n.splice(0, 1, ...o.slice(0, +n[0].dataset.n)); // the first ones did not change (markdown.js)
  for (let i = 0; i < n.length; i++) {
    const a = o[i];
    const b = n[i];
    if (a === b) continue;
    if (!a) { oldEl.appendChild(b); continue; }
    if (a.nodeType !== b.nodeType || a.nodeName !== b.nodeName) { oldEl.replaceChild(b, a); continue; }
    if (a.nodeType !== 1) { if (a.nodeValue !== b.nodeValue) a.nodeValue = b.nodeValue; continue; }
    if (a.tagName === "IFRAME") {
      if (a.getAttribute("srcdoc") !== b.getAttribute("srcdoc") || a.getAttribute("src") !== b.getAttribute("src")) oldEl.replaceChild(b, a);
      continue;
    }
    if (b._code !== undefined) { a._code = b._code; a._lang = b._lang; }
    // Skip recursive isEqualNode() only on large containers (.md-body, big lists/code/details); keep fast subtree equality on small nodes.
    if (!a.classList?.contains("md-body") && a.childElementCount <= 8 && (a.textContent?.length || 0) < 800 && a.isEqualNode(b)) continue;
    for (const at of [...a.attributes]) if (!b.hasAttribute(at.name)) a.removeAttribute(at.name);
    for (const at of [...b.attributes]) if (a.getAttribute(at.name) !== at.value) a.setAttribute(at.name, at.value);
    morphChildren(a, b);
  }
  while (oldEl.childNodes.length > n.length) oldEl.removeChild(oldEl.lastChild);
}

const liveText = new Map(); // answers being written → what of their text is drawn for good

/** The end of what the model is thinking, for the few lines shown while it thinks. It starts at the beginning of a line, so what
 *  is already there keeps its place while the rest arrives. */
function lastThoughts(text) {
  const raw = String(text || "");
  // Avoid running full-string regexes over 50k-200k chars of reasoning on every streaming frame
  const tail = raw.length > 4000 ? raw.slice(-4000) : raw;
  const t = tail.replace(/\*\*|__|^#+ +/gm, "").replace(/\n\s*\n+/g, "\n").trimEnd(), keep = 400;
  if (t.length <= keep) return t;
  const line = t.lastIndexOf("\n", t.length - keep) + 1;
  return t.length - line < 2400 ? t.slice(line) : t.slice(t.indexOf(" ", Math.floor((t.length - keep) / 2000) * 2000) + 1);
}
/** How long it has been going on. The seconds go by themselves (below): nothing else is drawn again for them. */
const secsSince = (at) => { const n = Math.floor((Date.now() - at) / 1000); return n < 3 ? "" : n < 60 ? `${n} s` : `${Math.floor(n / 60)} min ${n % 60} s`; };
const liveClock = (at) => (at ? `<span class="live-secs" data-since="${at}" data-no-i18n>${secsSince(at)}</span>` : "");
setInterval(() => {
  if (document.hidden) return;
  const clocks = document.querySelectorAll(".live-secs");
  if (!clocks.length) return;
  for (const c of clocks) { const t = secsSince(+c.dataset.since); if (c.textContent !== t) c.textContent = t; }
}, 1000);

/** A step that only says it had to try again: all the same ones are one line, with how many they were. */
function mergeRetries(list, stepOf = (x) => x) {
  const first = new Map();
  return list.filter((x) => {
    const st = stepOf(x);
    if (!st || st.kind !== "net" || !st.done) return true;
    const seen = first.get(st.label);
    if (seen) { seen.times++; return false; }
    first.set(st.label, x);
    x.times = 1;
    return true;
  });
}
const timesHtml = (x) => (x.times > 1 ? `<span class="step-times" data-no-i18n>×${x.times}</span>` : "");
/** What it is writing now for a tool: which file, how long it is, its last lines as they come (chat/draft.rs). */
/** A question of the agent: what it wants, what that means, why (its own words, so they are marked as such), then the technical part. */
function permHtml(label, detail) {
  const parts = detail.split("\u0002"), [why, note, thing] = parts.length === 3 ? parts : ["", "", detail];
  // which device asks, when there is more than one
  const many = !window.Bot?.here() && (window.ChatFolders?.workers?.().length || 0) > 1, d = many ? ChatFolders.deviceById(remoteOpen()?.device || ChatFolders.me()) : null;
  return `<div class="perm-head"><span class="perm-tile"><svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS.approval}</svg></span><span class="perm-title">${d ? `<small class="perm-on">${Places.glyph(Places.kindOf(d), 14)}<span data-no-i18n>${escapeHtml(d.kind)}</span></small>` : ""}<b>${escapeHtml(label)}</b></span></div>` +
    (why ? `<div class="perm-why"><small>Perché, secondo l'agente</small><p data-no-i18n>${escapeHtml(why)}</p></div>` : "") +
    (note ? `<p class="perm-note">${escapeHtml(note)}</p>` : "") +
    (thing ? `<div class="perm-thing"><small>Nel dettaglio</small><pre class="perm-detail">${escapeHtml(thing)}</pre></div>` : "") +
    `<div class="perm-actions"><button class="btn-chip" data-allow="0">Rifiuta</button><button class="btn-chip accent" data-allow="1">Consenti</button></div>`;
}
/** What is being written: its name, how long it is, its last lines. Made anew each time: the page keeps what has not changed (morphChildren). */
function draftCard(d) {
  const [count, ...rest] = String(d.detail || "").split("\u0001"), n = +count || 0, text = rest.join("\u0001"), lines = text.split("\n").slice(-7), from = Math.max(1, n - lines.length + 1);
  const path = /^(.*?): (.+)$/.exec(d.label || ""), file = path ? path[2].split(/[\\/]/).pop() : "", folder = path ? path[2].slice(0, -file.length).replace(/[\\/]$/, "") : "";
  const box = document.createElement("div");
  box.className = "draft-card";
  box.dataset.of = d.label;
  box.innerHTML = `<div class="draft-head"><span class="draft-tile"><svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS.write}</svg></span><span class="draft-name"><small>${escapeHtml(path ? path[1] : d.label)}</small>${file ? `<b data-no-i18n>${escapeHtml(file)}${folder ? `<i>${escapeHtml(folder)}</i>` : ""}</b>` : ""}</span>${n ? `<span class="draft-n"><b data-no-i18n>${n.toLocaleString(I18N.locale)}</b><small>${n === 1 ? "riga" : "righe"}</small></span>` : ""}</div>` +
    (text ? `<div class="draft-text" data-no-i18n aria-hidden="true"><ol data-n="${n}">${lines.map((l, k) => `<li data-n="${from + k}">${escapeHtml(l)}</li>`).join("")}</ol></div>` : "");
  return box;
}
/** The file goes on: only its card is touched, not the whole answer (long, with many steps, it would be built again five times a second). */
let draftFrame = 0;
function patchDraft(msg) {
  const card = document.querySelector(`#chatMessages [data-msg-id="${msg.id}"] .draft-card`);
  if (!card || card.dataset.of !== msg.draft.label) return false;
  if (drawLater()) return false; // out of sight it waits; the answer is drawn whole when one comes back
  if (draftFrame) return true;
  draftFrame = requestAnimationFrame(() => {
    draftFrame = 0;
    if (!msg.draft || !card.isConnected || drawLater()) return;
    const before = +card.querySelector(".draft-text ol")?.dataset.n || 0;
    morphChildren(card, draftCard(msg.draft));
    draftMoves(card, before);
  });
  return true;
}
/** The lines that have just come push the others up: a movement, not a jump. */
function draftMoves(el, before) {
  const ol = el.querySelector(".draft-text ol"), n = +ol?.dataset.n || 0;
  if (!before || n <= before || document.hidden || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
  ol.animate([{ transform: `translateY(${Math.min(3, n - before) * 20}px)` }, { transform: "none" }], { duration: 190, easing: "cubic-bezier(.2, 0, 0, 1)" });
}
function buildAssistantInner(el, msg, idx, host = el) {
  el.innerHTML = "";
  const head = document.createElement("div");
  head.className = "assistant-head";
  head.innerHTML = `<svg class="assistant-spark" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M12 2c.6 4.6 2.8 6.8 7.4 7.4-4.6.6-6.8 2.8-7.4 7.4-.6-4.6-2.8-6.8-7.4-7.4C9.2 8.8 11.4 6.6 12 2z"/></svg><span class="assistant-name" data-no-i18n>${escapeHtml(msg.model || "Prometio")}</span>`;
  el.appendChild(head);

  // Work timeline, in the order it happened (Claude style): thoughts, tools, progress notes, user add-ons.
  // In Bot mode (Instinct / Meta Muse style), never expose raw chain-of-thought or verbose tool logs:
  // show only interactive approval/question cards + a single calm status line while working, and the clean reply once done.
  const isBot = !!window.Bot?.here?.();
  const steps = msg.toolSteps || [];
  const tl = timelineOf(msg);
  const working = !!msg.isStreaming;
  const collapsed = msg.timelineCollapsed !== false; // a finished answer shows its work in one line
  if (isBot) {
    if (working) {
      const pending = steps.filter((st) => !st.done && (st.kind === "approval" || st.kind === "question"));
      const wrap = document.createElement("div");
      wrap.className = "work-timeline live bot-live-wrap";
      for (const st of pending) {
        if (st.kind === "question") { wrap.appendChild(askCard(st)); continue; }
        const [askId, ...rest] = String(st.detail || "").split("\u0001");
        const card = document.createElement("div");
        card.className = "perm-card";
        card.dataset.askId = askId;
        card.innerHTML = permHtml(st.label, rest.join("\u0001"));
        wrap.appendChild(card);
      }
      if (!msg.content && !pending.length) {
        const active = [...steps].reverse().find((st) => !st.done && !waitsForUser(st) && !isPrefillStep(st));
        const BOT_PHASE = {
          search: "Sto cercando online…", fetch: "Sto leggendo una pagina…", browser: "Sto guardando una pagina…",
          read: "Sto controllando i file…", fs: "Sto controllando i file…", write: "Sto preparando un file…",
          edit: "Sto aggiornando un file…", shell: "Sto eseguendo un'operazione…", memory: "Sto memorizzando…",
          image: "Sto creando l'immagine…", video: "Sto creando il video…", wait: active?.label || "Un attimo…",
        };
        const statusText = msg.draft ? "Sto preparando un file…" : active ? (BOT_PHASE[active.kind] || "Ci sto lavorando…") : "Sta scrivendo…";
        const row = document.createElement("div");
        row.className = "bot-live-status";
        row.innerHTML = `<span class="activity-live">${escapeHtml(window.I18N ? I18N.t(statusText) : statusText)}</span>${liveClock(msg.heardStep || msg.startedAt)}`;
        wrap.appendChild(row);
      }
      if (wrap.childNodes.length) el.appendChild(wrap);
    }
  } else {
  if (tl.length && (working || steps.length)) {
    if (!msg.openThinks) msg.openThinks = {};
    if (!msg.openSteps) msg.openSteps = {};
    // the chat is redrawn at every token while the agent works (and the redraw only patches what changed,
    // copying the "open" attribute too): what the user opened is kept in the message and drawn open again.
    // Taps are caught once on the chat list (see wireChatFolds), since patched nodes lose their listeners.
    const keepOpen = (det, key, def = false) => {
      det.open = key in msg.openSteps ? msg.openSteps[key] : def;
      det.dataset.openKey = key;
    };
    // what is drawn: no prompt-reading steps
    const stepOf = (item) => item.t === "step" ? steps.find((x) => x.id === item.id) : null;
    let shown = tl.map((item, i) => ({ item, i })).filter(({ item }) => {
      const st = stepOf(item);
      if (item.t === "step" && (!st || isPrefillStep(st) || Team.isHelpers(st, steps))) return false;
      if (item.t === "step" && st.kind === "todo" && working) return false; // pinned above the composer instead
      return true;
    });
    shown = mergeRetries(shown, (x) => stepOf(x.item));
    // what it says to the user stays in the chat, in its place; between one thing and the next, the work in one line that opens
    const parts = [];
    for (const x of shown) {
      if (x.item.t === "note" || x.item.t === "user") parts.push({ say: x.item });
      else if (parts.at(-1)?.work) parts.at(-1).work.push(x);
      else parts.push({ work: [x] });
    }
    const count = toolsOf(steps.filter((st) => !Team.isHelpers(st, steps))).length, alone = parts.filter((p) => p.work).length === 1;
    parts.forEach(({ say, work }, k) => {
      if (say?.t === "note") {
        const note = document.createElement("div");
        note.className = "md-body said";
        renderMarkdownInto(note, say.text);
        linkCitations(note, msg.sources || []);
        el.appendChild(note);
        return;
      }
      if (say) {
        const u = document.createElement("div");
        u.className = "steer-bubble";
        u.innerHTML = `<span class="steer-tag">Hai aggiunto</span>${escapeHtml(say.text)}`;
        el.appendChild(u);
        return;
      }
      const now = working && k === parts.length - 1, of = work.map((x) => stepOf(x.item)).filter(Boolean), tools = toolsOf(of).length, key = work[0].i;
      const open = now || of.some((st) => !st.done && waitsForUser(st)) || (msg.openWork?.[key] ?? msg.timelineCollapsed === false);
      if (!now || tools) {
        const sum = document.createElement("button"), wide = now ? !!msg.showAllSteps : open;
        sum.type = "button";
        sum.className = `activity-summary${open ? "" : " collapsed"}${now ? " now" : ""}${wide ? " wide" : ""}`;
        sum.dataset.action = "work";
        sum.dataset.key = now ? "" : key;
        sum.setAttribute("aria-expanded", String(wide));
        sum.innerHTML = `<span>${workSummary(of, work[0].item.s || (alone && msg.workMs ? Math.max(1, Math.round(msg.workMs / 1000)) : 0), now, count)}</span>${now && tools <= 4 ? "" : `<span class="activity-chev">›</span>`}`;
        el.appendChild(sum);
      }
      if (open) drawWork(work, now);
    });
    function drawWork(shown, now) {
    const wrap = document.createElement("div");
    wrap.className = "work-timeline" + (now ? " live" : "");
    if (now) { // only the latest thought and the last 4 steps
      const lastThink = shown.map((x) => x.item.t).lastIndexOf("think");
      shown = shown.filter((x, k) => x.item.t !== "think" || k === lastThink);
      const stepIdx = shown.map((x, k) => (x.item.t === "step" && !["approval", "question"].includes(stepOf(x.item).kind) ? k : -1)).filter((k) => k >= 0);
      const hide = new Set(msg.showAllSteps ? [] : stepIdx.slice(0, Math.max(0, stepIdx.length - 4)));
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
    flat.forEach(({ item, i, node, times }) => {
      if (node) { wrap.appendChild(node); return; }
      const isLast = i === tl.length - 1;
      if (item.t === "think") {
        const det = document.createElement("details");
        const live = working && isLast && !msg.content;
        det.className = "think-block" + (live ? " live" : "");
        keepOpen(det, "t:" + i, !!msg.openThinks[i]);
        const first = live ? "" : lastThoughts((item.text || "").trim().split("\n").find((x) => x.trim()));
        // the peek is first here and last on the screen (theme.css): so it stays the same while the rest changes, and it can fold
        det.innerHTML = `<summary>${working ? `<div class="think-peek${live ? "" : " gone"}" data-no-i18n><div>${escapeHtml(live ? lastThoughts(item.text) : "")}</div></div>` : ""}<span class="think-label${live ? " activity-live" : ""}">${live ? "Sto ragionando…" : "Ragionamento"}</span>${live ? liveClock(item.at) : ""}<span class="think-preview">${escapeHtml(first.slice(0, 110))}</span>${+item.n ? `<span class="think-n">${Number(item.n).toLocaleString("it-IT")} token</span>` : ""}${live ? `<button type="button" class="answer-now" data-action="answer-now"${msg.answerAsked ? " disabled" : ""}>${msg.answerAsked ? "Un attimo…" : "Rispondi subito"}</button>` : ""}<span class="activity-chev">›</span></summary>`;
        const body = document.createElement("div");
        body.className = "thinking-body";
        // Skip building and DOM-diffing tens of thousands of hidden reasoning chars while the block is folded during streaming
        if (!working || det.open) growingText(body, item.text);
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
        if (Team.crewOf(st)) {
          wrap.appendChild(Team.card(st, steps, keepOpen));
          return;
        }
        if (st.kind === "question") {
          wrap.appendChild(st.done ? askRow(st) : askCard(st));
          return;
        }
        if (st.kind === "approval" && !st.done) {
          // the agent waits for a yes / no
          const [askId, ...rest] = String(st.detail || "").split("\u0001");
          const card = document.createElement("div");
          card.className = "perm-card";
          card.dataset.askId = askId;
          card.innerHTML = permHtml(st.label, rest.join("\u0001"));
          wrap.appendChild(card);
          return;
        }
        const row = document.createElement("details");
        row.className = `tool-step tool-row ${st.done ? "done" : "running"}`;
        const icon = `<svg class="ic" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS[st.kind] || TOOL_ICONS.shell}</svg>`;
        // pictures and videos are in the answer itself (pictures.js): their gallery tags are not repeated as text
        const stDetail = st.kind === "image" || st.kind === "video" ? (st.detail || "").replace(/\s*·?\s*\[gallery:[^\]]+\]/g, "").trim() : st.detail;
        const hasDetail = !!stDetail;
        if (hasDetail) keepOpen(row, "s:" + st.id);
        const detClipped = (!working || row.open) && stDetail && stDetail.length > 6000 ? stDetail.slice(0, 6000) + `\n… (${Math.round(stDetail.length / 1000)}k caratteri, mostrati i primi 6k)` : stDetail;
        const detHtml = (!working || row.open) && detClipped
          ? (st.kind === "edit"
            ? `<div class="tool-detail-wrap"><pre class="tool-detail-pre diff-pre">${renderDiffLinesHtml(detClipped)}</pre></div>`
            : `<div class="tool-detail-wrap"><pre class="tool-detail-pre">${escapeHtml(detClipped)}</pre></div>`)
          : "";
        row.innerHTML = `<summary>${icon}<span class="${st.done ? "" : "activity-live"}">${escapeHtml(st.label)}</span>${timesHtml({ times })}${hasDetail ? `<span class="activity-chev">›</span>` : ""}</summary>` + detHtml;
        wrap.appendChild(row);
      }
    });
    el.appendChild(wrap);
    }
  }
  }
  // what was made, big and in view: not folded away with the steps
  const pics = Pics.html(msg);
  if (pics) el.insertAdjacentHTML("beforeend", pics);
  if (typeof renderPinnedTodo === "function") renderPinnedTodo();
  if (msg.isStreaming) window.noteBrowserSteps?.(msg); // the globe shows when the agent is browsing
  // live status while nothing is being written yet
  if (!isBot && working && !msg.content) {
    const last = tl[tl.length - 1];
    // a running step is already on screen as its own live row: no second line saying the same
    const runningShown = steps.some((st) => !st.done && !waitsForUser(st) && !isPrefillStep(st));
    if ((!last || last.t !== "think") && !runningShown && !msg.draft && !steps.some(waitsForUser)) {
      const running = [...steps].reverse().find((st) => !st.done && !waitsForUser(st));
      const todo = steps.find((st) => st.kind === "todo");
      const items = todo ? parseTodo(todo) : [];
      const prog = items.length ? ` · ${items.filter((x) => x.status === "completed").length}/${items.length}` : "";
      const live = document.createElement("div");
      live.className = "live-line";
      const since = msg.heardStep || msg.startedAt;
      live.innerHTML = `<span class="activity-live">${escapeHtml((running ? `${String(running.label).replace(/…$/, "")}…` : "Sto pensando…") + prog)}</span>${liveClock(since)}`;
      el.appendChild(live);
    }
  }

  // Rich Markdown Body, with [n] citations turned into source chips and a soft pulsing dot while streaming
  const mdDiv = document.createElement("div");
  mdDiv.className = "md-body";
  if (msg.content) {
    // only while it is compared with what is on the screen, and the sources are the same
    const memo = msg.isStreaming && host !== el ? (liveText.get(msg.id)?.sources === (msg.sources || []).length ? liveText.get(msg.id) : { sources: (msg.sources || []).length }) : null;
    if (memo) liveText.set(msg.id, memo); else liveText.delete(msg.id);
    renderMarkdownInto(mdDiv, shownContent(msg), memo && { memo, old: host.querySelector(":scope > .md-body:not(.said) > div") });
    linkCitations(mdDiv, msg.sources || []);
  }
  if (msg.isStreaming && msg.content && !msg.draft) {
    const dot = document.createElement("span");
    dot.className = "stream-dot";
    const last = deepestLastBlock(mdDiv);
    (last || mdDiv).appendChild(dot);
  }
  el.appendChild(mdDiv);
  if (working && !isBot && msg.draft) el.appendChild(draftCard(msg.draft));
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
      const page = canTry(f.name); // a page is tried for real, in the browser of the app
      pv.textContent = page ? "Prova" : "Anteprima";
      if (page) pv.title = "Prova la pagina nel browser dell'app";
      pv.addEventListener("click", () => (page ? tryApp({ path: f.path }) : showFilePreview(f)));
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
      actions.appendChild(toolButton("copy", "Copia la risposta", (b) => {
        navigator.clipboard?.writeText(msg.content);
        Details.copied(b);
      }, "Copia"));
    }
    const ofBot = window.Bot?.here(); // it has one version of what it says, and is not asked again
    if (ofBot && !msg.isStreaming) actions.appendChild(Bot.bin(msg));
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
        msg.written = snapV.written ?? null;
        msg.workMs = snapV.workMs ?? null;
        msg.model = snapV.model || msg.model;
        patchOrRender(msg, host, idx);
      };
      prevB.addEventListener("click", () => pickVer(curV - 1));
      nextB.addEventListener("click", () => pickVer(curV + 1));
      nav.append(prevB, lbl, nextB);
      actions.appendChild(nav);
    }
    if (!msg.isStreaming && msg.halted && idx === chatHistory.length - 1) {
      const more = document.createElement("button");
      more.className = "msg-action-btn go-on";
      more.textContent = "▶ Continua";
      more.addEventListener("click", continueAnswer);
      actions.appendChild(more);
    }
    if (!msg.isStreaming && !ofBot && idx === chatHistory.length - 1) {
      actions.appendChild(toolButton("again", "Rigenera la risposta", regenerateLast, "Rigenera"));
    }
    if (!msg.isStreaming && !ofBot) actions.appendChild(toolButton("trash", "Elimina da qui in giù", () => deleteFrom(chatHistory.indexOf(msg))));
    footer.appendChild(actions);

    if (msg.tps != null || msg.totalTokens != null) {
      const meta = document.createElement("div");
      meta.className = "msg-meta";
      const parts = [];
      if (msg.tps != null) parts.push(`${msg.tps < 20 ? figures(msg.tps.toFixed(1)) : Math.round(msg.tps)} token/s`);
      if (msg.totalTokens != null) parts.push(`${msg.written ?? msg.totalTokens} token`);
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
    const det = e.target.closest("summary")?.parentElement;
    if (msg && det?.dataset.openKey) {
      if (!msg.openSteps) msg.openSteps = {};
      const opening = !det.open;
      msg.openSteps[det.dataset.openKey] = opening; // read before the browser flips it
      if (opening && msg.isStreaming) {
        // Hydrate lazy-skipped body of thinking/tool block immediately when user opens it
        requestAnimationFrame(() => { patchStreamingMessage(msg.id); followThinking(det); });
      }
      return;
    }
    const head = e.target.closest(".todo-card .todo-head");
    if (msg && head) {
      const card = head.closest(".todo-card");
      msg.todoOpen = card.classList.contains("collapsed");
      card.classList.toggle("collapsed", !msg.todoOpen);
      head.setAttribute("aria-expanded", String(msg.todoOpen));
      head.title = msg.todoOpen ? "Comprimi" : "Mostra tutto";
      try { SoundFX.click(); } catch (_) {}
      return;
    }
    const stretch = e.target.closest('[data-action="work"]');
    if (msg && stretch) {
      const key = stretch.dataset.key;
      if (key) (msg.openWork ||= {})[key] = stretch.classList.contains("collapsed"); else msg.showAllSteps = !msg.showAllSteps;
      if (msg.isStreaming) patchStreamingMessage(msg.id); else renderChat(true);
      return;
    }
    // these do not need the message: a block of code can also be in the memory of the chat
    const cite = e.target.closest("button.cite[data-url]");
    if (cite) { openExternal(cite.dataset.url); return; }
    const allowBtn = e.target.closest(".perm-card button[data-allow]");
    if (allowBtn) {
      const card = allowBtn.closest(".perm-card");
      const askId = card?.dataset.askId;
      if (askId) {
        card.querySelectorAll("button").forEach((x) => (x.disabled = true));
        SoundFX.click();
        answerStep(askId, { allow: allowBtn.dataset.allow === "1" });
      }
      return;
    }
    const askOpt = e.target.closest(".ask-card .ask-option, .ask-card .ask-skip");
    if (askOpt) {
      const card = askOpt.closest(".ask-card");
      const askId = card?.dataset.askId;
      if (askId && !card.classList.contains("sent")) {
        if (askOpt.classList.contains("ask-option")) askOpt.classList.add("picked");
        card.classList.add("sent");
        card.querySelectorAll("button, input").forEach((x) => (x.disabled = true));
        answerQuestion(askId, askOpt.classList.contains("ask-skip") ? "" : askOpt.textContent);
      }
      return;
    }
    const codeBtn = e.target.closest("[data-code-act]");
    if (codeBtn) {
      const act = codeBtn.dataset.codeAct;
      const blk = codeBtn.closest(".code-block, .visual-block");
      const code = blk?._code ?? blk?.querySelector("pre")?.textContent ?? "";
      if (act === "copy" || act === "visual-copy") {
        navigator.clipboard?.writeText(code);
        const orig = act === "visual-copy" ? "Codice" : "Copia";
        codeBtn.textContent = "Copiato";
        setTimeout(() => { codeBtn.textContent = orig; }, 1400);
      } else if (act === "browser" && typeof tryApp === "function") {
        const kind = codeBtn.dataset.codeKind;
        tryApp(kind ? { html: code, kind } : { html: code });
      } else if (act === "preview" && blk) {
        const pre = blk.querySelector("pre");
        let frame = blk.querySelector("iframe.code-preview-frame");
        if (!frame) {
          frame = document.createElement("iframe");
          frame.className = "code-preview-frame";
          fillFrame(frame, /<!doctype|<html/i.test(code)
            ? /<\/body>/i.test(code) ? code.replace(/<\/body>/i, () => PAGE_SIZE + "</body>") : code + PAGE_SIZE
            : `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;padding:10px;background:#fff;color:#111;font:14px/1.5 system-ui,sans-serif}svg{max-width:100%;height:auto}</style></head><body>${code}${PAGE_SIZE}</body></html>`);
          blk.appendChild(frame);
          frame.hidden = true;
        }
        const show = frame.hidden;
        frame.hidden = !show;
        if (pre) pre.hidden = show;
        codeBtn.textContent = show ? "Codice" : "▶ Anteprima";
      }
    }
  });
  list.addEventListener("submit", (e) => {
    const form = e.target.closest(".ask-card form.ask-own");
    if (!form) return;
    e.preventDefault();
    const card = form.closest(".ask-card");
    const askId = card?.dataset.askId;
    const t = form.querySelector("input")?.value.trim();
    if (askId && t && !card.classList.contains("sent")) {
      card.classList.add("sent");
      card.querySelectorAll("button, input").forEach((x) => (x.disabled = true));
      answerQuestion(askId, t);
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
  const fresh = el.cloneNode(false);
  buildAssistantInner(fresh, msg, idx, el);
  // a picture has come: its place is made first, so that everything else keeps its own
  const pics = fresh.querySelector(":scope > .cm");
  if (pics && !el.querySelector(":scope > .cm")) el.insertBefore(document.createElement("div"), el.children[[...fresh.children].indexOf(pics)] || null);
  const drafted = +el.querySelector(".draft-text ol")?.dataset.n || 0;
  const folded = (x) => x.querySelectorAll(":scope > .activity-summary.collapsed").length, folds = folded(fresh) > folded(el) ? el.offsetHeight : 0;
  morphChildren(el, fresh);
  draftMoves(el, drafted);
  wireThinkFollow();
  followThinking(el);
  chatStickToBottom(scroller);
  // a stretch of work has closed in its line: what is over it comes down, it does not jump
  const less = folds && folds - el.offsetHeight;
  if (less > 0 && scroller.scrollTop > 0 && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 80 && !document.hidden && !matchMedia("(prefers-reduced-motion: reduce)").matches)
    container.animate([{ transform: `translateY(${-Math.min(less, scroller.clientHeight / 2)}px)` }, { transform: "none" }], { duration: 300, easing: "cubic-bezier(.05, .7, .1, 1)" });
  updateJumpButton();
  if (performance.now() - meterAt > 300) { meterAt = performance.now(); updateContextMeter(); } // a figure that nobody reads 60 times a second
}
let meterAt = 0;

// Fluid (every frame) while redraws are cheap; when a long agent answer makes each redraw slow,
// the pause grows with it so the page never stops responding.
let lastStreamPatch = 0;
let lastPatchCost = 0;
let streamTimer = null;
// Smooth writing: the model sends text in bursts (several words per packet, uneven gaps); the chat shows it
// letter by letter at the rate of the screen, whatever it is, catching up with a short delay, so it flows instead of jumping.
// Off in the Settings ("Testo fluido"); "Ridotta" draws at most 60 times a second. A step is cheap: the new letters go at the
// end of the last words. The whole answer is made again some times a second, and when there is more than plain words.
const SMOOTH_CATCHUP_MS = 160, WHOLE_EVERY_MS = 240;
let smoothRaf = null, smoothLast = 0, smoothPart = 0, smoothWhole = 0;
const smoothOn = () => localStorage.getItem("smoothText") !== "0";
function shownContent(msg) {
  const c = msg.content || "";
  if (!msg.isStreaming || msg._shown == null || msg._shown >= c.length || !smoothOn()) return c;
  let n = msg._shown;
  const code = c.charCodeAt(n - 1);
  if (code >= 0xd800 && code <= 0xdbff) n++; // never split an emoji
  return c.slice(0, n);
}
const PLAIN = /^[\p{L}\p{N} ,.;?!'’"“”«»…]+$/u;
/** Adds the letters from..to at the end of what is on the screen. False = they are not plain words after plain words. */
function growText(msg, from, to) {
  let piece = msg.content.slice(from, to);
  const tail = msg.content.slice(Math.max(0, from - 8), from), words = tail.trimEnd();
  if (words.length < 4 || /\s$/.test(piece) || !PLAIN.test(tail) || !PLAIN.test(piece)) return false;
  let at = document.querySelector(`#chatMessages > [data-msg-id="${msg.id}"] > .md-body:not(.said)`);
  while (at && at.nodeType === 1) { at = at.lastChild; while (at && (at.nodeType === 1 ? at.classList.contains("stream-dot") : !at.data?.trim())) at = at.previousSibling; }
  if (at?.nodeType !== 3 || at.parentElement.closest("pre, code, a, .katex, .cite, table")) return false;
  if (!at.data.endsWith(tail)) { if (!at.data.endsWith(words)) return false; piece = tail.slice(words.length) + piece; }
  at.appendData(piece);
  return true;
}
function smoothText(msg) {
  if (!smoothOn()) { msg._shown = null; return; }
  if (smoothRaf != null) return;
  const tick = (now) => {
    smoothRaf = null;
    if (localStorage.getItem("refreshMode") === "60" && now - smoothLast < 15.5) { smoothRaf = requestAnimationFrame(tick); return; }
    const dt = smoothLast ? Math.min(100, now - smoothLast) : 16.7;
    smoothLast = now;
    const m = chatHistory.find((x) => x.isStreaming && x._shown != null && x._shown < (x.content || "").length);
    if (!m) { smoothLast = smoothPart = 0; return; }
    if (pagesMove()) { smoothRaf = requestAnimationFrame(tick); return; }
    if (!chatInView()) { m._shown = m.content.length; smoothLast = smoothPart = 0; if (m.id) scheduleStreamingRender(m.id); return; } // nobody sees the letters come
    if (pendingStreamMsgId === m.id && (streamTimer != null || streamRafId != null)) {
      const gap = lastPatchCost > 8 ? Math.min(250, lastPatchCost * 3) : 0;
      if (performance.now() - lastStreamPatch < gap) { smoothRaf = requestAnimationFrame(tick); return; }
    }
    // an even pace: on a fast screen a letter does not come at every frame, and the part of it that is due is kept
    smoothPart += Math.max(dt * 0.03, (m.content.length - m._shown) * dt / SMOOTH_CATCHUP_MS);
    const n = Math.floor(smoothPart), from = m._shown;
    if (n > 0) {
      smoothPart -= n;
      m._shown = Math.min(m.content.length, from + n);
      if (now - smoothWhole < WHOLE_EVERY_MS && m.id && growText(m, from, m._shown)) chatStickToBottom($("chatScroll"));
      else if (m.id) { smoothWhole = now; scheduleStreamingRender(m.id, true); }
    }
    smoothRaf = requestAnimationFrame(tick);
  };
  smoothRaf = requestAnimationFrame(tick);
}

function runStreamingPatch() {
  const t0 = performance.now();
  const id = pendingStreamMsgId;
  pendingStreamMsgId = null;
  if (id) patchStreamingMessage(id);
  lastStreamPatch = performance.now();
  lastPatchCost = lastStreamPatch - t0;
}

// Nobody is reading: while the pages slide the answer waits until they have stopped, and behind another page it is drawn again
// only now and then, when no finger is on the screen. An agent that works for minutes made every passage stumble.
const AWAY_EVERY_MS = 3000;
let awayTimer = 0, touchedAt = 0, landing = false;
for (const e of ["touchstart", "touchmove", "touchend", "wheel"]) addEventListener(e, () => { touchedAt = performance.now(); }, { capture: true, passive: true });
document.addEventListener("visibilitychange", () => { if (!document.hidden) drawWhatWaits(); });
const pagesMove = () => typeof Pages !== "undefined" && Pages.moving;
/** True = not now: it will be drawn later by itself. */
function drawLater() {
  if (pagesMove()) {
    if (!landing) { landing = true; Pages.rest().then(() => { landing = false; drawWhatWaits(); }); }
    return true;
  }
  if (chatInView()) return false;
  awayTimer ||= setTimeout(function look() {
    awayTimer = 0;
    if (chatInView() || document.hidden) return drawWhatWaits();
    if (pagesMove() || performance.now() - touchedAt < 1200) { awayTimer = setTimeout(look, 700); return; }
    if (pendingStreamMsgId) runStreamingPatch();
  }, AWAY_EVERY_MS);
  return true;
}

const drawWhatWaits = () => { if (pendingStreamMsgId) scheduleStreamingRender(pendingStreamMsgId); };
function scheduleStreamingRender(msgId, inRaf = false) {
  pendingStreamMsgId = msgId;
  if (chatGlide || drawLater()) return;
  const gap = lastPatchCost > 8 ? Math.min(250, lastPatchCost * 3) : 0;
  const wait = Math.max(0, gap - (performance.now() - lastStreamPatch));
  if (inRaf && wait <= 0) {
    if (streamRafId != null) { cancelAnimationFrame(streamRafId); streamRafId = null; }
    if (streamTimer != null) { clearTimeout(streamTimer); streamTimer = null; }
    runStreamingPatch();
    return;
  }
  if (streamRafId != null || streamTimer != null) return;
  streamTimer = setTimeout(() => {
    streamTimer = null;
    streamRafId = requestAnimationFrame(() => {
      streamRafId = null;
      if (!drawLater()) runStreamingPatch();
    });
  }, wait);
}

/** How tall each message was: drawn again, the ones out of view keep their room and the chat does not jump. */
const msgHeights = new Map();
let heightsKept = false; // measured a moment ago (pages.js)
function keepHeights(container) {
  const zoom = container.offsetWidth / container.getBoundingClientRect().width || 1;
  const edges = {}; // padding and border, the same for all the messages of a kind (asking for each is slow in WebKit)
  for (const el of container.children) {
    if (!el.dataset.msgId || el.querySelector(":scope > .edit-box")) continue;
    if (edges[el.className] == null) {
      const s = getComputedStyle(el);
      edges[el.className] = ["paddingTop", "paddingBottom", "borderTopWidth", "borderBottomWidth"].reduce((t, k) => t + (parseFloat(s[k]) || 0), 0);
    }
    const h = el.getBoundingClientRect().height * zoom - edges[el.className];
    if (h > 0) msgHeights.set(el.dataset.msgId, h);
  }
}

/** The empty chat, the first thing one sees when the app opens: who will answer and something to begin with, or, with nobody
 *  there, how to have somebody. Drawn again only when what it says has changed. */
function welcome(container, snap) {
  const model = snap ? modelById(snap.activeModelId) : null, llm = model?.category === "llm", on = window.apiTarget || (snap?.isRunning && llm && snap.activeUrl), soon = !on && llm && snap?.isStarting;
  const says = window.apiTarget ? `Connesso a ${chatModelName()}. Ricerca web multi-sito e lettura pagine attive.`
    : on ? `Connesso a ${model.badgeTag} su ${snap.activeHardware}. Ricerca web multi-sito e lettura pagine attive.`
    : soon ? `Accendo ${splitModelLabel(model.label).name.replace(/\s*\(.*\)\s*$/, "")}: quando è pronto scrivi qui.`
    : "Prima scegli chi ti risponde: un modello aperto su una GPU di Google Colab, o uno di un provider API.";
  // how many chats can work together: said where a new one starts
  const places = on && snap?.chatPlaces > 1 ? `Segue fino a ${snap.chatPlaces} chat insieme.` : "";
  const now = [says, places, !!on, window.I18N?.lang].join("|");
  if (container.dataset.first === now && container.firstElementChild) return;
  container.dataset.first = now;
  const tile = (px, name, sub, what) => `<button class="starter-card" ${what}><i data-px="${px}"></i>${name}<span>${sub}</span></button>`;
  const ask = (t) => `data-prompt="${t}"`;
  container.innerHTML = `
      <div class="chat-welcome">
        <div class="up-slot"></div>
        <div class="welcome-top">
          <div class="logo" aria-hidden="true"></div>
          <div><h2>Come posso aiutarti oggi?</h2><p><span>${escapeHtml(says)}</span> <span>${places}</span></p></div>
        </div>
        <div class="starter-grid">${on
    ? tile("news", "Ultime notizie AI di oggi", "Ricerca live multi-sito", ask("Cerca le ultime notizie AI e tech di oggi sul web e riassumile con le fonti")) +
      tile("search", "Cerca novità su X", "Ricerca mirata su siti", ask("Cerca su X (Twitter) le discussioni tech più recenti di oggi")) +
      tile("code", "Aiuto programmazione", "Codice con copia rapida", ask("Scrivimi uno script Python pulito ed efficiente per organizzare file per estensione")) +
      tile("bulb", "Spiegazione chiara", "Ragionamento strutturato", ask("Spiegami in modo semplice e chiaro la differenza tra quantizzazione Q4 e Q8 negli LLM"))
    : tile("chip", soon ? "Guarda come va" : "Accendi una GPU", soon ? "L'avvio, passo per passo" : "Un modello aperto, su Google Colab", 'data-start="gpu"') +
      tile("key", "Usa un provider API", Providers.count() ? "Scegli uno dei suoi modelli" : "Ti serve solo la sua chiave", 'data-start="api"')}
        </div>
      </div>
    `;
  window.Pixel?.fill(container);
  window.Update?.paint();
  container.querySelectorAll(".starter-card").forEach((btn) => btn.addEventListener("click", () => {
    if (btn.dataset.prompt) { $("chatInput").value = btn.dataset.prompt; sendChat(); return; }
    SoundFX.click();
    if (btn.dataset.start === "gpu") switchToTab("server"); else if (Providers.count()) $("chatModelInfo").click(); else Providers.openSheet();
  }));
}

/** What is drawn in the chat: the messages, and the last node of each. When some have only been added (one writes, the answer
 *  begins) the ones before stay as they are: made again all together, in a long chat, they stopped everything for a moment. */
let drawnChat = null;
function chatToAdd(container, bot) {
  const d = drawnChat, n = d?.list.length || 0;
  if (bot || !n || d.lang !== window.I18N?.lang || chatHistory.length <= n || container.querySelector(".edit-box")) return 0;
  for (let i = 0; i < n; i++) if (d.list[i] !== chatHistory[i] || d.ends[i].parentNode !== container) return 0;
  if (chatHistory.slice(n - 1).some((m) => m.role === "compacted")) return 0;
  return n - 1; // the one that was the last is made again: it has buttons that only the last one has
}
/** `again`: the chat as it was drawn the last time (chat-live.js), put there again as it is. */
function renderChat(preserveScroll = false, again = null) {
  window.Mascot?.moving();
  const snap = chatSnap();
  if (typeof renderGoalBar === "function") renderGoalBar();
  const container = $("chatMessages");
  const scroller = $("chatScroll");
  setupChatScrollTracking();
  wireChatFolds(); // an empty chat too
  if (!preserveScroll) chatAutoStick = true; // opening / switching a chat starts at its end
  syncReading();
  const bot = window.Bot?.here() ? Bot : null; // the chat of the bot: who made it write, the days, the tasks it has made
  const chatTab = $("tab-chat");
  chatTab?.classList.toggle("has-welcome", chatHistory.length === 0 && !bot);
  chatTab?.classList.toggle("has-hello", chatHistory.length === 0 && !!bot);
  if (chatHistory.length === 0) {
    drawnChat = null;
    if (bot) return bot.welcome(container);
    return welcome(container, snap);
  }
  delete container.dataset.first;

  const kept = again ? chatHistory.length : chatToAdd(container, bot), ends = again ? again.drawn.ends : kept ? drawnChat.ends.slice(0, kept) : [];
  if (kept && !again) while (container.lastChild !== ends[kept - 1]) container.lastChild.remove();
  else {
    if (!heightsKept) keepHeights(container);
    container.replaceChildren(...(again?.nodes || []));
    for (const el of container.children) if (msgHeights.has(el.dataset.msgId)) el.style.containIntrinsicSize = `auto 260px auto ${msgHeights.get(el.dataset.msgId)}px`;
  }
  heightsKept = false;
  wireChatFolds();

  chatHistory.forEach((msg, idx) => {
    if (idx < kept) return;
    if (idx) ends[idx - 1] = container.lastChild;
    bot?.above(container, msg, idx);
    const el = document.createElement("div");
    el.className = `msg ${msg.role}`;
    if (!msg.id && msg.role === "assistant") msg.id = `old-${idx}-${Date.now().toString(36)}`; // chats saved before ids existed
    if (msg.id) el.dataset.msgId = msg.id;
    if (msgHeights.has(msg.id)) el.style.containIntrinsicSize = `auto 260px auto ${msgHeights.get(msg.id)}px`;

    if (msg.role === "assistant") {
      buildAssistantInner(el, msg, idx);
    } else if (msg.role === "compacted") {
      el.appendChild(memoryCard(msg, idx));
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
      // a command shows as it was written, not in the words that went to the model
      if (msg.cmd && msg.cmd.text === msg.content) {
        const c = document.createElement("span"); c.className = "msg-cmd"; c.dataset.noI18n = ""; c.textContent = msg.cmd.name;
        textNode.append(c, msg.cmd.arg || "");
      } else textNode.textContent = msg.content || "";
      el.appendChild(textNode);
      container.appendChild(el);
      container.appendChild(bot ? bot.tools(msg) : userTools(msg, idx, el));
      bot?.below(container, msg, idx);
      return;
    }

    container.appendChild(el);
    bot?.below(container, msg, idx);
  });
  ends[chatHistory.length - 1] = container.lastChild;
  drawnChat = { list: [...chatHistory], ends, lang: window.I18N?.lang };
  showCompacting();
  const toEnd = () => { chatStickToBottom(scroller); updateJumpButton(); };
  if (!window.Pages?.wait(toEnd)) toEnd();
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
    id: m.id,
    content: m.content || "",
    reasoning: m.reasoning || "",
    sources: m.sources || [],
    toolSteps: m.toolSteps || [],
    timeline: m.timeline || [],
    createdFiles: m.createdFiles || [],
    tps: m.tps ?? null,
    totalTokens: m.totalTokens ?? null,
    written: m.written ?? null,
    workMs: m.workMs ?? null,
    model: m.model || "",
  };
}

let pendingPrevVersions = null;
async function regenerateLast() {
  if (chatBusy() || elsewhere()) return;
  while (chatHistory[chatHistory.length - 1]?.role === "compacted") chatHistory.pop(); // its memory tells the answer being redone
  const at = chatHistory.length - 1;
  if (!chatHistory.some((m) => m.role === "user") || (chatHistory[at].role === "assistant" && !(await filesBefore(at)))) return;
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
  if (window.apiTarget?.isImage) pendingPrevVersions = null;
  await triggerAssistantTurn();
}

/** On a phone a chat with something to read keeps only its own bar on top. */
function syncReading() {
  const at = document.querySelector(".tab-panel.active")?.id;
  document.querySelector(".app-shell").classList.toggle("reading", at === "tab-bot" || (at === "tab-chat" && (chatHistory.length > 0 || !!window.Bot?.here())));
}
function switchToTab(tabName) {
  // the bot is its chat, in the panel of the chats, or its own page (bot.js)
  const inChats = tabName === "bot" && window.Bot?.view() === "chat", to = $(`tab-${inChats ? "chat" : tabName}`);
  const tabs = [...document.querySelectorAll(".nav-btn")], at = (f) => tabs.findIndex(f);
  const was = document.querySelector(".tab-panel.active"), from = at((b) => b.classList.contains("active")), way = at((b) => b.dataset.tab === tabName) < from || (tabName === "bot" && inChats && was?.id === "tab-bot") ? -1 : 1;
  const moved = tabs[from]?.dataset.tab !== tabName;
  Motion.pages(was, to, way, () => {
    tabs.forEach((b) => b.classList.toggle("active", b.dataset.tab === tabName));
    document.querySelectorAll(".tab-panel").forEach((p) => p.classList.toggle("active", p === to));
    if (inChats || tabName === "chat") window.Bot?.mode(inChats);
    syncReading();
  }, moved);
  if (inChats || tabName === "chat") Pages.rest().then(drawWhatWaits);
  window.AndroidPowerBridge?.pageIs?.(inChats ? "bot" : tabName);
  if (tabName === "bot") Pages.rest().then(() => window.Bot?.load());
  if (tabName === "media") Studio.shown();
  if (tabName === "dsh") {
    const curLlmKey = (snap?.isRunning && snap?.activeUrl) ? `${snap.activeUrl}|${snap.activeModelId || snap.selectedModelId || ""}` : "";
    if (!dshLoaded || (curLlmKey && curLlmKey !== dshSyncedUrl)) {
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
    dshSyncedUrl = (snap?.isRunning && snap?.activeUrl) ? `${snap.activeUrl}|${snap.activeModelId || snap.selectedModelId || ""}` : "";
    dshProxyUrl = url;
    $("dshStatus").textContent = `DeepSeek Harness · ${new URL(url).origin}`;
    $("dshLoading").style.display = "none";
    $("dshFrame").style.display = "block";
    $("dshFrame").src = `${url}&t=${Date.now()}`;
  } catch (e) {
    $("dshStatus").textContent = `Errore DeepSeek Harness: ${e}`;
    notify(`DeepSeek Harness: ${errText(e)}`);
  }
}

let persistInFlight = null, persistQueued = false;
async function flushSavedChats() {
  if (persistInFlight) { persistQueued = true; return persistInFlight; }
  persistInFlight = (async () => {
    try {
      do {
        persistQueued = false;
        await invoke("save_chats", { jsonData: JSON.stringify(savedChats) });
      } while (persistQueued);
      if (typeof scheduleSync === "function") scheduleSync();
    } catch (e) {
      notify(`Le chat non sono state salvate su disco: ${errText(e)}`, "warn");
    } finally {
      persistInFlight = null;
    }
  })();
  return persistInFlight;
}

/** Saves the open chat (a new one gets its id here), or the one at work aside with this id. */
async function persistChats(id = currentChatId) {
  if (remote.has(id) || window.Bot?.isChat(id)) return; // its device saves it, or the app (bot/talk.rs)
  if (id !== currentChatId && !aside.get(id)?.messages) return;
  if (!currentChatId && id === currentChatId) {
    if (chatHistory.length === 0) return;
    id = currentChatId = `chat-${Date.now()}`;
    if (typeof pendingGoal !== "undefined" && pendingGoal) { localStorage.setItem(`goal:${currentChatId}`, pendingGoal); pendingGoal = ""; }
  }
  const messages = messagesOf(id);
  const back = id === currentChatId ? rewound : aside.get(id).rewound;
  const firstUser = messages.find((m) => m.role === "user") || back?.list[back.cur]?.[0];
  const title = (firstUser?.content || "Nuova chat").trim().slice(0, 48);
  const slimMsgs = messages.map((m) => slimMessage(m));
  const existingIdx = savedChats.findIndex((c) => c.id === id);
  const entry = { id, title, updatedAt: Date.now(), messages: slimMsgs };
  if (back) entry.rewound = { at: back.at, cur: back.cur, list: back.list.map((t) => (t ? t.map((m) => slimMessage(m, 1)) : null)), memory: back.memory?.map((x) => ({ at: x.at, msg: slimMessage(x.msg) })) };
  if (existingIdx >= 0) {
    savedChats[existingIdx] = entry;
  } else {
    savedChats.unshift(entry);
  }
  if (window.ChatFolders) savedChats = ChatFolders.trim(savedChats);
  renderChatDrawer();
  await flushSavedChats();
}

// Slide-in/out chat history: display toggles around a CSS transition on the .open class
let drawerHideTimer = null;
function openChatDrawer() {
  const bd = $("chatDrawerBackdrop");
  window.ChatFolders?.render(true);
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
  if (typeof workOn !== "undefined") workOn.delete("");
  showChat(null);
}

/** Asks for the answer to the last message: of the open chat, or of one that went on aside. */
async function triggerAssistantTurn(id = currentChatId, how = null) {
  const messages = messagesOf(id);
  if (!messages.length) return; // the chat was deleted in the meantime
  for (const m of messages) m.awaits = false;
  // an API picture model is the chat model: the message is the prompt, the answer is the picture
  if (window.apiTarget?.isImage) return imageTurn(id);
  const request = { ...chatRequest(messages, id), ...how };
  const assistantId = `a-${Date.now()}`;
  const inheritedVersions = pendingPrevVersions ? [...pendingPrevVersions] : null;
  pendingPrevVersions = null;
  messages.push({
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
  const open = id === currentChatId;
  persistChats(id);
  if (open) {
    id = currentChatId; // a new chat has its id now
    setTimeout(() => window.ChatFolders?.homeBar());
    renderChat();
    updateSendButton();
  }
  try {
    window.ChatFolders?.settle(id);
    await invoke("send_chat_message", { request, chatId: id, messageId: assistantId });
  } catch (err) {
    const home = homeOf(assistantId);
    if (home) { home.msg.content = `⚠ ${errText(err)}`; answerOver(home, errText(err)); }
  }
}

async function sendChat() {
  if (window.Voice?.active?.()) await window.Voice.stop(true);
  if (window.Bot?.here()) return Bot.send();
  const snap = chatSnap();
  chatAutoStick = true; // a new message always follows its reply
  if (answering()) {
    if ($("chatInput").value.trim().startsWith("/") && handleSlash($("chatInput").value.trim())) { updateSendButton(); return; }
    const t = $("chatInput").value.trim();
    if (!t) {
      await stopChat();
      return;
    }
    // writing while it works adds to the queue instead of stopping it; a question on screen is answered
    if (onlyYes(t)) return;
    const asked = openPermission();
    $("chatInput").value = "";
    const q = openQuestion();
    if (q) {
      answerQuestion(askOf(q).id, t);
      updateSendButton();
      return;
    }
    SoundFX.send();
    if (remoteOpen()) { const sent = remoteAsk("say", { text: t }); if (asked) { await sent; wordsInstead(asked); } else notify(`Inviato a ${remoteName(remoteOpen())}: l'agente lo legge al prossimo passo.`, "ok", 3000); updateSendButton(); return; }
    steerQueue.push({ text: t });
    renderSteerQueue();
    const read = await invoke("queue_chat_message", { chatId: currentChatId, text: t }).catch(() => false);
    if (read === false && !answering() && steerQueue.length) sendUnread(currentChatId); // the answer ended just before
    if (asked && currentChatId) wordsInstead(asked);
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
  if (workPlace()) return sendAway(workPlace(), text);
  const activeLlm = snap ? modelById(snap.activeModelId) : null;
  if (!(snap?.isRunning && activeLlm?.category === "llm" && snap?.activeUrl) && !window.apiTarget) {
    updateContextMeter("⚠ Nessun LLM attivo: avvialo nella tab Server GPU o scegli un modello API (il messaggio resta nella casella).");
    SoundFX.error();
    return;
  }
  // first the memory: the message waits in the box
  const compacting = compactionOf();
  if (compacting) {
    if (compacting.waiting) return;
    compacting.waiting = true;
    notify("Finisco di compattare la conversazione, poi invio il messaggio.", "info", 3500);
    await compacting.done;
    return currentChatId === compacting.chat ? sendChat() : undefined; // the box belongs to another chat now
  }
  const here = currentChatId;
  const compacted = await maybeAutoCompact();
  if (currentChatId !== here) return;
  if (compacted) return sendChat();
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
    cmd: typeof commandOf === "function" ? commandOf(text) : undefined,
    reasoning: "",
    isStreaming: false,
    page: pageInView(),
  }));

  const sent = chatHistory.at(-1).id, answer = triggerAssistantTurn();
  Motion.rise(document.querySelector(`#chatMessages [data-msg-id="${sent}"]`));
  await answer;
}

// One picture made by the API picture model chosen as chat model (image_api.rs), shown like the GPU ones
// and saved in the gallery (so it reaches the other devices too).
async function imageTurn(id) {
  const at = window.apiTarget, messages = messagesOf(id);
  const prompt = messages.findLast((m) => m.role === "user")?.content || "";
  const msg = {
    id: `a-${Date.now()}`, role: "assistant", content: "", images: [], files: [], reasoning: "", isStreaming: true, picture: true, model: chatModelName(),
    startedAt: Date.now(), timelineCollapsed: false,
    toolSteps: [{ id: "img1", kind: "image", label: `Genero l'immagine con ${at.model}…`, done: false }],
  };
  messages.push(msg);
  persistChats(id);
  if (id === currentChatId || !id) renderChat(true);
  let failed = null;
  try {
    const r = await invoke("api_image_generate", { prompt, width: null, height: null });
    const names = r?.names || [];
    msg.toolSteps[0] = { id: "img1", kind: "image", label: `Immagine creata con ${r.model}`, done: true, detail: names.map((n) => `[gallery:${n}]`).join("\n") };
    msg.content = names.length > 1 ? `Ecco ${names.length} immagini. Le trovi anche nella Galleria.` : "Ecco l'immagine. La trovi anche nella Galleria.";
    if (typeof Studio !== "undefined") Studio.refreshGallery?.();
  } catch (e) {
    msg.toolSteps[0] = { id: "img1", kind: "image", label: "Immagine non creata", done: true };
    failed = errText(e);
    msg.content = `⚠ ${failed}`;
  }
  msg.workMs = Date.now() - msg.startedAt;
  const home = homeOf(msg.id); // another chat may be on the screen now
  if (home) answerOver(home, failed);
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
  await listen("confirm-close", (ev) => askClose(ev.payload?.quit !== false));
  await listen("native-file-hover", (ev) => {
    const card = document.querySelector(".composer-card");
    if (card) card.classList.toggle("drop-active", !!ev.payload);
  });
  await listen("native-file-drop", (ev) => {
    const card = document.querySelector(".composer-card");
    if (card) card.classList.remove("drop-active");
    handleNativeDroppedPaths(ev.payload);
  });
  await listen("chat-delta", (ev) => { chatDelta(ev.payload); window.Talk?.onDelta(ev.payload); });

  // Theme, sound and dropdown menus
  applyTheme(appTheme);
  paintSystemBars();
  updateSoundButton();
  $("btnThemeToggle")?.addEventListener("click", () => {
    switchTheme(themeWanted === "dark" ? "light" : "dark");
    SoundFX.click();
  });
  setupDropdown("effortBtn", "effortMenu");
  setupDropdown("permBtn", "permMenu");
  document.querySelectorAll("#permMenu .dd-item[data-perm]").forEach((c) => c.addEventListener("click", () => { closeDropdown(); SoundFX.click(); pickPerm(c.dataset.perm); }));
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
      const msg = await invoke("undo_last_agent_edit", { messageIds: answerIds() });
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
  $("ctxChange").addEventListener("click", changeCtx);
  for (const id of ["btnRefresh", "btnCivitai", "btnHf", "btnSearchKey"]) $(id)?.addEventListener("click", () => closeDropdown());
  syncCustomSelects();
  $("btnSoundToggle")?.addEventListener("click", () => {
    soundEnabled = !soundEnabled;
    setChoice("soundEnabled", soundEnabled);
    updateSoundButton();
    if (soundEnabled) SoundFX.click();
  });
  $("btnCompactChat")?.addEventListener("click", () => { closeDropdown(); compactChat(); });
  // a letter more changes nothing around the box: the rest is looked at when the words begin or end, all once per frame
  let typing = 0;
  $("chatInput")?.addEventListener("input", (e) => {
    liveContextMeter();
    if (!!e.target.value.trim() !== sendTyped || !e.target.value) updateSendButton();
    typing ||= requestAnimationFrame(() => { typing = 0; fitChatInput(true); });
  });
  // The message box is one line, buttons included. Words that do not fit there get the whole width, on a row of their own that
  // grows up to a third of the screen; the single line comes back with the empty box.
  let fitted = 0;
  window.fitChatInput = (typed) => {
    const ta = $("chatInput"), card = ta?.closest(".composer-card");
    if (!ta) return;
    // more words than before, in a box that still holds them (or is as high as it gets): nothing to measure again
    const longer = typed === true && ta.value.length > fitted && !!ta.style.height;
    fitted = ta.value.length;
    if (longer && (ta.style.overflowY === "auto" || ta.scrollHeight <= ta.clientHeight + 1)) return;
    if (!ta.value) { card.classList.remove("tall"); ta.style.height = ta.style.overflowY = ""; return; }
    // hidden (app opened on another tab): measuring now would give 0 and squash the box until the next key
    if (!ta.clientWidth) { ta.style.height = ""; return; }
    const chat = $("chatScroll"), top = chat?.scrollTop;
    ta.style.height = "auto";
    let sh = ta.scrollHeight;
    if (sh > ta.clientHeight + 8) {
      card.classList.add("tall");
      sh = ta.scrollHeight;
    }
    const max = Math.round(window.innerHeight * 0.33);
    ta.style.height = `${Math.min(max, sh)}px`;
    ta.style.overflowY = sh > max ? "auto" : "hidden";
    // measured on one line, the box left more room to the chat for a moment, and WebKit had moved it
    if (chat && chat.scrollTop !== top) chat.scrollTop = top;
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
    if (!snap?.isSignedIn) return $("btnAuth").click();
    // Send exactly what the user sees in the selectors: the backend must never start a stale model
    const modelId = selModel.value;
    const gpuIndex = Number(selGpu.value);
    lockSelection();
    const m = modelById(modelId);
    appendLogLine(`▶ Avvio richiesto: ${m ? m.label : modelId}`);
    try {
      await invoke("start_or_switch_server", { modelId, gpuIndex, gpus: acceptedGpus(gpuOption()) });
    } catch (e) {
      notify(`Avvio non riuscito: ${errText(e)}`);
    }
  });
  $("btnStop").addEventListener("click", () =>
    invoke("stop_server").catch((e) => notify(`Spegnimento non riuscito: ${errText(e)}`)));
  $("btnRefresh").addEventListener("click", () =>
    invoke("refresh_status").catch((e) => notify(`Aggiornamento stato non riuscito: ${errText(e)}`)));
  $("btnClearLogs").addEventListener("click", () => { $("logBox").textContent = ""; logStick = true; });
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
        .then(() => { Details.copied($("btnCopyUrl")); appendLogLine("URL copiato negli appunti."); })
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
    $("btnCloseStopGpu").disabled = true;
    $("btnCloseStopGpu").textContent = "Spegnimento GPU in corso...";
    try { await invoke("force_close_app", { stopGpu: true, quit: closeQuits }); $("modalCloseConfirm").style.display = "none"; } catch (e) { notify(errText(e)); }
    askClose.words();
  });
  $("btnCloseKeepGpu").addEventListener("click", () => invoke("force_close_app", { stopGpu: false, quit: closeQuits }).then(() => { $("modalCloseConfirm").style.display = "none"; }, (e) => notify(errText(e))));
  $("btnCloseCancel").addEventListener("click", () => { $("modalCloseConfirm").style.display = "none"; });

  // Chat
  $("btnSendChat").addEventListener("click", (e) => (e.currentTarget.dataset.mode === "talk" ? Talk.open() : sendChat()));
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

  if (typeof window.AndroidFileBridge?.pickFolder === "function") {
    $("btnPickFolder").addEventListener("click", pickPhoneFolder);
    $("btnAppFolder").addEventListener("click", () => setWorkspace(""));
    window.onFolderPicked = (path, error) => { if (path) setWorkspace(path); else if (error) notify(error, "warn"); };
    window.onSharedToDaemon = (lost) => { takeShared(); if (lost > 0) notify(lost === 1 ? "1 file condiviso non si può leggere (massimo 60 MB)." : `${lost} file condivisi non si possono leggere (massimo 60 MB).`, "warn"); };
    takeShared();
  }
  $("btnOpenWorkspace")?.addEventListener("click", async () => {
    const p = activeWorkspaceDir;
    if (p) {
      try {
        await openLocalPath(p);
      } catch (e) {
        notify(`Impossibile aprire la cartella: ${errText(e)}`, "warn");
      }
    }
  });
  $("btnExportChat").addEventListener("click", () => {
    const md = chatHistory
      .filter((m, i) => m.role !== "compacted" || i === 0) // the messages it covers are there
      .map((m) => `### ${m.role === "user" ? "Utente" : "Assistente"}\n\n${m.content}`)
      .join("\n\n---\n\n");
    navigator.clipboard?.writeText(md || "(chat vuota)");
    notify("Chat copiata negli appunti, in Markdown.", "ok", 2500);
  });
  $("effortMenu").addEventListener("click", (e) => {
    const effort = e.target.closest("[data-effort]")?.dataset.effort;
    if (!effort) return;
    chooseEffort(effort);
    closeDropdown();
    SoundFX.click();
  });

  $("logBox")?.addEventListener("scroll", () => {
    const b = $("logBox");
    if (b && !$("svLog")?.hidden) logStick = b.scrollHeight - b.scrollTop - b.clientHeight < 36;
  }, { passive: true });
  // Load initial state, saved chats & refresh Colab status
  try {
    const initRes = await invoke("get_initial_state");
    syncServerLogs(initRes.logs || []);
    renderSnapshot(initRes.snapshot);
  } catch (e) { notify(`Stato del server non letto: ${errText(e)}`); } // the rest of the app must start anyway
  await maybeAskFirstLanguage();
  try {
    const rawChats = await invoke("load_chats");
    const parsed = JSON.parse(rawChats);
    if (Array.isArray(parsed)) savedChats = parsed.filter((c) => !window.Bot?.isChat(c.id));
  } catch (_) {}
  await window.ChatFolders?.load();
  renderChatDrawer();
  renderChat();
  window.Bot?.start();
  invoke("refresh_status").catch(() => {});
  resyncAfterResume(true);
}

// --- Resync after the app was in background (Android screen off, network change, WebView recreated) ---
let resyncRunning = false;
let lastResyncAt = 0;
async function resyncAfterResume(skipInitState = false) {
  const now = Date.now();
  if (resyncRunning || (!skipInitState && now - lastResyncAt < 600)) return;
  resyncRunning = true;
  lastResyncAt = now;
  try {
    try {
      if (!skipInitState) {
        const st = await invoke("get_initial_state");
        if (st?.logs) syncServerLogs(st.logs);
        if (st?.snapshot) renderSnapshot(st.snapshot);
      }
      const ms = await invoke("get_media_state");
      if (ms && typeof renderMediaSession === "function") renderMediaSession(ms);
    } catch (_) {}
    await catchUpAll();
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
/** A GPU is on, and the window is being closed: `quit` = the app goes with it, else it stays near the clock (tray.rs). */
let closeQuits = true;
function askClose(quit) { closeQuits = quit; askClose.words(); $("modalCloseConfirm").style.display = "flex"; }
askClose.words = () => {
  const stop = $("btnCloseStopGpu");
  stop.disabled = false;
  stop.textContent = closeQuits ? "Spegni GPU ed esci (0 crediti)" : "Spegni la GPU e chiudi la finestra";
  $("btnCloseKeepGpu").textContent = closeQuits ? "Lascia accesa ed esci" : "Lasciala accesa e chiudi la finestra";
  document.querySelector("#modalCloseConfirm .modal-desc").textContent = closeQuits
    ? "Se chiudi senza spegnere, la GPU continua a consumare crediti Colab in background (puoi comunque usarla da Android o riaprendo l'app)."
    : "Prometio resta attivo vicino all'orologio. Se non la spegni, la GPU continua a consumare crediti Colab.";
};

async function maybeAskFirstLanguage() {
  if (localStorage.getItem("lang")) return;
  const prefs = await invoke("prefs_get").catch(() => []);
  const saved = (prefs || []).find((p) => p.id === "lang")?.lang;
  if (saved && window.I18N?.LANGS?.[saved]) {
    I18N.setLang(saved);
    syncPresetLanguage();
    window.Settings?.sync?.();
    return;
  }
  await new Promise((resolve) => {
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<div class="confirm-card" role="dialog" aria-modal="true"><div class="confirm-msg"><b data-no-i18n>Lingua · Language</b></div><div class="choice-list"></div></div>`;
    const list = back.querySelector(".choice-list");
    let finished = false;
    const finish = async (code) => {
      if (finished) return;
      finished = true;
      document.removeEventListener("keydown", onKey, true);
      Motion.leave(back);
      await chooseLang(code);
      syncPresetLanguage({ persist: true });
      window.Settings?.sync?.();
      resolve();
    };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); finish(I18N.lang); } };
    for (const [code, name] of Object.entries(I18N.LANGS || {})) {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "choice-item";
      b.dataset.lang = code;
      b.innerHTML = '<span class="choice-name" data-no-i18n></span><small data-no-i18n></small>';
      b.querySelector(".choice-name").textContent = name;
      b.querySelector("small").textContent = code === I18N.lang ? "✓" : "";
      b.addEventListener("click", () => finish(code));
      list.appendChild(b);
    }
    back.addEventListener("click", (e) => { if (e.target === back) finish(I18N.lang); });
    document.addEventListener("keydown", onKey, true);
    document.body.appendChild(back);
  });
}
window.maybeAskFirstLanguage = maybeAskFirstLanguage;

async function chooseLang(code) {
  I18N.setLang(code);
  try {
    await invoke("prefs_put", { entry: { id: "lang", lang: code } });
    invoke("window_close").catch(() => {}); // the menu of the icon speaks it too
    if (typeof scheduleSync === "function") scheduleSync(800);
  } catch (_) {}
}

// The model answers in the interface language (unless the user writes in another one)
const REPLY_LANG = { en: "English", es: "Spanish", ru: "Russian", zh: "Simplified Chinese", ja: "Japanese" };
function withReplyLanguage(sp) {
  const l = window.I18N?.lang;
  if (!l || l === "it" || !REPLY_LANG[l]) return sp;
  const cleaned = (sp || "").replace(/Rispondi in italiano/gi, "Rispondi").trim();
  const rule = `Always reply in ${REPLY_LANG[l]}, unless the user writes in another language: then reply in theirs.`;
  return cleaned.includes(rule) ? cleaned : `${cleaned}\n\n${rule}`.trim();
}
