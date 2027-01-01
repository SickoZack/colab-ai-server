// A provider nobody knows, added like a person would, in the real app: from its site and a key the app finds where it answers, how
// much its models hold, who makes pictures and films, and how they are asked. Then the page of the pictures works with it.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 25000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const write = (id, t) => { const x = $(id); x.value = t; x.dispatchEvent(new Event("input", { bubbles: true })); };
  /** How many times it was asked for a picture or a film, and whether the last time was right: told by the sides of a picture. */
  const asked = () => new Promise((r) => { const i = new Image(); i.onload = () => r([i.naturalWidth - 1, i.naturalHeight === 2]); i.onerror = () => r([-1, false]); i.src = `${snap.activeUrl}/flame/asked/${Date.now()}`; });
  try {
    I18N.setLang("it"); await till(() => snap?.activeUrl);
    // typed: only the site of the provider
    Providers.openSheet(); write("provFind", `${snap.activeUrl}/flame/ai/v3/chat/completions`);
    $("provBody").querySelector("[data-base]").click(); await wait(100);
    write("provKey", "wrong"); $("provSave").click();
    ok("a wrong key is told", await till(() => /non ha accettato la chiave/.test($("provBody").textContent)), $("provBody").textContent);
    write("provKey", "flame-key-12345"); write("provName", "Flame"); $("provSave").click();
    ok("it is connected", await till(() => /Collegato/.test($("provBody").textContent) && Makers.of(Providers.all()[0])?.busy === false), $("provBody").textContent);
    const p = Providers.all()[0], text = $("provBody").textContent;
    ok("the app says what it found", /1 per la chat/.test(text) && /1 per le immagini/.test(text) && /1 per i video/.test(text), text);
    ok("the models are told apart", JSON.stringify([p.models.slice().sort(), p.img, p.vid]) === JSON.stringify([["flame-draw", "flame-talk"], ["flame-draw"], ["flame-film"]]), [p.models, p.img, p.vid]);
    ok("the key is not in the page", !JSON.stringify(await invoke("providers_get")).includes("flame-key") && !document.body.innerHTML.includes("flame-key"));
    $("provClose").click();

    // the chat: how much it holds, and how it reasons
    await Providers.choose(`${p.id}|flame-talk`); switchToTab("chat"); $("ctxPill").click(); await wait(200);
    ok("the context is the one of the model", /\/ 1M/.test($("ctxLabel").textContent) && /provider/.test($("ctxFromTxt").textContent), [$("ctxLabel").textContent, $("ctxFromTxt").textContent]);
    const t = await invoke("model_reasoning_levels").catch((e) => String(e));
    ok("the levels are the ones of the model", JSON.stringify(t?.levels) === '["low","high"]', t);
    await Providers.setSize(500000); ok("the user can correct it", /\/ 500k/.test($("ctxLabel").textContent), $("ctxLabel").textContent);
    await Providers.setSize(0); ok("and take it back", /\/ 1M/.test($("ctxLabel").textContent), $("ctxLabel").textContent); $("ctxPill").click();

    for (const b of ["btnAgentMode", "btnWebSearch"]) if ($(b).getAttribute("aria-pressed") === "true") $(b).click();
    startNewChat(); $("chatInput").value = "hi"; await sendChat(); const said = () => messagesOf(currentChatId).at(-1) || {};
    ok("it answers in the chat, with its key", await till(() => !said().isStreaming && /hello from the flame/.test(said().content || "")), said().content);

    // pictures
    switchToTab("media"); await wait(300);
    ok("the page asks who makes them", !!$("mediaEmpty").querySelector('[data-do="pick"]') && $("imgStudio").hidden, $("mediaEmpty").textContent);
    $("mediaMaker").click(); ok("its models are in the list", await till(() => [...$("pkBody").querySelectorAll(".pk-row b")].some((b) => b.textContent === "Flame Draw")), $("pkBody")?.textContent);
    [...$("pkBody").querySelectorAll(".pk-row")].find((b) => /Flame Draw/.test(b.textContent)).click();
    ok("the studio is ready", await till(() => !$("imgStudio").hidden && /Flame Draw/.test($("mediaName").textContent)), [$("mediaName").textContent, $("mediaStatus").textContent, $("mediaEmpty").textContent]);
    [...$("stAspects").children].find((b) => b.dataset.aspect === "16:9").click(); write("stPrompt", "a lighthouse"); $("stGo").click();
    ok("a picture is made", await till(() => /Immagine pronta/.test($("stProgTitle").textContent)), $("stProgTitle").textContent);
    const list = await invoke("media_local_list"), one = list[0];
    ok("it is in the gallery with its real size and its cost", one && one.width === 1280 && one.height === 720 && one.cost === 0.03 && /Flame Draw/.test(one.model), one);
    ok("the page says what it cost", /0,03 \$/.test($("stProgMeta").textContent), $("stProgMeta").textContent);
    ok("its small picture is light", await till(async () => (await invoke("media_local_read", { name: one.name, thumb: true })).startsWith("/9j/")));
    let l = await asked();
    ok("a refusal taught the size, and only the good request was paid", l[0] === 2 && l[1], l);
    $("stGo").click(); await till(() => $("stGo").hidden, 3000);
    ok("another one", await till(async () => (await invoke("media_local_list")).length === 2), $("stProgTitle").textContent);
    l = await asked(); ok("the second time it is right at once", l[0] === 3 && l[1], l);

    // films
    $("mediaKind").querySelector('[data-kind="video"]').click(); await wait(200);
    ok("films have a maker of their own", !!$("mediaEmpty").querySelector("[data-do]") && $("imgStudio").hidden, $("mediaEmpty").textContent);
    await Providers.chooseMaker(`${p.id}|flame-film`, true); await till(() => !$("imgStudio").hidden);
    write("stPrompt", "waves"); $("stGo").click();
    ok("the film is followed until it is ready", await till(() => /Video pronto/.test($("stProgTitle").textContent), 40000), $("stProgTitle").textContent);
    const film = (await invoke("media_local_list"))[0];
    ok("the film is in the gallery", /\.webm$/.test(film.name), film);
    // the same makers for the chat
    const r = await invoke("api_image_generate", { prompt: "a boat", width: null, height: null }).catch((e) => String(e));
    ok("the chat makes pictures with it too", r?.names?.length === 1 && /Flame Draw \(Flame\)/.test(r.model), r);
    await invoke("providers_delete", { id: p.id }); await Providers.load(); await wait(200);
    ok("removed, no choice of it is left", !Providers.mediaTarget(false) && !Providers.mediaTarget(true) && $("imgStudio").hidden, [Providers.mediaTarget(false), Providers.mediaTarget(true)]);

    // one that only makes pictures: nobody to talk to, and everything is in the description it publishes
    Providers.openSheet(); write("provFind", `${snap.activeUrl}/forge`); $("provBody").querySelector("[data-base]").click(); await wait(100);
    write("provKey", "wrong"); $("provSave").click();
    ok("its wrong key is told too", await till(() => /non ha accettato la chiave/.test($("provBody").textContent)), $("provBody").textContent);
    write("provKey", "forge-key-6789"); write("provName", "Forge"); $("provSave").click();
    ok("a provider without a chat is connected", await till(() => /Collegato/.test($("provBody").textContent) && Makers.of(Providers.all()[0])?.busy === false && /2 per le immagini/.test($("provBody").textContent)), $("provBody").textContent);
    const f = Providers.all()[0]; ok("nothing of it is offered for the chat", !f.models.length && !/per la chat/.test($("provBody").textContent), [f.models, $("provBody").textContent]); $("provClose").click();
    ok("its models have a name to read", JSON.stringify(Makers.list(f, false).map((m) => m.name).sort()) === JSON.stringify(["Forge 2 Image Flash", "Forge 2 Image Pro"]), Makers.list(f, false));
    $("mediaKind").querySelector('[data-kind="image"]').click(); await Providers.chooseMaker(`${f.id}|forge-2-image-pro`, false); await till(() => !$("imgStudio").hidden && /Forge 2/.test($("mediaName").textContent));
    write("stPrompt", "a forge"); [...$("stAspects").children].find((b) => b.dataset.aspect === "16:9").click(); $("stGo").click(); await till(() => $("stGo").hidden, 3000);
    ok("it makes a picture", await till(async () => /Forge 2/.test((await invoke("media_local_list"))[0]?.model || "")), [$("stProgTitle").textContent, $("stProgMeta").textContent]);
    const last = (await invoke("media_local_list"))[0]; ok("as it was asked", last.width === 1280 && last.height === 720 && last.cost === 0.05, last);
    await invoke("providers_delete", { id: f.id }); await Providers.load();

    // the best known ones, to start with a touch: two services of the same house are both there, also when one is connected
    const tiles = () => { Providers.openSheet(); const l = [...$("provBody").querySelectorAll(".pk-tile")].map((b) => b.dataset.name); return l; };
    const all = tiles(); ok("Vercel and the two of OpenCode are there", ["Vercel", "OpenCode", "OpenCode Go"].every((n) => all.includes(n)), all);
    const cut = [...$("provBody").querySelectorAll(".pk-tile b, .pk-tile small")].filter((x) => x.scrollWidth > x.clientWidth + 1).map((x) => x.textContent); ok("no name is cut", !cut.length, cut);
    [...$("provBody").querySelectorAll(".pk-tile")].find((b) => b.dataset.name === "OpenCode Go").click(); await wait(100);
    ok("a touch writes its address", $("provBase").value === "https://opencode.ai/inference/go/openai/v1" && $("provName").value === "OpenCode Go", [$("provBase").value, $("provName").value]); $("provClose").click();
    await invoke("providers_put", { provider: { id: "oc", name: "OpenCode", base: "https://opencode.ai/inference/openai/v1", key: "", models: ["x"] } }); await Providers.load();
    const left = tiles(); ok("one connected does not hide the other", !left.includes("OpenCode") && left.includes("OpenCode Go"), left); $("provClose").click();
    await invoke("providers_delete", { id: "oc" }); await Providers.load();
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
