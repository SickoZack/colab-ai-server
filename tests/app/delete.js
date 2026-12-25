// Deleting and changing a message in the real app, pressing its buttons: what is below goes, the files of the agent go back
// only when one says so, a server it left running stops, and for a moment the messages can be put back.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1200)}`);
  const list = () => messagesOf(currentChatId), last = () => list().at(-1) || {}, users = () => list().filter((m) => m.role === "user").length;
  const ws = await invoke("get_workspace_dir");
  const read = async (f) => { try { return (await invoke("read_file_preview", { path: `${ws}/${f}` })).trim(); } catch (_) { return null; } };
  const state = async () => { const s = {}; for (const f of ["del/one.txt", "del/list.txt", "del/new.txt", "srv/index.html"]) { const t = await read(f); if (t !== null) s[f] = t; } return JSON.stringify(s); };
  const done = async () => {
    for (const t = Date.now(); Date.now() - t < 40000;) {
      const b = document.querySelector('[data-allow="1"]'); if (b) b.click();
      if (!last().isStreaming && /RESULTS/.test(last().content || "")) break;
      await wait(60);
    }
    await wait(300);
    return last().content || "";
  };
  const run = async (calls) => { $("chatInput").value = "calls " + JSON.stringify(calls); await sendChat(); return done(); };
  const row = (n) => [...document.querySelectorAll("#chatMessages .user-tools")][n];
  const card = () => document.querySelector(".confirm-back:not([data-leaving]) .confirm-card");
  /** Presses a button of the window that has opened; its words come back. */
  const choose = async (choice) => {
    for (let i = 0; i < 40 && !card(); i++) await wait(50);
    const words = card()?.textContent || "";
    const b = [...(card()?.querySelectorAll(".choice-item, .confirm-actions button") || [])].find((x) => (x.querySelector(".choice-name") || x).textContent === choice);
    if (!b) return `no «${choice}»: ${words}`;
    b.click(); await wait(700);
    return words;
  };
  const remove = async (n, choice) => { row(n).querySelector('[title="Elimina da qui in giù"]').click(); return choose(choice); };
  const putBack = async () => { const b = [...document.querySelectorAll(".toast:not([data-leaving]) .toast-do")].at(-1); b?.click(); await wait(500); return !!b; };
  const linux = /Linux/i.test($("platformBadge").textContent), port = 21000 + (Date.now() % 9000);
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); startNewChat(); await wait(300);
    let r = await run([["write_file", { path: "del/one.txt", content: "one" }], ["write_file", { path: "del/list.txt", content: "a\nb" }]]);
    const s1 = await state();
    ok("the first message made its files", /one/.test(s1) && /a\\nb/.test(s1), [s1, r]);
    r = await run([["read_file", { path: "del/list.txt" }], ["edit_file", { path: "del/list.txt", old_string: "a", new_string: "CHANGED" }], ["write_file", { path: "del/new.txt", content: "new" }], ["write_file", { path: "srv/index.html", content: "<p>hi</p>" }],
      ["run_shell", { command: linux ? `python3 -m http.server ${port} -d srv` : `python -m http.server ${port} -d srv`, background: true }]]);
    const s2 = await state();
    ok("the second changed them", /CHANGED/.test(s2) && /new/.test(s2), [s2, r]);
    const jobs = async () => ((await invoke("shell_jobs")) || []).filter((j) => j.chat === currentChatId && j.running).length;
    const on = await jobs();

    let w = await remove(1, "Annulla");
    ok("thinking better of it changes nothing", users() === 2 && (await state()) === s2, w);
    ok("the window says which files", /list\.txt: torna com'era/.test(w) && /new\.txt: viene tolto/.test(w), w);
    w = await remove(1, "Solo i messaggi");
    ok("only the messages: the files stay", users() === 1 && (await state()) === s2, [w, await state()]);
    ok("they can be put back", (await putBack()) && users() === 2 && list().length === 4, list().length);
    w = await remove(1, "Messaggi e file");
    ok("messages and files", users() === 1 && list().length === 2 && (await state()) === s1, [w, await state(), s1]);
    ok("the server it had left running stops", !on || (await jobs()) === 0, [on, await jobs()]);
    const saved = JSON.stringify((await invoke("load_chats")) || "");
    ok("nothing of them in the saved chats", !/CHANGED/.test(saved), saved.length);

    // changing a message: the files too, or not
    r = await run([["write_file", { path: "del/new.txt", content: "second try" }]]);
    ok("again a file", /second try/.test(await state()), r);
    const change = async (n, calls, choice) => {
      row(n).querySelector("[data-edit]").click(); await wait(300);
      document.querySelector(".edit-box textarea").value = "calls " + JSON.stringify(calls);
      [...document.querySelectorAll(".edit-actions button")][1].click();
      const words = await choose(choice); await done();
      return words;
    };
    w = await change(1, [["write_file", { path: "del/one.txt", content: "third" }]], "Rimettili com'erano");
    ok("changed, with the files as they were", /third/.test(await state()) && !/second try/.test(await state()) && users() === 2, [w, await state()]);
    ok("the conversation of before stays, one press away", list().filter((m) => m.branches?.length === 2).length === 1, list().map((m) => m.branches?.length));
    w = await change(1, [["write_file", { path: "del/new.txt", content: "fourth" }]], "Lasciali così");
    ok("changed, on the files of now", /third/.test(await state()) && /fourth/.test(await state()), [w, await state()]);

    // the first message: nothing is left, and everything the agent did goes back
    const chat = currentChatId;
    w = await remove(0, "Messaggi e file");
    ok("the first one: the chat goes", currentChatId !== chat && !list().length && !savedChats.some((c) => c.id === chat), [w, currentChatId === chat]);
    ok("and nothing of the agent is left", (await state()) === "{}", await state());
    ok("the chat too can be put back", (await putBack()) && currentChatId === chat && users() === 2, [currentChatId === chat, users()]);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
