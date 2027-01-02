// The commands of the chat, in the real app: they are seen as commands while one writes, each does what it says, and a command that
// goes to the model shows in the chat as it was written.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(40); } return false; };
  const type = (t) => { $("chatInput").focus(); $("chatInput").value = t; $("chatInput").dispatchEvent(new Event("input", { bubbles: true })); };
  const go = async (t) => { type(t); await sendChat(); await wait(60); };
  const last = () => chatHistory.at(-1) || {}, done = () => till(() => !answering());
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); startNewChat(); await till(() => snap?.activeUrl);
    type("/"); const items = [...document.querySelectorAll("#slashMenu .slash-item")];
    ok("a slash shows all the commands, each with what it does", !$("slashMenu").hidden && items.length >= SLASH.length && items.every((i) => i.querySelector("b").textContent.startsWith("/") && i.querySelector(".slash-desc").textContent.length > 8) && document.querySelectorAll(".slash-cap").length >= 5, [items.length, SLASH.length]);
    const names = SLASH.flatMap((x) => [x.cmd, ...(x.also || [])]); ok("no name twice", new Set(names).size === names.length, names.filter((n, i) => names.indexOf(n) !== i));
    const M = $("cmdMark");
    type("/goal fai funzionare"); const b = M.querySelector("b");
    ok("a command is in colour, over its own letters", !M.hidden && b.textContent === "/goal" && getComputedStyle(b).color !== getComputedStyle($("chatInput")).color && Math.abs(b.getBoundingClientRect().left - $("chatInput").getBoundingClientRect().left - parseFloat(getComputedStyle($("chatInput")).paddingLeft)) < 1.5, [M.outerHTML, b.getBoundingClientRect().left, $("chatInput").getBoundingClientRect().left]);
    for (const t of ["/boh ciao", "ciao /goal", "/goals", "/home/utente"]) { type(t); ok(`«${t}» is only text`, M.hidden, M.outerHTML); }
    type("/goal "); ok("what goes after it is suggested", /<obiettivo>/.test(M.textContent), M.textContent);
    type("/goal x"); { const r = document.createRange(), s = getComputedStyle(M.querySelector("b")).boxShadow.match(/\d+px/g); ok("its colour does not touch the next word", s.every((x) => parseInt(x) <= 1), s); }
    I18N.setLang("en"); await wait(150); type("/goal "); ok("in the language of the app", /<goal>/.test(M.textContent), M.textContent); type("/"); await wait(250);
    ok("the list too", !/[<[](obiettivo|compito|domanda|nota|descrizione|argomento|livello|nome|titolo|file o i|che cosa|url o)/.test($("slashMenu").textContent), $("slashMenu").textContent.slice(0, 600)); I18N.setLang("it"); await wait(150);

    await go("/goal arrivare in fondo"); await till(() => chatHistory.length > 1); const u = chatHistory.find((m) => m.role === "user");
    ok("a goal begins the work", u?.content === "arrivare in fondo" && currentGoal() === "arrivare in fondo" && !$("goalBar").hidden, [u, currentGoal()]);
    ok("in the chat it is a command", document.querySelector(".msg.user .msg-cmd")?.textContent === "/goal" && /arrivare in fondo/.test(document.querySelector(".msg.user").textContent), document.querySelector(".msg.user")?.outerHTML);
    await done(); ok("it was asked to prove it", (last().toolSteps || []).some((s) => /Controllo se l'obiettivo/.test(s.label)), last());
    await go("/obiettivo"); ok("the same in its other name, and taken away", !currentGoal() && $("goalBar").hidden, currentGoal());
    const id = currentChatId, n = chatHistory.length;
    await go("/nome La mia prova"); await till(() => ChatFolders.titleOf(savedChats.find((c) => c.id === id)) === "La mia prova", 3000); ok("a name", ChatFolders.titleOf(savedChats.find((c) => c.id === id)) === "La mia prova", savedChats[0]?.title);
    { const a = chatHistory.findLast((m) => m.role === "assistant"), q = chatHistory.find((m) => m.role === "user"); // an answer made again, a question asked in another way
      a.versions = [{ id: "a-before", content: "before" }, { id: a.id, content: a.content }]; a.versionIdx = 1;
      q.branches = [[{ id: "u-other", role: "user", content: "other" }, { id: "a-other", role: "assistant", content: "other", versions: [{ id: "a-deep", content: "1" }, { id: "a-other", content: "2" }] }], null]; q.branchIdx = 1; }
    await go("/clone"); await till(() => currentChatId !== id, 4000); ok("a copy, that is another chat", currentChatId !== id && chatHistory.length === n && !chatHistory.some((m) => savedChats.find((c) => c.id === id).messages.some((x) => x.id && x.id === m.id)) && /copia/.test(ChatFolders.titleOf(savedChats.find((c) => c.id === currentChatId))), [currentChatId, id, chatHistory.length, n]);
    { const of = (c) => answersIn(savedChats.find((x) => x.id === c).messages), was = of(id), now = of(currentChatId);
      ok("no answer of the copy has the name of one of the first, nor in its other versions", was.includes("a-before") && was.includes("a-deep") && now.length === was.length && !now.some((x) => was.includes(x)), [was, now]); }
    await go("/thinking"); await wait(200); ok("the levels", $("effortMenu").classList.contains("open"), $("effortMenu").className); document.body.click(); await wait(100);
    await go("/session"); ok("what this chat is", /Modello:.*Messaggi: \d/.test(document.querySelector(".confirm-back")?.textContent || ""), document.querySelector(".confirm-back")?.textContent); document.querySelector(".confirm-back button")?.click(); await wait(100);
    await go("/resume"); ok("the chats of before", $("chatDrawerBackdrop").classList.contains("open")); closeChatDrawer();
    await go("/plan"); ok("only reading", localStorage.getItem("agentPermission") === "plan" || /Plan/i.test($("permBtn").textContent), $("permBtn").textContent); await go("/build");
    await go("/settings"); ok("the settings", !$("setSheet").hidden); Settings.close(); await wait(400);
    await go("/login"); ok("the providers", !$("provSheet").hidden); $("provClose").click();
    await go("/piano una pagina"); await till(() => /todo_write/.test(chatHistory.findLast((m) => m.role === "user")?.content || "")); const el = [...document.querySelectorAll(".msg.user")].at(-1);
    ok("the model gets the whole sentence, the chat shows the command", /todo_write/.test(chatHistory.findLast((m) => m.role === "user").content) && !/todo_write/.test(el.textContent) && el.querySelector(".msg-cmd")?.textContent === "/piano", el.outerHTML.slice(0, 300)); await done();
    await go("/new"); ok("a new chat", !chatHistory.length, chatHistory.length);
    ok("nothing was sent as text by mistake", !savedChats.some((c) => c.messages.some((m) => m.role === "user" && m.content.startsWith("/"))), savedChats.flatMap((c) => c.messages.map((m) => m.content.slice(0, 40))));
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
