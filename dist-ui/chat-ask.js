// A question of the agent (`ask_user`): a card in the chat with the answers to tap, or a line to write. Until it is
// answered the message box answers it too.
const askOf = (st) => { const [id, ...rest] = String(st.detail || "").split("\u0001"); let options = []; try { options = JSON.parse(rest.join("\u0001")) || []; } catch (_) {} return { id, options }; };
/** The agent of this chat waits for the user: a permission, or an answer. */
const waitsForUser = (st) => (st.kind === "approval" || st.kind === "question") && !st.done;
const openQuestion = (id = currentChatId) => messagesOf(id).filter((m) => m.isStreaming).flatMap((m) => m.toolSteps || []).findLast((s) => s.kind === "question" && !s.done);
/** The permission the chat on the screen waits for. */
const openPermission = (l = chatHistory) => l.filter((m) => m.isStreaming).flatMap((m) => m.toolSteps || []).findLast((s) => s.kind === "approval" && !s.done && String(s.detail || "").includes("\u0001"));
/** "Ok" written instead of pressing the button: a yes is only the button, and the words stay in the box. */
function onlyYes(text) {
  if (!openPermission() || !/^(s[iì]|ok(ay)?|va bene|certo|vai|consenti|procedi|yes|sure|allow|go|vale|claro|adelante|да|ок|хорошо|好的?|可以|是|はい|いいよ)[\s.!。！]*$/iu.test(text)) return false;
  notify("Per dire di sì premi «Consenti» nella richiesta", "info", 4000);
  return true;
}
/** Something else was written instead of a yes: it is a no, and the agent goes on from those words. Without this it would wait for ever. */
function wordsInstead(step) {
  if (!step) return;
  notify("Richiesta rifiutata: l'agente legge il tuo messaggio", "info", 3500);
  return answerStep(String(step.detail).split("\u0001")[0], { allow: false });
}

function answerQuestion(id, text) {
  SoundFX.send();
  return answerStep(id, { text });
}

function askCard(st) {
  const { id, options } = askOf(st);
  const card = document.createElement("div");
  card.className = "perm-card ask-card";
  card.dataset.askId = id;
  card.innerHTML = `<div class="perm-head"><svg class="ic" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS.question}</svg><span data-no-i18n>${escapeHtml(st.label)}</span></div>` +
    `<div class="ask-options">${options.map((o) => `<button type="button" class="ask-option" data-no-i18n>${escapeHtml(o)}</button>`).join("")}</div>` +
    `<form class="ask-own"><input type="text" placeholder="${options.length ? "Oppure scrivi tu…" : "Scrivi la risposta…"}" aria-label="La tua risposta" enterkeyhint="send"/><button type="submit" class="btn-chip accent">Rispondi</button></form>` +
    `<button type="button" class="ask-skip">Decidi tu</button>`;
  return card;
}

/** Answered: question and answer stay readable in the steps. */
function askRow(st) {
  const row = document.createElement("div");
  row.className = "tool-step ask-done done";
  row.innerHTML = `<svg class="ic" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${TOOL_ICONS.question}</svg><span data-no-i18n>${escapeHtml(st.label)}</span><b>${escapeHtml(st.detail || "")}</b>`;
  return row;
}
// answered from the Android notification
window.onQuestionAnswer = (id, text) => { answerQuestion(id, String(text || "").trim()); };
