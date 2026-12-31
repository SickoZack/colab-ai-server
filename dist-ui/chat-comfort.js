// Small comforts of the chat: searching in all of them, a draft for each one, keys, asking about a piece of an answer,
// going on with one that was stopped.

// ---------------------------------------------------------------- search
const FIND_ALIKE = { a: "aàáâäãå", e: "eèéêë", i: "iìíîï", o: "oòóôöõ", u: "uùúûü", n: "nñ", c: "cç" };
/** The words as patterns: "perche" finds "Perché". */
const findWords = (q) => q.normalize("NFD").replace(/[\u0300-\u036f]/g, "").split(/\s+/).filter(Boolean).slice(0, 6)
  .map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/[aeiounc]/gi, (c) => `[${FIND_ALIKE[c.toLowerCase()]}]`));

function findInChats(query) {
  const words = findWords(query).map((w) => new RegExp(w, "i"));
  const has = (t) => words.every((w) => w.test(t));
  const out = [];
  for (const c of [...savedChats].sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0))) {
    const list = c.id === currentChatId ? chatHistory : aside.get(c.id)?.messages || c.messages || [];
    let hit = null; // the newest message with all the words
    for (let i = list.length - 1; i >= 0 && !hit; i--) if (list[i].role !== "compacted" && has(list[i].content || "")) hit = list[i];
    const title = has(window.ChatFolders.titleOf(c));
    if (hit || title) out.push({ chat: c, hit, title });
  }
  return out.sort((a, b) => b.title - a.title).slice(0, 60);
}

/** Text with the words found in evidence. */
function markWords(text, query) {
  const re = new RegExp(findWords(query).join("|") || "$^", "gi");
  let out = "", at = 0;
  for (const m of text.matchAll(re)) { out += `${escapeHtml(text.slice(at, m.index))}<mark>${escapeHtml(m[0])}</mark>`; at = m.index + m[0].length; }
  return out + escapeHtml(text.slice(at));
}

function findHtml(query) {
  const l = findInChats(query);
  if (!l.length) return `<div class="dg-empty">Nessuna chat con queste parole.</div>`;
  const piece = (t) => {
    const flat = t.replace(/^\s*(?:>|#+|[-*+])\s+/gm, "").replace(/```\w*|[*`|]+/g, "").replace(/\s+/g, " ").trim();
    let at = Math.max(0, flat.search(new RegExp(findWords(query)[0], "i")) - 36);
    if (at) at = flat.indexOf(" ", at) + 1; // from a whole word
    return (at ? "…" : "") + markWords(flat.slice(at, at + 130), query) + (flat.length > at + 130 ? "…" : "");
  };
  return `<div class="df-group">${l.map(({ chat, hit }) => `<div class="drawer-item df-hit" data-chat="${escapeHtml(chat.id)}" data-msg="${escapeHtml(hit?.id || "")}"><button class="drawer-item-main" data-open>` +
    `<span class="drawer-item-title" data-no-i18n>${markWords(window.ChatFolders.titleOf(chat), query)}</span>${hit ? `<span class="df-piece" data-no-i18n>${piece(hit.content)}</span>` : ""}</button></div>`).join("")}</div>`;
}

/** Goes to a message of the open chat. The ones out of view have a guessed height: a second look puts it in its place. */
function showMessage(id) {
  const find = () => document.querySelector(`#chatMessages [data-msg-id="${CSS.escape(id)}"]`);
  if (!find()) return;
  chatAutoStick = false;
  const go = () => find()?.scrollIntoView({ block: "start" });
  go();
  setTimeout(go, 90);
  setTimeout(() => { go(); const el = find(); el?.classList.add("found"); setTimeout(() => el?.classList.remove("found"), 1600); }, 260);
}

// ---------------------------------------------------------------- drafts
const drafts = new Map(Object.entries((() => { try { return JSON.parse(localStorage.getItem("drafts") || "{}"); } catch (_) { return {}; } })())); // chat ("" = the new one) → text
const draftFiles = new Map(); // its attachments, while the app is open
let draftTimer = null;
/** What is in the box belongs to the open chat. */
function keepDraft() {
  const id = currentChatId || "", t = $("chatInput").value;
  drafts.delete(id); // the newest last
  if (t.trim()) drafts.set(id, t);
  if (pendingAttachments.length) draftFiles.set(id, pendingAttachments); else draftFiles.delete(id);
  try { localStorage.setItem("drafts", JSON.stringify(Object.fromEntries([...drafts].slice(-40)))); } catch (_) {} // no room: it stays until the app is closed
}
function restoreDraft() {
  $("chatInput").value = drafts.get(currentChatId || "") || "";
  pendingAttachments = draftFiles.get(currentChatId || "") || [];
  renderAttachments();
  window.fitChatInput?.();
}

// ---------------------------------------------------------------- going on with an answer that was stopped
async function continueAnswer() {
  if (chatBusy() || answering()) return;
  const box = $("chatInput"), text = box.value, files = pendingAttachments;
  const go = window.I18N?.t("Continua da dove ti eri fermato.") || "Continua da dove ti eri fermato.";
  pendingAttachments = [];
  box.value = go;
  await sendChat();
  if (!box.value || box.value === go) box.value = text; // sent, or not possible now
  pendingAttachments = files;
  renderAttachments();
  window.fitChatInput?.();
}

// ---------------------------------------------------------------- asking about a piece of an answer
let quoted = "";
function noteSelection() {
  const s = getSelection(), chip = $("quoteChip");
  if (!chip) return;
  const at = s?.anchorNode && (s.anchorNode.nodeType === 1 ? s.anchorNode : s.anchorNode.parentElement);
  const t = !s || s.isCollapsed || !at?.closest?.("#chatMessages .msg.assistant") ? "" : s.toString().trim();
  if (t) { quoted = t; chip.hidden = false; } else if (!chip.hidden) setTimeout(() => { if (!getSelection()?.toString().trim()) chip.hidden = true; }, 220); // a tap on the chip takes the selection away first
}
function askAboutQuote() {
  if (!quoted) return;
  const box = $("chatInput"), t = quoted.length > 1500 ? `${quoted.slice(0, 1500)}…` : quoted;
  box.value = `${t.split("\n").map((l) => `> ${l}`).join("\n")}\n\n${box.value}`;
  quoted = "";
  $("quoteChip").hidden = true;
  getSelection()?.removeAllRanges();
  box.focus();
  box.setSelectionRange(box.value.length, box.value.length);
  window.fitChatInput?.();
  updateSendButton();
}

// ---------------------------------------------------------------- wiring
document.addEventListener("DOMContentLoaded", () => {
  const box = $("chatInput"), find = $("chatFind");
  if (!box || !find) return;
  restoreDraft();
  updateSendButton();
  box.addEventListener("input", () => { clearTimeout(draftTimer); draftTimer = setTimeout(keepDraft, 400); });
  let findTimer = null;
  find.addEventListener("input", () => { clearTimeout(findTimer); findTimer = setTimeout(renderChatDrawer, 130); });
  find.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && find.value) { e.stopPropagation(); find.value = ""; renderChatDrawer(); }
    if (e.key === "Enter") document.querySelector("#chatDrawerList .df-hit [data-open]")?.click();
  });
  document.addEventListener("selectionchange", noteSelection);
  $("quoteChip").addEventListener("click", askAboutQuote);
  document.addEventListener("keydown", (e) => {
    const mod = e.ctrlKey || e.metaKey;
    if (mod && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "k") {
      e.preventDefault();
      switchToTab("chat"); renderChatDrawer(); openChatDrawer(); find.focus(); find.select();
    } else if (mod && e.shiftKey && e.key.toLowerCase() === "o") {
      e.preventDefault();
      switchToTab("chat"); startNewChat(); box.focus();
    } else if (e.key === "Escape" && document.activeElement === box && answering() && $("slashMenu")?.hidden !== false) {
      const open = [...document.querySelectorAll(".dd-menu.open, .confirm-back, .modal-backdrop, .df-layer, .hub-sheet, .pk-layer, #setSheet.open")].some((x) => x.offsetHeight);
      if (!open) stopChat();
    } else if (e.key === "ArrowUp" && document.activeElement === box && !box.value && !mod && !e.shiftKey && !chatBusy()) {
      const edit = [...document.querySelectorAll("#chatMessages .user-tools .ut-btn[data-edit]")].pop();
      if (edit) { e.preventDefault(); edit.click(); }
    }
  });
});
