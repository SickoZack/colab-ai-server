// One model leads and two others work, in the real app with server.py: who does what, and what is seen of it.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1500)}`);
  const till = async (f, ms = 40000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(40); } return false; };
  const last = () => messagesOf().at(-1) || {}, lines = () => [...document.querySelectorAll(".team-line")].map((l) => `${l.querySelector("b").textContent}|${l.querySelector("em")?.textContent}|${l.dataset.state}`);
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("full"); await wait(300);
    await invoke("providers_put", { provider: { id: "t", name: "Test", base: snap.activeUrl, key: "", models: ["boss", "alpha", "beta"], ctxManual: 60000 } });
    await Providers.load(); await Providers.choose("t|boss");
    $("chatModelInfo").click(); await wait(200);
    document.querySelector("[data-team]").click(); await wait(200);
    ok("the window opens from the menu of the model", !$("teamSheet").hidden && /boss/i.test($("teamBody").textContent) && $("teamOn").disabled, $("teamBody")?.textContent);
    document.querySelector('[data-act="add"]').click(); await wait(200);
    [...document.querySelectorAll('#pkBody [data-t]')].find((b) => b.dataset.t === "t|alpha").click(); await till(() => Team.state().helpers.length === 1, 3000);
    await Providers.setTeam(true, ["t|alpha", "t|beta"]); Team.render();
    ok("who works is chosen in it", Team.state().on && document.querySelectorAll(".team-seat").length === 3 && $("teamOn").checked, [Team.state(), $("teamBody").textContent]);
    $("teamClose").click();

    startNewChat(); $("chatInput").value = "lead"; await sendChat();
    ok("while they work each one has its line", await till(() => lines().length === 3 && lines().some((l) => /work/.test(l)), 15000), lines());
    ok("above the message box it says how many are at work", !$("teamStrip").hidden && /al lavoro|in attesa|ha finito/.test($("teamStrip").textContent), $("teamStrip").textContent);
    ok("the answer ends", await till(() => /RESULTS/.test(last().content || "") && !last().isStreaming, 40000), [last().content, (last().toolSteps || []).map((s) => s.label)]);
    const [reports, file, system] = JSON.parse((last().content || "RESULTS[]").split("RESULTS")[1]);
    ok("the leader is told who it has", /YOU LEAD A TEAM: `alpha` \(API, context 60k\), `beta`/.test(system), system.slice(0, 2500));
    ok("every job goes to its model", /«page» \(alpha, \d+ s\)[^]*alpha\.txt[^]*Done by alpha[^]*«data» \(beta, \d+ s\)[^]*beta\.txt[^]*Done by beta/.test(reports), reports);
    ok("the job of a model that is not there goes to another", /«lost» \(alpha, \d+ s\)\nDone by alpha/.test(reports), reports);
    ok("their files are in the same folder", /beta\.txt/.test(file), file);
    ok("and then nothing more", await till(() => $("teamStrip").hidden, 3000), $("teamStrip").textContent);
    last().timelineCollapsed = false; renderChat(true); await wait(200);
    ok("at the end the card says how it went", lines().join() === "page|alpha|done,data|beta|done,lost|alpha|done" && /3 aiutanti hanno finito/.test(document.querySelector(".team-head").textContent), [lines(), document.querySelector(".team-head")?.textContent]);
    ok("their steps are not among those of the leader", ![...document.querySelectorAll(".work-timeline > .tool-step")].some((x) => /↳/.test(x.textContent)), $("chatMessages").textContent.slice(0, 900));

    await Providers.setTeam(false, ["t|alpha"]);
    startNewChat(); $("chatInput").value = "hello"; await sendChat(); await till(() => !last().isStreaming, 15000);
    ok("switched off it is a normal chat", last().content === "Done by boss.", last().content);
    await Providers.choose("");
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
