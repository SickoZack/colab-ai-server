// What is made in a chat is seen in the chat: a picture and a film made by the agent, big in the answer, read straight from the disk
// (the address `gallery:`), opened on the whole screen, and still there when the chat is opened again.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 25000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const write = (id, t) => { const x = $(id); x.value = t; x.dispatchEvent(new Event("input", { bubbles: true })); };
  const loads = (src) => new Promise((r) => { const i = new Image(); i.onload = () => r(i.naturalWidth); i.onerror = () => r(0); i.src = src; });
  setTimeout(() => { window.__report ||= `${out.join("\n")}\nNO it stopped here`; }, 80000);
  try {
    I18N.setLang("it"); await till(() => snap?.activeUrl);
    Providers.openSheet(); write("provFind", `${snap.activeUrl}/flame/ai/v3`); $("provBody").querySelector("[data-base]").click(); await wait(100);
    write("provKey", "flame-key-12345"); write("provName", "Flame"); $("provSave").click();
    await till(() => /Collegato/.test($("provBody").textContent) && Makers.of(Providers.all()[0])?.busy === false); $("provClose").click();
    const p = Providers.all()[0]; await Providers.chooseMaker(`${p.id}|flame-draw`, false); await Providers.chooseMaker(`${p.id}|flame-film`, true);
    switchToTab("chat"); setPerm("full"); if ($("btnAgentMode").getAttribute("aria-pressed") !== "true") $("btnAgentMode").click();
    startNewChat(); $("chatInput").value = `calls ${JSON.stringify([["generate_image", { prompt: "a lighthouse", width: 1280, height: 720 }], ["generate_video", { prompt: "waves" }]])}`; await sendChat();
    const id = () => chatHistory.at(-1)?.id, box = () => document.querySelector(`#chatMessages [data-msg-id="${id()}"] .cm`), pics = () => [...(box()?.querySelectorAll(".cm-one") || [])];
    ok("the picture is there while the agent is still at work", await till(() => pics().length >= 1 && chatHistory.at(-1).isStreaming), [chatHistory.at(-1)?.toolSteps?.map((s) => [s.label, s.detail, s.done])]);
    ok("then the film", await till(() => pics().length === 2 && !chatHistory.at(-1).isStreaming, 60000), [pics().length, chatHistory.at(-1)?.toolSteps?.map((s) => [s.label, s.detail, s.done])]);
    const m = chatHistory.at(-1), names = Pics.made(m), [one, film] = names;
    ok("the model is told that the user sees them, the user is not", /The user already sees it/.test(m.content) && !m.toolSteps.some((s) => /already sees it/.test(s.detail || "")), [m.content.slice(0, 500), m.toolSteps.map((s) => s.detail)]);
    const img = () => box().querySelector("img.cm-l");
    ok("the whole picture, from its own address", await till(() => img()?.naturalWidth === 1280 && img().classList.contains("on")) && /^(gallery:|https?:\/\/gallery\.localhost)/.test(img().src), [img()?.src.replace(/[0-9a-f]{32}/, "…"), img()?.naturalWidth]);
    ok("the shape of the picture, before it comes", box().querySelector(".cm-one").style.getPropertyValue("--r") === "1.7778" && Studio.entry(one)?.prompt === "a lighthouse", [box().querySelector(".cm-one").getAttribute("style"), Studio.entry(one)]);
    const word = img().src.match(/[0-9a-f]{32}/)[0], other = "0".repeat(32);
    ok("only with the word", (await loads(img().src + "?")) > 0 && (await loads(img().src.replace(word, other))) === 0 && (await loads(img().src.replace(`${word}%2F`, ""))) === 0);
    ok("nothing else of the app", (await loads(window.__TAURI__.core.convertFileSrc(`${word}/../prefs.json`, "gallery"))) === 0 && !(await fetch(window.__TAURI__.core.convertFileSrc(`${word}/index.json%00`, "gallery")).then((r) => r.ok, () => false)));
    ok("no path is written in the answer as the app shows it", ![...document.querySelectorAll(".cm, .activity-summary")].some((e) => /generati/.test(e.innerText)));
    ok("nothing to undo for a picture", $("btnUndoEdit").hidden || !/edit|\(/.test($("btnUndoEdit").textContent), $("btnUndoEdit").textContent);

    // the film plays where it is
    ok("the film has its first moment", await till(() => box().querySelector(".cm-film img.cm-s")?.naturalWidth > 0), box().querySelector(".cm-film")?.innerHTML.slice(0, 200));
    box().querySelector(".cm-film").click(); const v = () => box().querySelector("video");
    ok("the film plays in the answer", await till(() => v()?.readyState >= 2 && v().videoWidth > 0), [v()?.readyState, v()?.error?.message, v()?.src.slice(0, 40)]);
    if (v()) { v().currentTime = v().duration / 2; ok("and one can go to the middle of it", await till(() => !v().seeking && v().currentTime > 0.05, 6000), [v().currentTime, v().duration]); }

    // on the whole screen
    pics()[0].click(); await wait(500);
    const vw = document.querySelector(".vw"), whole = () => [...vw.querySelectorAll(".vw-pic img:not(.vw-low)")].find((i) => i.naturalWidth === 1280);
    ok("a touch opens it", Viewer.isOpen() && await till(whole) && vw.querySelector(".vw-count").textContent === "1 / 2", vw.querySelector(".vw-count")?.textContent);
    ok("its own words in the details", (vw.querySelector('[data-do="info"]').click(), await till(() => /a lighthouse/.test(vw.querySelector(".vw-sheet").textContent) && /1280 × 720/.test(vw.querySelector(".vw-sheet").textContent))), vw.querySelector(".vw-sheet").textContent);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); await wait(300);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    ok("the film is the next one", await till(() => vw.querySelector(".vw-count").textContent === "2 / 2" && vw.querySelector("video")?.readyState >= 2), [vw.querySelector("video")?.readyState, vw.querySelector("video")?.error?.message]);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); await wait(400); ok("Esc puts it away", !Viewer.isOpen());

    // left and opened again
    const chat = currentChatId; startNewChat(); await wait(200); showChat(savedChats.find((c) => c.id === chat));
    ok("they are still there when the chat is opened again", await till(() => pics().length === 2 && img()?.naturalWidth === 1280), pics().length);
    await invoke("media_local_delete", { name: one }); await Studio.refreshGallery();
    ok("deleted, its place says so", await till(() => /Immagine eliminata/.test(box().textContent)) && pics().length === 1, box()?.innerText);
    ok("where they are", JSON.stringify(await invoke("gallery_where", { names: [one, film, "mai-vista.png"] })) === '["gone","here","coming"]', await invoke("gallery_where", { names: [one, film, "mai-vista.png"] }));
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
