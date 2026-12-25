// Two devices (devices.sh), the first: the bot lives here. It answers what is written on the second (bot2.js).
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1500)}`);
  const till = async (f, ms = 30000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const its = () => Bot.messages();
  try {
    I18N.setLang("it"); setPerm("auto"); await wait(300);
    await invoke("providers_put", { provider: { id: "t", name: "Test", base: snap.activeUrl, key: "", models: ["boss", "alpha"], ctxManual: 60000 } });
    await Providers.load(); await Providers.choose("t|boss");
    await invoke("bot_set", { settings: { ...Bot.state().settings, on: true, brain: "t|boss", wake: 0, quiet: false } }); await Bot.load();
    await invoke("sync_chats");
    ok("it lives here", Bot.state().here && Bot.state().homeOn, Bot.state());
    ok("the other device appears in the list", await till(() => Bot.state().places.length === 2, 40000), Bot.state().places);
    ok("what is written there arrives here and is answered", await till(() => its().some((m) => m.role === "assistant" && /w159 end\./.test(m.content)), 60000), its());
    ok("the message says where it was written", its()[0]?.by && its()[0].by !== Bot.state().device, its()[0]);
    ok("the job given there is done here", await till(() => its().some((m) => m.title === "Far job" && m.by === Bot.state().device), 60000), its().map((m) => [m.title, m.by]));
    ok("the yes given there is good here", await till(() => its().some((m) => (m.toolSteps || []).some((s) => /^Consentito/.test(s.label))), 60000), its().slice(-2));
    await till(() => its().at(-1).content === "bye" || its().some((m) => m.content === "calls []"), 20000); await wait(3000);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
