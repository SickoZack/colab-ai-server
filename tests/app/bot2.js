// Two devices (devices.sh), the second: the bot lives on the other one (bot1.js). It is written to from here, and followed live.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1500)}`);
  const till = async (f, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const its = () => Bot.messages(), top = () => $("botTopChat").textContent, shown = () => $("chatMessages").textContent;
  const say = async (t) => { $("chatInput").value = t; $("chatInput").dispatchEvent(new Event("input", { bubbles: true })); await sendChat(); };
  try {
    I18N.setLang("it"); setPerm("auto"); await wait(300);
    ok("the bot of the other device is here too", await till(async () => { await invoke("sync_chats").catch(() => {}); await Bot.load(); await wait(500); return Bot.state().settings.on && !Bot.state().here; }, 40000), Bot.state());
    await Providers.load(); Bot.openChat(); await wait(400);
    ok("and it says where it lives", await till(() => /Sul PC · boss/i.test(top()), 15000), top());
    let live = false, passed = false; const eye = setInterval(() => { live ||= /w\d+ /.test(shown()) && answering(); passed ||= /Lo passo al PC|Ci pensa il PC/.test(top()); }, 40);
    const t0 = Date.now(); say("slow 160 w");
    ok("the message is in the chat at once", await till(() => /slow 160 w/.test(shown()), 2000), shown());
    ok("the answer comes from the other device", await till(() => its().some((m) => /w159 end\./.test(m.content) && m.by !== Bot.state().device), 45000), its());
    clearInterval(eye); out.push(`   (${((Date.now() - t0) / 1000).toFixed(1)} s, eight of them to write it)`);
    ok("it said who was working, and was seen while it was written", passed && live, [passed, live]);
    ok("at the end it is there once", await till(() => !answering() && (shown().match(/w159 end\./g) || []).length === 1, 8000), shown());
    await invoke("bot_put", { task: { id: "", title: "Far job", what: "hello", remind: false, news: false, on: true, when: { at: Date.now() + 4000 } } }); await Bot.load();
    ok("a job given here is done there, and told here", await till(() => its().some((m) => m.title === "Far job" && m.by !== Bot.state().device && m.content === "Done by boss."), 45000), its().map((m) => [m.title, m.by]));
    ok("only once", its().filter((m) => m.title === "Far job").length === 1, "");
    say(`calls ${JSON.stringify([["run_shell", { command: "git push" }]])}`);
    ok("its question comes here", await till(() => $("chatMessages").querySelector(".perm-card"), 40000), shown().slice(-300));
    $("chatMessages").querySelector('.perm-card [data-allow="1"]')?.click();
    ok("and the yes goes there", await till(() => its().some((m) => (m.toolSteps || []).some((s) => /^Consentito/.test(s.label))), 30000), its().slice(-2));
    say("calls []"); ok("again", await till(() => its().at(-1).content === "RESULTS[]", 30000), its().slice(-2));
    ok("no chat of the bot among the others", !savedChats.some((c) => Bot.isChat(c.id)) && !remote.has("bot-main"), savedChats.map((c) => c.id));
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
