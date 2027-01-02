// A new version of the app, from a pretend page of downloads: it is said on the first page, downloaded even if the connection falls,
// and put in place only if its list is signed by the key of the app and the file is the one of the list.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 15000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(40); } return false; };
  const mode = (m) => new Promise((r) => { const i = new Image(); i.onload = i.onerror = r; i.src = `${snap.activeUrl}/releases/mode/${m}?${Date.now()}`; });
  const card = (at = "#chatMessages") => document.querySelector(`${at} .up-card`), says = (at) => card(at)?.innerText.replace(/\s+/g, " ") || "", press = (what, at) => card(at)?.querySelector(`[data-up="${what}"]`)?.click();
  const vis = (e) => !!e && e.getClientRects().length > 0;
  setTimeout(() => { window.__report ||= `${out.join("\n")}\nNO it stopped here`; }, 80000);
  try {
    I18N.setLang("it"); await till(() => snap?.activeUrl);
    ok("the app opens on the chat", document.querySelector(".tab-panel.active")?.id === "tab-chat" && document.querySelector(".nav-btn.active")?.dataset.tab === "chat", document.querySelector(".tab-panel.active")?.id);
    startNewChat();
    ok("it looks by itself, and says it on the first page", await till(() => /È uscita la versione 99\.0\.0/.test(says())), [says(), Update.state()]);
    ok("with the version there is and how much it weighs", new RegExp(`Hai la ${Update.state().current.replaceAll(".", "\\.")} · 2,9 MB da GitHub`).test(says()), says());
    ok("a dot on the gear", $("btnMoreMenu").classList.contains("news"));
    Settings.open("info"); await wait(400);
    ok("in the Settings too", vis(card("#setSheet")) && /C'è la versione 99\.0\.0/.test($("setUpSub").textContent), [says("#setSheet"), $("setUpSub").textContent]); Settings.close(); await wait(300);

    // signed by somebody else: said, but it is not the app that installs it
    await mode("stranger"); await Update.check(true);
    ok("a list signed by somebody else installs nothing", !card().querySelector('[data-up="get"]') && card().querySelector('[data-up="page"]') && Update.state().found.here === false, says());
    ok("not even if asked", /Non c'è un aggiornamento/.test(await invoke("update_download").then(() => "", String)));
    await mode("none"); await Update.check(true); ok("nothing new: nothing said", !card() && !Update.state().found && !$("btnMoreMenu").classList.contains("news"), says());
    await mode("good"); await Update.check(true); const had = Update.state().checked;
    await mode("down"); await Update.check(true); ok("GitHub does not answer: what was known stays", Update.state().found?.version === "99.0.0" && Update.state().checked === had, Update.state());

    // another file in the place of the good one
    await mode("changed"); const seen = []; const watch = setInterval(() => { const s = Update.state(); if (s.stage === "downloading") seen.push(s.got); }, 30);
    press("get"); ok("one sees how it goes", await till(() => /Scarico la versione 99\.0\.0/.test(says()) && card().querySelector(".up-bar")), says());
    ok("a changed file is not installed", await till(() => /non è quello originale/.test(says())), [says(), Update.state()]); clearInterval(watch);
    ok("the connection fell, and it went on from there", new Set(seen).size > 5 && seen.every((n, i) => !i || n >= seen[i - 1]), seen.slice(0, 30));

    // stopped, then done
    await mode("good"); press("get"); await till(() => Update.state().got > 0); press("stop");
    ok("it can be stopped", await till(() => Update.state().stage === "" && card().querySelector('[data-up="get"]')), says());
    press("get"); const end = Update.state().way === "swap" ? "installed" : "ready";
    ok("downloaded, checked, ready", await till(() => Update.state().stage === end && /è pronta/.test(says())), [says(), Update.state()]);
    ok("one button is left", card().querySelectorAll("button").length === 1 && /Riavvia|Installa/.test(card().querySelector("button").textContent), says());
    const done = await invoke("update_install").catch(String); ok("the new one takes its place", /^(riavvio|installo) .*(program|99\.0\.0)/.test(done), done);
    for (const l of ["en", "ru", "ja"]) { I18N.setLang(l); await wait(120); ok(`said in ${l}`, !/Riavvia|pronta|Installa/.test(says()), says()); }
    I18N.setLang("it");
    // on a phone: it goes among the downloads, and the card says what to touch there (a pretend phone)
    { const real = window.AndroidFileBridge, is = Update.state(), asked = [], send = (v) => window.__TAURI__.event.emit("update", { ...is, ...v });
      window.AndroidFileBridge = { ...(real || {}), showUpdate: (...a) => (asked.push(a), "ok:prometio-beta-99.0.0-android (1).apk") };
      await send({ stage: "ready", way: "apk" }); ok("on a phone it says where the new version is", await till(() => /nei Download del telefono/.test(says()) && /Apri i Download/.test(card().querySelector("button").textContent)), says());
      press("install"); ok("and the name it has there", await till(() => says().includes("tocca prometio-beta-99.0.0-android (1).apk")) && asked.length === 1 && /^Tocca .+ per aggiornare Prometio$/.test(asked[0][1]), [says(), asked]);
      ok("nothing sticks out there either", card().scrollWidth <= card().clientWidth + 1); window.AndroidFileBridge = real; await send({}); await wait(100); }
    ok("nothing sticks out", card().scrollWidth <= card().clientWidth + 1);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
