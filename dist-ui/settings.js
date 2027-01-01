// Settings: tiles that say how things are, and a short page behind each one; on a wide screen both side by side. A search
// finds any of them by its name or by another word for it. What is changed is saved at once, there is no "Save".
// The page is written in index.html: here it is opened, kept in line with the app, and its controls do their work, through
// the functions the rest of the app uses for the same things.
// The interface size is per device (each phone is different): stored in localStorage, not synced.
(() => {
  const el = (id) => document.getElementById(id);
  const all = (q, from = document) => [...from.querySelectorAll(q)];
  const t = (s) => (window.I18N ? I18N.t(s) : s);
  const isAndroid = () => !!(window.AndroidFileBridge || window.AndroidAgentBrowser);
  const SCALES = [80, 90, 100, 110, 120, 130];
  const GITHUB = "https://github.com/SickoZack/prometio";

  // ------------------------------------------------------------------ interface size
  // Linux/desktop: the webview's own zoom (everything scales, measures stay consistent).
  // Android (the webview has no native zoom): the page viewport is made narrower and scaled up to the
  // screen, like a browser zoom, so menus and popups keep their right place (CSS zoom would move them).
  const VIEWPORT_1 = "width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no";
  let baseWidth = 0;
  function setViewport(s) {
    const meta = document.querySelector('meta[name="viewport"]');
    if (!meta) return;
    if (s === 1) { meta.setAttribute("content", VIEWPORT_1); return; }
    if (!baseWidth) {
      meta.setAttribute("content", VIEWPORT_1);
      baseWidth = window.innerWidth || screen.width;
    }
    const w = Math.round(baseWidth / s);
    meta.setAttribute("content", `width=${w}, initial-scale=${s}, minimum-scale=${s}, maximum-scale=${s}, user-scalable=no`);
  }
  // turning the phone: measure the width again at 100%, then scale
  window.addEventListener("orientationchange", () => { baseWidth = 0; setTimeout(() => setViewport(uiScale() / 100), 250); });
  function uiScale() {
    const v = Number(localStorage.getItem("uiScale") || 100);
    return SCALES.includes(v) ? v : 100;
  }
  async function applyScale(pct) {
    const s = pct / 100;
    let native = false;
    const wv = window.__TAURI__?.webview?.getCurrentWebview?.();
    if (wv && !isAndroid()) {
      try { await wv.setZoom(s); native = true; } catch (_) {}
    }
    window.uiNativeZoom = native ? s : 1; // the docked browser panel converts its slot's position with it
    // phones (Android app, or a phone-size preview): the page viewport; a desktop browser ignores that, so
    // there the app area itself is zoomed (popups drawn over the page keep their normal size)
    const phone = isAndroid() || matchMedia("(pointer: coarse)").matches;
    const shellZoom = !native && !phone && s !== 1;
    if (!native && phone) setViewport(s);
    else setViewport(1);
    document.documentElement.style.setProperty("--ui-scale", String(s));
    document.documentElement.classList.toggle("ui-shell-zoom", shellZoom);
    window.dispatchEvent(new Event("resize"));
  }

  // ------------------------------------------------------------------ refresh rate actually reached
  // The app draws with requestAnimationFrame, which follows the screen (60, 90, 120, 144 Hz…): this measures
  // it for a moment so the Settings can show it.
  function measureHz(ms = 700) {
    return new Promise((resolve) => {
      const t = [];
      const start = performance.now();
      const step = (now) => {
        t.push(now);
        if (now - start < ms) requestAnimationFrame(step);
        else {
          // the clock of a page may go by whole milliseconds: the mean is right where one frame is not. A frame that was late is left out
          const d = t.slice(1).map((x, i) => x - t[i]).sort((a, b) => a - b), usual = d.filter((x) => x < d[d.length >> 1] * 1.6);
          const hz = 1000 / (usual.reduce((a, b) => a + b, 0) / usual.length || 16.7);
          const common = [30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 240];
          const near = common.reduce((a, b) => (Math.abs(b - hz) < Math.abs(a - hz) ? b : a));
          resolve(Math.abs(near - hz) < near * 0.04 ? near : Math.round(hz)); // a screen of any other rate says its own
        }
      };
      requestAnimationFrame(step);
    });
  }

  // ------------------------------------------------------------------ how things are
  const on = (id, v) => { const c = el(id); if (c && c.checked !== !!v) c.checked = !!v; };
  const say = (id, s) => { const x = el(id); if (x && x.textContent !== s) x.textContent = s; };
  const choose = (id, v) => all("button", el(id)).forEach((b) => { const yes = b.dataset.v === String(v); b.classList.toggle("selected", yes); b.setAttribute("aria-checked", String(yes)); });
  /** The entries of a list: [value, text]. Written again only when they change, or the list would close while it is open. */
  const fill = (id, list, v) => {
    const s = el(id), mark = JSON.stringify(list);
    if (s.dataset.list !== mark) { s.replaceChildren(...list.map(([value, text]) => new Option(text, value))); s.dataset.list = mark; }
    if (s.value !== String(v)) s.value = String(v);
  };
  const editing = (id) => document.activeElement === el(id);
  const chosen = (name, v) => all(`input[name="${name}"]`).forEach((r) => { r.checked = r.value === v; });
  // "Hugging Face · aggiungi token": what comes after the point, in the button of the menu that has the logic
  const stateOf = (id) => { const x = (el(id)?.textContent || "").trim(); return x.includes("·") ? x.split("·").slice(1).join("·").trim() : ""; };
  const count = (n, one, many) => t(n === 1 ? one : many.replace("{0}", n));

  let guard = [];
  function defences() {
    const s = window.ChatStatus?.safety?.();
    if (!s) return [];
    const free = currentPerm() === "full", phone = s.system === "android";
    return [
      s.fence ? ["Recinto", "I programmi che avvia scrivono solo nella sua cartella. Non vedono chiavi, password, browser e documenti: lo fa rispettare il sistema, non il modello.", !free]
        : phone ? ["Niente comandi", "Sul telefono non avvia programmi, e Android lo tiene separato dalle altre app.", true]
          : ["Comandi conosciuti", "Avvia da solo solo i comandi che l'app riconosce. Prima di un programma del progetto chiede.", !free],
      s.fence && ["Stanza separata", s.room ? "File temporanei, memoria e terminali sono solo suoi, come in un contenitore." : "Questo sistema non la permette: restano le altre difese.", !free && s.room],
      s.fence && ["Rete controllata", "I suoi programmi non arrivano agli altri programmi del PC né agli apparecchi di casa.", !free],
      !phone && ["Cartelle sconosciute", "Se una cartella ha istruzioni per l'agente te le mostra, e le segue solo con il tuo sì.", !free],
      ["Domande prima di agire", "Pagare, inviare, pubblicare, cancellare, scrivere password, uscire dalla sua cartella.", !free],
      ["Ordini nascosti", "Se una pagina prova a dargli ordini non li segue, e da lì in poi chiede per tutto.", !free],
    ].filter(Boolean);
  }

  /** What the X does: of this computer only (tray.rs). A phone has nothing of the kind. */
  function closing(v) {
    el("setCloseBox").hidden = el("setStaysRow").hidden = !v?.can;
    if (!v?.can) return;
    on("setStays", v.stays);
    say("setStaysSub", t(!v.stays ? (v.bot ? "Chiudere la finestra chiude Prometio e ferma il bot" : "Chiudere la finestra chiude Prometio") : v.icon ? "L'icona vicino all'orologio riapre la finestra, o chiude tutto" : "Riapri Prometio per rivedere la finestra"));
  }

  function sync() {
    const s = typeof snap !== "undefined" && snap ? snap : {};
    const dark = document.documentElement.dataset.theme !== "light", scale = uiScale();
    const perm = currentPerm(), free = perm === "full";
    // look
    choose("setTheme", dark ? "dark" : "light");
    choose("setScale", scale);
    choose("setRefresh", localStorage.getItem("refreshMode") === "60" ? "60" : "auto");
    fill("setLang", Object.entries(window.I18N?.LANGS || {}), window.I18N?.lang || "it");
    on("setSound", soundEnabled);
    on("setSmooth", localStorage.getItem("smoothText") !== "0");
    el("setHapticRow").hidden = !window.Haptic?.available();
    on("setHaptic", localStorage.getItem("haptics") !== "0");
    // accounts
    const provN = window.Providers?.count?.() || 0;
    say("setGoogle", t(s.isSignedIn ? "Esci" : "Accedi"));
    el("setGoogle").classList.toggle("accent", !s.isSignedIn);
    say("setGoogleSub", t(s.isSignedIn ? "Collegato: GPU Colab e sincronizzazione" : "Serve per le GPU Colab e per sincronizzare"));
    say("setProvVal", provN ? count(provN, "1 collegato", "{0} collegati") : t("nessuno"));
    say("setHfVal", t(stateOf("btnHf")));
    say("setCivitaiVal", t(stateOf("btnCivitai")));
    // chat
    chosen("setProfile", chatProfile);
    if (!editing("systemPromptInput")) el("systemPromptInput").value = customSystemPrompt;
    if (!editing("tempRange")) el("tempRange").value = String(chatTemperature || 0);
    showTemperature();
    on("setCompact", autoCompactOn);
    say("setVoiceVal", window.VoiceLangs?.name() || "");
    for (const [id, video] of [["setImgModel", false], ["setVidModel", true]]) {
      const name = window.Providers?.makerName?.(video) || "";
      say(id, name ? name.split(" · ")[0] : t("GPU Colab"));
      el(id).title = name;
    }
    // agent
    const folder = activeWorkspaceDir || "", name = folder.split(/[\\/]/).filter(Boolean).pop() || "";
    say("setFolder", folder);
    const c = window.Addons?.counts?.() || {};
    say("setAddVal", c.skills || c.plugins ? [c.skills && count(c.skills, "1 skill", "{0} skill"), c.plugins && count(c.plugins, "1 plugin", "{0} plugin")].filter(Boolean).join(" · ") : "");
    say("setTeamVal", t(Team.state().on ? "Attiva" : ""));
    // safety
    chosen("setPerm", perm);
    const where = window.ChatStatus?.safety?.();
    say("setFullSub", t(where?.system === "android" ? "Fa tutto da solo, senza chiedere" : "Legge e cambia tutto quello che puoi tu, senza chiedere"));
    el("setSitesRow").hidden = !where?.fence;
    on("setSites", !free && !agentSitesAll());
    el("setSites").disabled = free;
    const d = defences();
    if (JSON.stringify(d) !== JSON.stringify(guard)) {
      guard = d;
      el("setGuardList").replaceChildren(...d.map(([title, text, ok]) => {
        const li = document.createElement("li");
        li.className = ok ? "on" : "";
        const b = document.createElement("b"), small = document.createElement("small");
        b.textContent = title; small.textContent = text;
        li.append(b, small);
        return li;
      }));
    }
    const up = d.filter((x) => x[2]).length;
    say("setGuardSub", !up ? t("Spente: con «Accesso completo» fa tutto da solo") : count(up, "1 difesa attiva", "{0} difese attive"));
    // GPU
    const idle = el("selectIdleShutdown");
    if (idle) fill("setIdle", [...idle.options].map((o) => [o.value, t(o.textContent)]), idle.value);
    const ts = (el("tsState")?.textContent || "").trim();
    say("setTsVal", ts);
    say("setVersion", (document.querySelector(".brand-sub")?.textContent || "").trim());
    const up_ = window.Update?.state();
    on("setUpdates", up_?.on !== false);
    say("setUpSub", up_?.found ? t(`C'è la versione ${up_.found.version}`) : up_?.checked ? t(`Hai l'ultima versione · controllato ${new Date(up_.checked).toLocaleString(window.I18N?.lang || "it", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })}`) : t("Non ancora controllato"));
    // the tiles
    say("setSum_look", [t(dark ? "Scuro" : "Chiaro"), window.I18N?.LANGS?.[I18N.lang], `${scale}%`].filter(Boolean).join(" · "));
    say("setSum_keys", [s.isSignedIn ? "Google" : t("Google non collegato"), provN && s.isSignedIn && count(provN, "1 provider", "{0} provider")].filter(Boolean).join(" · "));
    say("setSum_chat", t({ assistant: "Assistente", coder: "Coder", researcher: "Ricercatore", creative: "Creativo" }[chatProfile] || "Il mio stile"));
    say("setSum_agent", name);
    say("setSum_safe", [t({ plan: "Solo lettura", ask: "Chiedi", auto: "Auto", full: "Accesso completo" }[perm]), up && count(up, "1 difesa", "{0} difese")].filter(Boolean).join(" · "));
    say("setSum_gpu", idle ? t(idle.value === "0" ? "Non si spegne da sola" : `Si spegne dopo ${idle.options[idle.selectedIndex]?.textContent}`) : "");
    say("setSum_info", (document.querySelector(".brand-sub")?.textContent || "").trim());
  }
  const askClosing = () => invoke("window_close").then(closing, () => closing(null));
  const showTemperature = () => { const v = parseFloat(el("tempRange").value); say("tempValue", t(v > 0 ? `Temperatura ${v.toFixed(1)}` : "Automatica: quella consigliata dal modello")); };
  function showHz() {
    say("setHzSub", t("Misuro…"));
    setTimeout(() => measureHz().then((hz) => say("setHzSub", t(`Ora ${hz} Hz. Ridotta consuma meno.`))), 400);
  }

  // ------------------------------------------------------------------ what the controls do
  const later = (f, ms) => { let n; return (...a) => { clearTimeout(n); n = setTimeout(() => f(...a), ms); }; };
  function saveStyle() {
    setChoice("chatProfile", chatProfile);
    setChoice("customSystemPrompt", customSystemPrompt);
    sync();
  }
  const typed = later(() => saveStyle(), 500);

  function wire() {
    const change = (id, f) => el(id)?.addEventListener("change", (e) => { f(e.target); sync(); });
    const pick = (id, f) => el(id).addEventListener("click", async (e) => {
      const b = e.target.closest("button");
      if (!b || b.classList.contains("selected")) return;
      SoundFX.click();
      await f(b.dataset.v);
      sync();
    });
    pick("setTheme", (v) => switchTheme(v));
    pick("setScale", async (v) => { localStorage.setItem("uiScale", v); await applyScale(+v); });
    pick("setRefresh", (v) => { localStorage.setItem("refreshMode", v); applyRefresh().then((later) => (later ? say("setHzSub", t("Vale dalla prossima apertura di Prometio.")) : showHz())); });
    change("setLang", (x) => chooseLang(x.value));
    change("setSound", () => el("btnSoundToggle")?.click());
    change("setHaptic", (x) => { localStorage.setItem("haptics", x.checked ? "1" : "0"); if (x.checked) window.Haptic?.fire("done"); }); // feel it right away
    el("setStays").addEventListener("change", (e) => invoke("window_close_set", { stays: e.target.checked }).then(closing, (x) => { notify(errText(x), "warn"); e.target.checked = !e.target.checked; }));
    change("setSmooth", (x) => setChoice("smoothText", x.checked ? "1" : "0"));
    all('input[name="setProfile"]').forEach((r) => r.addEventListener("change", () => {
      chatProfile = r.value;
      if (PROFILE_PRESETS[chatProfile]) { customSystemPrompt = PROFILE_PRESETS[chatProfile]; el("systemPromptInput").value = customSystemPrompt; } else el("systemPromptInput").focus();
      saveStyle();
    }));
    // the text of a style, changed, is a style of the user's own
    el("systemPromptInput").addEventListener("input", (e) => {
      customSystemPrompt = e.target.value.trim();
      if (chatProfile !== "custom" && customSystemPrompt !== PROFILE_PRESETS[chatProfile]) { chatProfile = "custom"; chosen("setProfile", "custom"); }
      typed();
    });
    el("tempRange").addEventListener("input", showTemperature);
    change("tempRange", (x) => { chatTemperature = parseFloat(x.value) || null; setChoice("chatTemperature", chatTemperature ? chatTemperature.toFixed(2) : "auto"); });
    change("setCompact", (x) => {
      autoCompactOn = x.checked;
      setChoice("autoCompact", autoCompactOn);
      if (el("ctxAutoChk")) el("ctxAutoChk").checked = autoCompactOn;
    });
    for (const id of ["setImgModel", "setVidModel"]) el(id).addEventListener("click", (e) => Picker.open({ anchor: e.currentTarget, mode: e.currentTarget.dataset.maker, only: true }));
    addEventListener("maker-chosen", () => sync());
    all('input[name="setPerm"]').forEach((r) => r.addEventListener("change", async () => { await pickPerm(r.value); sync(); }));
    change("setSites", (x) => setAgentSites(!x.checked));
    change("setUpdates", async (x) => {
      window.Update?.set(x.checked);
      await invoke("prefs_put", { entry: { id: "updates", on: x.checked } }).catch(() => {});
      if (typeof scheduleSync === "function") scheduleSync(800);
      if (x.checked) window.Update?.check();
    });
    change("setIdle", (x) => { const s = el("selectIdleShutdown"); s.value = x.value; s.dispatchEvent(new Event("change", { bubbles: true })); });
    el("setFolderPick").addEventListener("click", (e) => window.ChatStatus?.openMenu(e.currentTarget));
    if (typeof window.AndroidFileBridge?.pickFolder === "function") {
      for (const [id, there] of [["btnPickFolder", true], ["btnAppFolder", true], ["btnOpenWorkspace", false], ["setFolderPick", false]]) el(id).hidden = !there;
    }
    all("[data-act]", el("setSheet")).forEach((b) => b.addEventListener("click", () => act(b.dataset.act)));
    document.addEventListener("permchange", sync);
  }

  // the windows of the app open in front of this page, which is still there when they close
  function act(a) {
    const press = (id) => el(id)?.click();
    switch (a) {
      case "google": return press("btnAuth");
      case "providers": return window.Providers?.openSheet();
      case "hf": return press("btnHf");
      case "civitai": return press("btnCivitai");
      case "search": return press("btnSearchKey");
      case "addons": return window.Addons?.open();
      case "team": return Team.open();
      case "voices": return VoiceLangs.open();
      case "refresh": return press("btnRefresh");
      case "drive": return invoke("drive_folder_link").then(openExternal).catch((e) => notify(errText(e)));
      case "update": return window.Update?.check(true);
      case "github": return openExternal(GITHUB);
      case "issue": return openExternal(`${GITHUB}/issues/new`);
      case "third": return showThird();
      // it has a window of its own, in the page of the GPU
      case "tailscale": {
        close();
        switchToTab("server");
        setTimeout(() => Sheet.open("svTs"), 420);
      }
    }
  }

  // ------------------------------------------------------------------ search
  const plain = (s) => s.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
  function find(text) {
    const words = plain(text).split(/\s+/).filter(Boolean);
    const box = el("setFound");
    el("setTiles").hidden = !!words.length;
    box.hidden = !words.length;
    if (!words.length) return box.replaceChildren();
    const hits = [];
    for (const page of all(".set-page")) {
      const where = page.querySelector(".set-title").textContent;
      for (const r of all("[data-k]", page)) {
        if (r.hidden) continue;
        const name = r.querySelector("b").textContent, sub = r.querySelector("small")?.textContent || "";
        const inName = plain(`${name} ${r.dataset.k}`), rest = plain(`${sub} ${where}`);
        if (words.every((w) => inName.includes(w) || rest.includes(w))) hits.push([words.every((w) => plain(name).includes(w)) ? 0 : words.every((w) => inName.includes(w)) ? 1 : 2, name, where, page.dataset.page, r]);
      }
    }
    hits.sort((a, b) => a[0] - b[0]);
    box.replaceChildren(...hits.slice(0, 12).map(([, name, where, page, r]) => {
      const b = document.createElement("button"), title = document.createElement("b"), small = document.createElement("small");
      b.type = "button"; b.className = "set-row";
      title.textContent = name; small.textContent = where;
      const main = document.createElement("span"); main.className = "set-row-main"; main.append(title, small);
      b.append(main);
      b.addEventListener("click", () => { go(page); show(r); });
      return b;
    }));
    if (!hits.length) { const no = document.createElement("p"); no.className = "set-none"; no.textContent = t("Nessuna impostazione con questo nome."); box.append(no); }
  }
  function show(r) {
    r.scrollIntoView({ block: "center" });
    r.classList.remove("set-here");
    void r.offsetWidth; // the same one twice lights up twice
    r.classList.add("set-here");
  }

  // ------------------------------------------------------------------ the pages
  const wide = matchMedia("(min-width: 860px)");
  let timer = 0, last = "look", from = null;
  const at = () => el("setWin").dataset.at;
  function go(page) {
    const home = !page, narrow = !wide.matches;
    if (home && !narrow) page = last;
    if (page) last = page;
    el("setWin").dataset.at = page;
    all(".set-page").forEach((s) => { s.hidden = s.dataset.page !== page; });
    all(".set-tile").forEach((b) => (b.dataset.go === page ? b.setAttribute("aria-current", "page") : b.removeAttribute("aria-current")));
    if (page === "chat") refreshMemoryList();
    if (page === "look") showHz();
    if (narrow) (page ? el(`setPg_${page}`) : home && from?.isConnected ? from : el("setTitle")).focus({ preventScroll: !page });
    sync();
  }

  /** The licences of the projects whose code is in the app: their text is with it (third-party.txt), also without a network. */
  async function showThird() {
    if (!el("thirdSheet")) {
      document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="thirdSheet" hidden><div class="card hub-sheet-card" role="dialog" aria-modal="true" aria-labelledby="thirdTitle"><div class="hub-sheet-head"><div class="hub-sheet-name" id="thirdTitle">Progetti usati</div><button type="button" class="btn-mini" data-close>Chiudi</button></div><pre class="third-text" tabindex="0" data-no-i18n></pre></div></div>`);
      const sh = el("thirdSheet");
      sh.addEventListener("click", (e) => { if (e.target === sh || e.target.closest("[data-close]")) sh.hidden = true; });
      document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !sh.hidden) { e.preventDefault(); e.stopImmediatePropagation(); sh.hidden = true; } }, true);
    }
    const text = el("thirdSheet").querySelector("pre");
    if (!text.textContent) text.textContent = await fetch("third-party.txt").then((r) => r.text()).catch(() => `${GITHUB}/blob/main/dist-ui/third-party.txt`);
    el("thirdSheet").hidden = false;
  }

  let coming = 0, going = 0; // opened and closed in a hurry: the last one counts
  function open(page = "") {
    if (typeof closeDropdown === "function") closeDropdown();
    const sh = el("setSheet");
    if (going) { clearTimeout(going); going = 0; sh.hidden = true; } // it was on its way out: it comes in again
    if (sh.hidden) {
      sh.hidden = false;
      const x = document.createElement("div");
      x.style.cssText = "position:absolute;visibility:hidden;width:60px;height:60px;overflow-y:scroll";
      el("setWin").append(x);
      el("setWin").style.setProperty("--bar", `${Math.min(16, x.offsetWidth - x.clientWidth)}px`);
      x.remove();
      el("setFind").value = "";
      find("");
      coming = requestAnimationFrame(() => sh.classList.add("open"));
      clearInterval(timer);
      timer = setInterval(sync, 1500); // a sign-in, a key, another device: what changes meanwhile is seen
      askClosing();
      window.ChatStatus?.readSafety?.().then(sync);
      invoke("get_workspace_dir").then((p) => { activeWorkspaceDir = p; sync(); }).catch(() => {});
    }
    go(typeof page === "string" ? page : "");
    if (wide.matches) el("setTitle").focus({ preventScroll: true });
  }
  function close() {
    const sh = el("setSheet");
    if (!sh || sh.hidden) return;
    clearInterval(timer);
    cancelAnimationFrame(coming);
    sh.classList.remove("open");
    clearTimeout(going);
    going = setTimeout(() => { going = 0; sh.hidden = true; }, 200);
  }
  /** Another window of the app is in front of this one. */
  const covered = () => { const x = document.elementFromPoint(innerWidth / 2, innerHeight / 2); return x && !el("setSheet").contains(x); };

  function wireSheet() {
    const sh = el("setSheet");
    all("[data-set-close]", sh).forEach((b) => b.addEventListener("click", close));
    all("[data-set-back]", sh).forEach((b) => b.addEventListener("click", () => go("")));
    el("setTiles").addEventListener("click", (e) => { const b = e.target.closest("[data-go]"); if (b) { from = b; SoundFX.click(); go(b.dataset.go); } });
    el("setFind").addEventListener("input", (e) => find(e.target.value));
    let down = null; // a text selected with the mouse and let go outside is not a click outside
    sh.addEventListener("pointerdown", (e) => { down = e.target; });
    sh.addEventListener("click", (e) => { if (e.target === sh && down === sh) close(); });
    // before the others hear it: a window in front of this one closes by itself, and this one must not follow it
    document.addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || sh.hidden || covered()) return;
      e.preventDefault(); // the Back key of the phone comes here too: one step at a time
      e.stopImmediatePropagation();
      if (el("setFind").value) { el("setFind").value = ""; find(""); } else if (at() && !wide.matches) go(""); else close();
    }, true);
    wide.addEventListener("change", () => { if (!sh.hidden) go(at()); });
    // the ⋯ button of the top bar is the gear that opens this page
    const more = el("btnMoreMenu");
    if (more) {
      more.innerHTML = '<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg>';
      more.setAttribute("aria-label", "Impostazioni");
      more.title = "Impostazioni";
      more.removeAttribute("aria-haspopup");
      more.addEventListener("click", (e) => { e.stopImmediatePropagation(); e.stopPropagation(); open(); }, true);
    }
    el("btnChatSettings")?.addEventListener("click", () => open("chat"));
  }

  // Android: the window asks the display for its fastest mode, or 60 Hz (MainActivity.kt). Linux: as fast as the screen, or
  // half of it when it is a fast one (refresh.rs)
  function applyRefresh() {
    const less = localStorage.getItem("refreshMode") === "60";
    try { window.AndroidPowerBridge?.setRefreshMode?.(less ? "60" : "auto"); } catch (_) {}
    return invoke("set_refresh", { full: !less }).catch(() => false);
  }

  function wireAll() {
    wireSheet();
    wire();
    applyScale(uiScale());
    applyRefresh();
  }
  window.Settings = { open, close, applyScale, sync: () => { if (!el("setSheet").hidden) sync(); } };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wireAll);
  else wireAll();
})();
