// The languages to talk in, in the real app: taken away, downloaded again from a pretend place, chosen.
// VOICES=<folder with tts/, asr/ and piper.tar.gz> tests/app/run.sh <program> tests/app/voices.js
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(30); } return false; };
  const q = (s) => document.querySelector(s), row = (l) => q(`#vlList [data-pick="${l}"]`)?.parentElement, text = (l) => row(l)?.querySelector("small").textContent || "";
  const of = async (l) => (await invoke("voice_langs")).find((x) => x.lang === l);
  const yes = async () => { await till(() => q(".confirm-back [data-r='1']"), 2000); const m = q(".confirm-msg")?.textContent || ""; q(".confirm-back [data-r='1']")?.click(); await wait(300); return m; };
  try {
    I18N.setLang("it"); await wait(200); Settings.open(); await wait(300); q('.set-tile[data-go="chat"]').click(); await wait(200);
    ok("the settings say the language", $("setVoiceVal").textContent === "Italiano", $("setVoiceVal").textContent);
    q('[data-act="voices"]').click(); await till(() => row("ja"), 4000);
    ok("ten languages, and the one of the app", document.querySelectorAll("#vlList .vl-row").length === 11 && row("").classList.contains("on"), $("vlList")?.textContent);
    ok("what is here is ready, the rest says how much it is", text("it") === "Pronta" && /64 MB/.test(text("en")) && /98 MB/.test(text("fr")) && /35 MB/.test(text("ja")), ["it", "en", "fr", "ja"].map(text));
    ok("only what is here can be taken away", q("#vlList [data-drop='it']") && document.querySelectorAll("#vlList [data-drop]").length === 1);

    q("#vlList [data-drop='it']").click(); const said = await yes();
    ok("it asks, and says what goes with it", /Italiano/.test(said) && /English, Español, Português/.test(said), said);
    ok("taken away", await till(() => /MB/.test(text("it")), 4000) && !(await of("it")).ears && !(await of("it")).voice, text("it"));

    const seen = new Set(), eye = setInterval(() => seen.add(text("it")), 15);
    q("#vlList [data-get='it']").click(); q("#vlList [data-get='en']").click(); await wait(60);
    ok("one at a time, the other waits", /attesa/.test(text("en")) && !q("#vlList [data-get='it']"), text("en"));
    ok("downloaded", await till(() => text("it") === "Pronta", 50000), text("it")); clearInterval(eye);
    const pct = [...seen].map((s) => +(s.match(/(\d+)%/)?.[1] ?? -1)).filter((n) => n >= 0);
    ok("the percentage only goes up", pct.length > 2 && Math.max(...pct) < 100 && pct.every((n, i) => !i || n > pct[i - 1]), pct);
    const it = await of("it"); ok("it is understood and spoken", it.ears && it.voice && !it.sizeMb && (await invoke("tts_speak", { text: "Ciao a tutti.", lang: "it" })).length > 9000, it);
    ok("what cannot be had is said, and can be tried again", await till(() => q("#vlList [data-get='en']"), 15000) && !(await of("en")).voice, text("en"));

    row("fr").querySelector("[data-pick]").click(); await wait(200);
    const p = (await invoke("prefs_get")).find((x) => x.id === "choice:voiceLang");
    ok("the chosen one is for the voice only, and for the other devices", Voice.lang() === "fr" && I18N.lang === "it" && p?.value === "fr" && row("fr").classList.contains("on") && $("setVoiceVal").textContent === "Français", [Voice.lang(), p]);
    ok("the app speaks it too", Talk.test.aloud("Il codice è sullo schermo.") === "Le code est à l'écran.");
    applyChoices([{ id: "choice:voiceLang", value: "es" }]); await wait(150);
    ok("chosen on another device", row("es").classList.contains("on") && Talk.test.aloud("Il codice è sullo schermo.") !== "Il codice è sullo schermo.", Talk.test.aloud("Il codice è sullo schermo."));
    row("").querySelector("[data-pick]").click(); await wait(150); I18N.setLang("en"); await wait(300);
    ok("with the app it changes with the app", Voice.lang() === "en" && text("") === "English" && $("vlTitle").textContent === "Voice languages" && !/Pronta|scaricare/.test($("vlList").textContent), $("vlList").textContent);
    I18N.setLang("it"); await wait(200);
    ok("nothing is cut", [...document.querySelectorAll("#vlList small, #vlList b")].every((x) => x.scrollWidth <= x.clientWidth + 1 && x.scrollHeight <= x.clientHeight + 1));
    document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true })); await wait(300);
    ok("closed, the settings are still there", $("vlSheet").hidden && !$("setSheet").hidden);
    let bad = ""; try { await invoke("voice_lang_remove", { lang: "../../x" }); } catch (e) { bad = String(e); } ok("a name that is not a language takes nothing away", /lingua/.test(bad) && (await of("it")).voice, bad);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
