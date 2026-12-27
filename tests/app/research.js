// Deep Research in the real app with server.py: it looks for what the conversation is about, not for the letters of the last
// message; as few searches as are needed, none for a thank you; the list says who is at work.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1500)}`);
  const till = async (f, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(30); } return false; };
  const last = () => messagesOf().at(-1) || {}, steps = (k) => (last().toolSteps || []).filter((s) => s.kind === k), todo = () => { try { return JSON.parse(steps("todo")[0].detail); } catch (_) { return []; } };
  const say = async (t) => { $("chatInput").value = t; await sendChat(); }, end = () => till(() => last().role === "assistant" && !last().isStreaming), told = () => { try { return JSON.parse(last().content.split("TOLD")[1]); } catch (_) { return ""; } };
  const squares = () => [...document.querySelectorAll("#todoPinned .todo-item")].map((e) => ({ wait: "-", work: "w", done: "d" })[e.dataset.state]).join("");
  try {
    I18N.setLang("it"); localStorage.setItem("todoCollapsed", "0"); switchToTab("chat"); await wait(300);
    startNewChat(); await say("Is the new ferry to the island cheaper than the old one?"); await end();
    if (!deepResearchEnabled) $("btnDeepResearch").click(); await wait(150);
    ok("the deep research is on", deepResearchEnabled);

    say("guarda u n po in giro"); const seen = new Set();
    ok("the list is there with the plan", await till(() => { const q = squares(); if (q) seen.add(q); return todo().length === 5; }), [todo(), steps("plan")]);
    const box = () => $("todoPinned").getBoundingClientRect(), me = () => Mascot.el.getBoundingClientRect();
    ok("the mascot looks out from above the list, not from under it", await till(() => { const q = squares(); if (q) seen.add(q); return Mascot.where === "chat" && Math.abs(me().top + 36 - box().top) < 4; }, 5000), [me().top, box().top]);
    await till(() => { const q = squares(); if (q) seen.add(q); return !last().isStreaming; });
    const plan = steps("plan")[0] || {}, both = [...seen].some((q) => /-/.test(q.slice(0, 3)) && /w/.test(q)) && [...seen].some((q) => /d/.test(q.slice(0, 3)) && !/^ddd/.test(q));
    ok("three searches, the same one twice is one", plan.label === "Piano: 3 ricerche" && /^Is the new ferry/.test(plan.detail), plan);
    ok("nobody goes after the letters of the message", !/giro|\bu\b/.test(plan.detail + JSON.stringify(todo())), [plan.detail, todo()]);
    ok("who waits is not shown at work, who has finished says so", both, [...seen]);
    ok("who answers knows the question and has the reports", /cheaper than the old one/.test(told()) && /Looked for Price of the new ferry/.test(told()) && /Looked for Who runs/.test(told()) && /3 researchers/.test(told()), told());
    ok("the report is written once, and closes the list", todo().every((i) => i.status === "completed") && !(last().toolSteps || []).some((s) => /passi non completati/.test(s.label)), [todo(), last().toolSteps]);
    ok("the card of the team says how it went", JSON.parse(steps("agent")[0].detail).team.every((h) => h.ok && h.secs != null && /leave it to them/.test(h.task)), steps("agent"));
    ok("nothing turns", ![...document.querySelectorAll("*")].some((e) => /^(spin|att-spin)$/.test(getComputedStyle(e).animationName)));

    await say("and the winter timetable?"); await end();
    ok("one question: it looks by itself, without helpers", steps("plan")[0]?.label === "Piano: una ricerca" && !steps("agent").length && /Look for it yourself/.test(told()) && todo().length === 2, [steps("plan"), steps("agent"), told()]);
    await say("thanks a lot for that"); await end();
    ok("a thank you is not a research", steps("plan")[0]?.label === "Non serve una ricerca" && !steps("agent").length && !steps("todo").length && !last().content.includes("TOLD"), [last().toolSteps, last().content]);
    startNewChat(); await say("guarda u n po in giro per quello"); await end();
    ok("with nothing to go by it asks, it does not look", steps("plan")[0]?.label === "Chiedo cosa cercare" && !steps("agent").length && /Do not search now/.test(told()), [last().toolSteps, last().content]);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
