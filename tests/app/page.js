// The app's page with its CSP, in the real app: what is its own works, the scripts of others do not.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [], refused = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 600)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(50); } return false; };
  const add = (el) => { document.body.append(el); return el; };
  document.addEventListener("securitypolicyviolation", (e) => refused.push(`${e.effectiveDirective} ${String(e.blockedURI).slice(0, 90)} ${e.sourceFile || ""}:${e.lineNumber || ""}`));
  try {
    const straight = await fetch(window.__TAURI__.core.convertFileSrc("app_version", "ipc"), { method: "POST", body: "{}" }).then(() => true, () => false);
    ok("the commands reach the app the fast way", (await invoke("app_version")).length > 3 && straight && !refused.length, [straight, refused]);
    let events = 0; const stop = await listen("state-update", () => events++); await invoke("set_reasoning_effort", { effort: "medium" });
    ok("the events reach the page", await till(() => events > 0)); stop();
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
    for (const open of [() => Settings.open(), () => Providers.openSheet(), () => Addons.open(), () => $("btnModelSettings").click()]) {
      open(); await wait(350); document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); document.querySelectorAll('[id$="Close"]').forEach((x) => x.offsetParent && x.click()); await wait(120);
    }
    applyTheme("light"); await wait(150); applyTheme("dark"); SoundFX.click(); await wait(300);
    ok("nothing of the whole app is refused", !refused.length, refused);
  } catch (e) { out.push(`NO error: ${e} ${e.stack || ""}`); }
  window.__report = out.join("\n");
})();
