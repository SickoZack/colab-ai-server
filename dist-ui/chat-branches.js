// Going back in a conversation without losing anything: edited messages keep the old conversation as a branch
// (‹ 1/2 ›), "Riavvolgi" returns to any message (and puts the files back as they were), "Rispondi subito" ends
// the thinking, and the commands left running are shown above the message box.
const BRANCH_MAX = 5;

// ---------------------------------------------------------------- what is saved of a message
function slimMessage(m, depth = 0) {
  const s = {
    id: m.id,
    role: m.role,
    content: m.content,
    reasoning: m.reasoning || "",
    toolSteps: m.toolSteps || [],
    timeline: m.timeline || [],
    sources: m.sources || [],
    createdFiles: m.createdFiles || [],
    tps: m.tps ?? null,
    totalTokens: m.totalTokens ?? null,
    written: m.written ?? null,
    workMs: m.workMs ?? null,
    cacheUse: m.cacheUse || undefined,
    cacheTokens: m.cacheTokens ?? undefined,
    promptTokens: m.promptTokens ?? undefined,
    model: m.model || undefined,
    beforeTokens: m.beforeTokens ?? undefined,
    afterTokens: m.afterTokens ?? undefined,
    auto: m.auto || undefined,
    short: m.short || undefined,
    until: m.until || undefined,
    statusNote: m.statusNote || "",
    versions: Array.isArray(m.versions) && m.versions.length > 1 ? m.versions.slice(-8) : undefined,
    versionIdx: typeof m.versionIdx === "number" ? m.versionIdx : undefined,
    // Strip heavy base64 images when saving history JSON so disk store stays light & fast
    images: [],
    // Keep attached document text (not base64 images) so follow-up questions still see it
    files: (m.files || []).map((f) => ({ name: f.name, localPath: f.localPath || "", textContent: (f.textContent || "").slice(0, 60000) })),
    isStreaming: false,
  };
  if (Array.isArray(m.branches) && m.branches.length > 1 && depth < 3) {
    s.branches = m.branches.map((b) => (b ? b.map((x) => slimMessage(x, depth + 1)) : null));
    s.branchIdx = m.branchIdx || 0;
  }
  return s;
}

/** Every answer in these messages, also in their other branches and versions. */
function answersIn(messages) {
  const ids = new Set();
  const walk = (list) => (list || []).forEach((m) => {
    if (!m) return;
    if (m.role === "assistant") { ids.add(m.id); (m.versions || []).forEach((v) => v?.id && ids.add(v.id)); }
    (m.branches || []).forEach(walk);
  });
  walk(messages);
  return [...ids].filter(Boolean);
}
/** The answers of the open chat: what "Annulla" can take back. */
const answerIds = () => answersIn([...chatHistory, ...(rewound?.list || []).flat()]);

// ---------------------------------------------------------------- branches
// A user message with alternatives has `branches`: one list of messages (itself and what followed) for each,
// null for the one on screen (`branchIdx`).
function parkTail(tail) {
  const first = { ...tail[0] };
  const list = Array.isArray(first.branches) && first.branches.length ? [...first.branches] : [null];
  const cur = first.branchIdx || 0;
  delete first.branches; delete first.branchIdx;
  list[cur] = [first, ...tail.slice(1)];
  return { list, cur };
}
function withNewBranch(parked, msg) {
  let list = [...parked.list, null];
  while (list.length > BRANCH_MAX) list = list.slice(1); // the oldest goes
  return { ...msg, branches: list, branchIdx: list.length - 1 };
}
function showBranch(idx, k) {
  if (chatBusy()) return;
  const { list } = parkTail(chatHistory.slice(idx));
  const tail = list[k];
  if (!tail) return;
  list[k] = null;
  tail[0] = { ...tail[0], branches: list, branchIdx: k };
  chatHistory = [...chatHistory.slice(0, idx), ...tail];
  dropStaleMemory();
  SoundFX.click();
  renderChat(true);
  persistChats();
}

// Edit an earlier message: the conversation starts again from there, the old one stays as a branch
async function resendFrom(idx, text) {
  if (elsewhere()) return;
  const old = chatHistory[idx];
  const parked = parkTail(chatHistory.slice(idx));
  chatHistory = [...chatHistory.slice(0, idx), withNewBranch(parked, { ...old, content: text, id: `u-${Date.now()}`, awaits: true })];
  dropStaleMemory();
  renderChat();
  const chat = currentChatId;
  await maybeAutoCompact();
  await triggerAssistantTurn(chat); // also if another chat is on the screen now
}

// ---------------------------------------------------------------- rewind
let rewound = null; // { at, list, cur, memory }: what was after the point the chat was taken back to
function setRewound(r) { rewound = r; renderRewindBar(); }
function renderRewindBar() {
  let bar = $("rewindBar");
  if (!bar) {
    const q = $("steerQueue");
    if (!q) return;
    bar = document.createElement("div");
    bar.id = "rewindBar";
    bar.className = "goal-bar rewind-bar";
    bar.innerHTML = '<span class="steer-tag">Riavvolta</span><span class="rw-text">La parte dopo è da parte: resta anche se scrivi un altro messaggio.</span><button class="btn-mini">Rimetti</button>';
    bar.querySelector("button").addEventListener("click", undoRewind);
    q.before(bar);
  }
  bar.hidden = !(rewound && rewound.at === chatHistory.length);
}
function undoRewind() {
  if (!rewound) return;
  const { list, cur, memory } = rewound;
  const tail = list[cur];
  for (const { at, msg } of memory || []) chatHistory.splice(at, 0, msg);
  if (list.length > 1) { const l = [...list]; l[cur] = null; tail[0] = { ...tail[0], branches: l, branchIdx: cur }; }
  chatHistory = [...chatHistory, ...tail];
  rewound = null;
  recountContext();
  if ($("chatInput").value.trim() === (tail[0].content || "").trim()) $("chatInput").value = "";
  SoundFX.click();
  renderChat();
  renderRewindBar();
  persistChats();
}
// the next message written after a rewind becomes the new branch
function adoptRewound(msg) {
  if (!rewound || rewound.at !== chatHistory.length) return msg;
  const r = rewound;
  setRewound(null);
  return withNewBranch(r, msg);
}
// ---------------------------------------------------------------- what the agent did after a message
/** The files its answers have changed from this message on: { ids, good: how many can come back, words }. */
async function doneSince(idx) {
  const ids = answersIn(chatHistory.slice(idx));
  let files = [];
  try { files = (ids.length && (await invoke("rewind_preview", { messageIds: ids }))) || []; } catch (_) {}
  const what = { restore: "torna com'era", remove: "viene tolto (l'ha creato l'agente)", lost: "non si può ripristinare" };
  const lines = files.slice(0, 8).map((f) => `${f.name}: ${what[f.what] || f.what}${f.touched ? ", ma è stato cambiato anche dopo" : ""}`);
  if (files.length > 8) lines.push(`… e altri ${files.length - 8}`);
  return { ids, any: files.length > 0, good: files.filter((f) => f.what !== "lost").length, words: lines.join("\n") };
}
const backNote = (n) => (n === 1 ? "Rimette a posto 1 file" : `Rimette a posto ${n} file`);
/** Everything these answers did goes back: the files as they were, the servers they left running stopped. */
async function undoWork(ids) {
  try {
    const mine = ((await invoke("shell_jobs")) || []).filter((j) => ids.includes(j.answer));
    await Promise.all(mine.map((j) => invoke("shell_job_stop", { id: j.id })));
    const r = await invoke("rewind_files", { chatId: currentChatId || "", messageIds: ids });
    if (r?.problems?.length) notify(`File non ripristinati: ${r.problems.join(" · ")}`, "warn", 9000);
    if (r?.restored) notify(r.restored === 1 ? "1 file rimesso com'era." : `${r.restored} file rimessi com'erano.`, "ok", 3500);
    refreshUndoBtn();
    refreshJobs();
    return true;
  } catch (e) { notify(errText(e)); return false; }
}
/** Before the answers from this message on are done again: do the files they had changed go back? False = he thought better of it. */
async function filesBefore(idx) {
  const done = await doneSince(idx);
  if (!done.good) return true;
  const c = await askChoice("E i file cambiati da qui in poi?", done.words, [{ label: "Rimettili com'erano", note: "L'agente riparte dai file di allora" }, { label: "Lasciali così", note: "Riparte dai file di adesso" }]);
  return c === 1 || (c === 0 && undoWork(done.ids));
}

async function rewindTo(idx) {
  if (chatBusy() || elsewhere()) return;
  const msg = chatHistory[idx], done = await doneSince(idx);
  const opts = [];
  if (done.good) opts.push({ id: "both", label: "Chat e file", note: backNote(done.good) });
  opts.push({ id: "chat", label: "Solo la chat", note: "I file restano come sono adesso" });
  if (done.good) opts.push({ id: "files", label: "Solo i file", note: "La conversazione resta com'è" });
  const c = await askChoice("Riavvolgi a prima di questo messaggio", done.any ? done.words : "Dopo questo messaggio non risultano file cambiati dall'agente su questo dispositivo.", opts);
  if (c < 0) return;
  const pick = opts[c].id;
  if (pick !== "chat" && !(await undoWork(done.ids))) return;
  if (pick === "files") return;
  const parked = parkTail(chatHistory.slice(idx));
  chatHistory = chatHistory.slice(0, idx);
  const memory = dropStaleMemory();
  setRewound({ at: chatHistory.length, memory, ...parked });
  const input = $("chatInput");
  if (!input.value.trim()) { input.value = msg.content || ""; input.dispatchEvent(new Event("input")); }
  SoundFX.click();
  renderChat();
  persistChats();
  input.focus();
}

// ---------------------------------------------------------------- deleting
const UNDO_MS = 8000;
/** A message goes with everything below it. If the agent had changed files one says whether they go back too; for a moment the
 *  messages can be put back, then what the app kept of those answers leaves the disk as well. */
async function deleteFrom(idx) {
  if (chatBusy()) return;
  const chat = currentChatId, first = chatHistory[idx], more = chatHistory.slice(idx + 1).filter((m) => m.role !== "compacted").length;
  const title = !more ? "Eliminare questo messaggio?" : more === 1 ? "Eliminare questo messaggio e quello dopo?" : `Eliminare questo messaggio e i ${more} dopo?`;
  const done = await doneSince(idx), others = (first.branches || []).filter(Boolean).length;
  const note = others ? "Al suo posto torna l'altra versione di questo messaggio." : "";
  let files = false;
  if (done.good) {
    const c = await askChoice(title, [done.words, note].filter(Boolean).join("\n"), [{ label: "Messaggi e file", note: backNote(done.good) }, { label: "Solo i messaggi", note: "I file restano come sono adesso" }]);
    if (c < 0) return;
    files = c === 0;
  } else if (!(await askConfirm([title, note].filter(Boolean).join("\n"), "Elimina"))) return;
  if (currentChatId !== chat || chatHistory[idx] !== first || chatBusy()) return; // something else happened meanwhile
  if (files && !(await undoWork(done.ids))) return;
  const was = { list: chatHistory, rewound, saved: savedChats.find((c) => c.id === chat) };
  const { list, cur } = parkTail(chatHistory.slice(idx)), left = list.filter((_, k) => k !== cur), k = Math.max(0, Math.min(cur, left.length) - 1);
  chatHistory = chatHistory.slice(0, idx);
  if (left[k]) {
    const tail = left[k];
    if (left.length > 1) { left[k] = null; tail[0] = { ...tail[0], branches: left, branchIdx: k }; }
    chatHistory = [...chatHistory, ...tail];
  }
  dropStaleMemory();
  setRewound(null);
  SoundFX.click();
  const empty = !chatHistory.length;
  if (empty) ChatFolders.drop(chat); // there was nothing before it: the chat goes
  else { renderChat(true); persistChats(); }
  refreshUndoBtn();
  const gone = done.ids.filter((id) => !answerIds().includes(id));
  const forget = setTimeout(() => invoke("forget_answers", { messageIds: gone }).catch(() => {}), UNDO_MS + 500);
  notify(empty ? "Chat eliminata." : "Messaggi eliminati.", "ok", UNDO_MS, { label: "Rimetti", run: () => {
    clearTimeout(forget);
    if (empty) { ChatFolders.restore({ ...was.saved, id: chat, messages: was.list.map((m) => slimMessage(m)) }); return; }
    if (currentChatId !== chat || chatBusy()) { const c = savedChats.find((x) => x.id === chat); if (c) { c.messages = was.list.map((m) => slimMessage(m)); c.updatedAt = Date.now(); ChatFolders.save(); } return; }
    chatHistory = was.list;
    setRewound(was.rewound);
    recountContext();
    renderChat(true);
    persistChats();
    refreshUndoBtn();
  } });
}

// The row under each message of the user: branches, edit, rewind, delete
const UT_ICON = {
  edit: '<path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/>',
  rewind: '<path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6.5 7l1 13h9l1-13M10 11v5M14 11v5"/>',
  copy: '<rect x="8.5" y="8.5" width="12" height="12" rx="2.5"/><path d="M15.5 5.5v-.5a2 2 0 0 0-2-2H5.5a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h.5"/>',
  again: '<path d="M21 12a9 9 0 1 1-2.6-6.4L21 8"/><path d="M21 3v5h-5"/>',
};
/** A small button with a drawing; `word` is written next to it where there is room. */
function toolButton(icon, label, run, word = "") {
  const b = document.createElement("button");
  b.type = "button"; b.className = "ut-btn"; b.title = label; b.setAttribute("aria-label", label);
  b.innerHTML = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${UT_ICON[icon]}</svg>${word ? `<span>${word}</span>` : ""}`;
  b.addEventListener("click", () => run(b));
  return b;
}
function userTools(msg, idx, el) {
  const row = document.createElement("div");
  row.className = "user-tools";
  if (Array.isArray(msg.branches) && msg.branches.length > 1) {
    const cur = msg.branchIdx || 0, n = msg.branches.length;
    const nav = document.createElement("span");
    nav.className = "version-nav";
    const go = (t, k, label) => { const b = document.createElement("button"); b.type = "button"; b.className = "ut-btn"; b.textContent = t; b.title = label; b.setAttribute("aria-label", label); b.disabled = k < 0 || k >= n; b.addEventListener("click", () => showBranch(idx, k)); return b; };
    const lbl = document.createElement("span");
    lbl.className = "ver-lbl"; lbl.textContent = `${cur + 1}/${n}`;
    nav.append(go("‹", cur - 1, "Conversazione precedente"), lbl, go("›", cur + 1, "Conversazione successiva"));
    row.append(nav);
  }
  // its answer is not there (deleted, or never come): it can be asked for
  if (idx === chatHistory.length - 1 && !msg.awaits && !handed.has(currentChatId)) row.append(toolButton("again", "Rispondi", () => regenerateLast(), "Rispondi"));
  const edit = toolButton("edit", "Modifica e riparti da qui", () => { row.remove(); startEditMessage(idx, el); });
  edit.dataset.edit = "";
  row.append(edit, toolButton("rewind", "Riavvolgi a qui", () => rewindTo(idx)), toolButton("trash", "Elimina da qui in giù", () => deleteFrom(idx)));
  return row;
}

// ---------------------------------------------------------------- short list of the agent's steps
// For the devices that do not have the full log of the answer (steplog.rs)
function condensedSteps(m) {
  const st = (m.toolSteps || []).filter((x) => x.done && x.label && !["todo", "approval", "compact"].includes(x.kind) && !isPrefillStep(x))
    .map((x) => (x.kind === "question" ? { ...x, label: `Domanda all'utente: ${x.label} → ${x.detail}` } : x));
  if (!st.length) return undefined;
  const lines = st.map((x) => `- ${String(x.label).slice(0, 160)}`);
  return (lines.length > 40 ? [...lines.slice(0, 10), `- … altri ${lines.length - 40} passi`, ...lines.slice(-30)] : lines).join("\n");
}
// "u-1766400000000" → "2025-12-22 10:40"
function sentAt(m) {
  const t = +(String(m.id || "").match(/^u-(\d{12,})/) || [])[1];
  if (!t) return undefined;
  const d = new Date(t), p = (n) => String(n).padStart(2, "0");
  const time = `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  return m.page ? `${time} · browser: ${String(m.page).replace(/[\s[\]]+/g, "")}` : time; // only the address: what a page says of itself is not for here
}

// ---------------------------------------------------------------- "Rispondi subito"
async function answerNow(btn) {
  btn.disabled = true;
  const msg = chatHistory.find((m) => m.isStreaming);
  if (msg) { msg.answerAsked = true; setTimeout(() => { msg.answerAsked = false; }, 12000); } // the redraws keep it
  try { await (remoteOpen() ? remoteAsk("now") : invoke("answer_now", { chatId: currentChatId })); SoundFX.click(); } catch (e) { if (msg) msg.answerAsked = false; notify(errText(e), "info", 2500); }
}
document.addEventListener("click", (e) => {
  const b = e.target.closest?.('[data-action="answer-now"]');
  if (!b) return;
  e.preventDefault(); e.stopPropagation();
  answerNow(b);
}, true);

// ---------------------------------------------------------------- commands still running
let jobsTimer = null;
async function refreshJobs() {
  clearTimeout(jobsTimer);
  let list = [];
  try { list = ((await invoke("shell_jobs")) || []).filter((j) => j.chat === currentChatId); } catch (_) {}
  const q = $("steerQueue");
  let box = $("jobsBar");
  if (!box) {
    if (!list.length || !q) return;
    box = document.createElement("div");
    box.id = "jobsBar"; box.className = "steer-queue jobs-bar";
    q.before(box);
  }
  box.hidden = !list.length;
  const time = (s) => (s < 60 ? `${s} s` : `${Math.floor(s / 60)} min`);
  const known = new Map([...box.children].map((c) => [c.dataset.id, c]));
  for (const j of list) {
    let chip = known.get(String(j.id));
    known.delete(String(j.id));
    if (!chip) {
      chip = document.createElement("div");
      chip.className = "steer-chip"; chip.dataset.id = j.id;
      chip.innerHTML = '<span class="steer-tag">In corso</span><span class="steer-text mono"></span><small></small><button class="btn-mini job-try" hidden>Prova</button><button class="btn-mini job-stop">Ferma</button>';
      chip.querySelector(".steer-text").textContent = j.command;
      chip.title = j.command;
      chip.querySelector(".job-try").addEventListener("click", (e) => tryApp({ url: e.target.dataset.url }));
      chip.querySelector(".job-stop").addEventListener("click", async (e) => { e.target.disabled = true; await invoke("shell_job_stop", { id: j.id }).catch(() => {}); refreshJobs(); });
      box.append(chip);
    }
    chip.querySelector("small").textContent = time(j.seconds);
    // a server that shows a page: one press and it opens in the browser of the app
    const go = chip.querySelector(".job-try");
    go.hidden = !j.url;
    if (j.url) { go.dataset.url = j.url; go.title = j.url; }
  }
  known.forEach((c) => c.remove());
  if (list.length) jobsTimer = setTimeout(refreshJobs, 3000);
}

// ---------------------------------------------------------------- the agent is waiting for a yes / no
const askedFor = new Map(); // step of an answer → id of its question
function permissionWaiting(step, { id: chat, msg, open }) {
  const key = `${msg.id} ${step.id}`;
  if (window.Bot?.isChat(chat)) return updateSendButton(); // the app tells it by itself (bot/hands.rs)
  if (open) updateSendButton();
  else { renderLiveStrip(); renderChatDrawer(); }
  if (step.done) { window.AndroidPowerBridge?.clearPermission?.(askedFor.get(key) || ""); return; }
  const id = String(step.detail || "").split("\u0001")[0];
  if (!id || askedFor.has(key)) return;
  askedFor.set(key, id);
  if (!document.hidden && document.hasFocus()) {
    const q = step.kind === "question";
    if (!open || !chatInView()) notify(q ? `La chat «${chatTitle(chat)}» ha una domanda.` : `La chat «${chatTitle(chat)}» chiede un permesso.`, "warn", 15000, () => goToChat(chat));
    return;
  }
  if (step.kind === "question") {
    if (window.AndroidPowerBridge?.askQuestion) window.AndroidPowerBridge.askQuestion(id, step.label, JSON.stringify(askOf(step).options));
    else invoke("notify_native", { title: "Prometio ha una domanda", body: step.label }).catch(() => {});
  } else if (window.AndroidPowerBridge?.askPermission) window.AndroidPowerBridge.askPermission(id, step.label);
  else invoke("notify_native", { title: "Prometio aspetta un permesso", body: step.label }).catch(() => {});
}
// answered from the Android notification
window.onPermissionAnswer = (id, allow) => { invoke("tool_approval_answer", { id, allow: !!allow }).catch(() => {}); };
