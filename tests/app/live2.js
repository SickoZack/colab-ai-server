// The other device of the same user: it follows from afar the chats of live1.js.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 40000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const live = () => chatHistory.at(-1) || {};
  // the chat at work there whose question says `t`
  const find = async (t) => { let id; await till(() => { for (const [k, r] of remote) if ((r.chat.messages.at(-1)?.content || "").startsWith(t)) id = k; return id; }, 30000); return id; };
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("ask"); await wait(1500);
    const t0 = Date.now(), a = await find("slow 260");
    ok("a chat at work elsewhere is seen", !!a, [...remote.keys()]);
    ok("the strip says where", /al lavoro su /.test($("liveStrip").textContent), $("liveStrip").textContent);
    goToChat(a); await wait(300);
    const first = live().content || "";
    ok("opened, its answer is there", /river0/.test(first) && live().isStreaming && chatHistory[0].content.startsWith("slow 260"), chatHistory);
    ok("it says that it is live", !$("placeBar").hidden && $("placeBar").dataset.state === "work" && $("csFolder").classList.contains("away") && $("csPlace").textContent.trim().length > 1, [$("placeBar").outerHTML, $("csFolder").outerHTML]);
    ok("it goes on while one looks", await till(() => (live().content || "").length > first.length + 60, 9000), [first.length, live().content?.length]);
    ok("nothing of it is saved here", !savedChats.find((c) => c.id === a)?.messages.length, savedChats.find((c) => c.id === a));
    ok("at the end the whole chat comes", await till(() => savedChats.find((c) => c.id === a)?.messages.at(-1)?.content.includes("river259 end") && /river259 end/.test(live().content) && !live().isStreaming && !live().remote, 25000), [live(), savedChats.find((c) => c.id === a)]);
    ok("and it is not live any more", await till(() => $("placeBar").dataset.state !== "work", 3000) && !remote.has(a), [...remote.keys(), $("placeBar").outerHTML]);

    const b = await find("ask a colour"); await till(() => remoteState(b)?.[0] === "ask", 9000);
    ok("a question there is seen here", /ha una domanda, su /.test($("liveStrip").textContent), $("liveStrip").textContent);
    goToChat(b); await till(() => document.querySelector(".ask-option"), 5000);
    document.querySelector(".ask-option")?.click();
    ok("the answer goes back", await till(() => /answered: Red/.test(live().content), 25000), live());

    ok("what it wrote before the question is here, in its place", (live().timeline || []).map((x) => x.t).join().includes("note,step") && live().timeline.some((x) => x.t === "note" && /I need to know one thing/.test(x.text)), live().timeline);

    const c = await find("command touch"); await till(() => remoteState(c)?.[0] === "ask", 9000);
    goToChat(c); await till(() => document.querySelector('[data-allow="0"]'), 5000);
    document.querySelector('[data-allow="0"]')?.click();
    ok("a no goes back", await till(() => (live().toolSteps || []).some((s) => /^Rifiutato/.test(s.label)), 25000), live().toolSteps);

    const d = await find("slow 900"); goToChat(d); await till(() => /sea9/.test(live().content), 9000);
    $("chatInput").value = "from the sofa"; await sendChat(); await wait(5000);
    ok("a message does not start an answer here", !(snap.chatRuns || []).length && $("chatInput").value === "", snap.chatRuns);
    await stopChat();
    ok("stopped from here, it is over here too", await till(() => !live().isStreaming, 20000) && !/sea899/.test(live().content), live().content?.slice(-50));
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
