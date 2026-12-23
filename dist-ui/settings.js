// Settings page: one place for everything that was spread around the app (theme, interface size,
// language, sounds, Google account, keys, API providers, Tailscale, chat, browser, GPU, info).
// It reuses the app's own dialogs and controls (it clicks / mirrors them), so no logic is duplicated.
// The interface size is per device (each phone is different): stored in localStorage, not synced.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (t) => String(t ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const isAndroid = () => !!(window.AndroidFileBridge || window.AndroidAgentBrowser);
  const SCALES = [80, 90, 100, 110, 120, 130];
  const ic = (d) => `<svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  const ICONS = {
    look: '<circle cx="12" cy="12" r="9"/><path d="M12 3v18M12 3a9 9 0 0 1 0 18"/>',
    key: '<circle cx="8" cy="15" r="4"/><path d="M10.8 12.2 20 3M16 7l3 3M14 9l2 2"/>',
    chat: '<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.4A8 8 0 1 1 21 12z"/>',
    gpu: '<rect x="3" y="6" width="18" height="12" rx="2"/><path d="M7 10h4v4H7zM15 10h2M15 14h2"/>',
    info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8h.01"/>',
    chev: '<path d="m9 6 6 6-6 6"/>',
  };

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
          const d = t.slice(1).map((x, i) => x - t[i]).sort((a, b) => a - b);
          const med = d[Math.floor(d.length / 2)] || 16.7;
          const hz = 1000 / med;
          const common = [30, 48, 50, 60, 72, 75, 90, 100, 120, 144, 165, 240];
          resolve(common.reduce((a, b) => (Math.abs(b - hz) < Math.abs(a - hz) ? b : a)));
        }
      };
      requestAnimationFrame(step);
    });
  }

  // ------------------------------------------------------------------ helpers to reuse the app's controls
  const click = (id) => { const b = el(id); if (b) { close(); setTimeout(() => b.click(), 60); } };
  const txt = (id, fallback = "") => (el(id)?.textContent || fallback).trim();
  const after = (s) => (s.includes("·") ? s.split("·").slice(1).join("·").trim() : s);

  function row({ icon, title, sub, action, value, id, chevron = true }) {
    return `<button type="button" class="set-row" ${id ? `data-act="${id}"` : ""}>
      <span class="set-row-main"><b>${esc(title)}</b>${sub ? `<small>${esc(sub)}</small>` : ""}</span>
      ${value ? `<span class="set-row-val">${esc(value)}</span>` : ""}${action || ""}${chevron ? `<span class="set-chev">${ic(ICONS.chev)}</span>` : ""}
    </button>`;
  }
  const toggle = (on) => `<span class="set-switch${on ? " on" : ""}" aria-hidden="true"><i></i></span>`;

  function sectionHtml(icon, title, body) {
    return `<section class="set-sec"><div class="set-sec-head">${ic(ICONS[icon])}<span>${esc(title)}</span></div><div class="set-sec-body">${body}</div></section>`;
  }

  function render() {
    const s = typeof snap !== "undefined" && snap ? snap : {};
    const dark = document.documentElement.dataset.theme !== "light";
    const scale = uiScale();
    const refresh = localStorage.getItem("refreshMode") === "60" ? "60" : "auto";
    const soundOn = !/disattiv|spent|off/i.test(txt("soundLabel"));
    const autoC = typeof autoCompactOn !== "undefined" ? !!autoCompactOn : localStorage.getItem("autoCompact") !== "false";
    const adb = el("chkAdblock") ? !!el("chkAdblock").checked : true;
    const idleSel = el("selectIdleShutdown");
    const idleOpts = idleSel ? [...idleSel.options].map((o) => `<option value="${esc(o.value)}"${o.value === idleSel.value ? " selected" : ""}>${esc(o.textContent)}</option>`).join("") : "";
    const provN = (() => { try { return (window.Providers?.count?.() ?? null); } catch (_) { return null; } })();
    const version = (document.querySelector(".brand-sub")?.textContent || "").trim();

    const look =
      `<div class="set-row set-static"><span class="set-row-main"><b>Tema</b><small>Chiaro o scuro, su questo dispositivo</small></span>
        <span class="set-seg" role="radiogroup" aria-label="Tema"><button type="button" data-theme-pick="light" class="${dark ? "" : "selected"}" aria-pressed="${!dark}">Chiaro</button><button type="button" data-theme-pick="dark" class="${dark ? "selected" : ""}" aria-pressed="${dark}">Scuro</button></span></div>` +
      `<div class="set-row set-static set-scale"><span class="set-row-main"><b>Dimensione interfaccia</b><small>Ingrandisce o rimpicciolisce testo, pulsanti e riquadri. Vale solo per questo dispositivo.</small></span>
        <span class="set-seg set-seg-wide" role="radiogroup" aria-label="Dimensione interfaccia">${SCALES.map((v) => `<button type="button" data-scale="${v}" class="${v === scale ? "selected" : ""}" aria-pressed="${v === scale}">${v}%</button>`).join("")}</span></div>` +
      `<div class="set-row set-static"><span class="set-row-main"><b>Frequenza di aggiornamento</b><small>Automatica segue lo schermo (60, 90, 120, 144 Hz…); 60 Hz fissi consuma meno batteria. Ora: <span id="setHz">misuro…</span></small></span>
        <span class="set-seg" role="radiogroup" aria-label="Frequenza di aggiornamento"><button type="button" data-refresh="auto" class="${refresh === "auto" ? "selected" : ""}" aria-pressed="${refresh === "auto"}">Automatica</button><button type="button" data-refresh="60" class="${refresh === "60" ? "selected" : ""}" aria-pressed="${refresh === "60"}">60 Hz</button></span></div>` +
      row({ id: "smooth", title: "Testo fluido", sub: "Le risposte compaiono lettera per lettera, alla frequenza dello schermo, invece che a scatti", action: toggle(localStorage.getItem("smoothText") !== "0"), chevron: false }) +
      row({ id: "lang", title: "Lingua", sub: "Lingua dell'interfaccia", value: txt("langLabel") }) +
      row({ id: "sound", title: "Suoni", sub: "Effetti sonori dell'interfaccia", action: toggle(soundOn), chevron: false }) +
      (window.Haptic?.available() ? row({ id: "haptic", title: "Vibrazione", sub: "Piccoli tocchi quando premi un pulsante e mentre arriva la risposta, al ritmo dei token", action: toggle(localStorage.getItem("haptics") !== "0"), chevron: false }) : "");

    const keys =
      row({ id: "google", title: "Account Google", sub: s.isSignedIn ? "Collegato: serve per le GPU Colab e per sincronizzare i dati" : "Non collegato: accedi per usare le GPU Colab", value: s.isSignedIn ? "Esci" : "Accedi" }) +
      row({ id: "providers", title: "Provider API", sub: "OpenRouter, Google AI Studio, DeepSeek, Groq…: chat anche con la GPU spenta", value: provN ? (provN === 1 ? "1 collegato" : `${provN} collegati`) : "nessuno" }) +
      row({ id: "hf", title: "Hugging Face", sub: "Token per avviare gli LLM più in fretta su T4 e A100", value: after(txt("btnHf")) }) +
      row({ id: "civitai", title: "CivitAI", sub: "Token per scaricare modelli e LoRA", value: after(txt("btnCivitai")) }) +
      row({ id: "search", title: "Ricerca web", sub: "Chiave Brave Search per una ricerca completa (facoltativa)" }) +
      row({ id: "tailscale", title: "Tailscale", sub: "Rete privata tra la GPU e i tuoi dispositivi (nella scheda Server)" });

    // where the chat makes pictures: the Colab GPU, or a picture model of an API provider (also chosen in the chat menu)
    const imgModels = window.Providers?.imageModels?.() || [];
    const imgCur = window.Providers?.imageTarget?.() || "";
    const imgRow = `<label class="set-row set-static"><span class="set-row-main"><b>Immagini in chat</b><small>${imgModels.length
        ? "Chi crea le immagini quando le chiedi in chat: la GPU Colab o un modello di un provider API. Si sceglie anche dal menu del modello in chat. Finiscono nella Galleria."
        : "Nessun modello immagini nei tuoi provider: aggiungi OpenRouter, Google AI Studio o OpenAI in «Provider API» e aggiorna i modelli."}</small></span>
        ${imgModels.length ? `<select class="set-select" id="setImgModel" aria-label="Modello immagini"><option value="">GPU Colab</option>${imgModels.map((m) => `<option value="${esc(m.target)}"${m.target === imgCur ? " selected" : ""}>${esc(m.model.split("/").pop())} · ${esc(m.provider)}</option>`).join("")}</select>` : ""}</label>`;

    const chat =
      imgRow +
      row({ id: "profile", title: "Profilo e istruzioni", sub: "System prompt, temperatura e memoria della chat" }) +
      row({ id: "addons", title: "Skill e plugin", sub: "Guide per il modello e strumenti esterni per l'agente" }) +
      row({ id: "autocompact", title: "Compattazione automatica", sub: "Riassume la conversazione quando il contesto si riempie, senza perdere i tuoi messaggi", action: toggle(autoC), chevron: false }) +
      row({ id: "adblock", title: "Blocca pubblicità nel browser", sub: "Pagine più veloci per l'agente", action: toggle(adb), chevron: false });

    const gpu = idleSel
      ? `<label class="set-row set-static"><span class="set-row-main"><b>Spegnimento per inattività</b><small>Spegne la GPU Colab dopo questo tempo senza richieste, per non consumare crediti</small></span>
          <select class="set-select" id="setIdle" aria-label="Spegnimento per inattività">${idleOpts}</select></label>`
      : "";

    const info =
      row({ id: "refresh", title: "Aggiorna stato", sub: "Ricontrolla GPU, account e crediti" }) +
      row({ id: "github", title: "Daemon su GitHub", sub: "Codice, novità e segnalazioni", value: version });

    el("setBody").innerHTML =
      sectionHtml("look", "Aspetto", look) +
      sectionHtml("key", "Account e chiavi", keys) +
      sectionHtml("chat", "Chat e agente", chat) +
      (gpu ? sectionHtml("gpu", "GPU Colab", gpu) : "") +
      sectionHtml("info", "Informazioni", info);
    wire();
  }

  function wire() {
    const body = el("setBody");
    body.querySelectorAll("[data-theme-pick]").forEach((b) => b.addEventListener("click", async () => {
      const want = b.dataset.themePick;
      const now = document.documentElement.dataset.theme === "light" ? "light" : "dark";
      if (want !== now) { SoundFX.click(); await switchTheme(want); }
      render();
    }));
    body.querySelectorAll("[data-refresh]").forEach((b) => b.addEventListener("click", () => {
      localStorage.setItem("refreshMode", b.dataset.refresh);
      applyRefresh();
      render();
      const v = el("setHz"); if (v) v.textContent = "misuro…";
      setTimeout(() => measureHz().then((hz) => { const x = el("setHz"); if (x) x.textContent = `${hz} Hz`; }), 500);
    }));
    body.querySelectorAll("[data-scale]").forEach((b) => b.addEventListener("click", async () => {
      localStorage.setItem("uiScale", b.dataset.scale);
      await applyScale(+b.dataset.scale);
      try { SoundFX.click(); } catch (_) {}
      render();
    }));
    el("setImgModel")?.addEventListener("change", (e) => { window.Providers?.setImageTarget?.(e.target.value); });
    el("setIdle")?.addEventListener("change", (e) => {
      const sel = el("selectIdleShutdown");
      if (!sel) return;
      sel.value = e.target.value;
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    body.querySelectorAll("[data-act]").forEach((b) => b.addEventListener("click", () => act(b.dataset.act)));
  }

  function act(a) {
    switch (a) {
      case "lang": return click("btnLang");
      case "sound": el("btnSoundToggle")?.click(); return setTimeout(render, 30);
      case "haptic": {
        const nowOn = localStorage.getItem("haptics") === "0";
        localStorage.setItem("haptics", nowOn ? "1" : "0");
        if (nowOn) window.Haptic?.fire("done"); // feel it right away
        return render();
      }
      case "smooth": localStorage.setItem("smoothText", localStorage.getItem("smoothText") === "0" ? "1" : "0"); return render();
      case "google": return click("btnAuth");
      case "addons": close(); return setTimeout(() => window.Addons?.open(), 60);
      case "providers": close(); return setTimeout(() => window.Providers?.openSheet(), 60);
      case "hf": return click("btnHf");
      case "civitai": return click("btnCivitai");
      case "search": return click("btnSearchKey");
      case "profile": return click("btnChatSettings");
      case "refresh": return click("btnRefresh");
      case "tailscale": {
        close();
        document.querySelector(".nav-btn")?.click(); // the Server tab
        setTimeout(() => { const i = el("tsKeyInput"); (i?.closest(".card") || i)?.scrollIntoView({ behavior: "smooth", block: "center" }); }, 250);
        return;
      }
      case "autocompact": {
        const on = !(typeof autoCompactOn !== "undefined" ? autoCompactOn : true);
        try { autoCompactOn = on; } catch (_) {}
        localStorage.setItem("autoCompact", String(on));
        if (el("ctxAutoChk")) el("ctxAutoChk").checked = on;
        return render();
      }
      case "adblock": {
        const c = el("chkAdblock");
        if (c) { c.checked = !c.checked; c.dispatchEvent(new Event("change", { bubbles: true })); }
        return render();
      }
      case "github": {
        const url = "https://github.com/SickoZack/colab-ai-server";
        if (typeof openExternal === "function") openExternal(url); else window.open(url, "_blank");
        return;
      }
    }
  }

  // ------------------------------------------------------------------ the page
  function open() {
    if (typeof closeDropdown === "function") closeDropdown();
    render();
    el("setSheet").hidden = false;
    setTimeout(() => measureHz().then((hz) => { const v = el("setHz"); if (v) v.textContent = `${hz} Hz`; }), 300);
    requestAnimationFrame(() => el("setSheet").classList.add("open"));
    el("setClose").focus();
  }
  function close() {
    const sh = el("setSheet");
    if (!sh || sh.hidden) return;
    sh.classList.remove("open");
    setTimeout(() => { if (!sh.classList.contains("open")) sh.hidden = true; }, 180);
  }

  function inject() {
    if (el("setSheet")) return;
    const wrap = document.createElement("div");
    wrap.innerHTML = `
      <div class="set-sheet" id="setSheet" hidden role="dialog" aria-modal="true" aria-labelledby="setTitle">
        <div class="set-panel">
          <div class="set-head"><div><div class="set-title" id="setTitle">Impostazioni</div></div><button class="btn-mini" id="setClose">Chiudi</button></div>
          <div class="set-body" id="setBody"></div>
        </div>
      </div>`;
    document.body.append(...wrap.children);
    el("setClose").addEventListener("click", close);
    el("setSheet").addEventListener("click", (e) => { if (e.target === el("setSheet")) close(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("setSheet").hidden) close(); });
    // the ⋯ button of the top bar becomes the gear that opens this page
    const more = el("btnMoreMenu");
    if (more) {
      more.innerHTML = ic('<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>').replace('width="18" height="18"', 'width="20" height="20"');
      more.setAttribute("aria-label", "Impostazioni");
      more.title = "Impostazioni";
      more.removeAttribute("aria-haspopup");
      more.addEventListener("click", (e) => { e.stopImmediatePropagation(); e.stopPropagation(); open(); }, true);
    }
  }

  // Android: the window asks the display for its fastest mode, or 60 Hz (MainActivity.kt)
  function applyRefresh() {
    try { window.AndroidPowerBridge?.setRefreshMode?.(localStorage.getItem("refreshMode") === "60" ? "60" : "auto"); } catch (_) {}
  }

  function wireAll() {
    inject();
    applyScale(uiScale());
    applyRefresh();
  }
  window.Settings = { open, close, applyScale };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wireAll);
  else wireAll();
})();
