// The device that gets the work of away1.js.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 60000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); await wait(1000);
    startNewChat(); const mine = currentChatId;
    const got = () => [...aside.entries()].find(([, c]) => c.messages?.some((m) => m.role === "user" && /^calls/.test(m.content)));
    ok("the work comes by itself", await till(got), [...aside.keys()]);
    const id = got()[0];
    ok("the chat on the screen here is not moved", currentChatId === mine);
    ok("done with the files of this device", await till(() => savedChats.find((c) => c.id === id)?.messages.at(-1)?.content.includes("made-there.txt")), savedChats.find((c) => c.id === id)?.messages.at(-1));
    ok("it is on the shelf of this device", ChatFolders.homeIdOf(id) === ChatFolders.me());
    ok("then it goes on", await till(() => savedChats.find((c) => c.id === id)?.messages.at(-1)?.content.includes("river119 end")), savedChats.find((c) => c.id === id)?.messages.length);
    await till(() => savedChats.some((c) => c.id === "chat-1") || aside.has("chat-1"), 90000);
    await invoke("live_share", { on: false }); // as if it were closed
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
  await wait(40000);
})();
