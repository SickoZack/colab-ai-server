// The agent makes an app with some faults and tries it, in the real app with server.py: what comes back to the model.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("full"); await wait(300);
    startNewChat(); $("chatInput").value = "tryapp"; await sendChat(); const id = currentChatId;
    const last = () => messagesOf(id).at(-1) || {};
    ok("the panel opens by itself", await till(() => !$("browserPanel").hidden, 45000), $("browserPanel").hidden);
    ok("the answer ends", await till(() => /RESULTS/.test(last().content || "") && !last().isStreaming, 75000), [last().content, (last().toolSteps || []).map((s) => s.label)]);
    const [phone, count, broken, ask, name, desktop, count2, scrolled, bad, notPage, again, story] = JSON.parse((last().content || "RESULTS[]").split("RESULTS")[1]);
    const has = (t, ...l) => l.every((x) => (t || "").includes(x));
    ok("modules and data load, as on a real site", has(phone, "42 orders", "http://127.0.0.1:") && /shop[\\/]index\.html/.test(phone), phone);
    ok("the errors of the console come back", has(phone, "Not loaded: /missing.png", "GET /missing.json → 404"), phone);
    ok("what is wrong is said", has(phone, "scrolls sideways", 'Field without a label: <input#name>', "little contrast", "Picture not shown: /missing.png"), phone);
    ok("on a phone it is as wide as a phone", has(phone, "width 390"), phone);
    ok("a click works", has(count, "count 1", "Console, new messages ---\nnothing"), count);
    ok("an error after a click comes back", has(broken, "the button is broken", "app.js"), broken);
    ok("a question of the page does not stop it", has(ask, "answer true", 'confirm("Sure?") → true'), ask);
    ok("text is written", has(name, "hello Lina Verdi"), name);
    ok("on a computer it is as wide as a computer", has(desktop, "width 1280") && !/sideways/.test(desktop), desktop);
    ok("a click works where the page is made smaller", has(count2, "count 1"), count2);
    ok("only the web can be opened", has(bad, "Errore") && !/URL:/.test(bad), bad);
    ok("only pages are tried", has(notPage, "non è una pagina"), notPage);
    ok("back to the phone", has(again, "width 390"), again);
    ok("a link on two lines is pressed where it is", has(story, "the story is open"), story);
    ok("and is not taken for something covered", !/cannot be pressed/.test(phone), phone);
    const con = await invoke("agent_browser_console"); ok("the panel can show the console", con?.file?.endsWith("index.html") && con.log.some((x) => x.kind === "error"), con);
    ok("the steps say what was tried", (last().toolSteps || []).some((s) => s.label === "Provo l'app: shop · telefono"), (last().toolSteps || []).map((s) => s.label));
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
