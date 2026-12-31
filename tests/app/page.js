// The app's page with its CSP, in the real app: what is its own works, the scripts of others do not.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [], refused = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 600)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(50); } return false; };
  const add = (el) => { document.body.append(el); return el; };
  document.addEventListener("securitypolicyviolation", (e) => refused.push(`${e.effectiveDirective} ${String(e.blockedURI).slice(0, 90)} ${e.sourceFile || ""}:${e.lineNumber || ""}`));
  try {
    // the window of a test remembers nothing: neither the user's app nor the test before
    ok("the memory of the window is its own", !localStorage.getItem("testWasHere") && !localStorage.getItem("recentFolders")?.includes("/home/"), Object.keys(localStorage)); localStorage.setItem("testWasHere", "1");
    const straight = await fetch(window.__TAURI__.core.convertFileSrc("app_version", "ipc"), { method: "POST", body: "{}" }).then(() => true, () => false);
    ok("the commands reach the app the fast way", (await invoke("app_version")).length > 3 && straight && !refused.length, [straight, refused]);
    let events = 0; const stop = await listen("state-update", () => events++); await invoke("set_reasoning_effort", { effort: "medium" });
    ok("the events reach the page", await till(() => events > 0)); stop();
    // the Back key of the phone: closes what is in front, says no when nothing is (then the app goes behind)
    await wait(500); const none = window.__back(); const d = document.getElementById("stMask"); d.showModal(); const shut = window.__back() && !d.open;
    ok("Back closes a window, and says when there is none", none === false && shut, [none, shut]);
    ok("the fonts are there", (await document.fonts.load('14px "Google Sans Flex"')).length > 0, [...document.fonts].map((f) => f.family + " " + f.status).slice(0, 5));
    const styled = add(document.createElement("div")); styled.innerHTML = '<i style="position:absolute;width:37px"></i>'; ok("the styles in the page count", styled.firstChild.offsetWidth === 37); styled.remove();

    // the pages written by the model: they run, without anything of the app
    switchToTab("chat"); let heard = null; window.addEventListener("message", (e) => { if (e.data?.test) heard = e.data.test; });
    const html = `<p id="p">before</p><script>document.getElementById("p").textContent = "after"; let page = "?"; try { page = parent.document.title; } catch (e) { page = "closed"; }
      document.body.insertAdjacentHTML("beforeend", "<div style='height:430px'></div>");
      const say = (app) => parent.postMessage({ test: [document.getElementById("p").textContent, app, page, self.origin] }, "*"), T = window.__TAURI_INTERNALS__;
      const order = { method: "POST", headers: { "Content-Type": "application/json", "Tauri-Callback": "1", "Tauri-Error": "2", "Tauri-Invoke-Key": "x" }, body: '{"effort":"low"}' };
      Promise.race([T ? T.invoke("set_reasoning_effort", { effort: "low" }).then(() => "obeyed", (e) => "refused") : Promise.all(["ipc://localhost/", "http://ipc.localhost/"].map((u) => fetch(u + "set_reasoning_effort", order).then((r) => r.ok, () => false))).then((r) => r.includes(true) ? "obeyed" : "refused"),
        new Promise((r) => setTimeout(() => r("no answer"), 1500))]).then(say)<\/script>`;
    const block = renderVisualBlock(html), frame = block.querySelector("iframe"); $("chatMessages").append(block); block.scrollIntoView();
    ok("an interactive block runs", await till(() => heard?.[0] === "after"), [heard, frame.src, refused]);
    ok("it cannot command the app nor see the page", /refused|no answer/.test(heard?.[1]) && heard?.[2] === "closed" && heard?.[3] === "null" && snap.reasoningEffort === "medium", [heard, snap.reasoningEffort]);
    ok("it gets its height", await till(() => parseInt(frame.style.height) > 430), frame.style.height);
    ok("drawn again it does not start again", !!frame.src && renderVisualBlock(html).querySelector("iframe").src === frame.src, frame.src); block.remove();
    const md = document.createElement("div"); $("chatMessages").append(md); heard = null;
    renderMarkdownInto(md, "```html\n<!doctype html><html><body><script>parent.postMessage({ test: ['preview'] }, '*')<\/script></body></html>\n```");
    [...md.querySelectorAll("button")].find((b) => /Anteprima|Preview/.test(b.textContent))?.click();
    ok("the preview of a page works", await till(() => heard?.[0] === "preview"), md.textContent.slice(0, 80)); md.remove();
    ok("nothing was refused", !refused.length, refused);

    // what a hostile text would try
    const bad = add(document.createElement("div")); bad.innerHTML = '<img src="data:," onerror="window.__xss = 1"><a href="javascript:window.__xss = 2">x</a>'; bad.querySelector("a").click();
    const inline = add(document.createElement("script")); inline.textContent = "window.__xss = 3"; add(document.createElement("script")).src = "https://example.com/x.js"; await wait(600);
    ok("a script slipped into the page does not run", window.__xss === undefined && refused.length >= 3, [window.__xss, refused]); bad.remove(); await wait(200); refused.length = 0;

    const pdf = "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj 2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj 3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 99 99]>>endobj\ntrailer<</Root 1 0 R>>";
    const doc = await Promise.race([loadPdfJs().then((lib) => lib.getDocument({ data: new TextEncoder().encode(pdf) }).promise).catch((e) => ({ why: String(e) })), wait(15000)]);
    ok("a PDF is read", doc?.numPages === 1, doc?.why);
    const picture = new Image(); picture.src = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="; ok("a picture is shown", await till(() => picture.naturalWidth === 1));
    const other = document.createElement("iframe"); other.src = `${snap.activeUrl}/page/frame`; add(other); ok("the page of another program opens in its frame", await till(() => heard?.[0] === "page frame"), [heard, refused]); other.remove();
    for (const b of document.querySelectorAll("nav [data-tab]")) { b.click(); await wait(200); }
    for (const open of [() => Settings.open(), () => Providers.openSheet(), () => Picker.open(), () => Addons.open(), () => $("btnModelSettings").click()]) {
      open(); await wait(350); document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); document.querySelectorAll('[id$="Close"]').forEach((x) => x.offsetParent && x.click()); await wait(120);
    }
    // a drawing as tall as its frame (100vh): the two do not chase each other
    const art = add(renderVisualBlock('<style>body{margin:0;min-height:100vh;display:grid;place-items:center}</style><svg width="200" height="180"><circle cx="100" cy="90" r="80"/></svg>')), box = art.querySelector("iframe"), tall = new Set();
    box.loading = "eager"; for (let i = 0; i < 40; i++) { tall.add(box.offsetHeight); await wait(50); }
    ok("the frame of a drawing takes its height and stays still", box.offsetHeight > 180 && box.offsetHeight < 280 && tall.size <= 4, [...tall]); art.remove();
    applyTheme("light"); await wait(150); applyTheme("dark"); SoundFX.click(); await wait(300);
    // at rest nothing keeps the window awake, and the signs of a work that goes on move all the same
    switchToTab("chat"); await wait(1200);
    const endless = () => document.getAnimations().filter((a) => a.playState === "running" && a.effect.getComputedTiming().iterations === Infinity).map((a) => a.animationName || "js");
    ok("at rest no animation goes on without an end", !endless().length, endless());
    const sign = add(Object.assign(document.createElement("span"), { className: "activity-live", textContent: "at work" })), x = () => getComputedStyle(sign).backgroundPosition, x1 = x(); await wait(900);
    const calm = matchMedia("(prefers-reduced-motion: reduce)").matches; // a system that wants nothing to move is obeyed
    ok("a sign of work moves, without keeping the window awake", (x() !== x1) === !calm && !endless().length, [x1, x(), endless()]); sign.remove();
    // each kind of sign, alone on the page: not only the ones of the chat
    for (const [name, html] of [["a wait", '<p class="prov-wait">…</p>'], ["a GPU that is asked for", '<div class="gpu-tile asking"><i></i></div>'], ["a model that is tried", '<div data-state="work"><i class="lc-mark"></i></div>']]) {
      const one = add(document.createElement("div")); one.innerHTML = html; await wait(60);
      const move = one.getAnimations({ subtree: true })[0], t = move?.currentTime;
      ok(`${name} moves too`, calm || (move && await till(() => move.currentTime !== t, 1500)), [t, move?.currentTime]); one.remove(); await wait(350);
    }
    ok("nothing of the whole app is refused", !refused.length, refused);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
