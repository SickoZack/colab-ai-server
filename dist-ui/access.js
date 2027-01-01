// One window for everything that needs a sign-in: a protected Hugging Face model, the CivitAI or provider key,
// the Google account, a GPU waiting to be approved on Tailscale. It says what is needed, asks whether to do it
// now, shows the link and, where the app can check it, notices by itself when the access works.
const Access = (() => {
  const KEY_PAGES = [
    [/opencode/i, "https://opencode.ai/console"], [/vercel/i, "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai-gateway%2Fapi-keys"],
    [/openrouter/i, "https://openrouter.ai/settings/keys"], [/generativelanguage|google ai studio/i, "https://aistudio.google.com/apikey"],
    [/deepseek/i, "https://platform.deepseek.com/api_keys"], [/groq/i, "https://console.groq.com/keys"],
    [/mistral/i, "https://console.mistral.ai/api-keys"], [/openai/i, "https://platform.openai.com/api-keys"],
  ];
  let open = null; // { key, el, off }

  // What a message is asking for, if anything
  function detect(text) {
    const t = String(text || "");
    let m = t.match(/protetto: apri huggingface\.co\/([\w.-]+\/[\w.-]+)/i);
    if (m) return { kind: "hf", repo: m[1] };
    if (/Hugging Face nega l'accesso/i.test(t)) return { kind: "hf", repo: "" };
    m = t.match(/https:\/\/login\.tailscale\.com\/[A-Za-z0-9/_-]+/);
    if (m) return { kind: "tailscale", url: m[0] };
    if (/civitai/i.test(t) && /token/i.test(t) && !/salvat|rimoss/i.test(t)) return { kind: "civitai" };
    if (/login con Google|Login Google|Autenticazione Google/i.test(t)) return { kind: "google" };
    if (/Chiave Brave Search non valida/i.test(t)) return { kind: "brave" };
    if (/Chiave API non valida/i.test(t) || /\bHTTP 401\b/.test(t) && window.apiTarget) return $("provSheet")?.hidden === false ? null : { kind: "provider" };
    return null;
  }

  function spec(r) {
    switch (r.kind) {
      case "hf": {
        const has = !!snap?.hasHfToken;
        const token = { label: has ? "Cambia token" : "Inserisci il token", run: () => $("btnHf").click() };
        return {
          title: "Serve l'accesso a Hugging Face",
          text: r.repo ? "Chi pubblica questo modello chiede di accettare la licenza con il tuo account. Vuoi farlo ora?" : "Questo modello è privato o chiede di accettare la licenza. Vuoi accedere ora?",
          name: r.repo,
          url: r.repo ? `https://huggingface.co/${r.repo}` : "https://huggingface.co/login",
          steps: ["Apri la pagina, accedi e accetta la licenza.", has ? "Il token salvato nell'app deve essere dello stesso account." : "Crea un token di lettura e inseriscilo nell'app."],
          extra: has ? null : { label: "Crea un token", url: "https://huggingface.co/settings/tokens" },
          second: token,
          check: r.repo ? () => invoke("hf_access", { repo: r.repo }) : null,
        };
      }
      case "civitai":
        return {
          title: "Serve la chiave di CivitAI", text: "Per scaricare questo modello CivitAI vuole la tua API Key. Vuoi crearla ora?",
          url: "https://civitai.com/user/account", steps: ["Accedi, scorri fino ad “API Keys” e creane una.", "Copiala e inseriscila nell'app."],
          second: { label: "Inserisci la chiave", run: () => $("btnCivitai").click() },
        };
      case "google":
        return { title: "Serve l'accesso a Google", text: "Le GPU di Colab si usano con il tuo account Google. Vuoi accedere ora?", action: { label: "Accedi ora", run: () => $("btnAuth").click() } };
      case "tailscale":
        return {
          title: "Approva su Tailscale", text: "Un dispositivo o una GPU chiede di entrare nella tua rete Tailscale. Vuoi approvarlo ora?",
          url: r.url, steps: ["Apri la pagina, accedi e premi Connect."],
        };
      case "brave":
        return {
          title: "La chiave di Brave Search non va", text: "Senza una chiave valida la chat cerca con le fonti gratuite. Vuoi sistemarla ora?",
          url: "https://api-dashboard.search.brave.com/app/keys", second: { label: "Inserisci la chiave", run: () => $("btnSearchKey").click() },
        };
      case "provider": {
        const n = r.provider || window.apiTarget?.provider || "";
        const page = KEY_PAGES.find(([re]) => re.test(`${n} ${r.base || ""}`));
        return {
          title: "La chiave API non va", text: `${n ? n : "Il servizio"} non accetta la chiave salvata: è sbagliata, scaduta o senza permessi. Vuoi sistemarla ora?`,
          url: page ? page[1] : "", second: { label: "Apri i modelli API", run: () => window.openProviders?.() },
        };
      }
    }
    return null;
  }

  function close() {
    if (!open) return;
    open.off();
    Motion.leave(open.el);
    open = null;
  }

  // retry: what to do again once the access is there (start the model, add it…)
  function ask(r, retry = null) {
    const s = r && spec(r);
    if (!s) return false;
    const key = `${r.kind}|${r.repo || r.url || ""}`;
    if (open?.key === key) { if (retry) open.retry = retry; return true; }
    close();
    const back = document.createElement("div");
    back.className = "confirm-back";
    back.innerHTML = `<div class="confirm-card access-card" role="dialog" aria-modal="true" aria-labelledby="accTitle">
      <h3 id="accTitle"></h3><p class="acc-text"></p><b class="acc-name" hidden></b><ol class="acc-steps" hidden></ol>
      <button class="acc-link" hidden title="Copia il link"><span></span><small>Copia</small></button>
      <div class="acc-state" role="status" hidden></div>
      <div class="acc-more" hidden></div>
      <div class="confirm-actions"><button class="btn-chip" data-r="no">Non ora</button><button class="btn-chip accent" data-r="go"></button></div></div>`;
    const q = (sel) => back.querySelector(sel);
    q("#accTitle").textContent = s.title;
    q(".acc-text").textContent = s.text;
    if (s.name) { q(".acc-name").hidden = false; q(".acc-name").textContent = s.name; }
    for (const t of s.steps || []) { const li = document.createElement("li"); li.textContent = t; q(".acc-steps").append(li); q(".acc-steps").hidden = false; }
    if (s.url) {
      q(".acc-link").hidden = false;
      q(".acc-link span").textContent = s.url.replace(/^https:\/\//, "");
      q(".acc-link").addEventListener("click", async () => {
        try { await navigator.clipboard.writeText(s.url); q(".acc-link small").textContent = "Copiato"; } catch (_) { openExternal(s.url); }
      });
    }
    const more = q(".acc-more");
    const chip = (label, run) => { const b = document.createElement("button"); b.className = "btn-chip"; b.textContent = label; b.addEventListener("click", run); more.append(b); more.hidden = false; };
    if (s.extra) chip(s.extra.label, () => openExternal(s.extra.url));
    if (s.second) chip(s.second.label, () => { if (!s.check) close(); else back.classList.add("behind"); s.second.run(); });
    const go = q('[data-r="go"]');
    go.textContent = s.action?.label || (s.url ? "Accedi ora" : s.second?.label || "OK");
    let ok = false;
    go.addEventListener("click", () => {
      if (ok || (!s.url && !s.action)) { const again = open?.retry; close(); if (ok) again?.(); else s.second?.run(); return; }
      if (s.action) { close(); s.action.run(); return; }
      openExternal(s.url);
      if (!s.check) close();
    });
    q('[data-r="no"]').addEventListener("click", close);
    back.addEventListener("click", (e) => { if (e.target === back) close(); });
    // back in the app after the page was opened: does the access work now?
    let checking = false;
    const recheck = async () => {
      if (!s.check || checking || ok || document.hidden) return;
      checking = true;
      try {
        ok = !!(await s.check());
        const st = q(".acc-state");
        st.hidden = false;
        st.classList.toggle("ok", ok);
        st.textContent = ok ? "Accesso attivo." : "L'accesso non risulta ancora: a volte chi pubblica il modello approva a mano.";
        if (ok) go.textContent = open?.retry ? "Riprova" : "Fatto";
      } catch (_) {} finally { checking = false; }
    };
    let first = true;
    const onFocus = () => { if (first) { first = false; return; } recheck(); };
    const onVis = () => { if (!document.hidden) recheck(); };
    const onKey = (e) => { if (e.key === "Escape") { e.stopPropagation(); close(); } };
    const onToken = () => { back.classList.remove("behind"); setTimeout(recheck, 400); };
    window.addEventListener("focus", onFocus);
    document.addEventListener("visibilitychange", onVis);
    document.addEventListener("keydown", onKey, true);
    window.addEventListener("hf-modal-closed", onToken);
    open = { key, el: back, retry, off: () => { window.removeEventListener("focus", onFocus); document.removeEventListener("visibilitychange", onVis); document.removeEventListener("keydown", onKey, true); window.removeEventListener("hf-modal-closed", onToken); } };
    first = document.hasFocus() ? false : true;
    document.body.appendChild(back);
    go.focus();
    if (typeof SoundFX !== "undefined") SoundFX.click();
    return true;
  }

  // true = the message was a request for access and the window is open
  const fromMessage = (text, retry) => ask(detect(text), retry);
  // a protected model was added: better to know now than after having taken a GPU
  async function checkRepo(repo) {
    try { if (!(await invoke("hf_access", { repo }))) ask({ kind: "hf", repo }); } catch (_) {}
  }
  return { ask, detect, fromMessage, checkRepo, close };
})();
window.Access = Access;
