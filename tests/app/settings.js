// The Settings in the real app: every control changes what it says, the windows opened from there leave it where it was,
// the search finds things by other words too.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const q = (s) => document.querySelector(s), all = (s) => [...document.querySelectorAll(s)];
  const till = async (f, ms = 4000) => { for (const t = Date.now(); Date.now() - t < ms;) { if (f()) return true; await wait(60); } return false; };
  const esc = async () => { document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); await wait(260); };
  const page = async (p) => { q(`.set-tile[data-go="${p}"]`).click(); await wait(150); return !q(`.set-page[data-page="${p}"]`).hidden; };
  const flip = async (id) => { $(id).click(); await wait(120); };
  // chooses from a list of the app as a finger does
  const choose = async (id, text) => { const w = q(`.auto-dd[data-for="${id}"]`); w.querySelector(".select-btn").click(); await wait(120); [...w.querySelectorAll(".dd-item")].find((b) => b.textContent === text)?.click(); await wait(200); };
  const pref = async (id) => (await invoke("prefs_get")).find((p) => p.id === id);
  const shown = () => !$("setSheet").hidden;
  try {
    I18N.setLang("it"); setPerm("auto"); Settings.open(); await wait(500);
    ok("it opens with every tile saying how things are", all(".set-tile").length === 7 && all(".set-tile small").every((s) => s.textContent.trim()), all(".set-tile").map((x) => x.textContent));
    const seen = []; for (const t of all(".set-tile")) seen.push(await page(t.dataset.go) && all(".set-page:not([hidden])").length === 1);
    ok("every tile opens its page, one at a time", seen.every(Boolean), seen);

    await page("look");
    const dark = document.documentElement.dataset.theme !== "light"; q(`#setTheme [data-v="${dark ? "light" : "dark"}"]`).click(); await wait(500);
    ok("theme", (document.documentElement.dataset.theme === "light") === dark && q("#setTheme .selected").dataset.v === (dark ? "light" : "dark")); q(`#setTheme [data-v="${dark ? "dark" : "light"}"]`).click(); await wait(500);
    q('#setScale [data-v="110"]').click(); await wait(400); const big = localStorage.getItem("uiScale"); q('#setScale [data-v="100"]').click(); await wait(400);
    ok("size", big === "110" && localStorage.getItem("uiScale") === "100", big);
    await choose("setLang", "English"); const en = [I18N.lang, $("setTitle").textContent, $("setSum_look").textContent, (await pref("lang"))?.lang]; await choose("setLang", "Italiano");
    ok("language, at once and for the other devices", en[0] === "en" && en[1] === "Settings" && /English/.test(en[2]) && en[3] === "en" && I18N.lang === "it", en);
    const s0 = soundEnabled; await flip("setSound"); ok("sounds", soundEnabled !== s0 && $("setSound").checked === soundEnabled); await flip("setSound");
    await flip("setSmooth"); ok("smooth text", localStorage.getItem("smoothText") === "0" && !$("setSmooth").checked); await flip("setSmooth");
    // what the X does (a computer only)
    if ((await invoke("window_close")).can) {
      await wait(200); ok("the X closes the app, until one says otherwise", !$("setStaysRow").hidden && !$("setStays").checked && /chiude Prometio/.test($("setStaysSub").textContent), $("setStaysSub").textContent);
      await flip("setStays"); await wait(300); ok("closed, it can stay at work", (await invoke("window_close")).stays && $("setStays").checked && !/chiude Prometio/.test($("setStaysSub").textContent), $("setStaysSub").textContent);
      await flip("setStays"); await wait(300); ok("and back", !(await invoke("window_close")).stays);
      askClose(false); const near = $("btnCloseStopGpu").textContent; askClose(true); const quits = $("btnCloseStopGpu").textContent; $("modalCloseConfirm").style.display = "none";
      ok("with a GPU on it says what each button does", /finestra/.test(near) && /esci/.test(quits), [near, quits]);
    } else ok("a phone has no window to close", $("setStaysRow").hidden);
    q('#setRefresh [data-v="60"]').click(); await wait(100); ok("refresh rate", localStorage.getItem("refreshMode") === "60"); q('#setRefresh [data-v="auto"]').click();
    await wait(200); if (/prossima apertura/.test($("setHzSub").textContent)) { await page("keys"); await page("look"); } // Linux: good from the next time, and it is said
    ok("the rate of the screen is measured", await till(() => /\d+ Hz/.test($("setHzSub").textContent)), $("setHzSub").textContent);

    await page("chat");
    q('input[name="setProfile"][value="coder"]').click(); await wait(150);
    ok("style", chatProfile === "coder" && customSystemPrompt === PROFILE_PRESETS.coder && $("systemPromptInput").value === customSystemPrompt);
    $("systemPromptInput").value = "Answer in verse."; $("systemPromptInput").dispatchEvent(new Event("input", { bubbles: true })); await wait(800);
    ok("written by hand it is one's own, and it is saved", chatProfile === "custom" && q('input[name="setProfile"][value="custom"]').checked && (await pref("choice:customSystemPrompt"))?.value === "Answer in verse." && localStorage.getItem("customSystemPrompt") === "Answer in verse.", [chatProfile, await pref("choice:customSystemPrompt")]);
    q('input[name="setProfile"][value="assistant"]').click();
    const heat = async (v) => { $("tempRange").value = v; $("tempRange").dispatchEvent(new Event("input", { bubbles: true })); $("tempRange").dispatchEvent(new Event("change", { bubbles: true })); await wait(100); return [chatTemperature, $("tempValue").textContent]; };
    const hot = await heat("0.8"), mild = await heat("0"); ok("temperature", hot[0] === 0.8 && /0\.8/.test(hot[1]) && mild[0] === null && /^Automatica/.test(mild[1]), [hot, mild]);
    await flip("setCompact"); const noCompact = autoCompactOn; await flip("setCompact"); ok("compaction", noCompact === false && autoCompactOn === true);
    $("memoryInput").value = "Test memory"; $("btnAddMemory").click();
    ok("a memory is added", await till(() => /Test memory/.test($("memoryList").textContent)), $("memoryList").textContent);
    all("#memoryList .memory-item").find((m) => /Test memory/.test(m.textContent))?.querySelector("button").click();
    ok("and taken away", await till(() => !/Test memory/.test($("memoryList").textContent)), $("memoryList").textContent);

    await page("agent");
    ok("the folder of the agent", $("setFolder").textContent === await invoke("get_workspace_dir"), $("setFolder").textContent);
    $("setFolderPick").click(); await wait(500); const menu = !$("csLayer").hidden && $("csPop").getBoundingClientRect().height > 100 && document.elementFromPoint($("csPop").getBoundingClientRect().left + 20, $("csPop").getBoundingClientRect().top + 20)?.closest("#csPop"); await esc();
    ok("its menu opens in front, and Escape closes only that", !!menu && shown() && await till(() => $("csLayer").hidden), [!!menu, shown()]);
    const a0 = subagentsEnabled; await flip("chkSubagents"); ok("helpers", subagentsEnabled !== a0); await flip("chkSubagents");
    const ad = $("chkAdblock").checked; await flip("chkAdblock"); await wait(300); ok("ads", (await invoke("adblock_state")).enabled === !ad); await flip("chkAdblock");
    for (const [act, sheet] of [["addons", "adSheet"], ["team", "teamSheet"]]) {
      q(`[data-act="${act}"]`).click(); await wait(400); const r = $(sheet).getBoundingClientRect(), front = document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest(`#${sheet}`); await esc();
      ok(`${act} opens in front, and leaves the Settings there`, !!front && r.width > 0 && shown() && $(sheet).hidden, [!!front, shown(), $(sheet).hidden]);
    }

    await page("keys");
    for (const [act, box, x] of [["hf", "modalHf", "btnCloseHf"], ["search", "modalSearchKey", "btnCloseSearchKey"]]) { q(`[data-act="${act}"]`).click(); await wait(300); const front = document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest(`#${box}`); $(x).click(); await wait(100); ok(`the key of ${act} opens in front`, !!front && shown()); }
    q('[data-act="providers"]').click(); await wait(500); const prov = document.elementFromPoint(innerWidth / 2, innerHeight / 2)?.closest("#provSheet"); await esc(); ok("so do the API providers", !!prov && shown());

    await page("safe");
    q('input[name="setPerm"][value="ask"]').click(); await wait(150); ok("how far the agent goes", currentPerm() === "ask");
    q('input[name="setPerm"][value="full"]').click(); await wait(300); const asked = q(".confirm-back"); [...(asked?.querySelectorAll("button") || [])].find((b) => /Annulla/.test(b.textContent))?.click(); await wait(200);
    ok("full access is said first, and a no leaves things as they were", !!asked && currentPerm() === "ask" && q('input[name="setPerm"][value="ask"]').checked, currentPerm());
    q('input[name="setPerm"][value="auto"]').click(); await wait(150);
    q("#setGuard summary").click(); await wait(100); ok("what protects the computer", $("setGuard").open && all("#setGuardList li").length >= 3 && all("#setGuardList li.on").length >= 3, $("setGuardList").textContent);
    if (!$("setSitesRow").hidden) { await flip("setSites"); const free = agentSitesAll(); await flip("setSites"); ok("new sites", free && !agentSitesAll() && (await pref("agentsites"))?.all === false); }

    await page("gpu"); await choose("setIdle", "30 min"); ok("switching off", $("selectIdleShutdown").value === "30" && /30 min/.test($("setSum_gpu").textContent), $("setSum_gpu").textContent); await choose("setIdle", "Spento");

    const search = async (t) => { $("setFind").value = t; $("setFind").dispatchEvent(new Event("input", { bubbles: true })); await wait(80); return all("#setFound .set-row b").map((b) => b.textContent); };
    const hits = [await search("notte"), await search("fluidita"), await search("sandbox"), await search("xyzzy")];
    ok("the search knows other words, and does not mind the accents", hits[0].includes("Tema") && hits[1].includes("Fluidità dello schermo") && hits[2].includes("Cosa ti protegge") && !hits[3].length && /Nessuna impostazione/.test($("setFound").textContent), hits);
    await search("creativita"); q("#setFound .set-row").click(); await wait(200); ok("a found one is there, lit up", !q('.set-page[data-page="chat"]').hidden && !!q('.set-page[data-page="chat"] .set-here'));
    await esc(); const cleared = shown() && !$("setFind").value; await esc(); await wait(250); ok("Escape empties the search, then closes", cleared && $("setSheet").hidden, [cleared, $("setSheet").hidden]);
    switchToTab("chat"); await wait(200); $("btnChatSettings").click(); await wait(400); ok("the button of the chat opens its page", shown() && !q('.set-page[data-page="chat"]').hidden); Settings.close();
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
