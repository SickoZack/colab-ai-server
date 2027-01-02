// The chats at work on another device of the user, followed live from here: what the answer says, its steps, its questions.
// Stop, a yes and the messages written here go back there (live.rs). Nothing of them is saved here: when the answer is
// over the chat arrives whole, like every other one, with the synchronisation.

/** chat id → { device, os, chat (its last question), state (the answer so far), waiting, seen } */
const remote = new Map();
let staleView = null; // a chat still shown as it was followed: the whole one is on its way

/** The name of the device where a chat is at work: the model of the phone, the name of the computer. */
const remoteName = (r) => window.ChatFolders?.nameOf?.(r.device) || (r.os === "android" ? "telefono" : "PC");
/** The chat on the screen is at work on another device. */
const remoteOpen = () => remote.get(currentChatId) || null;

/** A command for the chat on the screen, sent to where it is at work. */
function remoteAsk(kind, more = {}) {
  const r = remoteOpen();
  if (!r) return Promise.resolve();
  lookSoon(700);
  return invoke("live_ask", { device: r.device, order: { chat: currentChatId, kind, ...more } })
    .catch((e) => notify(errText(e), "warn"));
}
/** The answer to a permission or to a question of the agent, here or there. */
function answerStep(id, { allow, text }) {
  if (window.Bot?.here() && text == null) return Bot.answerStep(id, !!allow);
  if (remoteOpen()) return remoteAsk(text == null ? "allow" : "reply", { id, yes: !!allow, text: text ?? "" });
  return (text == null ? invoke("tool_approval_answer", { id, allow: !!allow }) : invoke("agent_question_answer", { id, text })).catch(() => {});
}

/** What a chat is doing elsewhere, for the strip and the list: [state, words]. */
function remoteState(id) {
  const r = remote.get(id);
  if (!r) return null;
  const on = remoteName(r), open = (r.state.toolSteps || []).filter(waitsForUser);
  if (open.length) return ["ask", open.some((s) => s.kind === "question") ? `ha una domanda, su ${on}` : `chiede permesso, su ${on}`];
  return r.waiting ? ["wait", `in coda su ${on}`] : ["work", `al lavoro su ${on}`];
}

/** The answer of the other device in the chat on the screen. */
function followHere() {
  window.ChatFolders?.homeBar();
  const r = remoteOpen();
  if (!r) return window.ChatStatus?.sync();
  window.ChatStatus?.sync();
  const missing = r.chat.messages.filter((m) => !chatHistory.some((h) => h.id === m.id));
  let msg = chatHistory.find((m) => m.id === r.state.messageId);
  if (missing.length || !msg) {
    for (const m of missing) chatHistory.push({ ...m });
    if (!msg) {
      msg = { id: r.state.messageId, role: "assistant", content: "", reasoning: "", images: [], files: [], sources: [], toolSteps: [], isStreaming: true, remote: true, startedAt: Date.now() };
      chatHistory.push(msg);
    }
    renderChat(true);
  }
  msg.remote = true;
  msg.isStreaming = true;
  // thoughts, notes and steps in the order they came; an older version of the app over there only tells the steps
  msg.timeline = r.state.timeline || (r.state.toolSteps || []).map((s) => ({ t: "step", id: s.id }));
  const had = (msg.content || "").length;
  catchUp({ ...r.state, done: false });
  window.Team?.strip();
  // what has come since the last look flows like an answer written here
  if (had && msg.content.length > had && msg._shown == null) { msg._shown = had; smoothText(msg); }
  updateSendButton();
}

/** Over, or not heard any more: the whole chat comes with the synchronisation. */
function remoteOver(id) {
  remote.delete(id);
  if (id === currentChatId) {
    for (const m of chatHistory) if (m.remote) { m.isStreaming = m.stopping = false; m._shown = null; for (const s of m.toolSteps || []) s.done = true; }
    staleView = id;
    cancelPendingStreamFrame();
    renderChat(true);
    updateSendButton();
  }
  window.ChatStatus?.sync();
  window.ChatFolders?.homeBar();
  scheduleSync(300);
}

function remoteNews(list) {
  const now = new Set();
  let moved = false;
  for (const d of list) {
    window.Bot?.remote(d);
    for (const c of d.chats || []) {
      const id = c.chat?.id;
      if (window.Bot?.isChat(id)) continue; // its chat is shown by bot.js
      if (!id || !c.state || remote.get(id)?.device !== d.device && (unfinished(id) || snap?.chatRuns?.some((r) => r.chat === id))) continue; // it is at work here
      const was = remote.get(id), over = c.state.done;
      if (handed.delete(id) && over) scheduleSync(300); // it has taken it, and it may have finished already
      if (over && !was) continue; // ended before anybody looked: it comes with the others
      now.add(id);
      const next = { told: was?.told, device: d.device, os: d.os, chat: c.chat, state: c.state, waiting: c.waiting };
      moved ||= !was || JSON.stringify(remoteState(id)) !== JSON.stringify((remote.set(id, next), remoteState(id)));
      remote.set(id, next);
      // a chat born there: it can be opened from here at once
      if (!savedChats.some((x) => x.id === id)) savedChats.unshift({ id, title: c.chat.title || "Chat", updatedAt: c.chat.updatedAt || 0, messages: [], remoteOnly: true });
      if (id === currentChatId) followHere();
      if (over) { now.delete(id); }
    }
  }
  for (const id of [...remote.keys()]) if (!now.has(id)) { remoteOver(id); moved = true; }
  if (moved) { renderLiveStrip(); renderChatDrawer(); }
}

// ---------------------------------------------------------------- a chat that works on another device
/** chat id ("" = the new one) → the device chosen for it. Nothing = where the chat is from; a new one is of this device. */
const workOn = new Map();
/** chat id → { device, file (the request, until it is taken), at, agent, web }: given to another device, no sign from there yet. */
const handed = new Map();
const SILENT = 25000; // the other device has not answered: it is said
/** The device where the chat on the screen works, when it is not this one. */
function workPlace() {
  if (window.Bot?.here() || !window.ChatFolders?.deviceById || !syncEnabled || !snap?.isSignedIn) return null;
  const said = workOn.get(currentChatId || ""), id = said || (currentChatId && ChatFolders.homeIdOf(currentChatId));
  // one that is not used any more, or has no window, cannot go on with its chats: they go on here
  return ChatFolders.workers().find((d) => d.id === id && !d.me) || null;
}
/** What is done again or changed is done where the chat works, and from here it cannot: it has to be brought here first. */
function elsewhere() {
  if (!workPlace() && !handed.has(currentChatId)) return false;
  notify("Questa chat lavora su un altro dispositivo: per rifarla o cambiarla premi prima «Lavora qui»", "info", 4500);
  return true;
}
function chooseWork(id) {
  workOn.set(currentChatId || "", id);
  updateSendButton();
  ChatFolders.homeBar();
  ChatStatus.sync();
}
/** The message of the user goes there, with its chat: that device answers with its own files. */
async function sendAway(d, text) {
  if (!text) return;
  if (pendingAttachments.length) return notify("Gli allegati sono su questo dispositivo: toglili, o fai lavorare la chat qui", "warn", 5000);
  if (!syncEnabled || !snap?.isSignedIn) return notify("Per lavorare su un altro dispositivo servono l'accesso con Google e la sincronizzazione delle chat", "warn", 6000);
  handedLook(); // its answer may have just come
  if (handed.has(currentChatId)) return notify("Aspetto ancora una risposta dall'altro dispositivo", "info", 3500);
  const prev = chatHistory.at(-1)?.id || "", id = `u-${Date.now()}`, fresh = !currentChatId;
  $("chatInput").value = "";
  SoundFX.send();
  chatHistory.push(adoptRewound({ id, role: "user", content: text, images: [], files: [], reasoning: "", isStreaming: false }));
  await persistChats();
  const chat = currentChatId, how = { agent: agentModeEnabled, web: webSearchEnabled || deepResearchEnabled };
  workOn.set(chat, d.id);
  if (fresh) workOn.delete("");
  handed.set(chat, { device: d.id, file: "", at: Date.now(), order: { chat, kind: "start", id, text, prev, ...how } });
  renderChat();
  updateSendButton();
  handedLook();
  scheduleSync(50); // the other one needs what was said before
  await hand(chat);
}
/** The request goes to the other device. */
async function hand(chat) {
  const h = handed.get(chat);
  try {
    const file = await invoke("live_start", { device: h.device, order: h.order });
    h.file = file;
    h.at = h.sent = Date.now();
  } catch (e) { notify(errText(e), "warn"); h.at = 0; }
  handedLook();
}
/** It did not answer, and now it may: the same request goes there once more, never twice at the same time. */
async function askAgain() {
  const id = currentChatId, h = handed.get(id);
  if (!h || h.busy) return;
  h.busy = true;
  h.at = Date.now(); // the tab says at once that it is on its way
  ChatFolders.homeBar();
  await syncChatsNow();
  await lookAround();
  // it has answered, or is at work, since the last look: nothing to ask
  if (handed.get(id) !== h) return;
  const back = h.file ? await invoke("live_take_back", { file: h.file }).catch(() => null) : true;
  h.busy = false;
  if (back == null) { h.at = 0; notify("Google Drive non risponde: riprova tra poco", "warn", 4000); return ChatFolders.homeBar(); }
  // taken a moment ago: its answer is coming. A request too old is thrown away by who finds it: that one goes again
  if (!back && Date.now() - h.sent < 600000) return handedLook();
  h.file = "";
  await hand(id);
}
/** Is there a sign? Seen at work there, or its answer has come. */
function handedLook() {
  for (const [id] of handed) {
    if (remote.has(id) || (id === currentChatId ? chatHistory : savedChats.find((c) => c.id === id)?.messages || []).at(-1)?.role === "assistant" || !savedChats.some((c) => c.id === id)) handed.delete(id);
  }
  window.ChatFolders?.homeBar();
  clearTimeout(handedLook.t);
  if (handed.size) { handedLook.t = setTimeout(handedLook, 1000); if (!lookTimer || handedLook.n++ % 2 === 0) lookSoon(600); }
}
handedLook.n = 0;
/** The other device does not answer: the same message is done here, if nobody has taken it meanwhile. */
async function workHere() {
  const id = currentChatId, h = handed.get(id);
  workOn.set(id || "", ChatFolders.me());
  updateSendButton();
  if (!h) { ChatFolders.homeBar(); ChatStatus.sync(); return; }
  if (h.file) {
    const back = await invoke("live_take_back", { file: h.file }).catch(() => null);
    if (back == null) return notify("Google Drive non risponde: riprova tra poco", "warn", 4000);
    if (!back) { h.file = ""; h.at = Date.now(); workOn.set(id, h.device); notify("L'altro dispositivo ha appena preso il lavoro: aspetto la sua risposta", "info", 5000); return ChatFolders.homeBar(); }
  }
  handed.delete(id);
  ChatFolders.homeBar();
  ChatStatus.sync();
  if (chatHistory.at(-1)?.role === "user") triggerAssistantTurn(id);
}
/** Another device of the user has given a chat to this one. */
async function startHere(o) {
  const ready = () => { const c = savedChats.find((x) => x.id === o.chat), l = c?.messages || []; return l.some((m) => m.id === o.id) || (o.prev ? l.at(-1)?.id === o.prev : !l.length); };
  for (let i = 0; i < 8 && !ready(); i++) { await syncChatsNow(); if (!ready()) await new Promise((r) => setTimeout(r, 1500)); }
  if (!ready() || unfinished(o.chat) || snap?.chatRuns?.some((r) => r.chat === o.chat)) return notify("Un altro dispositivo mi ha mandato una chat, ma non mi è arrivata tutta", "warn", 6000);
  const c = savedChats.find((x) => x.id === o.chat), at = (c?.messages || []).findIndex((m) => m.id === o.id);
  if (at >= 0 && c.messages[at + 1]) return; // asked twice, and answered already
  const msg = { id: o.id, role: "user", content: o.text, images: [], files: [], reasoning: "", isStreaming: false };
  workOn.delete(o.chat);
  if (o.chat === currentChatId) { if (!chatHistory.some((m) => m.id === o.id)) chatHistory.push(msg); renderChat(); }
  else {
    const before = (c?.messages || []).map((m) => ({ ...m, isStreaming: false }));
    aside.set(o.chat, { messages: before.some((m) => m.id === o.id) ? before : [...before, msg], rewound: c?.rewound || null, steer: [] });
  }
  notify("Un altro dispositivo mi ha mandato un lavoro: comincio", "ok", 5000, () => goToChat(o.chat));
  triggerAssistantTurn(o.chat, { agentMode: !!o.agent, webSearch: !!o.web, deepResearch: false });
}

// ---------------------------------------------------------------- looking around
let lookTimer = null;
function lookSoon(ms) { clearTimeout(lookTimer); lookTimer = setTimeout(lookAround, ms); }
async function lookAround() {
  clearTimeout(lookTimer);
  if (!document.hidden && syncEnabled && !syncBusy && snap?.isSignedIn) {
    try {
      const { stamp, live, botOn } = await invoke("sync_look");
      window.Bot?.homeIs(botOn);
      if (stamp && stamp !== lastStamp) syncChatsNow();
      remoteNews(live || []);
    } catch (_) {}
  }
  // reading it, one wants it now: the other device is told, and writes more often
  const r = document.hidden ? null : remoteOpen();
  if (r && Date.now() - (r.told || 0) > 15000) {
    remote.set(currentChatId, { ...r, told: Date.now() });
    invoke("live_ask", { device: r.device, order: { chat: currentChatId, kind: "watch" } }).catch(() => {});
  }
  lookSoon(r ? 900 : handed.size ? 1500 : remote.size || window.Bot?.waiting() ? 2200 : 8000);
}
/** From a notification: the chat opens as soon as it is known here. */
async function openAfar(id) {
  lookSoon(0);
  for (let i = 0; i < 60 && !savedChats.some((c) => c.id === id); i++) await new Promise((r) => setTimeout(r, 500));
  goToChat(id);
}

function wireRemote() {
  invoke("live_share", { on: syncEnabled }).catch(() => {});
  listen("live-start", ({ payload }) => startHere(payload));
  // written on another device for a chat at work here
  listen("live-say", ({ payload: { chat, text, late } }) => {
    if (chat !== currentChatId && !aside.has(chat)) {
      const c = savedChats.find((x) => x.id === chat);
      if (!c || !late) return;
      aside.set(chat, { messages: c.messages.map((m) => ({ ...m, isStreaming: false })), rewound: c.rewound || null, steer: [] });
    }
    (chat === currentChatId ? steerQueue : aside.get(chat).steer).push({ text });
    if (chat === currentChatId) renderSteerQueue();
    if (late && !unfinished(chat)) sendUnread(chat);
  });
  document.addEventListener("visibilitychange", () => { if (!document.hidden) lookSoon(300); else if (remote.size) window.AndroidPowerBridge?.followChats?.(); });
  lookSoon(4000);
}
