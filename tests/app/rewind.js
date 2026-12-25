// «Riavvolgi» in the real app, pressing its buttons: the files the agent has made, changed, renamed and deleted go back,
// also the ones of its commands and of a helper; the ones of the user stay as they are.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1500)}`);
  const list = () => messagesOf(currentChatId), last = () => list().at(-1) || {};
  // the files that are there, with their text (null = it is not there)
  const ws = await invoke("get_workspace_dir");
  const read = async (f) => { try { return (await invoke("read_file_preview", { path: `${ws}/${f}` })).trim(); } catch (_) { return null; } };
  const folders = async (d = "") => (await invoke("list_folders", { path: ws + d })).dirs.map((x) => x.name);
  const state = async () => { const s = {}; for (const f of ["casa/uno.txt", "casa/due.txt", "elenco.txt", "foto.txt", "dati/x.csv", "dati/y.csv", "nuova/z.txt", "gamma.txt", "mio.txt"]) { const t = await read(f); if (t !== null) s[f] = t; } s.folders = (await folders()).filter((d) => d !== "allegati").join(","); return s; };
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const run = async (calls) => {
    $("chatInput").value = "calls " + JSON.stringify(calls); await sendChat();
    for (const t = Date.now(); Date.now() - t < 40000;) {
      const b = document.querySelector('[data-allow="1"]'); if (b) b.click();
      if (!last().isStreaming && /RESULTS/.test(last().content || "")) break;
      await wait(60);
    }
    await wait(300);
    return last().content || "";
  };
  // the button under the message of the user, then the choice in the window that opens
  const back = async (n, choice) => {
    for (let i = 0; i < 60 && document.querySelector(".choice-item"); i++) await wait(50); // the window of before has gone
    const users = [...document.querySelectorAll("#chatMessages .user-tools")];
    const b = users[n]?.querySelector('[title="Riavvolgi a qui"]');
    if (!b) return `no button (${users.length})`;
    b.click();
    for (let i = 0; i < 40 && !document.querySelector(".choice-item"); i++) await wait(50);
    const hint = document.querySelector(".choice-hint")?.textContent || "";
    const c = [...document.querySelectorAll(".choice-item")].find((x) => x.querySelector(".choice-name").textContent === choice);
    if (!c) { document.querySelector('.confirm-card [data-r="x"]')?.click(); return "no choice: " + hint; }
    c.click();
    for (let i = 0; i < 100 && document.querySelector(".choice-item"); i++) await wait(50);
    await wait(700);
    return hint;
  };
  // the same work for bash and for PowerShell
  const linux = /Linux/i.test($("platformBadge").textContent), sh = (a, b) => ({ command: linux ? a : b });
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); subagentsEnabled = true; startNewChat(); await wait(300);
    const s0 = await state();
    let r = await run([["write_file", { path: "casa/uno.txt", content: "uno" }], ["write_file", { path: "elenco.txt", content: "a\nb" }], ["run_shell", sh("mkdir -p dati && echo 1 > dati/x.csv && printf vero > foto.txt", "New-Item -ItemType Directory dati | Out-Null; Set-Content dati/x.csv 1; Set-Content foto.txt vero")]]);
    const s1 = await state();
    ok("the first message made its files", s1["casa/uno.txt"]?.includes("uno") && s1["dati/x.csv"]?.includes("1") && s1["foto.txt"]?.includes("vero"), [s1, r]);
    r = await run([["read_file", { path: "elenco.txt" }], ["edit_file", { path: "elenco.txt", old_string: "a", new_string: "CAMBIATO" }], ["run_shell", sh("rm foto.txt; mv dati/x.csv dati/y.csv; echo 2 >> dati/y.csv; mkdir nuova; echo z > nuova/z.txt", "Remove-Item foto.txt; Move-Item dati/x.csv dati/y.csv; Add-Content dati/y.csv 2; New-Item -ItemType Directory nuova | Out-Null; Set-Content nuova/z.txt z")], ["write_file", { path: "casa/due.txt", content: "due" }]]);
    const s2 = await state();
    ok("the second changed, renamed and deleted", s2["elenco.txt"]?.includes("CAMBIATO") && !s2["foto.txt"] && !s2["dati/x.csv"] && s2["dati/y.csv"] && s2["nuova/z.txt"], [s2, r]);
    r = await run([["run_subagents", { tasks: [{ role: "helper", task: "file gamma.txt" }] }]]);
    const s3 = await state();
    ok("a helper made a file", s3["gamma.txt"]?.includes("gamma"), [s3, r]);

    let h = await back(2, "Chat e file");
    ok("back to before the helper", same(await state(), s2) && list().filter((m) => m.role === "user").length === 2, [h, await state(), s2]);
    ok("the window said which file", /gamma\.txt/.test(h), h);
    h = await back(1, "Solo i file");
    ok("only the files of the second", same(await state(), s1) && list().filter((m) => m.role === "user").length === 2, [h, await state(), s1]);
    ok("it said what comes back and what goes", /elenco\.txt: torna com'era/.test(h) && /foto\.txt: torna com'era/.test(h) && /y\.csv: viene tolto/.test(h), h);
    r = await run([["write_file", { path: "casa/due.txt", content: "ancora" }]]);
    h = await back(2, "Solo la chat");
    ok("only the chat: the file stays", (await read("casa/due.txt"))?.includes("ancora"), h);
    h = await back(0, "Chat e file");
    const end = await state();
    ok("back to the beginning: nothing of the agent is left", !end["casa/uno.txt"] && !end["elenco.txt"] && !end["foto.txt"] && !end["dati/x.csv"], [h, end, s0]);
    ok("the folders it had made go too", end.folders === (end["casa/due.txt"] ? "casa" : s0.folders), [end, s0]);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
