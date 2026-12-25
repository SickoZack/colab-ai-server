// The device at work (devices.sh, with live2.js on the other one).
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 40000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const ask = async (text) => { startNewChat(); $("chatInput").value = text; await sendChat(); await wait(80); return currentChatId; };
  const all = (id) => (messagesOf(id).length ? messagesOf(id) : savedChats.find((c) => c.id === id)?.messages || []);
  const last = (id) => all(id).at(-1) || {}, text = (id) => last(id).content || "", steps = (id) => last(id).toolSteps || [];
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("ask"); await wait(1500);
    ok("signed in to the pretend account", snap?.isSignedIn === true, snap?.isSignedIn);
    const a = await ask("slow 260 river"); // 13 seconds
    ok("the answer ends by itself", await till(() => !unfinished(a), 30000) && /river259 end/.test(text(a)), text(a).slice(-60));
    const b = await ask("ask a colour"); // a question: the other device answers it
    ok("the question is answered from the other device", await till(() => /answered: Red/.test(text(b)), 30000), [text(b), steps(b)]);
    const c = await ask("command touch"); // a permission: the other device says no
    ok("a no comes from the other device", await till(() => steps(c).some((s) => /^Rifiutato/.test(s.label)), 30000), steps(c));
    await till(() => !unfinished(c), 10000);
    const d = await ask("slow 900 sea"); // 45 seconds: the other one writes, then stops it
    ok("a message written there is read here", await till(() => steerQueue.some((q) => q.text === "from the sofa") || JSON.stringify(last(d).timeline || []).includes("from the sofa"), 25000), [steerQueue, last(d).timeline]);
    steerQueue = [];
    ok("it is stopped from there", await till(() => !unfinished(d), 20000) && !/sea899/.test(text(d)), text(d).slice(-60));
    await wait(9000); // the other one looks at the end of it
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
