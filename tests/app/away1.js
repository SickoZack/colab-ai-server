// A chat given to another device, and back (with away2.js, by devices.sh): this one is where the user writes.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const last = () => chatHistory.at(-1) || {}, other = () => ChatFolders.workers().find((d) => !d.me);
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); await wait(1500);
    ok("the other device is known", await till(async () => { await syncChatsNow(); return other(); }), ChatFolders.workers());
    startNewChat(); await wait(200);
    ok("a new chat is of this device", !workPlace() && !$("csFolder").classList.contains("away"), $("csFolder").outerHTML);
    // a new one, started there from here
    $("csFolder").click(); await wait(600);
    document.querySelector(`#csPop [data-device="${other().id}"]`)?.click(); await wait(300);
    ok("chosen, it is said", workPlace()?.id === other().id && $("placeBar").dataset.state === "there", [$("placeBar").textContent, $("csFolder").textContent]);
    $("chatInput").value = "calls " + JSON.stringify([["write_file", { path: "made-there.txt", content: "hello" }], ["list_files", { path: "" }]]); await sendChat();
    const id = currentChatId, n = () => savedChats.find((c) => c.id === id)?.messages.length;
    ok("nothing answers here", !(snap.chatRuns || []).some((r) => r.chat === id) && last().role === "user" || remote.has(id), last());
    ok("the answer comes from there", await till(() => last().role === "assistant" && /RESULTS/.test(last().content) && !last().isStreaming), [last(), handed.size]);
    ok("once", chatHistory.length === 2, chatHistory.map((m) => m.role));
    // the list of the chats, divided by device
    await till(() => ChatFolders.homeIdOf(id) === other().id || syncChatsNow()); openChatDrawer(); await wait(700);
    const titles = () => document.querySelectorAll("#chatDrawerList [data-chat]").length;
    ok("the list begins with the chats of this device", !!$("plSwitch") && titles() === 0, [$("chatShelves").outerHTML, titles()]);
    $("plSwitch").click(); await wait(600); const rows = [...document.querySelectorAll("#plPop .pl-row")];
    ok("the others are one touch away", rows.length === 3 && rows.every((r) => r.offsetHeight >= 48), rows.map((r) => r.textContent));
    document.querySelector(`#plPop [data-id="${other().id}"]`).click(); await wait(600);
    ok("and there is the chat made there", titles() === 1 && $("plLayer").hidden, [titles(), $("chatShelves").textContent]);
    closeChatDrawer(); await wait(300);
    // it goes on there by itself
    await till(async () => { await syncChatsNow(); return ChatFolders.homeIdOf(id) === other().id; });
    ok("it is a chat of that device now", ChatFolders.homeIdOf(id) === other().id && workPlace()?.id === other().id, ChatFolders.homeIdOf(id));
    workOn.delete(id);
    await till(() => !chatBusy()); $("chatInput").value = "slow 120 river"; await sendChat();
    ok("seen live", await till(() => remote.has(id) && /river/.test(last().content || "")), [last(), [...remote.keys()]]);
    ok("and whole at the end", await till(() => /river119 end/.test(last().content || "") && !last().isStreaming && !remote.has(id), 40000), last());
    ok("four messages, none twice", await till(() => n() === 4 && chatHistory.length === 4, 20000), chatHistory.map((m) => m.id));
    // taken here
    $("placeBar").querySelector(".pb-act:not(.pb-again)").click(); await wait(500);
    ok("the button brings it here", !workPlace() && $("placeBar").hidden, $("placeBar").outerHTML);
    $("chatInput").value = "calls " + JSON.stringify([["list_files", { path: "" }]]); await sendChat();
    ok("and here it answers, without the files of there", await till(() => /RESULTS/.test(last().content || "") && !last().isStreaming) && !/made-there/.test(last().content) && !remote.has(id), last());
    ok("it is of this device again", ChatFolders.homeIdOf(id) === ChatFolders.me());
    // it was off: the same request goes there again with a touch, and it is answered there, once
    startNewChat(); chooseWork(other().id); $("chatInput").value = "calls " + JSON.stringify([["list_files", { path: "" }]]); const sent = sendChat();
    await till(() => handed.get(currentChatId)?.file, 9000);
    const lost = handed.get(currentChatId); ok("it is taken back before it is read", lost && await invoke("live_take_back", { file: lost.file }), lost);
    await sent; lost.file = ""; lost.at = Date.now() - 26000; ChatFolders.homeBar();
    const bar = $("placeBar"), again = bar.querySelector(".pb-again");
    ok("it can be tried again, or done here", bar.dataset.state === "silent" && [...bar.querySelectorAll(".pb-act")].every((b) => !b.hidden && b.offsetHeight >= 40) && again.textContent === "Riprova", bar.textContent);
    again.click(); again.click();
    ok("it says at once that it is on its way", bar.dataset.state === "pass" && again.hidden, bar.dataset.state);
    ok("tried again, it is answered there, once", await till(() => /made-there/.test(last().content || "") && !last().isStreaming && !handed.size) && chatHistory.length === 2, [chatHistory, handed.size]);
    // the other one is closed: it is said, and the work is done here
    window.__d = other(); await invoke("live_start", { device: other().id, order: { chat: "chat-1", kind: "start", id: "u-1", text: "quit now", prev: "", agent: false, web: false } }); await wait(14000);
    startNewChat(); chooseWork(__d.id); $("chatInput").value = "hello there"; await sendChat();
    handed.get(currentChatId).at = Date.now() - 26000; ChatFolders.homeBar();
    ok("without an answer it says so", $("placeBar").dataset.state === "silent" && /non risponde/.test($("placeBar").textContent), $("placeBar").textContent);
    const first = handed.get(currentChatId).file; $("placeBar").querySelector(".pb-again").click();
    ok("still closed: the request is a new one, and it says so again", await till(() => handed.get(currentChatId)?.file && handed.get(currentChatId).file !== first, 15000) && (handed.get(currentChatId).at -= 26000, ChatFolders.homeBar(), $("placeBar").dataset.state === "silent"), [first, handed.get(currentChatId)]);
    $("placeBar").querySelector(".pb-act:not(.pb-again)").click();
    ok("and it is done here, once", await till(() => last().role === "assistant" && last().content && !last().isStreaming) && chatHistory.length === 2 && !handed.size, [chatHistory, handed.size]);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
