// The agent makes a program with a window, opens it on its own screen and uses it, in the real app with server.py. The user
// sees it in the panel, and puts a hand on it. Only on Linux.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const colours = () => { const d = $("spCanvas").getContext("2d").getImageData(0, 0, 1280, 800).data, s = new Set(); for (let i = 0; i < d.length; i += 4 * 97) s.add(d[i] << 16 | d[i + 1] << 8 | d[i + 2]); return s.size; };
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); await wait(300);
    ok("no screen, no button", $("btnScreen").hidden && $("screenPanel").hidden);
    startNewChat(); $("chatInput").value = "window"; await sendChat(); const id = currentChatId;
    const last = () => messagesOf(id).at(-1) || {};
    ok("the panel opens by itself", await till(() => !$("screenPanel").hidden, 45000), [last().content, (last().toolSteps || []).map((s) => s.label + s.detail)]);
    ok("the picture is there", await till(() => colours() > 8, 8000), colours());
    ok("with the name of the window", await till(() => $("spTitle").textContent === "Rubrica di prova", 4000), $("spTitle").textContent);
    const c = $("spCanvas").getBoundingClientRect(), p = $("screenPanel").getBoundingClientRect();
    ok("whole, in its panel", c.width > 200 && Math.abs(c.width / c.height - 1.6) < 0.02 && c.left >= p.left && c.right <= p.right && c.bottom <= p.bottom, [c, p]);
    // the user, while the agent waits: a click on the drawing, and a key
    ok("the agent has saved", await till(() => (last().toolSteps || []).some((s) => s.kind === "window" && /salvato/.test(s.detail || "")), 30000), (last().toolSteps || []).map((s) => s.label));
    const all = (last().toolSteps || []).map((s) => s.detail).join("\n"), [, x, y] = /dove tela (\d+) (\d+)/.exec(all) || [];
    const at = { clientX: c.left + (x * c.width) / 1280, clientY: c.top + (y * c.height) / 800, pointerId: 1, bubbles: true, cancelable: true };
    $("spCanvas").setPointerCapture = () => {};
    for (const [kind, button] of [["pointermove", 0], ["pointerdown", 0], ["pointerup", 0]]) { $("spCanvas").dispatchEvent(new PointerEvent(kind, { ...at, button })); await wait(60); }
    $("spCanvas").dispatchEvent(new KeyboardEvent("keydown", { key: "F7", bubbles: true, cancelable: true }));
    $("spCanvas").dispatchEvent(new KeyboardEvent("keydown", { key: "S", ctrlKey: true, shiftKey: true, bubbles: true, cancelable: true }));
    // × only hides while the agent works
    $("spClose").click(); await wait(300);
    ok("while the agent works × only hides", $("screenPanel").hidden && !$("btnScreen").hidden && (await invoke("agent_screens")).length === 1);
    ok("the room goes back to the chat", !document.querySelector(".app-shell").classList.contains("browser-open"));
    await wait(1200); ok("and it does not come back by itself", $("screenPanel").hidden);
    $("btnScreen").click(); await wait(500);
    ok("the button brings it back", !$("screenPanel").hidden && colours() > 8);
    ok("the answer ends", await till(() => /RESULTS/.test(last().content || "") && !last().isStreaming, 60000), [last().content, (last().toolSteps || []).map((s) => s.label)]);
    const [open, look, type, click, fly, wait4, cat, stop] = JSON.parse((last().content || "RESULTS[]").split("RESULTS")[1]);
    const has = (t, ...l) => l.every((w) => (t || "").includes(w));
    ok("the model is told of the window", has(open, "«Rubrica di prova»", "(in front)", "On your screen, 1280x800") && has(open + look, "dove salva"), [open, look]);
    ok("a model that does not see is told so", has(open, "does not see pictures"), open);
    ok("what changes is told", has(type, "Changed since the last picture") && has(click, "salvato"), [type, click]);
    ok("a wrong action is explained", has(fly, "no action `fly`", "double_click"), fly);
    ok("the hands of the user arrive", /giu 1 \d+ \d+/.test(wait4) && has(wait4, "tasto F7", "tasto S ctrl"), wait4);
    ok("the file is right, and other commands have no screen", has(cat, "Lina Verdi", "DISPLAY=\n") || /DISPLAY=\s*$/.test(cat.trim()), cat);
    ok("it is stopped as any other", has(stop, "fermato"), stop);
    ok("the steps say what was done", ["Scrivo nella finestra: Lina Verdi", "Clicco nella finestra", "Guardo la finestra"].every((l) => last().toolSteps.some((s) => s.label === l)), last().toolSteps.map((s) => s.label));
    ok("no question was needed", !last().toolSteps.some((s) => s.kind === "approval"), last().toolSteps.map((s) => s.label));
    ok("with nothing open the screen goes off", await till(async () => !(await invoke("agent_screens")).length && $("btnScreen").hidden && $("screenPanel").hidden, 30000));
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
