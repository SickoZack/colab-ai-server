// A model that was taken away can be found and put back: with all it had, also one of the app, and with one press on the notice.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 9000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const rows = (id) => [...document.querySelectorAll(`#${id} .hub-row`)], row = (id, name) => rows(id).find((r) => r.querySelector(".hub-row-name").textContent === name);
  const more = async (r, what) => { r.querySelector(".hub-more-btn").click(); await wait(80); [...document.querySelectorAll(".hub-row-menu button")].find((b) => b.textContent === what).click(); };
  try {
    I18N.setLang("it"); await till(() => snap?.activeUrl && catalog?.models?.length);
    const app = catalog.models.find((m) => m.category === "llm" && !m.id.startsWith("custom")), name = splitModelLabel(app.label).name;
    document.querySelector('.nav-btn[data-tab="hub"]').click(); await wait(500);
    ok("nothing taken away: no bin", $("hubBinBtn").hidden);
    $("hubMineBtn").click(); await wait(300); [...document.querySelectorAll(".hub-mine-tab")][0].click(); await wait(200);
    document.querySelector(".hub-subfolder").click(); ok("the models of the app are there", await till(() => row("hubMine", name)), rows("hubMine").map((r) => r.textContent));
    await more(row("hubMine", name), "Togli dalla lista");
    ok("it goes in the bin, that shows up", await till(() => !$("hubBinBtn").hidden && $("hubBinN").textContent === "1" && !row("hubMine", name)), [$("hubBinBtn").hidden, $("hubBinN").textContent]);
    const toast = [...document.querySelectorAll(".toast")].find((t) => /è in Eliminati/.test(t.textContent)); ok("it is said, with a way back", !!toast?.querySelector(".toast-do"), toast?.textContent);
    $("hubExploreBtn").click(); await wait(200); ok("the bin is seen from Explore", !$("hubBinBtn").hidden && $("hubBinBtn").getClientRects().length > 0);
    $("hubBinBtn").click(); ok("it is in there", await till(() => row("hubBin", name)), rows("hubBin").map((r) => r.textContent));
    row("hubBin", name).querySelector(".btn-chip").click();
    ok("and comes back", await till(() => !rows("hubBin").length && /Qui non c'è niente/.test($("hubBin").textContent) && !hiddenModels().has(app.id)), $("hubBin").textContent);
    ok("nothing sticks out of the page", document.querySelector(".hub").scrollWidth <= document.querySelector(".hub").clientWidth + 1);
    ok("the app says no to what is not there", /non è più tra gli eliminati/.test(await invoke("hub_restore", { id: "custom_mai" }).then(() => "", String)));
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
