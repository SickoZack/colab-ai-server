// The bot in the real app, with server.py: its chat, a reminder, a job with all the tools done by itself, a yes and a no, a model whose
// credit is over, what is added while it works, the other chats left alone.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 1800)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const its = () => Bot.messages(), last = () => its().at(-1), top = () => $("botTopChat").textContent;
  const task = (t) => invoke("bot_put", { task: { id: "", device: "", title: "", what: "", remind: false, on: true, news: false, when: {}, ...t } }).then(() => Bot.load());
  const steps = (m) => (m?.toolSteps || []).map((s) => s.label);
  const say = async (t) => { $("chatInput").value = t; $("chatInput").dispatchEvent(new Event("input", { bubbles: true })); await sendChat(); };
  const over = (ms = 25000) => till(() => !Bot.state().doing && !answering() && last()?.role === "assistant", ms);
  const calls = (l) => `calls ${JSON.stringify(l)}`;
  try {
    I18N.setLang("it"); setPerm("auto"); await wait(300);
    await invoke("providers_put", { provider: { id: "t", name: "Test", base: snap.activeUrl, key: "", models: ["boss", "alpha", "poor", "worn"], ctxManual: 60000 } });
    await Providers.load(); await Providers.choose("t|boss");
    switchToTab("chat"); await say("hello"); await till(() => !answering() && messagesOf().length === 2); const other = currentChatId;
    document.querySelector('.nav-btn[data-tab="bot"]').click(); await wait(500);
    ok("the bot opens on its chat, off and empty", Bot.here() && $("tab-chat").classList.contains("active") && /Spento/.test(top()) && document.querySelectorAll(".bot-hello .bot-ideas button").length === 4, top());
    await say("hello");
    ok("writing to it switches it on, with the model of the chats", await till(() => Bot.state().settings.on && Bot.state().settings.brain === "t|boss"), Bot.state().settings);
    ok("it answers", await over() && last().content === "Done by boss." && last().to.length === 1, its());
    ok("the answer on the screen is one", document.querySelectorAll("#chatMessages .msg").length === 2 && !!$("chatMessages").querySelector(".msg.assistant .md-body")?.textContent.includes("Done by boss."), $("chatMessages").textContent);
    ok("it lives here, and the devices of the user are listed", Bot.state().here && Bot.state().places.length === 1 && Bot.state().places[0].me && /Su questo PC · boss/i.test(top()), [Bot.state().places, top()]);
    ok("its chat is not among the others", !JSON.parse(await invoke("load_chats")).some((c) => /^bot-/.test(c.id)), "");

    // a reminder: no model is asked
    await task({ remind: true, title: "Bread", what: "Buy the bread", when: { at: Date.now() + 2000 } });
    ok("the reminder arrives by itself, in its chat", await till(() => its().some((m) => m.content === "Buy the bread" && m.own && m.remind)), its());
    ok("with its label", await till(() => /Bread/.test(document.querySelector(".bot-tag.ring")?.textContent || ""), 3000), $("chatMessages").textContent);
    ok("once and for all: it is switched off", await till(() => Bot.state().tasks.find((t) => t.title === "Bread")?.on === false, 5000), Bot.state().tasks);

    // a job: its folder, the commands in the fence, the browser that stays behind
    const jobs = [["write_file", { path: "notes/a.md", content: "one" }], ["run_shell", { command: "echo $((6*7)) > notes/b.txt; cat notes/b.txt" }], ["write_file", { path: "notes/page.html", content: "<title>Page</title><h1>PAGE-bot</h1><button onclick=\"this.textContent='CLICK-bot'\">Press me</button>" }], ["preview_app", { path: "notes/page.html" }], ["browser_click", { press: "Press" }], ["browser_read", {}], ["read_file", { path: "notes/a.md" }]];
    await task({ title: "Everything", what: calls(jobs), when: { at: Date.now() + 1200 } });
    ok("while it works the page says so", await till(() => /Al lavoro: Everything/.test(top()) && document.querySelector(".bot-top.busy"), 9000), top());
    ok("and its steps are there as they happen", await till(() => $("chatMessages").querySelector(".work-timeline.live"), 9000), $("chatMessages").textContent.slice(-300));
    let shown = false;
    const seen = setInterval(() => { shown ||= bpOpen; }, 30);
    // where there is no fence (Windows) every command of the bot needs a yes
    const yes = setInterval(() => $("chatMessages").querySelector('.perm-card [data-allow="1"]:not([disabled])')?.click(), 250);
    const done = await till(() => its().some((m) => /^RESULTS/.test(m.content)), 45000);
    clearInterval(seen); clearInterval(yes);
    const job = its().find((m) => /^RESULTS/.test(m.content)), r = job ? JSON.parse(job.content.slice(7)) : [];
    ok("the job is done with the app's tools", done && /Bot.{1,2}notes.{1,2}a\.md/.test(r[0]) && /42/.test(r[1]) && /PAGE-bot/.test(r[3]) && /CLICK-bot/.test(r[5]) && /one/.test(r[6]), r);
    ok("the browser stays behind", !shown && !bpOpen, [shown, bpOpen]);
    ok("the chat has its steps, and whose job it is", steps(job).length >= 7 && job.title === "Everything" && job.own, [steps(job), job?.title]);

    // what needs a yes: asked in the chat, a no and a yes
    const answer = async (yes) => { await till(() => $("chatMessages").querySelector(".perm-card"), 15000); const c = $("chatMessages").querySelector(`.perm-card [data-allow="${yes ? 1 : 0}"]`); c?.click(); return !!c; };
    say(calls([["write_file", { path: "/etc/daemon-bot", content: "x" }]])); await wait(600);
    ok("outside of its folder it asks", await answer(false), $("chatMessages").textContent.slice(-300)); await over();
    ok("a no is a no", /NOT allow/.test(last().content), last().content);
    say(calls([["run_shell", { command: "git push" }]])); await wait(600); const asked = await answer(true); await over();
    ok("a yes, and it goes on", asked && !/NOT allow|nobody/.test(last().content) && steps(last()).some((s) => /^Consentito/.test(s)), [last().content, steps(last())]);

    // the credit is over: the model of reserve goes on
    await invoke("bot_set", { settings: { ...Bot.state().settings, brain: "t|poor" } }); await Providers.setBackup("t|alpha"); await Bot.load();
    Bot.go("set"); await wait(300);
    ok("the reserve is one for the chats and for the bot", /alpha/i.test(document.querySelector('[data-act="backup"]').textContent) && Providers.backup() === "t|alpha", document.querySelector('[data-act="backup"]').textContent);
    Bot.go("chat"); await wait(300); await say("calls []"); await over();
    ok("another model takes its place, and it says so", steps(last()).some((s) => /Crediti finiti su Test: continuo con alpha/.test(s)), [last().content, steps(last())]);
    await Providers.setBackup("t|worn"); await say("calls []"); await over();
    ok("when the reserve stops too, the chosen model is not hidden", last().failed && /^Non ci sono riuscito\. Crediti finiti su Test\. Neanche il modello di riserva può rispondere: Limite di oggi raggiunto su Test\./.test(last().content) && (last().toolSteps || []).some((s) => /Insufficient credits/.test(s.detail || "")), [last().content, last().toolSteps]);
    await Providers.setBackup(""); await say("calls []"); await over();
    ok("without a reserve it is said in words, and can be asked again", last().failed && /^Non ci sono riuscito\. Crediti finiti su Test\./.test(last().content) && await till(() => $("chatMessages").querySelector(".bot-again"), 3000), last());
    await invoke("bot_set", { settings: { ...Bot.state().settings, brain: "t|boss" } }); await Bot.load(); const n = its().length;
    $("chatMessages").querySelector(".bot-again").click(); await till(() => !last().failed && last().role === "assistant");
    ok("the second try takes the place of the first", its().length === n && last().content === "RESULTS[]", [its().length, n, last().content]);

    // it gives itself a task, and its card is in the chat
    await say(calls([["bot_task", { action: "add", kind: "remind", title: "Tea", what: "The tea is ready", in_minutes: 30 }], ["bot_task", { action: "list" }]])); await over(); await till(() => Bot.state().tasks.some((t) => t.title === "Tea"), 3000);
    ok("asked in the chat, it gives itself a task", /Tea.{1,12}once/.test(last().content) && Bot.state().tasks.some((t) => t.title === "Tea" && t.remind), [last().content, Bot.state().tasks.map((t) => t.title)]);
    ok("and its card is under the answer", await till(() => /Tea/.test(document.querySelector(".bot-card")?.textContent || ""), 4000), $("chatMessages").textContent.slice(-300));

    // added while it works, then stopped
    say("slow 60 word"); await till(() => answering() && /word3/.test($("chatMessages").textContent)); say("calls []"); await wait(400);
    ok("what is added is in the chat at once", its().at(-1).content === "calls []" && [...$("chatMessages").querySelectorAll(".msg.user")].at(-1).textContent === "calls []" && answering(), its().slice(-3));
    await till(() => !Bot.state().doing && !answering() && its().at(-1).role === "assistant", 20000);
    ok("and gets its answer", its().filter((m) => m.role === "user").every((u) => its().some((a) => (a.to || []).includes(u.id))), its().slice(-4));
    say("slow 200 stop"); await till(() => /stop5/.test($("chatMessages").textContent)); $("chatInput").value = ""; await sendChat(); await over();
    ok("Stop stops it, and what it had written stays", last().halted && /stop3/.test(last().content) && !/end\./.test(last().content), last());

    // a switch at the end of its page takes the focus (coming back from the memories): the page stays where it is
    Bot.go("set"); await wait(600); document.querySelector(".bot-scroll").scrollTop = 99999;
    [...document.querySelectorAll("#botBody input")].at(-1)?.focus(); await wait(200);
    const pushed = []; for (let e = $("tab-bot"); e; e = e.parentElement) { e.scrollTop = 400; if (e.scrollTop) pushed.push(e.id || e.className); }
    ok("nothing pushes the whole page out of sight", !pushed.length && $("botTopPage").getBoundingClientRect().top >= 0, pushed);
    Bot.openChat(); await wait(400);

    // the other chats
    document.querySelector('.nav-btn[data-tab="chat"]').click(); await wait(400);
    ok("the other chats are as they were", currentChatId === other && !Bot.here() && messagesOf().length === 2 && !$("tab-chat").classList.contains("of-bot"), [currentChatId, other, messagesOf().length]);
    await Providers.choose("t|alpha"); await say("hello"); await till(() => !answering());
    ok("with their model", messagesOf().at(-1).content === "Done by alpha.", messagesOf().at(-1));
    const before = its().length; Bot.openChat(); await wait(500); await invoke("bot_unsay", { ids: null }); await till(() => !its().length, 4000);
    ok("the chat of the bot can start over", before > 10 && !its().length && !!document.querySelector(".bot-hello"), [before, its().length]);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
