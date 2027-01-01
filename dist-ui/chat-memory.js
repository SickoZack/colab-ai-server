// The memory of a long conversation. When the context fills up the model writes what it has to remember, and from then
// on only that and the last exchanges are sent. Nothing is deleted: the messages stay in the chat, a marker (role
// "compacted") says where the memory starts, and the model can still search what is before it.
// The work is done in src-tauri/src/chat/memory.rs; here: when, the marker on screen, and "Annulla".
const AUTO_COMPACT_PCT = 80; // leaves room for the memory and the next answer
let autoCompactOn = localStorage.getItem("autoCompact") !== "false";
const compactions = new Map(); // the ones in progress, one for each chat: { chat, label, done }
const compactionOf = (id = currentChatId) => compactions.get(id);
const autoTried = new Set(); // the state of the chats already tried: a failed one is not repeated at every message

const lastMarker = (list = chatHistory) => list.map((m) => m.role).lastIndexOf("compacted");
/** The messages the model gets: from the last memory on. */
const sentPart = () => chatHistory.slice(Math.max(0, lastMarker()));
/** When a message was made, from its id ("u-1766400000000"). */
const madeAt = (m) => +(String(m?.id || "").match(/-(\d{12,})$/) || [])[1] || 0;
/** An answer or a compaction is running on this chat: it cannot be changed under it. */
const chatBusy = () => answering() || !!compactionOf();

// ---------------------------------------------------------------- what is sent
/** The conversation and the choices, the same for an answer and for a compaction: the server then finds the beginning
 *  of the request in its cache. Everything is sent (the old part is only searched), pictures only where they are seen. */
function chatRequest(messages = chatHistory, id = currentChatId) {
  const from = lastMarker(messages);
  const history = messages.map((m, i) => ({
    role: m.role,
    content: buildWireContent(i < from ? { ...m, images: [] } : m),
    id: m.id,
    sent: m.role === "user" ? sentAt(m) : undefined,
    steps: m.role === "assistant" ? condensedSteps(m) : undefined,
    short: m.short,
  }));
  return {
    history,
    webSearch: webSearchEnabled || deepResearchEnabled,
    agentMode: agentModeEnabled,
    systemPrompt: withReplyLanguage(customSystemPrompt),
    temperature: chatTemperature,
    goal: currentGoal(id),
    subagents: typeof subagentsEnabled !== "undefined" ? subagentsEnabled : false,
    deepResearch: deepResearchEnabled,
    searchFocus,
  };
}

// ---------------------------------------------------------------- how full the context is
function draftTokens() {
  return Math.ceil(($("chatInput")?.value || "").length / 3.8) + pendingAttachments.reduce((t, a) => t + attachmentTokens(a), 0);
}
/** Instructions and tools (chat/prompt.rs), measured with Qwen4: a chat, with the web and the browser, with the agent. */
const instructionTokens = () => Math.ceil((customSystemPrompt || "").length / 3.8) + (agentModeEnabled ? 3100 : webSearchEnabled || deepResearchEnabled ? 1300 : 300);
/** From the length of the texts, when the server has not counted yet. A model on the GPU has its thoughts in front too. */
function estimateHistoryTokens() {
  let chars = 0;
  let imgs = 0;
  for (const m of sentPart()) {
    chars += (m.content || "").length + (window.apiTarget ? 0 : (m.reasoning || "").length);
    for (const f of m.files || []) chars += (f.textContent || "").length;
    imgs += (m.images || []).length;
  }
  return instructionTokens() + Math.ceil(chars / 3.8) + imgs * 1024 + draftTokens();
}
/** What the server counted at the last answer still in the chat, or what the compaction after it left. */
function recountContext() {
  const c = lastMarker(), mark = chatHistory[c];
  const last = chatHistory.slice(c + 1).reverse().find((m) => m.role === "assistant" && m.promptTokens && (!mark || madeAt(m) > madeAt(mark)));
  lastRealContextTokens = last ? last.promptTokens + (last.totalTokens || 0) : mark?.afterTokens || 0;
}
function usedTokens() {
  if (!chatHistory.length) return draftTokens() ? estimateHistoryTokens() : 0;
  return lastRealContextTokens > 0 ? lastRealContextTokens + draftTokens() : estimateHistoryTokens();
}
const contextPct = () => (usedTokens() / chatCtxInfo().max) * 100;

// ---------------------------------------------------------------- compaction
const chatState = () => `${currentChatId}:${chatHistory[chatHistory.length - 1]?.id}`;
async function maybeAutoCompact() {
  if (!autoCompactOn || window.Bot?.here() || chatBusy() || window.apiTarget?.isImage || contextPct() < AUTO_COMPACT_PCT) return false;
  if (autoTried.has(chatState())) return false;
  autoTried.add(chatState());
  return compactChat(true);
}

/** True when the conversation was compacted. */
/** `focus`: what the user wants kept above all. */
function compactChat(auto = false, focus = "") {
  if (compactionOf()) return compactionOf().done;
  if (answering() || !chatHistory.some((m) => m.role === "assistant")) return Promise.resolve(false);
  const run = { chat: currentChatId, auto, focus, label: "Preparo la conversazione…" };
  compactions.set(run.chat, run);
  const changed = () => { showCompacting(); updateSendButton(); updateContextMeter(); updateKeepAlive(snap || {}); }; // on the phone it goes on with the screen off
  run.done = runCompaction(run, auto).finally(() => { compactions.delete(run.chat); changed(); });
  changed();
  return run.done;
}

async function runCompaction(run, auto) {
  try {
    const r = await invoke("compact_chat_context", { request: chatRequest(), chatId: run.chat, used: lastRealContextTokens || null, focus: run.focus || null });
    const mark = { id: `cmp-${Date.now()}`, role: "compacted", content: r.memory, short: r.short?.length ? r.short : undefined, beforeTokens: r.before, afterTokens: r.after, auto, isStreaming: false };
    const open = run.chat === currentChatId;
    const list = withMarker(messagesOf(run.chat), mark, r.keep);
    if (!list || !open && !aside.has(run.chat)) return false; // its messages, or the chat, are gone
    if (open) {
      chatHistory = list;
      lastRealContextTokens = r.after;
      renderChat(true);
    } else aside.get(run.chat).messages = list; // another chat was opened in the meantime
    await persistChats(run.chat);
    SoundFX.compact();
    return true;
  } catch (e) {
    const why = errText(e);
    // stopped by the user, or nothing to take out while it was trying by itself: no need to say it
    if (/interrotta/.test(why) || (auto && /già corta/.test(why))) return false;
    SoundFX.error();
    notify(/già corta/.test(why) ? why : `Compattazione non riuscita: ${why} La conversazione è rimasta com'era.`, "warn");
    return false;
  }
}

/** The marker goes before the first message still sent word for word (none: at the end). */
function withMarker(list, mark, keep) {
  const at = keep ? list.findIndex((m) => m.id === keep) : list.length;
  if (at < 0) return null;
  // the memory covers the exchanges kept after it too: if they are taken back it is no longer true (dropStaleMemory).
  // The last one can be changed: asking again in other words is normal
  const asked = list.slice(at).filter((m) => m.role === "user");
  if (asked.length > 1) mark.until = asked[asked.length - 2].id;
  return [...list.slice(0, at), mark, ...list.slice(at)];
}

/** After an edit, a rewind or another branch: a memory that tells exchanges no longer there goes away with them.
 *  Returns the ones taken away and where they were. */
function dropStaleMemory() {
  const stale = (m, i) => m.role === "compacted" && m.until && !chatHistory.slice(i + 1).some((x) => x.id === m.until);
  const gone = chatHistory.map((msg, at) => ({ at, msg })).filter(({ msg, at }) => stale(msg, at));
  chatHistory = chatHistory.filter((m) => !gone.some((g) => g.msg === m));
  recountContext();
  return gone;
}

function undoCompaction(id) {
  if (chatBusy()) return;
  chatHistory = chatHistory.filter((m) => m.id !== id);
  recountContext();
  // not again at once: only after the next message
  autoTried.add(chatState());
  SoundFX.click();
  renderChat(true);
  persistChats();
  if (contextPct() >= AUTO_COMPACT_PCT) notify("Compattazione annullata. Il contesto però è quasi pieno: dopo il prossimo messaggio verrà rifatta.", "info", 6000);
}

// ---------------------------------------------------------------- on screen
const CN_LINE = '<span class="cn-line"></span>';

/** At the end of the chat, while it works: what it is doing and a button to stop it. */
function showCompacting() {
  let el = $("compactLive");
  const compacting = compactionOf();
  if (!compacting) { el?.remove(); return; }
  const box = $("chatMessages");
  if (!el) {
    el = document.createElement("div");
    el.id = "compactLive";
    el.className = "msg compacted live";
    el.setAttribute("role", "status");
    el.innerHTML = `<div class="compact-notice"><div class="cn-row">${CN_LINE}<span class="cn-text"></span><button type="button" class="btn-mini">Ferma</button>${CN_LINE}</div></div>`;
    el.querySelector("button").addEventListener("click", () => { invoke("stop_chat_stream", { chatId: currentChatId }).catch(() => {}); });
  }
  const placed = el.parentNode === box && box.lastElementChild === el;
  if (!placed) box.appendChild(el);
  const t = el.querySelector(".cn-text");
  if (t.textContent !== compacting.label) t.textContent = compacting.label;
  chatStickToBottom($("chatScroll"), !placed && !compacting.auto); // asked by hand: it is shown
}

/** The marker in the chat: one line; opened, what the model remembers. */
function memoryCard(msg, idx) {
  const det = document.createElement("details");
  det.className = "compact-notice";
  const saved = (msg.beforeTokens || 0) - (msg.afterTokens || 0);
  const what = msg.auto ? "Compattata da sola" : "Chat compattata";
  const size = saved > 0 ? ` · ${fmtTok(msg.beforeTokens)} → ${fmtTok(msg.afterTokens)} token` : "";
  det.innerHTML = `<summary>${CN_LINE}<span class="cn-text"><span>${what}</span>${size}<svg class="cn-chev" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 9l6 6 6-6"/></svg></span>${CN_LINE}</summary>`;
  det.addEventListener("toggle", () => {
    if (!det.open || det.childElementCount > 1) return;
    const box = document.createElement("div");
    box.className = "compacted-body";
    const about = document.createElement("p");
    about.className = "cn-about";
    about.textContent = idx > 0
      ? "I messaggi qui sopra restano nella chat e il modello può ancora cercarci dentro. A ogni risposta però riceve solo questa memoria e i messaggi che seguono."
      : "Quello che il modello ricorda di prima.";
    const md = document.createElement("div");
    md.className = "md-body";
    renderMarkdownInto(md, msg.content || "");
    const row = document.createElement("div");
    row.className = "cn-actions";
    const add = (label, run) => {
      const b = document.createElement("button");
      b.type = "button"; b.className = "btn-mini"; b.textContent = label;
      b.addEventListener("click", () => run(b));
      row.appendChild(b);
    };
    add("Copia", (b) => {
      navigator.clipboard?.writeText(msg.content || "");
      b.textContent = "Copiato";
      setTimeout(() => { b.textContent = "Copia"; }, 1400);
    });
    // the originals are there, and no later memory was made from this one
    if (idx > 0 && idx === lastMarker()) add("Annulla la compattazione", () => undoCompaction(msg.id));
    box.append(about, md, row);
    det.appendChild(box);
  });
  return det;
}

window.__TAURI__?.event?.listen("compact-progress", (ev) => {
  const run = compactions.get(ev.payload?.chat);
  if (!run) return;
  run.label = ev.payload.label || run.label;
  if (run.chat === currentChatId) showCompacting();
});
