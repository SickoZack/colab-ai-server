// An answer that is being written flows: letters at (nearly) every frame, no jumps, and at any moment what is on the screen is
// what a whole drawing of the same text would show, also with lists, bold words, code and links.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(50); } return false; };
  const shown = (id) => document.querySelector(`#chatMessages > [data-msg-id="${id}"] > .md-body`)?.textContent || "";
  /** Each frame for `ms`: how many letters have come. */
  const watch = (id, ms) => new Promise((done) => { const n = [], t0 = performance.now(); let was = shown(id).length, last = t0, gap = 0, at = t0; const f = (now) => { const l = shown(id).length; n.push(l - was); if (l !== was) { gap = Math.max(gap, now - at); at = now; } was = l; if (now - t0 < ms) requestAnimationFrame(f); else done({ frames: n.length, moved: n.filter((x) => x > 0).length, most: Math.max(...n), back: n.filter((x) => x < 0).length, gap: Math.round(gap), hz: Math.round(n.length / (now - t0) * 1000) }); }; requestAnimationFrame(f); });
  try {
    I18N.setLang("it"); localStorage.setItem("smoothText", "1"); switchToTab("chat"); setPerm("full"); await till(() => snap?.activeUrl); await wait(1500);
    for (const b of ["btnAgentMode", "btnWebSearch"]) if ($(b).getAttribute("aria-pressed") === "true") $(b).click();
    startNewChat(); $("chatInput").value = "slow 220 river"; await sendChat(); const id = () => chatHistory.at(-1)?.id;
    await till(() => shown(id()).length > 60); const w = await watch(id(), 5000);
    ok("the letters come one after the other", w.back === 0 && (/Windows/.test(navigator.userAgent) ? w.moved > w.frames * 0.2 && w.gap < 500 : w.moved > w.frames * 0.45 && w.most <= 14 && w.gap < 130), w); // the Windows of the tests has no graphics card
    out.push(`ok (a ${w.hz} Hz: ${w.moved} fotogrammi su ${w.frames} portano lettere, al massimo ${w.most} insieme, pausa più lunga ${w.gap} ms)`);
    await till(() => !unfinished(currentChatId), 20000); ok("at the end it is all there", /river219 end\.?/.test(shown(id())), shown(id()).slice(-60));

    // a text with all that Markdown has, given in uneven pieces like a model does
    const text = "Ecco come **funziona davvero**, passo per passo: leggo il file, poi scrivo.\n\n## I passi\n\n1. Apri la cartella e guarda *che cosa* contiene.\n2. Usa `npm install` e aspetta la fine.\n   - prima questo\n   - poi quello, con [una guida](https://example.com/a)\n\n| Nome | Costo |\n|---|--:|\n| Casa | 12,50 |\n| Auto | 3 |\n\n```js\nconst a = 1; // un commento lungo abbastanza\nconsole.log(a);\n```\n\nÈ tutto: città, perché, 😀 emoji e così via. Alla fine resta una frase lunga senza segni che deve scorrere bene fino in fondo";
    startNewChat(); $("chatInput").value = `rich ${JSON.stringify(text)}`; await sendChat();
    const m = chatHistory.at(-1);
    const whole = (t) => { const d = document.createElement("div"); renderMarkdownInto(d, t); return d.textContent.replace(/\s+/g, " ").trim(); };
    const plain = (t) => t.replace(/\s+/g, " ").trim(), wrong = []; let looked = 0;
    await till(() => { const t = shownContent(m), on = plain(shown(m.id)); if (t.length > 20) { looked++; if (Math.abs(whole(t).length - on.length) > 24) wrong.push([whole(t).slice(-40), on.slice(-40)]); } return !m.isStreaming; }, 30000);
    ok("with signs of every kind the screen keeps up with the text", !wrong.length && looked > 40, [wrong.slice(0, 3), looked]);
    await wait(500); ok("and at the end it is the same as drawn whole", plain(shown(m.id)) === whole(text), [plain(shown(m.id)).slice(-80), whole(text).slice(-80)]);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
