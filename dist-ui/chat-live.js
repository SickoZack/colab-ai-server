// More chats at work together, as many as the model in use can follow. Every answer is written in its own chat, also
// while another one is on the screen: the chats at work that are not open wait here with their messages, and the strip
// under the header shows them. Who works and who is in line is decided by the app (chat_runs.rs): `snap.chatRuns`.

/** Chats with something going on that are not on the screen, in the order they were left: id → { messages, rewound,
 *  steer, end }. `end` = "done" or "error" once the answer is over and nobody has seen it yet. */
const aside = new Map();

const messagesOf = (id = currentChatId) => (id === currentChatId ? chatHistory : aside.get(id)?.messages) || [];
/** The answer of a chat being written now, or in line for the model. */
const answering = (id = currentChatId) => messagesOf(id).some((m) => m.isStreaming && !m.stopping && !m.picture);
/** Also a message whose answer is about to be asked for (`awaits`: the memory is being made first). */
const unfinished = (id = currentChatId) => messagesOf(id).some((m) => m.isStreaming || m.awaits);
const chatInView = () => !document.hidden && $("tab-chat").classList.contains("active");
const chatTitle = (id) => window.ChatFolders?.titleOf(savedChats.find((c) => c.id === id) || { id }) || "Chat";

/** What a chat is doing: [state, words], null = nothing. */
function liveState(id) {
  if (remote.has(id)) return remoteState(id);
  const end = aside.get(id)?.end;
  if (end) return end === "error" ? ["error", "si è fermata"] : ["done", "ha finito"];
  const run = snap?.chatRuns?.find((r) => r.chat === id);
  if (run && !run.message) return ["work", "compatta la memoria"];
  if (!unfinished(id)) return null;
  const asks = messagesOf(id).some((m) => m.isStreaming && (m.toolSteps || []).some(waitsForUser));
  return asks ? ["ask", openQuestion(id) ? "ha una domanda" : "chiede permesso"] : run?.waiting ? ["wait", "in coda"] : ["work", "al lavoro"];
}

/** The chat a message belongs to, among the open one and those aside. */
function homeOf(messageId) {
  for (const id of [currentChatId, ...aside.keys()]) {
    const msg = messagesOf(id).find((m) => m.id === messageId);
    if (msg) return { id, msg, open: id === currentChatId };
  }
  return null;
}

// ---------------------------------------------------------------- from one chat to another
/** The last chats left, as they were drawn. Going back to one (to the bot and back, above all) it is put there again: made
 *  again from nothing, a long one stopped the pages while they were sliding. */
const drawnBefore = new Map(); // id → { mark, history, nodes, drawn }
/** Is it still the same? Language and day are in the words of a chat too. */
const markOf = (id, list) => [window.I18N?.lang, new Date().toDateString(), window.Bot?.isChat(id) ? Bot.mark(list) : ((c) => c && `${c.updatedAt}|${c.messages?.length}`)(savedChats.find((c) => c.id === id))].join("|");
function keepDrawn() {
  const id = currentChatId, box = $("chatMessages"), d = drawnChat;
  if (!id || remoteOpen() || !d || !chatHistory.length || d.list.length !== chatHistory.length || d.list.some((m, i) => m !== chatHistory[i]) || !(window.Bot?.isChat(id) || savedChats.some((c) => c.id === id))) return;
  if (chatHistory.some((m) => m.isStreaming || m.awaits) || chatBusy() || d.ends.some((e) => e.parentNode !== box) || box.querySelector(".edit-box, #compactLive")) return;
  drawnBefore.set(id, { mark: markOf(id, chatHistory), history: chatHistory, nodes: [...box.childNodes], drawn: d });
  if (drawnBefore.size > 3) drawnBefore.delete(drawnBefore.keys().next().value);
}
/** Before another chat takes the screen: this one, if it is at work, goes on aside. */
function leaveChat() {
  window.Talk?.close(); // the talk was of this chat
  window.Voice?.abort();
  cancelPendingStreamFrame();
  keepDraft();
  if (currentChatId && !remoteOpen() && !window.Bot?.here() && (chatBusy() || unfinished())) {
    for (const m of chatHistory) m._shown = null; // no letter by letter while nobody looks
    aside.set(currentChatId, { messages: chatHistory, rewound, steer: steerQueue });
  }
  steerQueue = [];
}

/** Puts a chat on the screen (null = a new one). */
function showChat(chat) {
  if (chat && chat.id === currentChatId) return;
  keepDrawn();
  leaveChat();
  const left = chat && aside.get(chat.id), before = chat && drawnBefore.get(chat.id), again = !left && before?.mark === (chat && markOf(chat.id, chat.messages || [])) ? before : null;
  drawnBefore.delete(chat?.id);
  aside.delete(chat?.id);
  const bots = window.Bot?.here();
  currentChatId = chat?.id || null;
  setTimeout(() => window.Team?.strip());
  AgentScreen.draw(); // each chat has its own
  $("tab-chat").classList.toggle("of-bot", !!window.Bot?.here());
  if (window.Bot && bots !== Bot.here()) Providers.refresh(); // the chat of the bot has its own model
  restoreDraft();
  chatHistory = left?.messages || again?.history || (chat?.messages || []).map((m) => ({ ...m, isStreaming: false }));
  steerQueue = left?.steer || [];
  if (chat) recountContext(); else lastRealContextTokens = 0;
  renderChat(false, again);
  setRewound(left?.messages ? left.rewound : chat?.rewound || null);
  renderSteerQueue();
  renderPinnedTodo();
  renderChatDrawer();
  renderLiveStrip();
  updateSendButton();
  updateContextMeter("");
  refreshUndoBtn();
  refreshJobs();
  staleView = null;
  followHere();
  Motion.fresh($("chatMessages"));
}

/** Stop, for the open chat only. */
function stopChat() {
  if (window.Bot?.here()) return Bot.stop();
  for (const m of chatHistory) if (m.isStreaming) m.stopping = true; // for the buttons it is over, its last words may still come
  updateSendButton();
  if (remoteOpen()) return remoteAsk("stop");
  return invoke("stop_chat_stream", { chatId: currentChatId }).catch(() => {});
}

// ---------------------------------------------------------------- the answers
/** It begins to speak, or it is over: how long the work before these words took stays with it. */
function workEnds(tl) {
  const first = tl[tl.findLastIndex((x) => x.t === "note" || x.t === "user") + 1];
  if (first?.at) first.s = Math.max(1, Math.round((Date.now() - first.at) / 1000));
}
/** A piece of an answer, whatever chat it belongs to. */
function chatDelta(d) {
  const home = homeOf(d.messageId);
  if (!home) return;
  const { msg, open } = home;
  msg.heardAt = Date.now();
  const tl = (msg.timeline ||= []);
  if (d.reasoningDelta) {
    const last = tl[tl.length - 1];
    if (last && last.t === "think") last.text += d.reasoningDelta;
    else tl.push({ t: "think", text: d.reasoningDelta, at: Date.now() });
  }
  // what it is writing for a tool is looked at while it is written, and is not a step: the step comes when the tool runs
  if (d.toolStep?.kind === "draft") { msg.draft = d.toolStep; if (open && !patchDraft(msg)) scheduleStreamingRender(d.messageId); return; }
  if (d.toolStep || d.done || d.contentDelta || d.reasoningDelta) msg.draft = null;
  if (d.toolStep && d.toolStep.kind === "user") {
    // a message the user added while the agent worked, now read by the model
    if ((msg.content || "").trim()) { tl.push({ t: "note", text: msg.content }); msg.content = ""; msg._shown = 0; } // what it was saying comes before
    tl.push({ t: "user", text: d.toolStep.label });
    const queue = open ? steerQueue : aside.get(home.id).steer;
    const qi = queue.findIndex((q) => q.text === d.toolStep.label);
    if (qi >= 0) queue.splice(qi, 1);
    if (open) renderSteerQueue();
  } else if (d.toolStep) {
    msg.heardStep = Date.now(); // the model starts to think again after this one
    if (d.toolStep.kind === "shell" && open) { clearTimeout(jobsTimer); jobsTimer = setTimeout(refreshJobs, 1500); }
    if ((d.toolStep.kind === "write" || d.toolStep.kind === "edit") && d.toolStep.done && open) refreshUndoBtn();
    if (!tl.some((x) => x.t === "step" && x.id === d.toolStep.id)) {
      // text written before the tools ran is a progress note: it stays visible, in order
      if ((msg.content || "").trim()) tl.push({ t: "note", text: msg.content });
      msg.content = "";
      tl.push({ t: "step", id: d.toolStep.id, at: Date.now() });
    }
    if (!msg.toolSteps) msg.toolSteps = [];
    const existing = msg.toolSteps.find((s) => s.id === d.toolStep.id);
    if (existing) {
      existing.label = d.toolStep.label;
      existing.done = d.toolStep.done;
      if (d.toolStep.detail != null) existing.detail = d.toolStep.detail;
    } else {
      msg.toolSteps.push(d.toolStep);
      if (open) SoundFX.search();
    }
    if (/^goal_/.test(d.toolStep.id) && d.toolStep.detail === "reached") {
      localStorage.removeItem(`goal:${home.id}`);
      if (open) renderGoalBar();
      notify("Obiettivo raggiunto", "ok", 4000);
    }
    if (["approval", "question"].includes(d.toolStep.kind)) permissionWaiting(d.toolStep, home);
  }
  if (d.sources && d.sources.length > 0) msg.sources = d.sources;
  if (d.createdFiles && d.createdFiles.length > 0) msg.createdFiles = d.createdFiles;
  if (d.reasoningDelta) msg.reasoning += d.reasoningDelta;
  if (d.replaceContent != null) {
    if (d.keepAsNote && (msg.content || "").trim()) tl.push({ t: "note", text: msg.content });
    msg.content = d.replaceContent;
    if (open) msg._shown = Math.min(msg._shown ?? 0, msg.content.length);
  } else if (d.contentDelta) {
    if (open && msg._shown == null) msg._shown = (msg.content || "").length;
    if (!(msg.content || "").trim()) workEnds(tl);
    msg.content += d.contentDelta;
    if (open) {
      smoothText(msg);
      if (chatInView() && msg.id === chatHistory[chatHistory.length - 1]?.id) Haptic.tick(); // the answer being watched
    }
  }
  // time spent working before the answer started (shown as "Ha lavorato per X s")
  if (msg.workMs == null && msg.startedAt && (msg.content || d.done)) msg.workMs = Date.now() - msg.startedAt;
  if (d.tokensPerSec != null) msg.tps = d.tokensPerSec;
  // `totalTokens` is the last request, what fills the context; `written` the whole answer, that for an agent is made of many
  if (d.totalTokens != null) { msg.totalTokens = d.totalTokens; msg.written = (msg.before || 0) + d.totalTokens; }
  if (d.written != null) msg.written = msg.before = d.written;
  if (d.cacheUse) msg.cacheUse = d.cacheUse;
  // what the request just ended spent on thinking, written next to its thoughts
  const thoughts = d.thinkTokens ? tl.filter((x) => x.t === "think").pop() : null;
  if (thoughts) thoughts.n ??= d.thinkTokens;
  if (d.promptTokens != null) {
    msg.promptTokens = d.promptTokens;
    if (open) {
      lastRealContextTokens = d.promptTokens + (d.totalTokens || 0);
      if (!d.done) liveContextMeter(); // it follows the agent's steps, not only the end of the answer
    }
  }
  if (d.error) msg.content += (msg.content ? "\n\n" : "") + `⚠ ${d.error}`;
  if (open && (d.toolStep || d.done)) setTimeout(() => window.Team?.strip());
  if (d.done) answerOver(home, d.error);
  else if (open) scheduleStreamingRender(d.messageId);
}

function answerOver({ id, msg, open }, error) {
  if (open) cancelPendingStreamFrame();
  if (msg.stopping || error) msg.halted = true; // there is more to say: "Continua"
  msg.isStreaming = msg.stopping = false;
  if (!(msg.content || "").trim()) workEnds(msg.timeline || []);
  msg._shown = null; // the whole answer at once
  // nothing keeps spinning once the answer is over (stopped, failed or finished)
  for (const st of msg.toolSteps || []) if (!st.done && !waitsForUser(st)) st.done = true;
  if (!error && !(msg.content || "").trim() && !(msg.timeline || []).some((x) => x.t === "note")) msg.statusNote = "Fermata prima della risposta: premi Rigenera per riprovare.";
  if (Array.isArray(msg.versions)) {
    const vi = typeof msg.versionIdx === "number" ? msg.versionIdx : msg.versions.length;
    msg.versions[vi] = snapshotAssistantVersion(msg);
    msg.versionIdx = vi;
  }
  if (error) { SoundFX.error(); Access.fromMessage(error); }
  else { SoundFX.done(); if (open) window.Mascot?.happy(); }
  if (msg.routed) noteRealModel(msg).then(() => { persistChats(id); if (id === currentChatId) patchStreamingMessage(msg.id); });
  if (!open) {
    persistChats(id);
    endedAside(id, error);
    return;
  }
  persistChats();
  patchStreamingMessage(msg.id);
  updateSendButton();
  updateContextMeter();
  refreshUndoBtn();
  refreshJobs();
  if (window.Bot?.here()) return; // the app goes on by itself with what was added
  if (steerQueue.length) sendUnread(id);
  else setTimeout(() => { if (!answering()) maybeAutoCompact(); }, 1200);
}

/** What was written for the agent and it did not read in time goes as the next message of the same chat. */
async function sendUnread(id) {
  const open = id === currentChatId;
  const text = (open ? steerQueue : aside.get(id).steer).splice(0).map((q) => q.text).join("\n\n");
  messagesOf(id).push({ id: `u-${Date.now()}`, role: "user", content: text, images: [], files: [], reasoning: "", isStreaming: false, awaits: true });
  if (open) {
    renderSteerQueue();
    await maybeAutoCompact();
  }
  await triggerAssistantTurn(id);
}

/** A chat that is not on the screen has finished: the strip says so until it is opened. */
function endedAside(id, error) {
  const c = aside.get(id);
  if (!c) return;
  if (c.steer.length) { sendUnread(id); return; }
  c.end = error ? "error" : "done";
  renderLiveStrip();
  renderChatDrawer();
  if (!chatInView()) notify(error ? `La chat «${chatTitle(id)}» si è fermata.` : `La chat «${chatTitle(id)}» ha finito.`, error ? "warn" : "ok", 6000, () => goToChat(id));
}

/** From a notice or from the strip. */
function goToChat(id) {
  const chat = savedChats.find((c) => c.id === id);
  if (!chat) { aside.delete(id); renderLiveStrip(); return; }
  switchToTab("chat");
  closeChatDrawer();
  showChat(chat);
}

// ---------------------------------------------------------------- the strip
/** Only when there is another chat to look at: the open one tells its own story. */
function renderLiveStrip() {
  const box = $("liveStrip");
  if (!box) return;
  const tiles = [...new Set([...aside.keys(), ...[...remote.keys()].filter((id) => id !== currentChatId)])].map((id) => [id, liveState(id)]).filter(([, s]) => s);
  const html = tiles.map(([id, [state, words]]) =>
    `<div class="lc-tile" data-chat="${escapeHtml(id)}" data-state="${state}"><button type="button" class="lc-open"><i class="lc-mark" aria-hidden="true"></i><span class="lc-text"><b data-no-i18n>${escapeHtml(chatTitle(id))}</b><small>${words}</small></span></button>` +
    (state === "done" || state === "error" ? `<button type="button" class="lc-x" aria-label="Togli" title="Togli">✕</button>` : "") + `</div>`).join("");
  if (box.dataset.html === html) return;
  const at = box.scrollLeft;
  box.innerHTML = box.dataset.html = html;
  box.hidden = !tiles.length;
  box.scrollLeft = at;
  box.querySelector('[data-state="ask"]')?.scrollIntoView({ block: "nearest", inline: "nearest" }); // it waits for the user
}
document.addEventListener("click", (e) => {
  const tile = e.target.closest?.(".lc-tile");
  if (!tile) return;
  SoundFX.click();
  if (e.target.closest(".lc-x")) { aside.delete(tile.dataset.chat); renderLiveStrip(); renderChatDrawer(); }
  else goToChat(tile.dataset.chat);
});

/** With a new state of the app: who is in line, who has started. */
let runsShown = "";
function chatRunsChanged(s) {
  const now = JSON.stringify([s.chatRuns, s.chatPlaces]);
  if (now === runsShown) return;
  runsShown = now;
  renderLiveStrip();
  renderChatDrawer();
}

// ---------------------------------------------------------------- catching up
/** What the app has written of an answer, after a time without its events (phone asleep, page loaded again). */
function catchUp(cs) {
  let home = homeOf(cs.messageId);
  if (!home) {
    // the page was loaded again while it was being written
    const chat = savedChats.find((c) => (c.messages || []).some((m) => m.id === cs.messageId));
    if (!chat || (cs.done && chat.messages.find((m) => m.id === cs.messageId).content)) return;
    if (!currentChatId && !chatHistory.length) showChat(chat);
    else aside.set(chat.id, { messages: chat.messages.map((m) => ({ ...m, isStreaming: false })), rewound: chat.rewound || null, steer: [] });
    home = homeOf(cs.messageId);
    if (!home) return;
  }
  const { id, msg, open } = home;
  // what the agent wrote before using a tool is already a note of its work: it is not the answer too
  const noted = !cs.done && cs.content && (msg.timeline || []).findLast((x) => x.t === "note")?.text === cs.content;
  const said = noted ? "" : cs.content || "";
  const errTxt = cs.error ? `${said ? "\n\n" : ""}⚠ ${cs.error}` : "";
  const fresh = said + errTxt;
  const wasStreaming = !!msg.isStreaming;
  const changed = msg.content !== fresh
    || wasStreaming !== !cs.done
    || (msg.reasoning || "") !== (cs.reasoning || "")
    || JSON.stringify(msg.toolSteps || []) !== JSON.stringify(cs.toolSteps || [])
    || JSON.stringify(msg.draft || null) !== JSON.stringify(cs.draft || null);
  // an answer already closed here may have been changed since (another version, an edit)
  if (!changed || (cs.done && !wasStreaming && msg.content)) return;
  msg.content = fresh;
  msg.reasoning = cs.reasoning || "";
  msg.toolSteps = cs.toolSteps || [];
  msg.draft = cs.draft || null;
  if (cs.sources?.length) msg.sources = cs.sources;
  if (cs.createdFiles?.length) msg.createdFiles = cs.createdFiles;
  if (cs.tokensPerSec != null) msg.tps = cs.tokensPerSec;
  if (cs.totalTokens != null) msg.totalTokens = cs.totalTokens;
  if (cs.written != null) { msg.written = cs.written; msg.before = cs.before || 0; }
  if (cs.cacheUse) msg.cacheUse = cs.cacheUse;
  if (cs.promptTokens != null) msg.promptTokens = cs.promptTokens;
  msg.isStreaming = !cs.done;
  msg.heardAt = Date.now();
  if (open && cs.promptTokens != null) {
    lastRealContextTokens = cs.promptTokens + (cs.totalTokens || 0);
    liveContextMeter();
  }
  // it ended while nobody listened: closed like any other (its version, the messages not read yet, "Annulla"…)
  if (cs.done) { answerOver(home, cs.error); return; }
  if (!open) { renderLiveStrip(); return; }
  if (msg._shown != null) msg._shown = Math.min(msg._shown, msg.content.length); // only its own message is updated
  patchStreamingMessage(msg.id);
  updateSendButton();
}

/** Every answer at once; one the app knows nothing about any more is over. */
async function catchUpAll() {
  const states = await invoke("get_chat_states");
  if (!Array.isArray(states)) return;
  for (const cs of states) catchUp(cs);
  for (const id of [currentChatId, ...aside.keys()]) {
    for (const m of messagesOf(id)) {
      if (!m.isStreaming || m.picture || m.remote || states.some((s) => s.messageId === m.id) || Date.now() - (m.startedAt || 0) < 20000) continue; // it may still be waiting for the end of the previous one
      answerOver({ id, msg: m, open: id === currentChatId });
    }
  }
}

// Safety net: a message still marked as streaming must never stay stuck if its final event was lost.
// Only when nothing arrived for a while: while the answer flows, a full check would redraw the chat.
setInterval(() => {
  const quiet = (m) => m.isStreaming && !m.picture && !m.remote && Date.now() - (m.heardAt || m.startedAt || 0) > 8000;
  if (!document.hidden && [currentChatId, ...aside.keys()].some((id) => messagesOf(id).some(quiet))) resyncAfterResume();
}, 4000);
