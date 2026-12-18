// "Modelli" tab: browse & onboard LLMs (GGUF), Image models, and Video models from Hugging Face & CivitAI.
// Zero-download header inspection detects architecture, pairs missing encoders/VAEs, estimates VRAM per GPU,
// and lets the user override any parameter manually when desired.
const Hub = (() => {
  const el = (id) => document.getElementById(id);
  let sort = "trending";
  let kind = "llm";
  let source = "hf";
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
    return d < 1 ? "oggi" : d < 2 ? "ieri" : d < 31 ? `${Math.floor(d)} giorni fa` : d < 365 ? `${Math.floor(d / 30)} mesi fa` : `${Math.floor(d / 365)} anni fa`;
  };
  const fitsText = (perGpu) => {
    const ok = (perGpu || []).filter((g) => g.quant || g.fits).map((g) => g.gpu);
    return ok.length ? `Gira su: ${ok.join(", ")}` : "Troppo grande per Colab";
  };

  // image/video models added before the LoRA / MLX check: verified once per session (headers only, a few KB)
  let mediaChecked = false;
  // "My models" as four folders (Chat, Images, Video, LoRA): one open at a time, remembered on this device
  let openFolder = localStorage.getItem("hubOpenFolder") || "";
  const openSubs = new Set();
  const FOLDER_SVG = '<svg width="26" height="26" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>';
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

    const grid = document.createElement("div");
    grid.className = "hub-folders";
    for (const f of folders) {
      const t = document.createElement("button");
      t.className = "hub-folder" + (openFolder === f.id ? " open" : "");
      t.setAttribute("aria-expanded", String(openFolder === f.id));
      t.innerHTML = `<div class="hub-folder-top">${FOLDER_SVG}<span class="hub-folder-count"></span></div><div class="hub-folder-name"></div><div class="hub-folder-sub"></div>`;
      t.querySelector(".hub-folder-count").textContent = String(f.count);
      t.querySelector(".hub-folder-name").textContent = f.name;
      t.querySelector(".hub-folder-sub").textContent = f.sub;
      t.addEventListener("click", () => {
        openFolder = openFolder === f.id ? "" : f.id;
        localStorage.setItem("hubOpenFolder", openFolder);
        refreshMine();
      });
      grid.appendChild(t);
    }
    box.appendChild(grid);

    const cur = folders.find((f) => f.id === openFolder);
    if (!cur) {
      const e = document.createElement("div");
      e.className = "hub-folder-hint";
      e.textContent = "Apri una cartella per vedere i modelli";
      box.appendChild(e);
      return;
    }
    const panel = document.createElement("div");
    panel.className = "hub-folder-panel";
    const head = document.createElement("div");
    head.className = "hub-folder-head";
    head.innerHTML = `<b></b><button class="hub-folder-close">Chiudi cartella</button>`;
    head.querySelector("b").textContent = cur.name;
    head.querySelector("button").addEventListener("click", () => { openFolder = ""; localStorage.setItem("hubOpenFolder", ""); refreshMine(); });
    panel.appendChild(head);
    box.appendChild(panel);

    if (cur.id === "lora") { renderLoraFolder(panel, loras, byName); return; }

    const own = mine(cur.id);
    if (!own.length) panel.appendChild(groupNote("Nessuno scaricato da te: cercalo qui sotto in Esplora e premi Aggiungi."));
    for (const m of own) panel.appendChild(customRow(m));

    const app = builtins.filter((x) => x.category === cur.id);
    const shown = app.filter((x) => !hidden.has(x.id));
    const gone = app.filter((x) => hidden.has(x.id));
    subFolder(panel, `${cur.id}-app`, "Inclusi nell'app", shown.length, () => shown.map((m) => modelRow({
      name: splitModelLabel(m.label).name, meta: "Dell'app", dot: "ok",
      main: { label: "Usa", run: () => { setModelHidden(m.id, false); useModel(m.id); } },
      menu: [{ label: "Nascondi dalla lista", run: () => { setModelHidden(m.id, true); refreshMine(); } }],
    })));
    if (gone.length) subFolder(panel, `${cur.id}-hidden`, "Nascosti da te", gone.length, () => gone.map((m) => modelRow({
      name: splitModelLabel(m.label).name, meta: "Dell'app · nascosto", dot: "off",
      main: { label: "Rimetti", run: () => { setModelHidden(m.id, false); refreshMine(); } },
    })));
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
      main: m.problem ? null : { label: "Usa", run: () => useModel(m.id) },
      menu: [{ label: "Dettagli", run: info }, { label: "Togli dai miei modelli", danger: true, run: () => removeModel(m) }],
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
        menu.push({ label: "Togli dai LoRA", danger: true, run: () => forgetLoraEntry(e) });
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
    if (!(await askConfirm(`Togliere il LoRA ${e.name}? Sparisce anche dagli altri dispositivi.`, "Togli"))) return;
    try {
      await invoke("lora_library_put", { entry: { id: e.id, url: e.url, file: e.file, family: e.family, deleted: true } });
      try { Studio?.reloadLoras?.(); } catch (_) {}
      if (typeof scheduleSync === "function") scheduleSync(800);
      refreshMine();
    } catch (err) { notify(errText(err)); }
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

  function appendHidden(box, builtins, hidden) {
    const gone = builtins.filter((m) => hidden.has(m.id));
    if (!gone.length) return;
    const d = document.createElement("details");
    d.className = "hub-hidden";
    d.innerHTML = `<summary>Tolti dalla lista · ${gone.length}</summary>`;
    for (const m of gone) {
      const row = document.createElement("div");
      row.className = "hub-item";
      row.innerHTML = `<div class="hub-item-main"><div class="hub-item-name"></div><div class="hub-item-meta">Originale dell'app</div></div><div class="hub-item-side"><button class="btn-chip accent">Rimetti</button></div>`;
      row.querySelector(".hub-item-name").textContent = splitModelLabel(m.label).name;
      row.querySelector("button").addEventListener("click", () => { setModelHidden(m.id, false); refreshMine(); });
      d.appendChild(row);
    }
    box.appendChild(d);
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
      const r = await invoke("hub_remove", { id: m.id });
      applyCatalogModels(r.models);
      try { Studio?.reloadLoras?.(); } catch (_) {}
      if (typeof scheduleSync === "function") scheduleSync(800);
      notify(`${m.name} spostato nei LoRA di ${m.loraLabel}.`, "ok", 4500);
      await refreshMine();
    } catch (e) { notify(errText(e)); }
  }

  async function removeModel(m) {
    if (!(await askConfirm(`Togliere ${m.name} dai tuoi modelli? Puoi riaggiungerlo quando vuoi.`, "Togli"))) return;
    try {
      const r = await invoke("hub_remove", { id: m.id });
      applyCatalogModels(r.models);
      if (typeof scheduleSync === "function") scheduleSync(800);
      await refreshMine();
      search();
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
      const elig = Array.isArray(snap?.eligibleGpus) && snap.eligibleGpus.length
        ? new Set(snap.eligibleGpus.map((x) => String(x).toUpperCase()))
        : null;
      const out = [];
      for (const g of gOpt.gpus || []) {
        const up = String(g).toUpperCase();
        if (elig && !elig.has(up)) continue;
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

  function renderResults() {
    const box = el("hubResults");
    const msg = el("hubResultsMsg");
    const isMedia = kind === "image" || kind === "video";
    const items = allItems.filter(passes);
    box.innerHTML = "";
    msg.hidden = items.length > 0 || !!nextCursor;
    msg.textContent = isMedia ? "Nessun modello trovato: prova un altro nome o incolla il link diretto." : "Nessun modello GGUF trovato: prova un altro nome o cambia filtro.";
    el("hubCount").textContent = allItems.length ? `${items.length} mostrati su ${allItems.length} caricati${nextCursor ? " · ce ne sono altri" : ""}` : "";
    el("hubFilters").hidden = false;
    if (el("hubVisionWrap")) el("hubVisionWrap").hidden = isMedia;
    syncHubGpuChips();
    if (el("hubSource")) el("hubSource").hidden = !isMedia;
    if (isMedia && items.length) {
      const note = document.createElement("div");
      note.className = "hub-note";
      note.textContent = kind === "image"
        ? "Supporta SD 1.5, SDXL / Pony / Illustrious (anche v-pred), Flux, Chroma, SD 3.5, Qwen-Image, Lumina 2, GGUF e repository Diffusers. L'app legge l'header del file, abbina encoder/VAE e calcola la VRAM su ogni GPU — e puoi sempre rifinire a mano."
        : "Supporta Wan 2.1 / 2.2 (T2V e I2V), LTX-Video, HunyuanVideo (safetensors/GGUF) e repository Diffusers (CogVideoX, Mochi…). Premi Info o Aggiungi per vedere la stima VRAM su tutte le GPU.";
      box.appendChild(note);
    }
    for (const m of items) {
      const b = document.createElement("div");
      b.className = "hub-item has-side";
      const badges = [];
      if (m.added) badges.push('<span class="hub-badge ok">Già nei tuoi modelli</span>');
      if (m.archLabel) badges.push(`<span class="hub-badge">${esc(m.archLabel)}</span>`);
      else if (m.baseModel) badges.push(`<span class="hub-badge muted">${esc(m.baseModel)}</span>`);
      if (m.vision) badges.push('<span class="hub-badge">Vede le immagini</span>');
      if (m.gated) badges.push('<span class="hub-badge muted">Richiede accesso</span>');
      const chips = (m.fit || []).map((f) => `<span class="fit-chip ${f.fit}" title="${f.fit === "ok" ? "entra comodo" : f.fit === "tight" ? "entra solo in versione molto compressa" : "non entra"}">${esc(f.gpu)}</span>`).join("");
      const size = m.params ? ` · ${m.params >= 1e9 ? (m.params / 1e9).toFixed(m.params >= 1e10 ? 0 : 1).replace(".", ",") + " B" : Math.round(m.params / 1e6) + " M"} parametri` : "";
      const fitsNone = (m.fit || []).length > 0 && (m.fit || []).every((f) => f.fit === "no");
      const addLabel = m.added ? "Aggiunto" : fitsNone ? "Non entra" : "Aggiungi";
      b.innerHTML = `<div class="hub-item-main"><div class="hub-item-name"></div><div class="hub-item-meta"></div>
        ${badges.length ? `<div class="hub-badges">${badges.join("")}</div>` : ""}${chips ? `<div class="fit-row">${chips}</div>` : ""}</div>
        <div class="hub-item-side"><button class="btn-chip accent" data-act="add"${m.added || fitsNone ? " disabled" : ""}>${addLabel}</button><button class="btn-chip" data-act="info">Info</button></div>`;
      b.querySelector(".hub-item-name").textContent = m.name;
      b.querySelector(".hub-item-meta").textContent = `${m.author} · ↓ ${kfmt(m.downloads)} · ♥ ${kfmt(m.likes)} · ${ago(m.updated)}${size}`;
      const info = () => {
        SoundFX.click();
        if (isMedia) openMediaSheet(m.repo, m.source || source, m.kind || kind);
        else openSheet(m.repo);
      };
      b.addEventListener("click", async (e) => {
        const act = e.target.closest("button")?.dataset.act;
        if (act === "add") {
          const btn = e.target.closest("button");
          btn.disabled = true;
          btn.textContent = "Analizzo…";
          try {
            const r = isMedia ? await quickAddMedia(m) : await invoke("hub_add", { repo: m.repo });
            if (!r) { btn.disabled = false; btn.textContent = "Aggiungi"; return; }
            applyCatalogModels(r.models);
            if (typeof scheduleSync === "function") scheduleSync(800);
            SoundFX.done();
            m.added = true;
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
    el("hubMore").hidden = !nextCursor;
    el("hubMore").disabled = loadingMore;
    el("hubMore").textContent = loadingMore ? "Carico…" : "Carica altri modelli";
  }

  async function fetchPage(reset) {
    const q = el("hubQuery").value.trim();
    const my = reset ? ++seq : seq;
    const src = (kind === "image" || kind === "video") ? source : "hf";
    const r = await invoke("hub_search", { query: q, sort, kind, cursor: reset ? null : nextCursor, source: src });
    if (my !== seq) return false;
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

  async function search() {
    const q = el("hubQuery").value.trim();
    if (/civitai\.com\/models\/|^civitai:\d+$/i.test(q)) {
      openMediaSheet(q, "civitai", kind === "video" ? "video" : "image");
      return;
    }
    if (/huggingface\.co\/|^[\w.-]+\/[\w.-]+$/.test(q)) {
      const repo = q.replace(/^https?:\/\/huggingface\.co\//, "").split(/[?#]/)[0].replace(/^\/+|\/+$/g, "").split("/").slice(0, 2).join("/");
      if (kind === "image" || kind === "video") {
        openMediaSheet(repo, "hf", kind);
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
    el("hubSheetOpen").textContent = "Pagina Hugging Face";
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
    const gpus = d.perGpu.map((g) => `<div class="hub-gpu ${g.quant ? "ok" : "no"}"><b>${esc(g.gpu)}</b><small>${g.quant ? `${esc(g.quant)} · ${gb(g.size)}` : "non entra"}</small></div>`).join("");
    const quants = d.quants.map((q) => `<span class="hub-badge muted">${esc(q.name)} · ${gb(q.size)}</span>`).join("");
    const quantOpts = `<option value="">Auto (la migliore per ogni GPU)</option>` +
      d.quants.map((q) => `<option value="${esc(q.name)}">${esc(q.name)} (${gb(q.size)})</option>`).join("");
    const lic = d.license ? ` · licenza ${esc(Array.isArray(d.license) ? d.license.join(", ") : d.license)}` : "";
    const altBtns = (d.ggufAlternatives || []).filter((a) => a !== d.repo).map((a) =>
      `<button class="btn-chip hub-alt-repo" data-repo="${esc(a)}">${esc(a)}</button>`
    ).join(" ");
    const resolvedBox = d.resolvedFrom
      ? `<div class="hub-note"><b>✓ Risolto in automatico da <code>${esc(d.resolvedFrom)}</code>:</b> questo repository non conteneva pesi GGUF, quindi l'app ha selezionato la versione GGUF pronta <code>${esc(d.repo)}</code>.${altBtns ? `<div style="margin-top:6px;display:flex;flex-wrap:wrap;gap:6px"><span>Altre versioni GGUF:</span> ${altBtns}</div>` : ""}</div>`
      : "";
    const visBadge = d.mmproj
      ? `<div class="hub-badges"><span class="hub-badge ok">👁 Vede le immagini in chat${d.autoPairedMmproj ? " (vision encoder abbinato in automatico)" : ""}</span></div>`
      : (d.visionHint ? `<div class="hub-warn">⚠ Questo modello sembra multimodale ma il repository non include un file <code>mmproj</code>: puoi indicarlo manualmente qui sotto.</div>` : "");
    const openLlmManual = !!d.resolvedFrom || (!!d.visionHint && !d.mmproj);
    el("hubSheetBody").innerHTML = `
      <div class="hub-item-meta">↓ ${kfmt(d.downloads)} download · ♥ ${kfmt(d.likes)} · aggiornato ${ago(d.updated)}${lic}</div>
      ${resolvedBox}
      ${visBadge}
      ${d.gated ? '<div class="hub-note">⚠ Questo modello richiede di accettare la licenza su Hugging Face e il tuo token HF (menu ••• → Token Hugging Face).</div>' : ""}
      <div class="hub-note"><b>Versione usata per ogni GPU</b> — la più grande che lascia spazio al contesto:</div>
      <div class="hub-gpus">${gpus}</div>
      <div class="hub-note">Versioni disponibili:</div>
      <div class="hub-quants">${quants}</div>
      <details class="hub-manual-box"${openLlmManual ? " open" : ""}>
        <summary>Configurazione manuale / assistita (facoltativa)</summary>
        <label class="hub-manual-row"><span>Quantizzazione predefinita (opzionale · Auto sceglie in base alla GPU attiva)</span><select id="hubLlmQuant">${quantOpts}</select></label>
        <label class="hub-manual-row"><span>Vision Encoder mmproj per immagini in chat (opzionale · file o <code>autore/repo|mmproj.gguf</code> · scrivi <code>off</code> per disattivare)</span><input id="hubLlmMmproj" type="text" value="${esc(d.mmproj || "")}" placeholder="es. unsloth/Modello-GGUF|mmproj-F16.gguf"></label>
      </details>
      <div class="hub-note">All'avvio la GPU scarica solo la versione scelta, legge l'header GGUF e calcola il contesto più lungo che entra in VRAM; puoi sempre regolare contesto, cache KV, offload MoE e visione da <b>⚙ Impostazioni del modello</b>.</div>`;
    el("hubSheetBody").querySelectorAll(".hub-alt-repo").forEach((b) => {
      b.addEventListener("click", () => { SoundFX.click(); openSheet(b.dataset.repo); });
    });
    el("hubSheetAdd").disabled = !d.perGpu.some((g) => g.quant);
    el("hubSheetAdd").textContent = d.added ? "Aggiorna nei miei modelli" : "Aggiungi ai miei modelli";
  }

  async function openMediaSheet(repo, src, kindHint) {
    sheetMode = "media";
    sheetMediaSpec = null;
    sheetRepo = repo;
    sheetExternalUrl = src === "civitai" ? `https://civitai.com/models/${String(repo).replace(/^civitai:/, "")}` : `https://huggingface.co/${repo}`;
    el("hubSheet").hidden = false;
    el("hubSheetOpen").textContent = src === "civitai" ? "Pagina CivitAI" : "Pagina Hugging Face";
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
    el("hubSheetOpen").textContent = d.source === "civitai" ? "Pagina CivitAI" : "Pagina Hugging Face";
    el("hubSheetName").textContent = d.name || d.repo;
    el("hubSheetRepo").textContent = d.repo;

    const badges = [
      `<span class="hub-badge">${esc(d.archLabel || d.arch)}</span>`,
      `<span class="hub-badge muted">${d.backend === "diffusers" ? "Motore Diffusers" : `ComfyUI · ${esc((d.packaging || "checkpoint").toUpperCase())}`}</span>`,
      d.headerInspected ? '<span class="hub-badge ok">✓ Header verificato</span>' : '<span class="hub-badge muted">⚙ Selezione assistita</span>',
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
      <div class="hub-item-meta">${d.downloads ? `↓ ${kfmt(d.downloads)} download · ` : ""}${d.likes ? `♥ ${kfmt(d.likes)} · ` : ""}${ago(d.updated)}</div>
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
      <div class="hub-note">Dopo l'aggiunta potrai sempre aprire <b>⚙ Impostazioni del modello</b> nella tab Server per cambiare GPU, precisione, offload, encoder o parametri predefiniti.</div>`;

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
      notify(`${r.model.label.replace(/^.*· /, "")} aggiunto: lo trovi nel menu dei modelli della tab Server.`, "ok", 4500);
      closeSheet();
      await refreshMine();
      if (allItems.length) {
        const hit = allItems.find((x) => x.repo === r.model?.repo || x.repo === sheetRepo);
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
    const refilter = () => { syncHubGpuChips(); renderResults(); if (allItems.filter(passes).length < 15 && nextCursor) loadMore(); };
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
    el("selectGpu")?.addEventListener("change", () => { if (selectedFitGpus.has("SELECTED")) refilter(); });
    el("hubQuery").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); search(); } });
    el("hubKind")?.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      kind = b.dataset.kind;
      el("hubKind").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b));
      if (el("hubSource")) el("hubSource").hidden = !(kind === "image" || kind === "video");
      search();
    }));
    el("hubSource")?.querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      source = b.dataset.source;
      el("hubSource").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b));
      SoundFX.click();
      search();
    }));
    el("hubSort").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      sort = b.dataset.sort;
      el("hubSort").querySelectorAll("button").forEach((x) => x.classList.toggle("on", x === b));
      SoundFX.click();
      search();
    }));
    el("hubSheetClose").addEventListener("click", closeSheet);
    el("hubSheet").addEventListener("click", (e) => { if (e.target === el("hubSheet")) closeSheet(); });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !el("hubSheet").hidden) closeSheet(); });
    el("hubSheetAdd").addEventListener("click", addCurrent);
    el("hubSheetOpen").addEventListener("click", () => { if (sheetExternalUrl) openExternal(sheetExternalUrl); });
    document.querySelector('.nav-btn[data-tab="hub"]')?.addEventListener("click", () => {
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
