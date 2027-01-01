// What the agent is writing is seen while it writes it, in the real app: which file, how many lines, its last words; then the step.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(30); } return false; };
  const card = () => document.querySelector("#chatMessages .draft-card"), last = () => chatHistory.at(-1) || {};
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); startNewChat(); await till(() => snap?.activeUrl);
    $("chatInput").value = "build 120"; await sendChat();
    ok("it is seen while it is written", await till(() => card()), last());
    await till(() => card()?.querySelector(".draft-text")); const text = () => card()?.textContent || "", n = () => +(card()?.querySelector(".draft-n b")?.textContent || 0);
    ok("which file", /Scrivo file/.test(text()) && /long\.html/.test(text()) && /site/.test(text()) && /righe/.test(text()), text());
    let shown = ""; const a = n(), high = new Set(), seen = []; for (let i = 0; i < 25 && card(); i++) { seen.push(n()); shown = text() || shown; high.add(card().offsetHeight); await wait(80); }
    ok("it grows, and never goes back", seen.at(-1) > a && seen.every((x, i) => !i || x >= seen[i - 1]), seen);
    ok("always as tall, so nothing jumps", high.size === 1, [...high]);
    ok("its last lines are in sight", new RegExp(`line number ${seen.at(-1) - 1}`).test(shown), shown.slice(-200));
    ok("what it said before stays above it", /Now I build the page/.test(document.querySelector("#chatMessages").textContent) && document.querySelectorAll("#chatMessages .stream-dot").length === 0);
    ok("then it is a step like the others", await till(() => !last().isStreaming) && !card() && last().toolSteps.some((s) => s.kind === "write" && s.done && /long\.html/.test(s.label)) && !last().toolSteps.some((s) => s.kind === "draft") && !last().draft, last());
    ok("and the file is there", /line number 120/.test(JSON.stringify(last().toolSteps)) || last().createdFiles?.length === 1, last().createdFiles);
    const notes = last().timeline.filter((x) => x.t === "note" && /Now I build/.test(x.text)); ok("what it said is there once", notes.length === 1, last().timeline);
    // asked for more, the model writes the same file again from the top: stopped at once, the file stays, and it is told how to go on
    startNewChat(); $("chatInput").value = "build 120"; await sendChat(); await till(() => !last().isStreaming && last().toolSteps?.length);
    ok("a file that is there is not written again", last().toolSteps.some((s) => /C'era già/.test(s.label)) && !last().toolSteps.some((s) => s.kind === "write"), last().toolSteps.map((s) => s.label));
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
