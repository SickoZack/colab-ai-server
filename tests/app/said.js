// What the agent says while it works stays in the chat, and how many tools it uses is seen while it uses them.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  try {
    I18N.setLang("it"); switchToTab("chat"); startNewChat(); await wait(300);
    const id = "a-said", E = (p) => chatDelta({ messageId: id, ...p }), box = () => document.querySelector(`[data-msg-id="${id}"]`);
    const kids = () => [...box().children].map((x) => x.className.split(" ").filter((c) => /said|summary|timeline|bubble|^md-body/.test(c)).join("+")).filter(Boolean);
    chatHistory.push({ id: "u-said", role: "user", content: "Why?", images: [], files: [] }, { id, role: "assistant", content: "", reasoning: "", images: [], files: [], sources: [], toolSteps: [], timeline: [], isStreaming: true, startedAt: Date.now() });
    currentChatId = "chat-said"; renderChat(true); await wait(200);
    let n = 0; const tool = (kind, done = true) => E({ toolStep: { id: `t${++n}`, kind, label: `Step ${n}`, detail: "x", done } });
    E({ reasoningDelta: "I look." }); E({ contentDelta: "First I look at the **folder**." }); await wait(400);
    tool("fs"); tool("read"); await wait(400);
    const said = () => [...box().querySelectorAll(":scope > .said")].map((x) => x.textContent);
    ok("what it said stays in the chat", said().length === 1 && /First I look at the folder/.test(said()[0]), kids());
    ok("outside of the work", !box().querySelector(".work-timeline .said"));
    const now = () => box().querySelector(".activity-summary.now")?.innerText.replace(/\s+/g, " ") || "";
    ok("the tools are counted while it works", /^2 strumenti/.test(now()), now());
    for (let i = 0; i < 5; i++) tool("shell"); tool("shell", false); await wait(400);
    ok("one by one", /^8 strumenti · 2 file letti · 6 comandi/.test(now()), now());
    ok("the last four are in sight", box().querySelectorAll(".work-timeline.live > .tool-step").length === 4, box().innerText);
    box().querySelector(".activity-summary.now").click(); await wait(300);
    ok("a touch shows them all", box().querySelectorAll(".work-timeline.live > .tool-step").length >= 7 && box().querySelector(".now.wide"), box().innerText);
    E({ toolStep: { id: `t${n}`, kind: "shell", label: "Step", detail: "x", done: true } });
    E({ contentDelta: "Found: a second profile." }); await wait(500); E({ toolStep: { id: "u1", kind: "user", label: "and the letters?", done: true } }); tool("read"); await wait(400);
    ok("the stretch before closes in one line", box().querySelectorAll(".activity-summary.collapsed").length >= 1 && !!box().querySelector(".steer-bubble"), kids());
    ok("in all, too", /^1 strumento · 9 in tutto/.test(now()), now());
    E({ contentDelta: "They are all there." }); E({ done: true, replaceContent: "They are all there." }); await wait(900);
    ok("at the end everything it said is there, in order", box().innerText.replace(/\s+/g, " ").search(/First I look at the folder\..*Found: a second profile\..*and the letters\?.*They are all there\./) >= 0, box().innerText);
    ok("and the work is closed", !box().querySelector(".work-timeline") && box().querySelectorAll(".activity-summary.collapsed").length >= 3, kids());
    const line = [...box().querySelectorAll(".activity-summary")].find((x) => /comandi/.test(x.innerText));
    ok("with its figures", /Ha lavorato \d+ s · 8 strumenti · 2 file letti · 6 comandi/.test(line?.innerText.replace(/\s+/g, " ")), line?.innerText);
    line.click(); await wait(300);
    ok("it opens by itself, the others stay closed", box().querySelectorAll(".work-timeline").length === 1 && box().querySelector(".activity-summary.wide").getAttribute("aria-expanded") === "true", kids());
    const m = chatHistory.at(-1);
    ok("the answer is only the last part", m.content === "They are all there.", m.content);
    chatHistory.length = 0; startNewChat();
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
