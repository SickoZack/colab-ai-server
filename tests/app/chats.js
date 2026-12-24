// Several chats at the same time, in the real app with server.py (2 places). Each line of the report: "ok" or "NO".
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 500)}`);
  const till = async (f, ms = 40000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(50); } return false; };
  const ask = async (text) => { startNewChat(); $("chatInput").value = text; await sendChat(); await wait(80); return currentChatId; };
  const all = (id) => (messagesOf(id).length ? messagesOf(id) : savedChats.find((c) => c.id === id)?.messages || []);
  const last = (id) => all(id).at(-1) || {}, text = (id) => last(id).content || "", steps = (id) => last(id).toolSteps || [];
  const tiles = () => [...document.querySelectorAll("#liveStrip .lc-tile")].map((t) => `${t.querySelector("b").textContent}:${t.dataset.state}`);
  const whole = (id, name, n) => text(id) === Array.from({ length: n }, (_, i) => `${name}${i} `).join("") + "end.";
  const jobs = () => invoke("shell_jobs"), undo = () => invoke("get_undo_count", { messageIds: answerIds() });
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("full"); await wait(300);
    ok("the agent works in the folder of the test", /colab-ai-selftest-ws/.test(await invoke("get_workspace_dir")), await invoke("get_workspace_dir"));
    ok("the model says how many chats it can follow", snap.chatPlaces === 2, snap.chatPlaces);

    const a = await ask("slow 60 one"), b = await ask("slow 90 two");
    ok("two write together", await till(() => text(a).includes("one3") && text(b).includes("two3")) && unfinished(a) && unfinished(b), [text(a), text(b)]);
    ok("the one left aside is on the strip", tiles().join() === "slow 60 one:work", tiles());
    const c = await ask("slow 5 three");
    ok("the third is in line and says so", await till(() => snap.chatRuns[2]?.waiting) && /In coda: lavorano già 2 chat/.test($("chatMessages").textContent), snap.chatRuns);
    const d = await ask("slow 5 four"); await stopChat();
    ok("Stop in line takes it away", await till(() => !unfinished(d) && snap.chatRuns.length === 3), snap.chatRuns);
    ok("each one is whole, with nothing of the others", await till(() => ![a, b, c].some((x) => unfinished(x))) && whole(a, "one", 60) && whole(b, "two", 90) && whole(c, "three", 5), [a, b, c].map((x) => text(x).slice(-30)));

    const x = await ask("command long"); ok("a command starts in one chat", await till(() => steps(x).some((s) => s.kind === "shell" && /started/.test(s.detail || ""))), steps(x));
    const y = await ask("file test-y.txt"); ok("another chat writes its file meanwhile", await till(() => !unfinished(y)) && text(y) === "Done.", [text(y), steps(y)]);
    ok("it can take back its change", (await undo()) === 1, await undo());
    ok("the command of the first one goes on", (await jobs()).some((j) => j.chat === x && j.running), await jobs());
    goToChat(x); await wait(100); ok("which has nothing to take back", (await undo()) === 0, await undo());
    await stopChat(); ok("its Stop closes its command", await till(async () => !(await jobs()).length && !unfinished(x)), await jobs());

    const s1 = await ask("site A"); await till(() => steps(s1).length); const s2 = await ask("site B");
    ok("two agents take turns at the browser", await till(() => !unfinished(s1) && !unfinished(s2), 90000) && /CLICK-A/.test(text(s1)) && !/-B/.test(text(s1)) && /CLICK-B/.test(text(s2)) && !/-A/.test(text(s2)), [text(s1), text(s2)]);

    const k = await ask("ask a colour"); ok("the agent asks and waits", await till(() => openQuestion(k)) && document.querySelectorAll(".ask-option").length === 2 && unfinished(k), steps(k));
    document.querySelectorAll(".ask-option")[1]?.click(); ok("a tap answers it", await till(() => !unfinished(k)) && /answered: Blue/.test(text(k)) && !document.querySelector(".ask-card"), text(k));

    const z = await ask("slow 30 six"); await till(() => text(z).includes("six2")); const real = window.chatDelta;
    window.chatDelta = () => {}; startNewChat(); await wait(2600); window.chatDelta = real; await resyncAfterResume(); await wait(200);
    ok("what was missed while asleep is there", whole(z, "six", 30) && tiles().includes("slow 30 six:done"), [text(z).slice(-30), tiles()]);
    ok("nothing is left at work", await till(() => !snap.chatRuns.length, 5000), snap.chatRuns);
    const disk = JSON.parse(await invoke("load_chats")); ok("everything is saved", savedChats.length === 10 && savedChats.every((s) => JSON.stringify(disk.find((k) => k.id === s.id)?.messages.map((m) => m.content)) === JSON.stringify(s.messages.map((m) => m.content))), [disk.length, savedChats.length]);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
