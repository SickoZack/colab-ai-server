// "Modelli" tab: browse & onboard LLMs (GGUF), Image models, and Video models from Hugging Face & CivitAI.
// Zero-download header inspection detects architecture, pairs missing encoders/VAEs, estimates VRAM per GPU,
// and lets the user override any parameter manually when desired.
const Hub = (() => {
  const el = (id) => document.getElementById(id);
  let sort = "trending";
  let kind = "llm";
  let source = "hf";
  let what = "models"; // "models" = what makes pictures by itself | "adds" = LoRAs and pieces of models
  let leftOut = 0; // of the other sort, among the ones found
  let myLoras = [];
  let loaded = false;
  let seq = 0;
  let sheetRepo = "";
  let sheetMode = "llm"; // "llm" | "media"
  let sheetMediaSpec = null;
  let sheetExternalUrl = "";

  const esc = (t) => String(t ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const gb = (b) => {
    if (!b) return "auto";
    return `${(b / 1024 ** 3).toFixed(b >= 10 * 1024 ** 3 ? 0 : 1).replace(".", ",")} GB`;
  };
  const kfmt = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1).replace(".", ",")} M` : n >= 1e3 ? `${Math.round(n / 1e3)} k` : String(n || 0));
  const ago = (iso) => {
    if (!iso) return "";
    const d = (Date.now() - Date.parse(iso)) / 86400000;
    return d < 1 ? "oggi" : d < 2 ? "ieri" : d < 31 ? `${Math.floor(d)} giorni fa` : d < 60 ? "1 mese fa" : d < 365 ? `${Math.floor(d / 30)} mesi fa` : d < 730 ? "1 anno fa" : `${Math.floor(d / 365)} anni fa`;
  };
  // small line icons for the model rows (no text symbols: every font draws those differently)
  const mini = (d) => `<svg class="ic mini" width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  const MINI = {
    down: mini('<path d="M6 9l6 6 6-6"/>'),
    dl: mini('<path d="M12 4v11M7 11l5 5 5-5M5 20h14"/>'),
    like: mini('<path d="M12 20s-7-4.6-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.4-7 10-7 10z"/>'),
  };
  const stats = (m) => `${m.downloads ? `<span>${MINI.dl}${kfmt(m.downloads)}</span>` : ""}${m.likes ? `<span>${MINI.like}${kfmt(m.likes)}</span>` : ""}<span>${ago(m.updated)}</span>`;
  const fitsText = (perGpu) => {
    const ok = (perGpu || []).filter((g) => g.quant || g.fits).map((g) => g.gpu);
    return ok.length ? `Gira su: ${ok.join(", ")}` : "Troppo grande per Colab";
  };

  // image/video models added before the LoRA / MLX check: verified once per session (headers only, a few KB)
  let mediaChecked = false;
  // "My models" as four folders (Chat, Images, Video, LoRA): one open at a time, remembered on this device
  let openFolder = localStorage.getItem("hubOpenFolder") || "llm";
  const openSubs = new Set();
  const CHEV = (on) => `<svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true"><path d="${on ? "M6 9l6 6 6-6" : "M9 6l6 6-6 6"}"/></svg>`;

  async function refreshMine() {
    let list = [];
    let loras = [];
    try { list = await invoke("hub_list"); } catch (_) {}
    try { loras = ((await invoke("lora_library_get")) || []).filter((e) => !e.deleted && e.file); } catch (_) {}
    if (!mediaChecked) {
      mediaChecked = true;
      invoke("hub_check_media").then((n) => { if (n > 0) { applyCatalogFresh(); refreshMine(); } }).catch(() => {});
    }
    const box = el("hubMine");
    box.innerHTML = "";
    el("hubMineEmpty").hidden = true;
    const hidden = hiddenModels();
    const builtins = (catalog?.models || []).filter((m) => !m.id.startsWith("custom_") && !m.id.startsWith("customimg_") && !m.id.startsWith("customvid_"));
    const byName = (x, y) => String(x.name || x.label).localeCompare(String(y.name || y.label), "it", { sensitivity: "base" });
    const mine = (cat) => list.filter((x) => (x.kind || "llm") === cat).sort(byName);
    el("hubMineCount").textContent = `${list.length + loras.length} scaricati da te · ${builtins.filter((m) => !hidden.has(m.id)).length} inclusi nell'app`;
    mineTotal = list.length + loras.length;
    syncViewBtn();

    const folders = [
      { id: "llm", name: "Chat (LLM)" }, { id: "image", name: "Immagini" }, { id: "video", name: "Video" }, { id: "lora", name: "LoRA" },
    ].map((f) => {
      if (f.id === "lora") {
        const n = new Set(loras.map((e) => e.base || e.family)).size;
        return { ...f, count: loras.length, sub: loras.length ? `per ${n} ${n === 1 ? "tipo di modello" : "tipi di modello"}` : "nessuno" };
      }
      const own = mine(f.id);
      const app = builtins.filter((m) => m.category === f.id && !hidden.has(m.id)).length;
      const bad = own.filter((m) => m.problem).length;
      const sub = bad ? `${bad} da sistemare` : own.length ? `${own[0].name}${own.length > 1 ? ` +${own.length - 1}` : ""}` : `${app} inclusi nell'app`;
      return { ...f, count: own.length, sub };
    });

    const tabs = document.createElement("div");
    tabs.className = "hub-mine-tabs";
    if (!folders.some((f) => f.id === openFolder)) openFolder = "llm";
    for (const f of folders) {
      const t = document.createElement("button");
      t.className = "hub-mine-tab" + (openFolder === f.id ? " on" : "");
      t.setAttribute("aria-pressed", String(openFolder === f.id));
      t.textContent = `${f.name.replace(" (LLM)", "")} · ${f.count}`;
      t.title = f.sub;
      t.addEventListener("click", () => {
        SoundFX.click();
        openFolder = f.id;
        localStorage.setItem("hubOpenFolder", openFolder);
        refreshMine();
      });
      tabs.appendChild(t);
    }
    box.appendChild(tabs);

    const cur = folders.find((f) => f.id === openFolder);
    const panel = document.createElement("div");
    panel.className = "hub-folder-panel hub-mine-panel";
    box.appendChild(panel);

    if (cur.id === "lora") { renderLoraFolder(panel, loras, byName); return; }

    const own = mine(cur.id);
    if (!own.length) panel.appendChild(groupNote("Nessuno aggiunto da te: cercalo in Esplora e premi Aggiungi."));
    for (const m of own) panel.appendChild(customRow(m));

    const app = builtins.filter((x) => x.category === cur.id);
    const shown = app.filter((x) => !hidden.has(x.id));
    subFolder(panel, `${cur.id}-app`, "Inclusi nell'app", shown.length, () => shown.map((m) => modelRow({
      name: splitModelLabel(m.label).name, meta: "Dell'app", dot: "ok",
      main: { label: "Usa", run: () => { setModelHidden(m.id, false); useModel(m.id); } },
      menu: [{ label: "Togli dalla lista", danger: true, run: () => { setModelHidden(m.id, true); refreshMine(); taken(splitModelLabel(m.label).name, () => { setModelHidden(m.id, false); refreshMine(); }); } }],
    })));
  }

  // ---------------------------------------------------------------- what was taken away: it stays here, to be put back
  let binTotal = 0;
  const KIND_NAMES = { "": "Chat", llm: "Chat", image: "Immagini", video: "Video", lora: "LoRA" };
  /** Yours, the ones of the app and the LoRAs, the last one taken away first. */
  async function binned() {
    const l = [], hidden = hiddenModels();
    try { l.push(...((await invoke("hub_bin")) || [])); } catch (_) {}
    try { for (const e of (await invoke("lora_library_get")) || []) if (e.deleted && e.file && e.url) l.push({ lora: e, name: e.name || String(e.file).replace(/\.(safetensors|pt)$/i, ""), kind: "lora", at: e.updatedAt || 0 }); } catch (_) {}
    l.sort((a, b) => (b.at || 0) - (a.at || 0));
    for (const m of catalog?.models || []) if (hidden.has(m.id) && !m.id.startsWith("custom")) l.push({ app: m.id, name: splitModelLabel(m.label).name, kind: m.category });
    return l;
  }
  async function countBin() { binTotal = (await binned()).length; syncViewBtn(); }
  async function refreshBin() {
    const l = await binned(), box = el("hubBin");
    binTotal = l.length;
    syncViewBtn();
    el("hubBinNote").textContent = l.length ? `${l.length} ${l.length === 1 ? "modello eliminato" : "modelli eliminati"} · su tutti i tuoi dispositivi` : "";
    box.replaceChildren(...l.map((m) => {
      const from = m.app ? "Dell'app" : m.lora ? "" : m.whole ? (m.source === "civitai" ? "CivitAI" : "Hugging Face") : "";
      const back = async () => {
        SoundFX.click();
        try {
          if (m.app) setModelHidden(m.app, false);
          else if (m.lora) { const { deleted, updatedAt, ...e } = m.lora; await invoke("lora_library_put", { entry: e }); try { Studio?.reloadLoras?.(); } catch (_) {} }
          else applyCatalogModels((await invoke("hub_restore", { id: m.id })).models);
          if (typeof scheduleSync === "function") scheduleSync(800);
          notify(`${m.name} è di nuovo tra i tuoi modelli.`, "ok", 3500);
        } catch (e) { notify(errText(e)); }
        await refreshBin();
      };
      const forget = async () => {
        if (!(await askConfirm(`Eliminare ${m.name} per sempre? Per riaverlo dovrai cercarlo di nuovo in Esplora.`, "Elimina"))) return;
        try {
          if (m.lora) await invoke("lora_library_put", { entry: { id: m.lora.id, deleted: true } }); else await invoke("hub_forget", { id: m.id });
          if (typeof scheduleSync === "function") scheduleSync(800);
        } catch (e) { notify(errText(e)); }
        await refreshBin();
      };
      return modelRow({
        name: m.name, meta: [KIND_NAMES[m.kind || ""] || "", from, m.at ? ago(new Date(m.at).toISOString()) : ""].filter(Boolean).join(" · "), dot: "off", title: m.repo,
        // taken away before the app kept them: only the name is left, and it can be looked for again
        main: m.app || m.lora || m.whole ? { label: "Rimetti", run: back } : { label: "Cerca", run: () => lookFor(m) },
        menu: m.app ? null : [{ label: "Elimina per sempre", danger: true, run: forget }],
      });
    }));
    if (!l.length) box.replaceChildren(groupNote("Qui non c'è niente. I modelli che elimini restano qui: puoi rimetterli quando vuoi."));
  }
  function lookFor(m) {
    const k = m.kind || "llm";
    el("hubKind")?.querySelector(`[data-kind="${k}"]`) && el("hubKind").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x.dataset.kind === k));
    kind = k;
    el("hubSourceSec").hidden = !isMediaKind();
    el("hubQuery").value = m.find || m.name;
    SoundFX.click();
    setView("explore");
    search();
  }
  /** Said once it is gone, with a way back. */
  function taken(name, back) {
    notify(`${name} è in Eliminati.`, "ok", 6000, { label: "Rimetti", run: back });
    countBin();
  }

  async function applyCatalogFresh() {
    try { const c = await invoke("get_catalog"); if (c?.models) applyCatalogModels(c.models); } catch (_) {}
  }

  function groupNote(text, cls = "hub-group-empty") {
    const e = document.createElement("div");
    e.className = cls;
    e.textContent = text;
    return e;
  }

  // a closed sub-folder inside the open folder (models of the app, hidden ones…)
  function subFolder(panel, id, title, count, rowsFn) {
    const on = openSubs.has(id);
    const b = document.createElement("button");
    b.className = "hub-subfolder";
    b.setAttribute("aria-expanded", String(on));
    b.innerHTML = `${CHEV(on)}<span class="hub-subfolder-title"></span><span class="hub-subfolder-count"></span>`;
    b.querySelector(".hub-subfolder-title").textContent = title;
    b.querySelector(".hub-subfolder-count").textContent = `${count} ${count === 1 ? "modello" : "modelli"}`;
    b.addEventListener("click", () => { if (on) openSubs.delete(id); else openSubs.add(id); refreshMine(); });
    panel.appendChild(b);
    if (on) for (const r of rowsFn()) panel.appendChild(r);
  }

  // one compact row: status dot, name, one line of details, main action, "⋯" for the rest
  function modelRow({ name, meta, dot, main, menu, onOpen, title }) {
    const row = document.createElement("div");
    row.className = "hub-row";
    row.innerHTML = `<span class="hub-dot ${dot}"></span><div class="hub-row-main"><div class="hub-row-name"></div><div class="hub-row-meta"></div></div><div class="hub-row-side"></div>`;
    row.querySelector(".hub-row-name").textContent = name;
    row.querySelector(".hub-row-meta").textContent = meta;
    if (title) row.title = title;
    const side = row.querySelector(".hub-row-side");
    if (main) {
      const b = document.createElement("button");
      b.className = "btn-chip accent";
      b.textContent = main.label;
      b.addEventListener("click", (e) => { e.stopPropagation(); main.run(); });
      side.appendChild(b);
    }
    if (menu?.length) {
      const b = document.createElement("button");
      b.className = "hub-more-btn";
      b.setAttribute("aria-label", "Altre azioni");
      b.textContent = "⋯";
      b.addEventListener("click", (e) => { e.stopPropagation(); showRowMenu(b, menu); });
      side.appendChild(b);
    }
    if (onOpen) { row.classList.add("clickable"); row.addEventListener("click", onOpen); }
    return row;
  }

  function showRowMenu(anchor, items) {
    document.querySelectorAll(".hub-row-menu").forEach((m) => m.remove());
    const m = document.createElement("div");
    m.className = "hub-row-menu";
    for (const it of items) {
      const b = document.createElement("button");
      b.textContent = it.label;
      if (it.danger) b.classList.add("danger");
      b.addEventListener("click", (e) => { e.stopPropagation(); m.remove(); it.run(); });
      m.appendChild(b);
    }
    document.body.appendChild(m);
    const r = anchor.getBoundingClientRect();
    const up = r.bottom + m.offsetHeight + 8 > window.innerHeight;
    m.style.top = `${up ? r.top - m.offsetHeight - 4 : r.bottom + 4}px`;
    m.style.left = `${Math.max(8, r.right - m.offsetWidth)}px`;
    setTimeout(() => document.addEventListener("click", () => m.remove(), { once: true }), 0);
  }

  function customRow(m) {
    const isMedia = m.kind === "image" || m.kind === "video";
    const src = m.source === "civitai" ? "CivitAI" : "Hugging Face";
    let meta;
    if (m.problem) meta = /MLX|Mac/i.test(m.problem) ? "Formato per Mac: non avviabile su Colab" : m.problem;
    else if (isMedia) meta = `${src} · ${m.archLabel || (m.arch || "").toUpperCase()} · ${(m.mediaPerGpu ? fitsText(m.mediaPerGpu) : "tutte le GPU").replace(/^Gira su:/, "gira su")}`;
    else meta = `${src} · ${fitsText(m.perGpu).replace(/^Gira su:/, "gira su")}${m.mmproj ? " · vede le immagini" : ""}`;
    const info = () => (isMedia ? openMediaSheet(m.repo, m.source || "hf", m.kind) : openSheet(m.repo));
    return modelRow({
      name: m.name, meta, dot: m.problem ? "warn" : "ok", title: m.problem || m.repo,
      main: m.loraFamily && m.loraUrl ? { label: "Sposta nei LoRA", run: () => moveToLoras(m) } : m.problem ? null : { label: "Usa", run: () => useModel(m.id) },
      menu: [{ label: "Dettagli", run: info }, { label: "Elimina", danger: true, run: () => removeModel(m) }],
      onOpen: info,
    });
  }

  // LoRAs: one group per base family, each listing the models (yours and the app's) it works with
  function renderLoraFolder(panel, loras, byName) {
    if (!loras.length) { panel.appendChild(groupNote("Nessun LoRA: aggiungili dallo Studio (menu LoRA) o cercali qui sotto.")); return; }
    const hidden = hiddenModels();
    const models = (catalog?.models || []).filter((m) => m.loraBase && !hidden.has(m.id));
    const legacyBase = (e) => (models.find((m) => m.imageModelEnv === e.family || m.id === e.family) || {}).loraBase || "";
    const withBase = loras.map((e) => ({ ...e, b: e.base || legacyBase(e), name: e.name || String(e.file).replace(/\.(safetensors|pt)$/i, "") }));
    const fitsOf = (b) => models.filter((m) => loraFits(b, m.loraBase)).sort((x, y) => (y.id.startsWith("custom") ? 1 : 0) - (x.id.startsWith("custom") ? 1 : 0));
    const bases = [...new Set(withBase.map((e) => e.b))].sort((x, y) => (fitsOf(x).length ? 0 : 1) - (fitsOf(y).length ? 0 : 1));
    for (const b of bases) {
      const fits = fitsOf(b);
      const short = (m) => splitModelLabel(m.label).name.replace(/\s*\(.*\)\s*$/, "");
      panel.appendChild(groupNote(fits.length ? `Per ${LORA_BASE_LABELS[b] || b}` : "Nessun modello compatibile nell'app", "hub-group-label"));
      for (const e of withBase.filter((x) => x.b === b).sort(byName)) {
        const first = fits[0];
        const menu = fits.slice(1).map((m) => ({ label: `Usa con ${short(m)}`, run: () => pickFor(m) }));
        menu.push({ label: "Elimina", danger: true, run: () => forgetLoraEntry(e) });
        panel.appendChild(modelRow({
          name: e.name,
          meta: fits.length ? `Nello Studio con ${fits.slice(0, 2).map(short).join(", ")}${fits.length > 2 ? ` e altri ${fits.length - 2}` : ""}` : `L'app non ha ancora un modello ${LORA_BASE_LABELS[b] || "compatibile"}`,
          dot: fits.length ? "ok" : "off", title: e.url,
          main: first ? { label: `Usa con ${short(first).split(/[\s-]/)[0]}`, run: () => pickFor(first) } : null,
          menu,
        }));
      }
    }
    function pickFor(m) {
      setModelHidden(m.id, false);
      useModel(m.id);
      notify(`Avvia ${splitModelLabel(m.label).name}: nello Studio trovi il LoRA nel menu LoRA.`, "ok", 6000);
    }
  }

  async function forgetLoraEntry(e) {
    const put = async (deleted) => {
      try {
        const { b, updatedAt, ...own } = e;
        await invoke("lora_library_put", { entry: deleted ? { ...own, deleted: true } : own });
        try { Studio?.reloadLoras?.(); } catch (_) {}
        if (typeof scheduleSync === "function") scheduleSync(800);
        await refreshMine();
        countBin();
        return true;
      } catch (err) { notify(errText(err)); }
    };
    if (await put(true)) taken(e.name, () => put(false));
  }

  // Quick add for Image / Video models: if header inspection is high-confidence and unambiguous, adds in 1 click;
  // otherwise opens the rich inspection + assisted setup sheet so the user sees auto picks and can tweak manually.
  async function quickAddMedia(m) {
    const src = m.source || source || "hf";
    const d = await invoke("hub_inspect_media", { repo: m.repo, kindHint: m.kind || kind, source: src });
    const usable = (d.variants || []).filter((v) => !v.incompatibleQuant);
    const hasWarn = (d.variants || []).some((v) => v.warning) || (d.requiresCivitai && !d.hasCivitaiToken) || d.gated;
    if (!d.supported || d.confidence !== "high" || usable.length !== 1 || hasWarn) {
      renderMediaSheet(d);
      return null;
    }
    const spec = { ...d, file: d.defaultFile || usable[0].file };
    return invoke("hub_add_media", { spec });
  }

  function useModel(id) {
    const sel = el("selectModel");
    sel.value = id;
    sel.dispatchEvent(new Event("change"));
    syncCustomSelects();
    switchToTab("server");
    SoundFX.click();
    notify("Modello selezionato: scegli la GPU e premi Avvia.", "ok", 3500);
  }

  // A LoRA that was added as a model: keep it, but where it works (the LoRA list of its base model, synced)
  async function moveToLoras(m) {
    if (!m.loraFamily || !m.loraUrl) return;
    const ok = await askConfirm(`${m.name} è un LoRA per ${m.loraLabel}. Lo sposto nei LoRA di ${m.loraLabel}: lo scegli nello Studio (menu LoRA) quando usi ${m.loraLabel}, e si scarica sulla GPU da solo.`, "Sposta nei LoRA", false);
    if (!ok) return;
    try {
      await invoke("lora_library_put", { entry: { id: `${m.loraFamily}|${m.loraUrl}`, url: m.loraUrl, file: m.loraFile, family: m.loraFamily } });
      const r = await invoke("hub_remove", { id: m.id, bin: false }); // it has not gone away: it is among the LoRAs
      applyCatalogModels(r.models);
      try { Studio?.reloadLoras?.(); } catch (_) {}
      if (typeof scheduleSync === "function") scheduleSync(800);
      notify(`${m.name} spostato nei LoRA di ${m.loraLabel}.`, "ok", 4500);
      await refreshMine();
    } catch (e) { notify(errText(e)); }
  }

  async function removeModel(m) {
    try {
      const r = await invoke("hub_remove", { id: m.id });
      applyCatalogModels(r.models);
      if (typeof scheduleSync === "function") scheduleSync(800);
      await refreshMine();
      search();
      taken(m.name, async () => {
        try { applyCatalogModels((await invoke("hub_restore", { id: m.id })).models); if (typeof scheduleSync === "function") scheduleSync(800); } catch (e) { notify(errText(e)); }
        await refreshMine();
        countBin();
      });
    } catch (e) { notify(errText(e)); }
  }

  let allItems = [];
  let nextCursor = null;
  let loadingMore = false;
  let selectedFitGpus = new Set(); // empty = all GPUs; "SELECTED" = Server tab GPU; or set of GPU keys ("T4","L4","A100","A100 80","H100","G4")
  const fitOf = (m, gpu) => (m.fit || []).find((f) => f.gpu === gpu)?.fit || "no";
  function activeFilterGpus() {
    if (!selectedFitGpus.size) return [];
    if (selectedFitGpus.has("SELECTED")) {
      const idx = parseInt(el("selectGpu")?.value || "0", 10) || 0;
      const gOpt = catalog?.gpus?.[idx];
      if (!gOpt) return [];
      const out = [];
      for (const g of acceptedGpus(gOpt)) {
        const up = String(g).toUpperCase();
        if (up === "A100") {
          if (gOpt.highMem === true) out.push("A100 80");
          else if (gOpt.highMem === false) out.push("A100");
          else out.push("A100", "A100 80");
        } else {
          out.push(up);
        }
      }
      return out;
    }
    return [...selectedFitGpus];
  }
  const passes = (m) => {
    if (m.addOn) return !el("hubUncensored")?.checked || !!m.uncensored; // a GPU does not count: it goes with its model
    const gpus = activeFilterGpus();
    const comfortOnly = !!el("hubFitComfort")?.checked;
    if (gpus.length && Array.isArray(m.fit) && m.fit.length) {
      const ok = gpus.some((g) => {
        const f = fitOf(m, g);
        return comfortOnly ? f === "ok" : f !== "no";
      });
      if (!ok) return false;
    }
    if ((kind === "llm" || kind === "vision") && el("hubVisionOnly")?.checked && !m.vision) return false;
    if (el("hubUncensored")?.checked && !m.uncensored) return false;
    return true;
  };
  function syncHubGpuChips() {
    const elig = Array.isArray(snap?.eligibleGpus) && snap.eligibleGpus.length
      ? new Set(snap.eligibleGpus.map((x) => String(x).toUpperCase()))
      : null;
    el("hubGpuChips")?.querySelectorAll("button[data-gpu]").forEach((b) => {
      const g = b.dataset.gpu;
      const on = g === "" ? selectedFitGpus.size === 0 : selectedFitGpus.has(g);
      b.classList.toggle("on", on);
      if (g && g !== "SELECTED" && elig) {
        const base = g === "A100 80" ? "A100" : g;
        const avail = elig.has(base);
        b.classList.toggle("gpu-unavail", !avail);
        b.title = avail ? `Filtra modelli che entrano su ${g}` : `${g} non è nel tuo piano Colab`;
      }
    });
  }

  const KIND_LABEL = { llm: "Chat", vision: "Vedono le immagini", image: "Immagini", video: "Video" };
  const SORT_LABEL = { trending: "Di tendenza", downloads: "Più scaricati", likes: "Più apprezzati", recent: "Più recenti" };
  const isMediaKind = () => kind === "image" || kind === "video";
  const addsOn = () => isMediaKind() && what === "adds";
  const TYPES = { lora: "LoRA", controlnet: "ControlNet", adapter: "Adattatore", vae: "VAE", encoder: "Encoder di testo", upscaler: "Ingranditore" };
  function setWhat(w) {
    if (what === w) return;
    what = w;
    SoundFX.click();
    search();
  }
  function syncWhat() {
    el("hubWhat").hidden = !isMediaKind();
    el("hubWhat").querySelectorAll("button").forEach((b) => { const on = b.dataset.what === what; b.classList.toggle("on", on); b.setAttribute("aria-checked", String(on)); b.tabIndex = on ? 0 : -1; });
  }
  const pageOf = (m) => (m.source === "civitai" ? `https://civitai.com/models/${String(m.repo).replace("civitai:", "")}` : m.repo);
  const haveLora = (m) => myLoras.some((e) => e.url === pageOf(m) || String(e.url).startsWith(`${m.repo}::`) || String(e.url).startsWith(`https://huggingface.co/${m.repo}/`));
  /** One of your models that takes this LoRA. */
  const goesWith = (base) => (base ? (catalog?.models || []).find((x) => loraFits(base, x.loraBase)) : null);
  /** Among your LoRAs, without going to the page of the pictures. → true when it is there */
  async function addLora(link, known) {
    let c = known || (await invoke("lora_inspect", { url: link }));
    let url = c.url || link;
    if (c.files?.length > 1) {
      const k = await askChoice("Quale LoRA vuoi?", "Questa pagina ne ha più di uno.", c.files.slice(0, 200).map((f) => ({ label: f.file.replace(/\.safetensors$/i, ""), note: `${Math.max(1, Math.round(f.size / 1e6))} MB` })));
      if (k < 0) return false;
      url = c.files[k].url;
      c = { ...(await invoke("lora_inspect", { url })), url };
    }
    if (c.isLora === false) { notify("Questo non è una LoRA: è un modello completo, o un altro tipo di file.", "warn", 6000); return false; }
    const file = (url.includes("::") ? url.split("/").pop().split("::").pop() : `${c.name || "lora"}.safetensors`).replace(/[^\w.-]+/g, "_");
    await invoke("lora_library_put", { entry: { id: `none:${c.base}|${url}`, url, file, family: `none:${c.base}`, base: c.base || undefined, name: c.name, words: c.words || undefined } });
    if (typeof scheduleSync === "function") scheduleSync(800);
    try { Studio?.reloadLoras?.(); } catch (_) {}
    SoundFX.done();
    const mine = goesWith(c.base);
    if (mine) notify(`LoRA aggiunta: la scegli in Immagini quando usi ${splitModelLabel(mine.label).name}.`, "ok", 6000);
    else if (c.label) notify(`LoRA aggiunta. Per usarla ti serve un modello ${c.label}.`, "ok", 6000);
    else notify("LoRA aggiunta: la trovi in I miei, sotto LoRA.", "ok", 5000);
    refreshMine();
    return true;
  }
  // Active filters as removable tags under the search bar, and their count on the Filtri button
  function renderActive() {
    const box = el("hubActive");
    if (!box) return;
    box.innerHTML = "";
    const tag = (label, cls, onRemove, popName) => {
      const b = document.createElement("button");
      b.className = "hub-tag" + (cls ? " " + cls : "");
      b.textContent = label;
      if (popName) {
        b.dataset.pop = popName;
        b.setAttribute("aria-haspopup", "menu");
        b.setAttribute("aria-expanded", String(popOpen === popName));
        b.insertAdjacentHTML("beforeend", MINI.down);
      }
      if (onRemove) {
        b.setAttribute("aria-label", `Togli il filtro ${label}`);
        const x = document.createElement("span");
        x.className = "hub-tag-x";
        x.textContent = "✕";
        x.setAttribute("aria-hidden", "true");
        b.appendChild(x);
        b.addEventListener("click", () => { SoundFX.click(); onRemove(); });
      } else if (popName) {
        b.addEventListener("click", () => openPop(popName, b));
      }
      box.appendChild(b);
    };
    let n = 0;
    if (kind !== "llm") n++;
    tag(`${KIND_LABEL[kind] || "Chat"}`, "ghost", null, "kind");
    if (isMediaKind() && source === "civitai") { n++; tag("CivitAI", "", () => setSource("hf")); }
    const gl = [...selectedFitGpus];
    if (gl.length) n++;
    for (const g of gl) tag(g === "SELECTED" ? "Entra sulla GPU scelta" : `Entra su ${g}`, "", () => { selectedFitGpus.delete(g); refilter(); });
    if (el("hubUncensored")?.checked) { n++; tag("Solo uncensored", "unc", () => { el("hubUncensored").checked = false; search(); }); }
    if (!isMediaKind() && el("hubVisionOnly")?.checked) { n++; tag("Vede le immagini", "", () => { el("hubVisionOnly").checked = false; refilter(); }); }
    if (el("hubFitComfort")?.checked) { n++; tag("Solo comodi", "", () => { el("hubFitComfort").checked = false; refilter(); }); }
    tag(`${SORT_LABEL[sort] || ""}`, "ghost", null, "sort");
    el("hubFilterN").textContent = n ? ` · ${n}` : "";
    el("hubFilterBtn").classList.toggle("on", n > 0);
  }
  // Three small panels (Tipo, Ordina, Filtri) that grow out of the button that opens them, like a drop
  const POPS = { kind: "hubKindPop", sort: "hubSortPop", filter: "hubFilterPop" };
  let popOpen = "";
  let popAnchor = null;
  function placePop(pop, anchor) {
    const r = anchor.getBoundingClientRect();
    const m = 12, vw = window.innerWidth, vh = window.innerHeight;
    const w = Math.min(pop.classList.contains("hub-menu") ? 250 : 380, vw - 2 * m);
    pop.style.width = `${w}px`;
    let left = pop.classList.contains("hub-menu") ? r.left : r.right - w;
    left = Math.max(m, Math.min(left, vw - w - m));
    const top = r.bottom + 8;
    pop.style.left = `${left}px`;
    pop.style.top = `${top}px`;
    pop.style.maxHeight = `${Math.max(160, vh - top - m)}px`;
    const ox = r.left + r.width / 2 - left, oy = r.top + r.height / 2 - top;
    pop.style.setProperty("--ox", `${ox}px`);
    pop.style.setProperty("--oy", `${oy}px`);
    pop.style.setProperty("--r", `${Math.ceil(Math.hypot(Math.max(ox, w - ox), pop.offsetHeight - oy)) + 24}px`);
  }
  function openPop(name, anchor) {
    if (popOpen === name) { closePop(); return; }
    SoundFX.click();
    if (name === "filter") {
      el("hubSourceSec").hidden = !isMediaKind();
      if (el("hubVisionWrap")) el("hubVisionWrap").hidden = isMediaKind();
    }
    el("hubFilterSheet").hidden = false;
    el("hubFilterSheet").classList.remove("closing");
    for (const [k, id] of Object.entries(POPS)) el(id).hidden = k !== name;
    const pop = el(POPS[name]);
    placePop(pop, anchor);
    Drop.open(pop, anchor);
    document.querySelectorAll("[data-pop][aria-expanded], #hubFilterBtn").forEach((x) => x.setAttribute("aria-expanded", "false"));
    anchor.setAttribute("aria-expanded", "true");
    popOpen = name;
    popAnchor = anchor;
    (pop.querySelector("button.on") || pop.querySelector("button"))?.focus({ preventScroll: true });
  }
  function closePop() {
    if (!popOpen) return;
    const layer = el("hubFilterSheet");
    const anchor = popAnchor;
    popOpen = "";
    popAnchor = null;
    anchor?.setAttribute("aria-expanded", "false");
    layer.classList.add("closing");
    setTimeout(() => { if (!popOpen) { layer.hidden = true; layer.classList.remove("closing"); } }, 140);
    if (anchor?.isConnected) anchor.focus({ preventScroll: true });
  }
  const closeFilters = closePop;
  function setSource(src) {
    source = src;
    el("hubSource").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x.dataset.source === src));
    search();
  }
  function refilter() { syncHubGpuChips(); renderResults(); if (allItems.filter(passes).length < 15 && nextCursor) loadMore(); }
  // Esplora, I miei modelli, Eliminati: one view at a time, with a button for each of the others
  let view = "explore";
  function setView(v) {
    view = v;
    el("hubExplore").hidden = v !== "explore";
    el("hubMineView").hidden = v !== "mine";
    el("hubBinView").hidden = v !== "bin";
    el("hubTitle").textContent = { mine: "I miei modelli", bin: "Eliminati" }[v] || "Esplora";
    syncViewBtn();
    if (v === "mine") refreshMine();
    if (v === "bin") refreshBin();
  }
  let mineTotal = 0;
  function syncViewBtn() {
    el("hubMineBtn").textContent = `I miei${mineTotal ? ` · ${mineTotal}` : ""}`;
    el("hubMineBtn").hidden = view === "mine";
    el("hubExploreBtn").hidden = view === "explore";
    el("hubBinBtn").hidden = view === "bin" || !binTotal;
    el("hubBinN").textContent = binTotal || "";
  }

  function renderResults() {
    const box = el("hubResults");
    const msg = el("hubResultsMsg");
    const isMedia = kind === "image" || kind === "video";
    const items = allItems.filter(passes);
    box.innerHTML = "";
    msg.hidden = items.length > 0 || !!nextCursor;
    msg.textContent = addsOn() ? "Nessuna LoRA trovata: prova un altro nome o incolla il link." : isMedia ? "Nessun modello trovato: prova un altro nome o incolla il link diretto." : "Nessun modello GGUF trovato: prova un altro nome o cambia filtro.";
    el("hubCount").textContent = allItems.length ? `${items.length} mostrati su ${allItems.length} caricati${nextCursor ? " · ce ne sono altri" : ""}` : "";
    if (el("hubFilterDone")) el("hubFilterDone").textContent = addsOn() ? "Mostra i risultati" : allItems.length ? `Mostra ${items.length} modelli` : "Mostra i modelli";
    if (el("hubVisionWrap")) el("hubVisionWrap").hidden = isMedia;
    syncHubGpuChips();
    syncWhat();
    renderActive();
    if (addsOn() && items.length) {
      const note = document.createElement("div");
      note.className = "hub-note";
      note.textContent = "Una LoRA dà uno stile o un effetto a un modello che hai già: da sola non genera nulla.";
      box.appendChild(note);
    }
    for (const m of items) {
      const b = document.createElement("div");
      b.className = "hub-item has-side";
      const badges = [], lora = m.addOn === "lora", have = lora && haveLora(m);
      if (have) badges.push('<span class="hub-badge ok">Già tra le tue LoRA</span>');
      if (m.added) badges.push('<span class="hub-badge ok">Già nei tuoi modelli</span>');
      if (m.uncensored) badges.push('<span class="hub-badge unc">Uncensored</span>');
      if (m.addOn) { /* said under the name, in words */ }
      else if (m.archLabel) badges.push(`<span class="hub-badge">${esc(m.archLabel)}</span>`);
      else if (m.baseModel) badges.push(`<span class="hub-badge muted">${esc(m.baseModel)}</span>`);
      if (m.vision) badges.push('<span class="hub-badge">Vede le immagini</span>');
      if (m.gated) badges.push('<span class="hub-badge muted">Richiede accesso</span>');
      const chips = (m.fit || []).map((f) => `<span class="fit-chip ${f.fit}" title="${f.fit === "ok" ? "entra comodo" : f.fit === "tight" ? "entra solo in versione molto compressa" : "non entra"}">${esc(f.gpu)}</span>`).join("");
      const size = m.params ? `${m.params >= 1e9 ? (m.params / 1e9).toFixed(m.params >= 1e10 ? 0 : 1).replace(".", ",") + " B" : Math.round(m.params / 1e6) + " M"} parametri` : "";
      const fitsNone = (m.fit || []).length > 0 && (m.fit || []).every((f) => f.fit === "no");
      const mine = lora ? goesWith(m.loraBase) : null;
      const forLine = !m.addOn ? "" : `<div class="hub-for"><span class="hub-type">${TYPES[m.addOn] || "Aggiunta"}</span>${lora
        ? m.forModel ? `<span><span>per</span> <b data-no-i18n>${esc(m.forModel)}</b></span><span>${mine ? "ce l'hai già" : "ti serve questo modello"}</span>` : "<span>non dice per quale modello</span>"
        : "<span>pezzo di un altro modello: da solo non genera nulla</span>"}</div>`;
      const addLabel = have ? "Aggiunta" : m.added ? "Aggiunto" : fitsNone ? "Non entra" : "Aggiungi";
      b.innerHTML = `<div class="hub-item-main"><div class="hub-item-name"></div><div class="hub-item-meta"></div>${forLine}
        ${chips || badges.length ? `<div class="fit-row">${chips}${badges.join("")}</div>` : ""}</div>
        <div class="hub-item-side">${m.addOn && !lora ? "" : `<button class="btn-chip accent" data-act="add"${m.added || fitsNone || have ? " disabled" : ""}>${addLabel}</button>`}<button class="btn-chip" data-act="info">Info</button></div>`;
      b.querySelector(".hub-item-name").textContent = m.name;
      b.querySelector(".hub-item-meta").innerHTML = `<span>${esc(m.author)}</span>${stats(m)}${size ? `<span>${size}</span>` : ""}`;
      const info = () => {
        SoundFX.click();
        if (m.addOn) openLocalOrWeb(m);
        else if (isMedia) openMediaSheet(m.repo, m.source || source, m.kind || kind);
        else openSheet(m.repo);
      };
      b.addEventListener("click", async (e) => {
        const act = e.target.closest("button")?.dataset.act;
        if (act === "add") {
          const btn = e.target.closest("button");
          btn.disabled = true;
          btn.textContent = "Analizzo…";
          if (lora) {
            try { if (await addLora(pageOf(m))) { myLoras = (await invoke("lora_library_get")).filter((x) => !x.deleted); return renderResults(); } } catch (err) { notify(errText(err)); }
            btn.disabled = false;
            btn.textContent = "Aggiungi";
            return;
          }
          try {
            const r = isMedia ? await quickAddMedia(m) : await invoke("hub_add", { repo: m.repo });
            if (!r) { btn.disabled = false; btn.textContent = "Aggiungi"; return; }
            applyCatalogModels(r.models);
            if (typeof scheduleSync === "function") scheduleSync(800);
            SoundFX.done();
            m.added = true;
            if (m.gated) Access.checkRepo(r.model.repo || m.repo);
            notify(`${r.model.label.replace(/^.*· /, "")} aggiunto: lo trovi nel menu dei modelli della tab Server.`, "ok", 4500);
            refreshMine();
            renderResults();
          } catch (err) {
            btn.disabled = false;
            btn.textContent = "Aggiungi";
            notify(errText(err));
          }
          return;
        }
        info();
      });
      box.appendChild(b);
    }
    // who looks for one by name must know that it is on the other side
    if (isMedia && leftOut && el("hubQuery").value.trim() && !addsOn()) {
      const b = document.createElement("button");
      b.type = "button"; b.className = "hub-left-out";
      b.textContent = leftOut === 1 ? "C'è anche un'aggiunta che non è un modello: guardala" : `Ci sono anche ${leftOut} aggiunte che non sono modelli: guardale`;
      b.addEventListener("click", () => setWhat("adds"));
      box.appendChild(b);
      msg.hidden = true;
    }
    el("hubMore").hidden = !nextCursor;
    el("hubMore").disabled = loadingMore;
    el("hubMore").textContent = loadingMore ? "Carico…" : addsOn() ? "Carica altri" : "Carica altri modelli";
  }

  async function fetchPage(reset) {
    const q = el("hubQuery").value.trim();
    const my = reset ? ++seq : seq;
    const src = (kind === "image" || kind === "video") ? source : "hf";
    const r = await invoke("hub_search", { query: q, sort, kind, cursor: reset ? null : nextCursor, source: src, uncensored: !!el("hubUncensored")?.checked, adds: addsOn() });
    if (my !== seq) return false;
    leftOut = (reset ? 0 : leftOut) + (r.leftOut || 0);
    if (addsOn()) try { myLoras = ((await invoke("lora_library_get")) || []).filter((e) => !e.deleted); } catch (_) {}
    const seen = new Set(reset ? [] : allItems.map((m) => m.repo));
    const fresh = (r.items || []).filter((m) => !seen.has(m.repo));
    allItems = reset ? fresh : allItems.concat(fresh);
    nextCursor = r.next || null;
    return true;
  }

  async function loadMore() {
    if (loadingMore || !nextCursor) return;
    loadingMore = true;
    renderResults();
    try {
      for (let i = 0; i < 6 && nextCursor; i++) {
        const before = allItems.filter(passes).length;
        if (!(await fetchPage(false))) break;
        if (allItems.filter(passes).length - before >= 20) break;
      }
    } catch (e) { notify(errText(e)); }
    loadingMore = false;
    renderResults();
  }

  /** The page of something that is not a model: there is nothing of it to set here. */
  function openLocalOrWeb(m) {
    const u = m.source === "civitai" ? pageOf(m) : `https://huggingface.co/${m.repo}`;
    openExternal(u);
  }
  /** A link that leads only to LoRAs goes among them; everything else is a model. */
  async function pasted(q, model) {
    const msg = el("hubResultsMsg");
    el("hubResults").innerHTML = "";
    msg.hidden = false; msg.textContent = "Guardo che cos'è…";
    let c = null;
    try { c = await invoke("lora_inspect", { url: q }); } catch (_) {}
    msg.hidden = true;
    if (el("hubQuery").value.trim() !== q) return;
    if (!c?.only) return model();
    if (await askConfirm(c.label ? `${c.name} è una LoRA per ${c.label}: dà uno stile o un effetto a quel modello. La aggiungo alle tue LoRA?` : `${c.name} è una LoRA: dà uno stile o un effetto a un altro modello. La aggiungo alle tue LoRA?`, "Aggiungi", false)) {
      try { await addLora(q, c); } catch (e) { notify(errText(e)); }
    }
  }

  async function search() {
    const q = el("hubQuery").value.trim();
    syncWhat();
    if (/civitai\.com\/models\/|^civitai:\d+$/i.test(q)) {
      pasted(q, () => openMediaSheet(q, "civitai", kind === "video" ? "video" : "image"));
      return;
    }
    if (/huggingface\.co\/|^[\w.-]+\/[\w.-]+$/.test(q)) {
      const repo = q.replace(/^https?:\/\/huggingface\.co\//, "").split(/[?#]/)[0].replace(/^\/+|\/+$/g, "").split("/").slice(0, 2).join("/");
      if (kind === "image" || kind === "video") {
        pasted(q, () => openMediaSheet(repo, "hf", kind));
        return;
      }
      openSheet(q);
      return;
    }
    const msg = el("hubResultsMsg");
    msg.hidden = false;
    const srcName = (kind === "image" || kind === "video") && source === "civitai" ? "CivitAI" : "Hugging Face";
    msg.textContent = `Cerco su ${srcName}…`;
    el("hubResults").innerHTML = "";
    el("hubMore").hidden = true;
    allItems = []; nextCursor = null;
    try {
      if (!(await fetchPage(true))) return;
    } catch (e) {
      msg.textContent = errText(e);
      return;
    }
    renderResults();
    if (allItems.filter(passes).length < 15 && nextCursor) loadMore();
  }

  async function openSheet(repo) {
    sheetMode = "llm";
    sheetMediaSpec = null;
    sheetRepo = repo;
    sheetExternalUrl = `https://huggingface.co/${repo}`;
    el("hubSheet").hidden = false;
    el("hubSheetOpen").textContent = "Apri su HF";
    el("hubSheetName").textContent = "Leggo i file del modello…";
    el("hubSheetRepo").textContent = repo;
    el("hubSheetBody").innerHTML = "";
    el("hubSheetAdd").disabled = true;
    let d;
    try {
      d = await invoke("hub_inspect", { repo });
    } catch (e) {
      if (sheetRepo !== repo) return;
      el("hubSheetName").textContent = "Modello non disponibile";
      el("hubSheetBody").textContent = errText(e);
      return;
    }
    if (sheetRepo !== repo) return;
    sheetRepo = d.repo;
    sheetExternalUrl = `https://huggingface.co/${d.repo}`;
    el("hubSheetName").textContent = d.name;
    el("hubSheetRepo").textContent = d.repo;
    const quantOpts = `<option value="">Auto (la migliore per ogni GPU)</option>` +
      d.quants.map((q) => `<option value="${esc(q.name)}">${esc(q.name)} (${gb(q.size)})</option>`).join("");
    const lic = d.license ? ` · licenza ${esc(Array.isArray(d.license) ? d.license.join(", ") : d.license)}` : "";
    const altBtns = (d.ggufAlternatives || []).filter((a) => a !== d.repo).map((a) =>
      `<button class="btn-chip hub-alt-repo" data-repo="${esc(a)}">${esc(a)}</button>`
    ).join(" ");
    const resolvedBox = d.resolvedFrom
      ? `<div class="hub-note"><b>✓ Risolto in automatico da <code>${esc(d.resolvedFrom)}</code>:</b> questo repository non conteneva pesi GGUF, quindi l'app ha selezionato la versione GGUF pronta <code>${esc(d.repo)}</code>.${altBtns ? `<div style="margin-top:6px;display:flex;flex-wrap:wrap;gap:6px"><span>Altre versioni GGUF:</span> ${altBtns}</div>` : ""}</div>`
      : "";
    const badges = [];
    if (d.uncensored) badges.push('<span class="hub-badge unc">Uncensored</span>');
    if (d.mmproj) badges.push(`<span class="hub-badge ok">Vede le immagini${d.autoPairedMmproj ? " · encoder abbinato da solo" : ""}</span>`);
    if (d.gated) badges.push('<span class="hub-badge muted">Richiede accesso</span>');
    badges.push(`<span class="hub-badge muted">${d.quants.length} ${d.quants.length === 1 ? "versione" : "versioni"}</span>`);
    const visWarn = !d.mmproj && d.visionHint
      ? `<div class="hub-warn">⚠ Questo modello sembra multimodale ma il repository non include un file <code>mmproj</code>: puoi indicarlo manualmente qui sotto.</div>` : "";
    const openLlmManual = !!d.resolvedFrom || (!!d.visionHint && !d.mmproj);
    const fitList = Array.isArray(d.gpuFit) && d.gpuFit.length ? d.gpuFit : null;
    el("hubSheetBody").innerHTML = `
      <div class="hub-info">
        <div class="hub-info-meta hub-item-meta"><span>${esc(d.repo.split("/")[0])}</span>${stats(d)}${lic ? `<span>${lic.replace(/^ · /, "")}</span>` : ""}</div>
        <div class="hub-badges">${badges.join("")}</div>
        ${resolvedBox}${visWarn}
        ${d.blocked || d.warning ? `<div class="hub-note">⚠ ${esc(d.blocked || d.warning)}</div>` : ""}
        ${d.gated ? '<div class="hub-note">⚠ Questo modello richiede di accettare la licenza su Hugging Face e il tuo token HF (menu ••• → Token Hugging Face).</div>' : ""}
        ${fitList ? `<div class="hub-flab">Su quale GPU lo vuoi usare</div>
        <div class="hub-info-gpus" id="hubInfoGpus" role="radiogroup" aria-label="GPU"></div>
        <div class="hub-flab">Versioni</div>
        <div class="hub-info-vers" id="hubInfoVers"></div>` : ""}
        <div class="hub-info-tip"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16h.01"/></svg><span>Non devi scegliere tu: all'avvio l'app prende la versione migliore che entra sulla GPU e calcola il contesto più lungo. Qui vedi solo cosa aspettarti.</span></div>
        <details class="hub-manual-box"${openLlmManual ? " open" : ""}>
          <summary>Configurazione manuale (facoltativa)</summary>
          <label class="hub-manual-row"><span>Versione da usare sempre (Auto sceglie in base alla GPU)</span><select id="hubLlmQuant">${quantOpts}</select></label>
          <label class="hub-manual-row"><span>Vision Encoder mmproj per immagini in chat (opzionale · file o <code>autore/repo|mmproj.gguf</code> · scrivi <code>off</code> per disattivare)</span><input id="hubLlmMmproj" type="text" value="${esc(d.mmproj || "")}" placeholder="es. unsloth/Modello-GGUF|mmproj-F16.gguf"></label>
        </details>
      </div>`;
    if (fitList) renderInfoFit(d, fitList);
    el("hubSheetBody").querySelectorAll(".hub-alt-repo").forEach((b) => {
      b.addEventListener("click", () => { SoundFX.click(); openSheet(b.dataset.repo); });
    });
    el("hubSheetAdd").disabled = !!d.blocked || !(d.gpuFit || []).some((g) => g.best || g.bestRam) && !d.perGpu.some((g) => g.quant);
    el("hubSheetAdd").textContent = d.added ? "Aggiorna nei miei modelli" : "Aggiungi ai miei modelli";
  }

  // Quality of a version, in words, from its name
  function quantHint(name) {
    const n = String(name).toUpperCase();
    if (/(^|[^A-Z])(I?Q1|IQ2|Q2)/.test(n)) return "molto compressa, meno precisa";
    if (/(^|[^A-Z])I?Q3/.test(n)) return "piccola, un po' meno precisa";
    if (/(^|[^A-Z])I?Q4|MXFP4|NVFP4/.test(n)) return "buon equilibrio";
    if (/(^|[^A-Z])Q[56]/.test(n)) return "quasi come l'originale";
    if (/Q8|F16|BF16|F32|FP8/.test(n)) return "massima qualità";
    return "";
  }
  let infoGpu = "";
  // GPU picker + versions list of the Info card: which version fits on the chosen GPU
  function renderInfoFit(d, fitList) {
    if (!fitList.some((g) => g.gpu === infoGpu)) {
      const idx = parseInt(el("selectGpu")?.value || "0", 10) || 0;
      const want = (catalog?.gpus?.[idx]?.gpus || []).map((g) => String(g).toUpperCase());
      infoGpu = (want.length === 1 && fitList.find((g) => g.gpu === want[0])?.gpu) || (fitList.find((g) => g.gpu === "L4") || fitList[0]).gpu;
    }
    const gbox = el("hubInfoGpus"), vbox = el("hubInfoVers");
    if (!gbox || !vbox) return;
    gbox.innerHTML = "";
    for (const g of fitList) {
      const b = document.createElement("button");
      b.className = "hub-info-gpu" + (g.gpu === infoGpu ? " on" : "");
      b.setAttribute("role", "radio");
      b.setAttribute("aria-checked", String(g.gpu === infoGpu));
      b.textContent = g.gpu;
      b.addEventListener("click", () => { SoundFX.click(); infoGpu = g.gpu; renderInfoFit(d, fitList); });
      gbox.appendChild(b);
    }
    const cur = fitList.find((g) => g.gpu === infoGpu);
    const best = cur.best || cur.bestRam;
    const viaRam = !cur.best && !!cur.bestRam;
    vbox.innerHTML = "";
    if (!best) vbox.appendChild(groupNote(`Su ${infoGpu} non entra nessuna versione, neanche usando la RAM della macchina.`, "hub-info-none"));
    for (const q of [...d.quants].sort((x, y) => x.size - y.size)) {
      const f = cur.fits?.[q.name] || "no";
      const row = document.createElement("div");
      row.className = "hub-info-ver" + (q.name === best ? " best" : "") + (f === "no" ? " no" : "");
      row.innerHTML = `<div class="hub-info-ver-main"><div class="hub-info-ver-name"><b></b></div><small></small></div><span class="hub-info-fit ${f}"></span>`;
      row.querySelector("b").textContent = q.name;
      if (q.name === best) {
        const t = document.createElement("span");
        t.className = "hub-info-best";
        t.textContent = viaRam ? "consigliata · con la RAM" : "consigliata";
        row.querySelector(".hub-info-ver-name").appendChild(t);
      }
      const hint = quantHint(q.name);
      row.querySelector("small").textContent = hint ? `${gb(q.size)} · ${hint}` : gb(q.size);
      row.querySelector(".hub-info-fit").textContent = f === "ok" ? "✓ entra" : f === "ram" ? "con la RAM" : "non entra";
      vbox.appendChild(row);
    }
  }

  async function openMediaSheet(repo, src, kindHint) {
    sheetMode = "media";
    sheetMediaSpec = null;
    sheetRepo = repo;
    sheetExternalUrl = src === "civitai" ? `https://civitai.com/models/${String(repo).replace(/^civitai:/, "")}` : `https://huggingface.co/${repo}`;
    el("hubSheet").hidden = false;
    el("hubSheetOpen").textContent = src === "civitai" ? "Pagina CivitAI" : "Apri su HF";
    el("hubSheetName").textContent = "Ispeziono header e architettura…";
    el("hubSheetRepo").textContent = repo;
    el("hubSheetBody").innerHTML = '<div class="hub-note">Lettura rapida dei tensori senza scaricare il modello…</div>';
    el("hubSheetAdd").disabled = true;
    el("hubSheetAdd").textContent = "Aggiungi ai miei modelli";
    let d;
    try {
      d = await invoke("hub_inspect_media", { repo, kindHint: kindHint || kind, source: src || source });
    } catch (e) {
      if (sheetRepo !== repo) return;
      el("hubSheetName").textContent = "Modello non leggibile";
      el("hubSheetBody").textContent = errText(e);
      return;
    }
    if (sheetRepo !== repo) return;
    renderMediaSheet(d);
  }

  function renderMediaSheet(d) {
    sheetMode = "media";
    sheetMediaSpec = { ...d };
    sheetRepo = d.repo;
    sheetExternalUrl = d.externalUrl || (d.source === "civitai" ? `https://civitai.com/models/${String(d.repo).replace(/^civitai:/, "")}` : `https://huggingface.co/${d.repo}`);
    el("hubSheet").hidden = false;
    el("hubSheetOpen").textContent = d.source === "civitai" ? "Pagina CivitAI" : "Apri su HF";
    el("hubSheetName").textContent = d.name || d.repo;
    el("hubSheetRepo").textContent = d.repo;

    const badges = [
      `<span class="hub-badge">${esc(d.archLabel || d.arch)}</span>`,
      `<span class="hub-badge muted">${d.backend === "diffusers" ? "Motore Diffusers" : `ComfyUI · ${esc((d.packaging || "checkpoint").toUpperCase())}`}</span>`,
      d.headerInspected ? '<span class="hub-badge ok">Header verificato</span>' : '<span class="hub-badge muted">Selezione assistita</span>',
    ];
    const warns = [];
    if (d.gated) warns.push("⚠ Modello con accesso protetto su Hugging Face: serve il tuo Token HF (menu ••• → Token Hugging Face).");
    if (d.requiresCivitai && !d.hasCivitaiToken) warns.push("⚠ Modello da CivitAI: assicurati di aver salvato la tua CivitAI API Key prima dell'avvio.");
    for (const v of (d.variants || [])) {
      if (v.warning) warns.push(`⚠ <b>${esc(v.name)}</b>: ${esc(v.warning)}`);
    }
    const comps = (d.companions || []).map((c) => `${esc(c.role.toUpperCase())}: <code>${esc(c.file.split("/").pop())}</code>`).join(" · ");
    const gpus = (d.perGpu || []).map((g) => `<div class="hub-gpu ${g.fits ? "ok" : "no"}"><b>${esc(g.gpu)}</b><small>${g.fits ? `${esc(g.weightDtype === "fp8_e4m3fn" ? "FP8 auto" : (g.variant || "auto"))} · ~${g.totalGiB} GB` : "non entra"}</small></div>`).join("");
    const defs = d.defaults || {};
    const defLine = [
      defs.width && defs.height ? `${defs.width}×${defs.height}` : "",
      defs.steps ? `${defs.steps} step` : "",
      defs.cfg ? `CFG ${defs.cfg}` : "",
      defs.sampler || "",
      defs.fps ? `${defs.fps} fps` : "",
    ].filter(Boolean).join(" · ");

    const fileOpts = (d.variants || []).map((v) =>
      `<option value="${esc(v.file)}"${v.file === d.defaultFile ? " selected" : ""}>${esc(v.name)} (${gb(v.size)}${v.incompatibleQuant ? " · ⚠ quant non compatibile" : ""})</option>`
    ).join("");
    const archOpts = (d.supportedArchs || []).map((a) =>
      `<option value="${esc(a.id)}"${a.id === d.arch ? " selected" : ""}>${esc(a.label)} (${a.kind === "video" ? "Video" : "Immagini"})</option>`
    ).join("");
    const openManual = d.confidence === "manual" || (d.variants || []).length > 1 || warns.length > 0;

    el("hubSheetBody").innerHTML = `
      <div class="hub-item-meta">${stats(d)}</div>
      <div class="hub-badges">${badges.join("")}</div>
      ${warns.map((w) => `<div class="hub-warn">${w}</div>`).join("")}
      ${!d.supported ? `<div class="hub-warn">${esc(d.reason || "Nessun file pesi rilevato automaticamente.")}</div>` : ""}
      ${gpus ? `<div class="hub-note"><b>Compatibilità e stima VRAM per GPU</b> (auto-selezione variante, FP8 e offload):</div><div class="hub-gpus">${gpus}</div>` : ""}
      ${comps ? `<div class="hub-note"><b>Componenti abbinati in automatico:</b> ${comps}</div>` : (d.backend === "diffusers" ? '<div class="hub-note"><b>Pipeline Diffusers completa:</b> encoder, scheduler e VAE vengono caricati automaticamente dal repository con offload CPU e VAE tiling.</div>' : '<div class="hub-note"><b>Checkpoint completo:</b> Text Encoder e VAE sono già inclusi nel file.</div>')}
      ${defLine ? `<div class="hub-note"><b>Parametri Studio consigliati:</b> ${esc(defLine)}</div>` : ""}
      <details class="hub-manual-box"${openManual ? " open" : ""}>
        <summary>Configurazione manuale / assistita (facoltativa)</summary>
        ${fileOpts ? `<label class="hub-manual-row"><span>File pesi principale (su GPU con meno VRAM l'app può scegliere comunque la variante adatta)</span><select id="hubMedFile">${fileOpts}</select></label>` : ""}
        <label class="hub-manual-row"><span>Architettura / Motore</span><select id="hubMedArch">${archOpts}</select></label>
        <label class="hub-manual-row"><span>Text Encoder personalizzato (opzionale · lascia vuoto per Auto)</span><input id="hubMedEnc" type="text" placeholder="autore/repo/file_encoder.safetensors"></label>
        <label class="hub-manual-row"><span>VAE personalizzato (opzionale · lascia vuoto per Auto)</span><input id="hubMedVae" type="text" placeholder="autore/repo/vae.safetensors"></label>
      </details>
      <div class="hub-note">Dopo l'aggiunta potrai sempre aprire <b>Impostazioni del modello</b> nella tab Server per cambiare GPU, precisione, offload, encoder o parametri predefiniti.</div>`;

    el("hubSheetAdd").disabled = !d.supported && !d.isLora;
    el("hubSheetAdd").textContent = d.isLora ? `Aggiungi ai LoRA (${d.loraLabel || "LoRA"})` : d.added ? "Aggiorna nei miei modelli" : "Aggiungi ai miei modelli";
  }

  function closeSheet() { el("hubSheet").hidden = true; sheetRepo = ""; sheetMediaSpec = null; }

  async function addCurrent() {
    const btn = el("hubSheetAdd");
    btn.disabled = true;
    btn.textContent = "Aggiungo…";
    try {
      let r;
      if (sheetMode === "media" && sheetMediaSpec?.isLora) {
        const d = sheetMediaSpec;
        const fam = d.loraFamily || `none:${String(d.loraLabel || "lora").toLowerCase().replace(/[^a-z0-9]+/g, "_")}`;
        await invoke("lora_library_put", { entry: { id: `${fam}|${d.loraUrl}`, url: d.loraUrl, file: d.loraFile, family: fam, label: d.loraLabel, name: d.name, source: d.source, base: d.loraBase || undefined } });
        await refreshMine();
        try { Studio?.reloadLoras?.(); } catch (_) {}
        if (typeof scheduleSync === "function") scheduleSync(800);
        notify(d.loraFamily ? `Aggiunto ai LoRA di ${d.loraLabel}: lo scegli nello Studio, menu LoRA.` : `Aggiunto ai LoRA: l'app non ha ancora un modello ${d.loraLabel} che lo usi.`, "ok", 5000);
        closeSheet();
        return;
      }
      if (sheetMode === "media" && sheetMediaSpec) {
        const chosenFile = el("hubMedFile")?.value || sheetMediaSpec.defaultFile || "";
        const chosenArch = el("hubMedArch")?.value || sheetMediaSpec.arch || "sdxl";
        const customEncoder = el("hubMedEnc")?.value.trim() || null;
        const customVae = el("hubMedVae")?.value.trim() || null;
        const archChanged = chosenArch !== sheetMediaSpec.arch;
        const spec = {
          ...sheetMediaSpec,
          file: chosenFile,
          arch: chosenArch,
          backend: chosenArch.startsWith("diffusers_") ? "diffusers" : (archChanged ? "comfyui" : sheetMediaSpec.backend),
          companions: archChanged ? [] : sheetMediaSpec.companions,
          defaults: archChanged ? null : sheetMediaSpec.defaults,
          customEncoder,
          customVae,
        };
        r = await invoke("hub_add_media", { spec });
      } else {
        const mmOv = el("hubLlmMmproj")?.value.trim();
        const qOv = el("hubLlmQuant")?.value || "";
        r = await invoke("hub_add", { repo: sheetRepo, mmprojOverride: mmOv !== undefined ? mmOv : null });
        if (qOv && r?.model?.id) {
          try { await invoke("model_settings_put", { entry: { id: r.model.id, quant: qOv } }); } catch (_) {}
        }
      }
      applyCatalogModels(r.models);
      if (typeof scheduleSync === "function") scheduleSync(800);
      SoundFX.done();
      const addedRepo = r.model?.repo || sheetRepo;
      if (sheetMediaSpec?.gated || r.model?.gated) Access.checkRepo(addedRepo);
      notify(`${r.model.label.replace(/^.*· /, "")} aggiunto: lo trovi nel menu dei modelli della tab Server.`, "ok", 4500);
      closeSheet();
      await refreshMine();
      if (allItems.length) {
        const hit = allItems.find((x) => x.repo === addedRepo);
        if (hit) hit.added = true;
        renderResults();
      }
    } catch (e) {
      notify(errText(e));
      btn.disabled = false;
      btn.textContent = "Aggiungi ai miei modelli";
    }
  }

  function wire() {
    el("hubGo").addEventListener("click", search);
    el("hubMore").addEventListener("click", () => { SoundFX.click(); loadMore(); });
    el("hubGpuChips")?.querySelectorAll("button[data-gpu]").forEach((b) => b.addEventListener("click", () => {
      const g = b.dataset.gpu;
      if (!g) {
        selectedFitGpus.clear();
      } else if (g === "SELECTED") {
        if (selectedFitGpus.has("SELECTED")) selectedFitGpus.clear();
        else selectedFitGpus = new Set(["SELECTED"]);
      } else {
        selectedFitGpus.delete("SELECTED");
        if (selectedFitGpus.has(g)) selectedFitGpus.delete(g);
        else selectedFitGpus.add(g);
      }
      SoundFX.click();
      refilter();
    }));
    el("hubFitComfort")?.addEventListener("change", refilter);
    el("hubVisionOnly").addEventListener("change", refilter);
    el("hubUncensored")?.addEventListener("change", () => { SoundFX.click(); search(); });
    el("hubFilterBtn")?.addEventListener("click", () => openPop("filter", el("hubFilterBtn")));
    window.addEventListener("resize", () => { if (popOpen && popAnchor?.isConnected) placePop(el(POPS[popOpen]), popAnchor); });
    el("hubFilterDone")?.addEventListener("click", () => { SoundFX.click(); closeFilters(); });
    el("hubFilterSheet")?.addEventListener("click", (e) => { if (e.target === el("hubFilterSheet")) closeFilters(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && popOpen) closePop(); });
    el("hubFilterReset")?.addEventListener("click", () => {
      SoundFX.click();
      selectedFitGpus.clear();
      el("hubVisionOnly").checked = false;
      el("hubFitComfort").checked = false;
      const reload = el("hubUncensored").checked || sort !== "trending" || kind !== "llm" || source !== "hf";
      el("hubUncensored").checked = false;
      sort = "trending"; kind = "llm"; source = "hf";
      el("hubSort").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x.dataset.sort === sort));
      el("hubKind").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x.dataset.kind === kind));
      el("hubSource").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x.dataset.source === source));
      el("hubSourceSec").hidden = true;
      if (el("hubVisionWrap")) el("hubVisionWrap").hidden = false;
      if (reload) search(); else refilter();
    });
    for (const [id, v] of [["hubMineBtn", "mine"], ["hubExploreBtn", "explore"], ["hubBinBtn", "bin"]]) el(id).addEventListener("click", () => { SoundFX.click(); setView(v); });
    el("selectGpu")?.addEventListener("change", () => { if (selectedFitGpus.has("SELECTED")) refilter(); });
    el("hubQuery").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); search(); } });
    el("hubWhat").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) setWhat(b.dataset.what); });
    el("hubWhat").addEventListener("keydown", (e) => { if (/^Arrow(Left|Right)$/.test(e.key)) { e.preventDefault(); setWhat(what === "adds" ? "models" : "adds"); el("hubWhat").querySelector(".on").focus(); } });
    el("hubKind")?.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      kind = b.dataset.kind;
      el("hubKind").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b));
      closePop();
      el("hubSourceSec").hidden = !isMediaKind();
      if (el("hubVisionWrap")) el("hubVisionWrap").hidden = isMediaKind();
      SoundFX.click();
      search();
    }));
    el("hubSource")?.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => { SoundFX.click(); setSource(b.dataset.source); }));
    el("hubSort").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      sort = b.dataset.sort;
      el("hubSort").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b));
      closePop();
      SoundFX.click();
      search();
    }));
    el("hubSheetClose").addEventListener("click", closeSheet);
    el("hubSheet").addEventListener("click", (e) => { if (e.target === el("hubSheet")) closeSheet(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("hubSheet").hidden) closeSheet(); });
    el("hubSheetAdd").addEventListener("click", addCurrent);
    el("hubSheetOpen").addEventListener("click", () => { if (sheetExternalUrl) openExternal(sheetExternalUrl); });
    document.querySelector('.nav-btn[data-tab="hub"]')?.addEventListener("click", () => {
      countBin();
      if (view === "bin") refreshBin();
      if (loaded) return;
      loaded = true;
      refreshMine();
      search();
    });
  }
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
  return { refreshMine };
})();
