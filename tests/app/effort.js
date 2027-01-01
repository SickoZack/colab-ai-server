// How much the model thinks, in the real app: the menu has only what the model in use takes, and what is chosen there is what
// its server receives; the GPU, an API that lists its levels, and one that only says them when it refuses.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(50); } return false; };
  const last = () => messagesOf(currentChatId).at(-1) || {};
  /** A new chat with this level: what its server received. */
  const received = async (level) => {
    chooseEffort(level); await wait(150);
    startNewChat(); $("chatInput").value = "effort"; await sendChat();
    await till(() => !last().isStreaming && last().content);
    try { return JSON.parse(last().content); } catch (_) { return { said: last().content }; }
  };
  const menu = () => [...document.querySelectorAll("#effortMenu [data-effort]")].map((b) => b.dataset.effort).join(" ");
  try {
    I18N.setLang("it"); switchToTab("chat");
    for (const b of ["btnAgentMode", "btnWebSearch"]) if ($(b).getAttribute("aria-pressed") === "true") $(b).click();
    // the GPU: no levels of its own, so limits that its server respects
    await till(() => menu() === "off low medium high max");
    ok("GPU: limits in place of the levels", menu() === "off low medium high max" && /limiti/.test(document.querySelector(".effort-note")?.textContent), menu());
    const low = await received("low"), max = await received("max"), off = await received("off");
    ok("GPU: low", low.effort === "low" && low.budget === 1024 && low.thinking === true, low);
    ok("GPU: the highest has no limit", max.effort === "max" && max.budget === -1, max);
    ok("GPU: off", off.effort === "none" && off.budget === 0 && off.thinking === false, off);

    // an API that lists the levels of its models
    await invoke("providers_put", { provider: { id: "e", name: "Test", base: snap.activeUrl, key: "" } });
    await invoke("providers_models", { id: "e" }); await Providers.load();
    await Providers.choose("e|thinker"); await till(() => menu() === "low high max");
    ok("API: the levels of the model, and it cannot be switched off", menu() === "low high max", menu());
    const [a, b, c] = [await received("max"), await received("medium"), await received("off")];
    ok("API: the highest level leaves as it is", a.effort === "max" && a.budget == null && a.thinking == null, a);
    ok("API: one it does not have becomes the nearest, and the menu says so", b.effort === "high" && $("effortTxt").textContent !== "Medio", [b, $("effortTxt").textContent]);
    ok("API: off becomes the lowest", c.effort === "low", c);
    await Providers.choose("e|parrot"); await till(() => !menu());
    ok("API: a model that does not reason has no levels", !menu() && $("effortTxt").textContent === "Non ragiona" && (await received("high")).effort == null, [menu(), $("effortTxt").textContent]);

    // one that says nothing: its server is asked, and the menu is right before a word is written
    await Providers.choose("e|picky"); await till(() => menu() === "medium high");
    ok("API: nobody tells, the server is asked", menu() === "medium high", menu());
    const first = await received("low");
    ok("and a level it does not have becomes the nearest", first.effort === "medium", first);
    // one that wants a switch of its own
    await Providers.choose("e|switchy"); await till(() => menu() === "off on");
    ok("API: only on and off, found by itself", menu() === "off on", menu());
    const [dark, lit] = [await received("off"), await received("max")];
    ok("API: it is switched its own way", dark.switch === "disabled" && dark.effort == null && lit.switch === "enabled" && lit.effort == null, [dark, lit]);

    // the choice stays: also for the app, when it has forgotten it
    chooseEffort("high"); await wait(200); await invoke("set_reasoning_effort", { effort: "medium" }); await till(() => snap.reasoningEffort === "high", 4000);
    ok("the app is told again", snap.reasoningEffort === "high" && localStorage.reasoningEffort === "high", snap.reasoningEffort);
    await Providers.choose("");
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
