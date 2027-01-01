// The chats at work on another device of the user, followed live from here: what the answer says, its steps, its questions.
// Stop, a yes and the messages written here go back there (live.rs). Nothing of them is saved here: when the answer is
// over the chat arrives whole, like every other one, with the synchronisation.

/** chat id → { device, os, chat (its last question), state (the answer so far), waiting, seen } */
const remote = new Map();
let staleView = null; // a chat still shown as it was followed: the whole one is on its way

/** "PC", "telefono": where the chat is at work. */
const remoteName = (os) => (os === "android" ? "telefono" : "PC");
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
  const on = remoteName(r.os), open = (r.state.toolSteps || []).filter(waitsForUser);
  if (open.length) return ["ask", open.some((s) => s.kind === "question") ? `ha una domanda, sul ${on}` : `chiede permesso, sul ${on}`];
  return r.waiting ? ["wait", `in coda sul ${on}`] : ["work", `al lavoro sul ${on}`];
}

/** The answer of the other device in the chat on the screen. */
function followHere() {
  const r = remoteOpen(), bar = $("remoteBar");
  if (bar) bar.hidden = !r;
  if (!r) return;
  if (bar) bar.querySelector("b").textContent = `Dal vivo dal ${remoteName(r.os)}`;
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
  if ($("remoteBar")) $("remoteBar").hidden = !remoteOpen();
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
  lookSoon(r ? 900 : remote.size || window.Bot?.waiting() ? 2200 : 8000);
}
/** From a notification: the chat opens as soon as it is known here. */
async function openAfar(id) {
  lookSoon(0);
  for (let i = 0; i < 60 && !savedChats.some((c) => c.id === id); i++) await new Promise((r) => setTimeout(r, 500));
  goToChat(id);
}

function wireRemote() {
  invoke("live_share", { on: syncEnabled }).catch(() => {});
  $("steerQueue")?.insertAdjacentHTML("beforebegin", `<div class="steer-queue remote-bar" id="remoteBar" role="status" hidden><i class="lc-mark" aria-hidden="true"></i><b></b><small>puoi rispondere o fermarla da qui</small></div>`);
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
