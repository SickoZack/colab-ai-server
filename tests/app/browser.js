// The page of the browser is on its panel as soon as it opens: not left aside until the user hides it and brings it back.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 9000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(120); } return false; };
  const said = async () => (await invoke("agent_browser_console").catch(() => null))?.log?.map((x) => x.text) || [];
  try {
    I18N.setLang("it"); switchToTab("chat"); await till(() => snap?.activeUrl);
    const url = `${snap.activeUrl}/seen`;
    // what the agent does: the size of the page first, then the page. The panel, still closed, says that it has no room, and
    // that can come when the page is already on its way
    for (const ms of [0, 0, 4, 10, 20, 35]) {
      invoke("agent_browser_view", { kind: "phone" }); invoke("agent_browser_view", { kind: "" });
      const opening = invoke("open_agent_browser", { url });
      await wait(ms); if (!bpOpen) invoke("agent_browser_bounds", { x: 0, y: 0, w: 0, h: 0, visible: false });
      await opening; await till(async () => (await said()).length); await wait(700);
      ok(`the page is on the panel (${ms})`, /visible/.test((await said()).at(-1)), await said());
      $("bpHide").click(); await wait(400); ok(`hidden, it is not (${ms})`, /hidden/.test((await said()).at(-1)), await said());
      $("btnBrowser").click(); ok(`the globe brings it back (${ms})`, await till(async () => /visible/.test((await said()).at(-1))), await said());
      await invoke("agent_browser_dock", { action: "close" }); await wait(500);
    }
    // the agent opens a page and presses two buttons, far from each other: the mouse goes there, it does not appear there
    const last = (id) => messagesOf(id).at(-1) || {};
    setPerm("full"); startNewChat();
    $("chatInput").value = `calls ${JSON.stringify([["browser_open", { url: `${snap.activeUrl}/glide` }], ["browser_click", { press: "First" }], ["browser_click", { press: "Second" }]])}`;
    await sendChat(); const chat = currentChatId;
    // the panel opens before the page exists, and the app asks again until the page is there: nobody helps it, and it stays so.
    // (While the agent works a page put aside is kept awake, so here it is the app that knows, not the page.)
    const there = async () => bpOpen && !bpWaiting && (await said()).some((t) => t.startsWith("page visible"));
    ok("opened by the agent, the page is on the panel", await till(async () => { for (let i = 0; i < 6; i++) { if (!await there()) return false; await wait(100); } return true; }, 15000), [bpOpen, bpWaiting, await said()]);
    let log = []; await till(async () => { const l = await said(); if (l.length > log.length) log = l; return !last(chat).isStreaming && /RESULTS/.test(last(chat).content || ""); }, 40000);
    const clicks = log.map((t, i) => (t.startsWith("click") ? i : -1)).filter((i) => i >= 0);
    ok("both buttons are pressed", clicks.length === 2 && /First/.test(log[clicks[0]]) && /Second/.test(log[clicks[1]]), log.slice(-12));
    const trip = log.slice(clicks[0], clicks[1]).filter((t) => t.startsWith("at ")).map((t) => t.slice(3).split(",").map(Number));
    const far = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1]), whole = trip.length > 1 ? far(trip[0], trip.at(-1)) : 0, jump = Math.max(0, ...trip.slice(1).map((p, i) => far(p, trip[i])));
    // a system that wants nothing to move is obeyed: there the mouse is only where it presses
    if (log.includes("calm")) ok("without movement, the mouse is where it presses", log.some((t) => t.startsWith("at ")), log.slice(-12));
    else ok("the mouse glides from one to the other", whole > 300 && trip.length >= 12 && jump < whole * 0.25, { steps: trip.length, whole, jump, log: log.slice(0, 12) });
    out.push(`ok (the trip: ${Math.round(whole)} points in ${trip.length} steps, the longest ${Math.round(jump)})`);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
