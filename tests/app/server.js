// The page of the server: what turns it on is in sight, every window opens, goes one step back and closes, a state follows the
// other with nothing left over, and what one chooses is kept only when it is saved.
(async () => {
  const out = [], ok = (n, v, more) => out.push(`${v ? "ok" : "NO"} ${n}${v ? "" : ` ${JSON.stringify(more ?? "")}`}`), W = (ms) => new Promise((r) => setTimeout(r, ms)), $1 = (s) => document.querySelector(s), id = (x) => document.getElementById(x);
  const until = async (f, ms = 5000) => { for (const t = performance.now(); performance.now() - t < ms;) { if (f()) return true; await W(40); } return false; };
  const seen = (e) => !!e && e.getClientRects().length > 0, text = (x) => id(x).textContent.replace(/\s+/g, " ").trim(), tap = (e) => { const r = e.getBoundingClientRect(); e.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: r.left + r.width / 2, clientY: r.top + r.height / 2 })); e.click(); };
  const key = (k) => (document.activeElement || document.body).dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true })), front = () => Sheet.front?.id || "";
  const left = () => [...document.querySelectorAll(".sv-ghost, .gone, .sv-was, .sv .bare, .sv-card.morphing")].map((e) => e.className);
  const errs = []; addEventListener("error", (e) => { if (!/ResizeObserver/.test(e.message)) errs.push(e.message); }); addEventListener("unhandledrejection", (e) => errs.push(String(e.reason?.message || e.reason)));
  const lang = I18N.lang, first = snap, model = id("selectModel").value, gpu = id("selectGpu").value, idle = id("selectIdleShutdown").value, view = localStorage.getItem("modelView"), accepted = localStorage.getItem("gpuAccept");
  try {
  I18N.setLang("it"); switchToTab("server"); await W(900);
  const base = { ...first, isSignedIn: true, isRunning: false, isStarting: false, isStopping: false, activeEndpoint: "", activeUrl: "", activeHardware: "", activeModelId: "", sessionCostText: "", gpuSearch: null, metrics: {}, badgeText: "● SERVER SPENTO (0 crediti/hr)", badgeStyle: "idle", usageSummary: "120.50 unità · 0.00/ora · 0 attive" };
  const S = {
    off: {}, start: { isStarting: true, activeEndpoint: "x", activeHardware: "L4", badgeText: "● AVVIO MODELLO PROVA IN CORSO SU L4...", badgeStyle: "warn" },
    on: { isRunning: true, activeEndpoint: "x", activeUrl: "https://prova.example.com", activeHardware: "L4", activeModelId: model, badgeText: "● LLM · PROVA ATTIVO SU L4 · CLOUDFLARE", badgeStyle: "running", sessionCostText: "Sessione: 42m 13s · ~1.260 unità", metrics: { vramUsedMb: 21400, vramTotalMb: 23034, gpuUtil: 94, gpuTempC: 61, cpuPct: 18, ramUsedGb: 9.4, ramTotalGb: 53, diskBusyPct: 4, diskReadMbs: 1.2, diskWriteMbs: .4, diskUsedGb: 64, diskTotalGb: 201, genStage: "In attesa" } },
  };
  const be = (n, more) => renderSnapshot(snap = { ...base, ...S[n], ...more }), now = () => id("sv").dataset.now;

  // ---- what is in sight
  be("off"); await W(900);
  ok("off: one button, to turn it on", seen(id("btnStart")) && !seen(id("btnStop")) && text("btnStart") === "Avvia" && id("btnStart").classList.contains("main"), text("btnStart"));
  ok("off: the title is short, whatever the server says", text("statusBadge") === "Server spento" && stateOf("● MODELLO TERMINATO SU GPU · PREMI AVVIA SERVER")[1] === "Premi «Avvia»" && stateOf("● È ARRIVATA UNA L4: SCEGLI")[0] === "Scegli la GPU", text("statusBadge"));
  ok("off: what is left to spend, no numbers of a machine that is not there", /120,50 unità/.test(text("svLine")) && !seen(id("svMet")), text("svLine"));
  be("off", { isSignedIn: false }); ok("not signed in: the button signs in", text("btnStart") === "Accedi con Google" && /Accedi/.test(text("svLine")), text("btnStart"));
  be("off"); be("start"); ServerPage.note("[10:16:13] ⬇ Scarico il modello: 45%"); ServerPage.note("[2ª sessione] [10:16:14] Altro"); await W(900);
  ok("starting: it says what it is doing, and it can be stopped", now() === "start" && text("svLine") === "Scarico il modello: 45%" && text("btnStop") === "Ferma" && !seen(id("btnStart")), [now(), text("svLine")]);
  notify("Una notizia che non c'entra", "info", 300); ok("starting: a notice of the app does not take its place", text("svLine") === "Scarico il modello: 45%", text("svLine"));
  const told = [["GPU pronta: L4 (Standard) · Avvio script remoto...", "GPU pronta, la preparo…"], ["Scarico llama.cpp con kernel nativi per questa GPU...", "Preparo il motore…"], ["Strata: scarico il modello: 12,5 di 88,1 GB...", "Scarico il modello: 12,5 di 88,1 GB"], ["✓ Scaricato pezzo-2-di-3 (9.10 GiB in 40 s, 230 MB/s)", "Scarico il modello: 12,5 di 88,1 GB"], ["Caricamento in VRAM: contesto=65536 token, kv=q8_0/q8_0...", "Carico il modello in memoria…"], ["0.0.0.0 E llama_model_load: something of its own", "Carico il modello in memoria…"], ["Uso le tue impostazioni manuali per questo modello.", "Uso le tue impostazioni manuali per questo modello."], ["Interfaccia pronta su: https://a.example.com", "Apro il collegamento…"]].filter(([a, b]) => { ServerPage.note(`[10:20:00] ${a}`); return text("svLine") !== b; });
  ok("starting: what the machine writes is said in plain words", !told.length, told); ServerPage.note("[10:21:00] ⬇ Scarico il modello: 45%");
  ok("starting: the register is live", text("svLogSub") === "In diretta" && id("btnSvLog").classList.contains("lit"));
  be("on"); await W(1000);
  ok("on: every parameter with its number", seen(id("svMet")) && ["mVram", "mRam", "mGpu", "mCpu", "mIo", "mSsd", "mGen"].every((m) => seen(id(`${m}Text`)) && /\d|attesa/i.test(text(`${m}Text`))), ["mVram", "mRam", "mGpu", "mCpu", "mIo", "mSsd", "mGen"].map((m) => text(`${m}Text`)));
  ok("on: the bars are made of whole squares", [...document.querySelectorAll("#svMet .bar")].every((b) => +b.style.getPropertyValue("--n") > 5), [...document.querySelectorAll("#svMet .bar")].map((b) => b.style.getPropertyValue("--n")));
  ok("on: it can be turned off", text("btnStop") === "Spegni" && id("btnStop").classList.contains("main") && !seen(id("btnStart")) && seen(id("btnSvInfo")));
  ok("no picture of the movement is left", !left().length, left());
  ok("the mascot is one, at its seat", document.querySelectorAll("svg.dm").length >= 1 && !!Mascot.el.closest(".status-card .logo"), Mascot.el.parentNode?.className);
  for (const n of ["off", "start", "on", "off", "on", "start", "off", "on"]) { be(n); await W(70); } await W(1100);
  ok("states in a hurry: the last one, and nothing left over", now() === "on" && !left().length && seen(id("svMet")) && !!Mascot.el.closest(".status-card .logo"), [now(), left(), Mascot.el.parentNode?.className]);

  // ---- the windows
  for (const [b, w] of [["ddModelBtn", "svModel"], ["ddGpuBtn", "svGpu"], ["btnSvTs", "svTs"], ["btnSvIdle", "svIdle"], ["btnSvLog", "svLog"], ["btnSvInfo", "svInfo"], ["btnModelSettings", "msetSheet"]]) {
    id(b).focus(); tap(id(b)); await until(() => front() === w); await W(650);
    const c = id(w).firstElementChild, r = c.getBoundingClientRect(), small = [...c.querySelectorAll("button")].filter((x) => seen(x) && (x.offsetWidth < 47.5 || x.offsetHeight < 47.5)).map((x) => `${x.textContent.trim().slice(0, 12)} ${x.offsetWidth}x${x.offsetHeight}`), dumb = [...c.querySelectorAll("button, input")].filter((x) => seen(x) && !x.textContent.trim() && !x.getAttribute("aria-label") && !x.labels?.length).length;
    ok(`${w}: open, all on the screen`, front() === w && r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight + 1 && r.right <= innerWidth + 1, [front(), r.top, r.bottom, innerHeight]);
    ok(`${w}: buttons as big as a finger, each with a name`, !small.length && !dumb, [small, dumb]);
    ok(`${w}: what is behind cannot be reached`, $1(".app-shell").inert && c.contains(document.activeElement), document.activeElement?.id);
    key("Escape"); ok(`${w}: Esc closes it, and one is where one was`, await until(() => !front() && !$1(".app-shell").inert && document.activeElement === id(b), 1500), [front(), document.activeElement?.id]);
  }
  tap(id("btnSvIdle")); await W(500); id("svIdle").click(); ok("a touch outside closes it", await until(() => !front(), 800), front());
  tap(id("ddModelBtn")); await W(500); tap(id("svToTune")); await until(() => front() === "msetSheet"); await W(600);
  ok("from the models to their settings: one window, with the way back", front() === "msetSheet" && seen($1("#msetSheet .sv-back")) && !left().length, [front(), left()]);
  key("Escape"); await W(600); ok("back: one step", front() === "svModel", front()); key("Escape"); await W(300); ok("back again: closed", !front(), front());
  tap(id("btnModelSettings")); await until(() => front() === "msetSheet"); ok("from the page there is no way back, only closed", !seen($1("#msetSheet .sv-back"))); Sheet.close(); await W(300);

  // ---- the model
  if (id("selectModel").options.length > 1) {
    const other = [...id("selectModel").options].find((o) => o.value !== model).value, name = () => text("ddModelTxt"), before = name();
    be("on"); id("selectModel").value = other; id("selectModel").dispatchEvent(new Event("change", { bubbles: true })); be("on", { selectedModelId: other }); await W(300);
    ok("another model while it is on: the page offers to change", name() !== before && seen(id("btnStart")) && text("btnStart") === "Cambia modello", [name(), text("btnStart")]);
    id("selectModel").value = model; id("selectModel").dispatchEvent(new Event("change", { bubbles: true })); be("off"); await W(700);
  } else { be("off"); await W(700); }

  // ---- the GPUs
  tap(id("ddGpuBtn")); await W(600);
  const ways = [...id("svWays").children], fine = () => [...document.querySelectorAll("#gpuAccept .gpu-accept-row button")], yes = () => fine().filter((b) => b.getAttribute("aria-pressed") === "true").length;
  ok("GPU: the ways to ask for it, one chosen", ways.length >= 3 && ways.filter((b) => b.getAttribute("aria-selected") === "true").length === 1, ways.map((b) => b.textContent));
  if (fine().length) { for (let i = 0; i < 12 && yes() > 1; i++) { fine().find((b) => b.getAttribute("aria-pressed") === "true").click(); await W(60); } const one = yes(); fine().find((b) => b.getAttribute("aria-pressed") === "true")?.click(); await W(60); ok("GPU: at least one is always fine", one === 1 && yes() === 1, [one, yes()]); ok("GPU: the page says which", /\S/.test(text("ddGpuTxt")), text("ddGpuTxt")); }
  Sheet.close(); await W(300);

  // ---- switching off by itself
  tap(id("btnSvIdle")); await W(500); [...id("svIdleRow").children].find((b) => b.dataset.v === "30")?.click(); await W(100);
  ok("off after 30 minutes: chosen, and the page says it", id("selectIdleShutdown").value === "30" && text("svIdleSub") === "Dopo 30 min" && id("btnSvIdle").classList.contains("lit"), [id("selectIdleShutdown").value, text("svIdleSub")]);
  Sheet.close(); await W(250);

  // ---- the register
  appendLogLine("❌ Errore di prova"); ok("an error is told on the page", text("svLogSub") === "Un errore", text("svLogSub"));
  tap(id("btnSvLog")); await W(400); ok("the register has it, and it has been read", /Errore di prova/.test(id("logBox").textContent) && text("svLogSub") === "Tutto bene", text("svLogSub")); Sheet.close(); await W(250);

  // ---- the settings of the model
  tap(id("btnModelSettings")); await until(() => front() === "msetSheet"); await W(700);
  const modes = [...id("msMode").children], easy = modes[0], pro = modes[1], save = id("msetSave"), card = $1("#msetSheet > .sv-card"), sets = () => [...document.querySelectorAll("#msetSheet .sv-set")].filter(seen).length;
  tap(easy); await W(600); ok("simple: no lists of controls", !card.classList.contains("is-pro") && !sets(), sets());
  tap(pro); await W(600); ok("expert: all of them, in sight", card.classList.contains("is-pro") && sets() >= 5 && !left().length, [sets(), left()]);
  Sheet.close(); await W(300); tap(id("btnModelSettings")); await W(700); ok("the view is remembered", card.classList.contains("is-pro"));
  const llm = modelById(id("selectModel").value)?.category === "llm";
  if (llm) {
    const row = () => [...document.querySelectorAll("#msetLlmBody .sv-set")].filter(seen).find((s) => /Se il contesto/.test(s.textContent)), pick = (t) => [...row().querySelectorAll(".sv-chips button")].find((b) => b.textContent.trim() === t), chosen = () => row().querySelector('[aria-pressed="true"]')?.textContent.trim();
    const was = chosen(), to = was === "Si ferma" ? "Lo accorcia" : "Si ferma"; ok("nothing changed, nothing to save", !seen(save));
    tap(pick(to)); await W(120); ok("changed: it can be saved", seen(save) && chosen() === to, chosen());
    const cut = []; for (const l of ["it", "en", "es", "ru", "zh", "ja"]) { I18N.setLang(l); await W(120); for (const b of document.querySelectorAll("#msetSheet .sv-foot button, .sv-tile b, .sv-tile small, .sv-act button")) if (seen(b) && b.scrollWidth > b.clientWidth + 1) cut.push(`${l} ${b.textContent}`); } I18N.setLang("it"); await W(120);
    ok("no button is cut, in any language", !cut.length, cut);
    Sheet.close(); await W(300); tap(id("btnModelSettings")); await W(700); ok("closed without saving: as before", chosen() === was && !seen(save), [chosen(), was]);
    tap(pick(to)); await W(120); tap(save); await until(() => !front(), 2500); await W(200); tap(id("btnModelSettings")); await W(700); ok("saved: it is kept", chosen() === to && !seen(save), [chosen(), to]);
    tap(pick(was)); await W(120); if (seen(save)) { tap(save); await until(() => !front(), 2500); } else Sheet.close(); await W(300);
    const q = [...document.querySelectorAll("#msetSheet .mset-q")]; tap(id("btnModelSettings")); await W(700); const help = q.find(seen); tap(help); await W(200);
    ok("the question mark opens its explanation", help.getAttribute("aria-expanded") === "true" && seen(help.closest(".sv-set, .sv-block").querySelector(".mset-help")), help.outerHTML.slice(0, 80)); Sheet.close(); await W(300);
  }
  ok("no errors", !errs.length, errs.slice(0, 4));
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  finally {
    try { Sheet.close(); const back = (e, v) => { if (e.value !== v) { e.value = v; e.dispatchEvent(new Event("change", { bubbles: true })); } }; back(id("selectModel"), model); back(id("selectGpu"), gpu); back(id("selectIdleShutdown"), idle); for (const [k, v] of [["modelView", view], ["gpuAccept", accepted]]) v == null ? localStorage.removeItem(k) : localStorage.setItem(k, v); I18N.setLang(lang); renderSnapshot(snap = first); } catch (_) {}
  }
  window.__report = out.join("\n");
})();
