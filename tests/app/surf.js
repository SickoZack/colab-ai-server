// The browser used by the user, like any browser: the bar takes an address or words to look for, the pages move forward and back,
// a link that wants a new window opens here; and the agent knows which page the user has in front of them.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 900)}`);
  const till = async (f, ms = 12000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const address = (t) => invoke("agent_browser_type", { text: t, open: false }).then((x) => x, (e) => `refused: ${errText(e)}`), last = () => messagesOf().at(-1) || {};
  const js = (code) => invoke("agent_browser_where"), at = () => $("bpUrl").value;
  try {
    I18N.setLang("it"); switchToTab("chat"); await till(() => snap?.activeUrl); const base = snap.activeUrl, host = base.replace("http://", "");
    const go = { "example.com": "https://example.com/", "  Example.com/a b": /^https:\/\/duckduckgo\.com\/\?q=Example\.com%2Fa\+b$/, "https://a.it/x?y=1": "https://a.it/x?y=1", "localhost:5173": "http://localhost:5173/", "192.168.1.1": "http://192.168.1.1/", "ricetta pizza": /q=ricetta\+pizza$/, "3.14": /[?]q=3\.14$/, "città.it": /^https:\/\/xn--citt-/ };
    for (const [t, want] of Object.entries(go)) { const got = await address(t); ok(`"${t.trim()}" goes where it should`, want instanceof RegExp ? want.test(got) : got === want, got); }
    for (const t of ["file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "chrome://settings", ""]) { const got = await address(t); ok(`"${t}" opens nothing`, got.startsWith("refused: "), got); }

    // the user writes in the bar
    await invoke("open_agent_browser", { url: `${base}/walk/one` }); ok("the panel is open", await till(async () => bpOpen && at() === `${host}/walk/one` && (await js().catch(() => ({}))).title === "Walk"), at());
    const bar = $("bpUrl"); bar.focus(); if (!document.hasFocus()) bar.dispatchEvent(new FocusEvent("focus")); await wait(80); ok("touched, it shows the whole address, all chosen", bar.value === `${base}/walk/one` && bar.selectionEnd - bar.selectionStart === bar.value.length, [bar.value, bar.selectionStart, bar.selectionEnd]);
    bar.value = `${host}/page/seven`; $("bpBar").requestSubmit(); ok("an address written goes there", await till(async () => (await js()).title === "Page seven") && await till(() => at() === `${host}/page/seven`), [at(), await js()]);
    $("bpBack").click(); ok("back", await till(async () => (await js()).url.endsWith("/walk/one")) && await till(() => at().endsWith("/walk/one")), at());
    $("bpNext").click(); ok("forward", await till(async () => (await js()).title === "Page seven"), await js());
    $("bpBack").click(); await till(async () => (await js()).url.endsWith("/walk/one"));

    // the agent presses the links of the page that is open: they are the ones a person presses
    setPerm("full"); startNewChat(); const press = async (l) => { const n = messagesOf().length; $("chatInput").value = `calls ${JSON.stringify(l)}`; await sendChat(); await till(() => messagesOf().length > n && !last().isStreaming, 40000); return last().content || ""; };
    await press([["browser_read", {}], ["browser_click", { press: "In a new window" }]]); ok("a link that wants a new window opens here", await till(() => at().endsWith("/walk/two")), [at(), last().content]);
    await press([["browser_read", {}], ["browser_click", { press: "Only the address" }]]); ok("a page that changes only its address is followed", await till(() => at().endsWith("/walk/quiet")), at());
    ok("the agent knows the page the user is looking at", /browser: http:\/\/127\.0\.0\.1:\d+\/walk\/two/.test(chatRequest().history.filter((m) => m.role === "user").at(-1).sent), chatRequest().history.map((m) => m.sent));
    $("bpHide").click(); await till(() => !bpOpen); await press([["browser_downloads", {}]]); ok("put away, it is not said", !/browser:/.test(chatRequest().history.filter((m) => m.role === "user").at(-1).sent), chatRequest().history.at(-2));

    $("btnBrowser").click(); await till(() => bpOpen); $("chatInput").value = ""; $("bpAsk").click(); ok("ask about this page: the box is ready", document.activeElement === $("chatInput") && $("chatInput").value.startsWith("Su questa pagina"), $("chatInput").value);
    $("chatInput").value = ""; await invoke("agent_browser_dock", { action: "close" });

    // the links of an answer open outside of the app, once, and the app stays where it is
    const opened = [], real = openExternal; openExternal = (u) => { opened.push(u); };
    const d = document.createElement("div"); d.className = "md-body"; renderMarkdownInto(d, "See [the site](https://example.com/a) and [here](#there)."); $("chatMessages").append(d);
    const here = location.href; d.querySelector("a[data-ext-url]").click(); await wait(200); openExternal = real; d.remove();
    ok("a link of an answer opens outside", opened.join() === "https://example.com/a" && location.href === here, [opened, location.href]);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
