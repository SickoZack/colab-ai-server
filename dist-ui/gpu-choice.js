// Which GPUs an "Auto" may ask Colab for: the buttons under the selector, the same on every device (preference
// "gpus_off"). The ones switched off are kept, not the ones that are on: a GPU that Colab adds later is accepted.
let gpusOff = new Set((() => { try { return JSON.parse(localStorage.getItem("gpusOff") || "[]"); } catch (_) { return []; } })());
const gpuName = (g) => String(g).toUpperCase();
const gpuOption = (selectId = "selectGpu") => catalog?.gpus?.[Number($(selectId)?.value)];

/** The GPUs of an option that the account has. */
function planGpus(opt) {
  const has = snap?.eligibleGpus?.length ? new Set(snap.eligibleGpus.map(gpuName)) : null;
  return (opt?.gpus || []).filter((g) => !has || has.has(gpuName(g)));
}
/** The ones that may be asked for: never none. */
function acceptedGpus(opt) {
  const all = planGpus(opt);
  const on = (opt?.gpus || []).length > 1 ? all.filter((g) => !gpusOff.has(gpuName(g))) : all;
  return on.length ? on : all;
}

function setGpusOff(list, save) {
  gpusOff = new Set((list || []).map(gpuName));
  localStorage.setItem("gpusOff", JSON.stringify([...gpusOff]));
  if (save) invoke("prefs_put", { entry: { id: "gpus_off", gpus: [...gpusOff] } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(800); }).catch((e) => notify(errText(e), "warn"));
  lastGpuEligKey = null; // "Auto (A100 → L4)" says which ones: written again
  if (snap?.isSignedIn) applyGpuEligibility(snap.eligibleGpus);
}
window.gpusOffFromPrefs = (list) => { if (Array.isArray(list) && JSON.stringify(list) !== JSON.stringify([...gpusOff])) setGpusOff(list, false); };

function toggleGpu(g) {
  const opt = gpuOption(), all = planGpus(opt), on = acceptedGpus(opt), was = on.includes(g);
  if (was && on.length === 1) { notify("Almeno una GPU deve restare accesa.", "info"); return; }
  SoundFX.click();
  const next = was ? on.filter((x) => x !== g) : [...on, g];
  setGpusOff([...[...gpusOff].filter((x) => !all.some((a) => gpuName(a) === x)), ...all.filter((x) => !next.includes(x))], true);
}

function gpuHint(opt, on) {
  if (opt.choose) return "Ti mostra le GPU man mano che arrivano e decidi tu. Intanto puoi chattare con un modello API.";
  if (on.length === 1) return `Chiede solo la ${on[0]} e aspetta in coda finché si libera.`;
  if (!opt.parallel) return "Le chiede una alla volta, dalla più potente: circa mezzo minuto per ognuna occupata.";
  return on.some((g) => gpuName(g) === "T4")
    ? "Le chiede insieme e tiene la più potente. La T4 solo se le altre sono occupate."
    : "Le chiede insieme e tiene la più potente. Se sono occupate, aspetta in coda.";
}

function renderGpuChoice() {
  const box = $("gpuAccept");
  if (!box) return;
  const opt = gpuOption(), all = planGpus(opt), on = acceptedGpus(opt);
  const shown = !!snap?.eligibleGpus?.length && (opt?.gpus || []).length > 1 && all.length > 1;
  box.hidden = !shown;
  const key = shown ? JSON.stringify([opt.label, all, on]) : "";
  if (box.dataset.key === key) return;
  box.dataset.key = key;
  if (!shown) return;
  box.querySelector(".gpu-accept-row").replaceChildren(...all.map((g) => {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = g;
    b.setAttribute("aria-pressed", String(on.includes(g)));
    b.addEventListener("click", () => toggleGpu(g));
    return b;
  }));
  box.querySelector("small").textContent = gpuHint(opt, on);
}

// ---------------------------------------------------------------- "Scelgo io": the search as it goes
// The state comes from Rust (snapshot.gpuSearch, see gpu_pick.rs); here it is shown, and the user's answer goes back.
let searchClock = null, arrivedBefore = "";
const units = (n) => String(Math.round(n * 10) / 10).replace(".", ",");
const clock = (ms) => { const s = Math.max(0, Math.ceil(ms / 1000)); return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`; };
const pickGpu = (what) => {
  SoundFX.click();
  document.querySelectorAll("#gpuSearch button, #gpuArrived button").forEach((b) => { b.disabled = true; }); // one answer only
  invoke("pick_gpu", { what }).catch((e) => notify(errText(e), "warn")).finally(() => setTimeout(() => renderGpuSearch(true), 1500));
};

/** What it costs and how often it was free, from this account's own answers. */
function gpuFacts(t, buttonBeside) {
  const [lo, hi] = t.rate || [0, 0], out = [];
  if (t.asked >= 3 && !buttonBeside) out.push(t.given ? `libera 1 volta su ${Math.max(1, Math.round(t.asked / t.given))}` : `mai libera in ${t.asked} richieste`);
  if (hi) out.push(lo === hi ? `${units(hi)} unità/ora` : `${units(lo)}–${units(hi)} unità/ora`);
  return out;
}

function gpuTile(t, s) {
  const el = document.createElement("div");
  const here = s.arrived === gpuName(t.gpu);
  const asking = t.asking > 0;
  el.className = `gpu-tile${here ? " here" : asking ? " asking" : t.state === "free" ? " free" : ""}`;
  const say = here ? "Accesa e pronta" : asking ? "La sto chiedendo…" : { busy: "Occupata", error: "Non risponde", free: "Quasi sempre libera", left: "Lasciata andare" }[t.state] || "In attesa";
  el.innerHTML = '<i aria-hidden="true"></i><b></b><span class="gpu-say"><span></span><small></small></span>';
  el.querySelector("b").textContent = t.gpu;
  el.querySelector(".gpu-say > span").textContent = say;
  const facts = el.querySelector("small"), usable = here || (!asking && (t.state === "free" || t.state === "left"));
  // each piece is a text of its own: it is translated on its own
  gpuFacts(t, usable).forEach((f, i) => { if (i) facts.append(" · "); const x = document.createElement("span"); x.textContent = f; facts.append(x); });
  if (usable) {
    const b = document.createElement("button");
    b.type = "button";
    b.textContent = `Usa la ${t.gpu}`;
    b.addEventListener("click", () => pickGpu(here ? "use" : t.gpu));
    el.appendChild(b);
  }
  return el;
}

function renderGpuSearch(again = false) {
  const box = $("gpuSearch"), s = snap?.isStarting ? snap.gpuSearch : null;
  if (!box) return;
  box.hidden = !s;
  if ($("gpuAccept") && s) $("gpuAccept").hidden = true;
  if (!s) {
    clearInterval(searchClock);
    searchClock = null;
    arrivedBefore = "";
    box.dataset.key = "";
    $("gpuArrived")?.remove();
    return;
  }
  const key = JSON.stringify([s.arrived, s.tiles]);
  if (again || box.dataset.key !== key) {
    box.dataset.key = key;
    const head = document.createElement("div");
    head.className = "gpu-search-head";
    head.setAttribute("role", "status");
    head.innerHTML = '<b></b><span id="gpuSearchClock"></span>';
    head.querySelector("b").textContent = s.arrived ? `È arrivata una ${s.arrived}` : "Cerco una GPU…";
    // the one that has arrived goes first
    const tiles = [...s.tiles].sort((a, b) => (gpuName(b.gpu) === s.arrived) - (gpuName(a.gpu) === s.arrived));
    const end = document.createElement("button");
    end.type = "button";
    end.className = "gpu-search-end";
    end.textContent = s.arrived ? "Lasciala e continua a cercare" : "Ferma la ricerca";
    end.addEventListener("click", () => (s.arrived ? pickGpu("skip") : $("btnStop").click()));
    box.replaceChildren(head, ...tiles.map((t) => gpuTile(t, s)), end);
  }
  if (s.arrived && s.arrived !== arrivedBefore) SoundFX.ready();
  arrivedBefore = s.arrived;
  if (!searchClock) searchClock = setInterval(tickGpuSearch, 1000);
  tickGpuSearch();
}

/** The times that run: how long to decide, when it asks again. */
function tickGpuSearch() {
  const s = snap?.isStarting ? snap.gpuSearch : null, el = $("gpuSearchClock");
  if (!s) return;
  const t = Date.now();
  if (el) el.textContent = s.arrived ? `scegli entro ${clock(s.until - t)}` : s.again > t ? `giro ${s.round} · riprovo tra ${s.again - t < 90000 ? `${Math.ceil((s.again - t) / 1000)} s` : clock(s.again - t)}` : `giro ${Math.max(1, s.round)}`;
  // in the other tabs: a notice that stays until the user has decided
  let bar = $("gpuArrived");
  const away = !!s.arrived && document.querySelector(".tab-panel.active")?.id !== "tab-server";
  if (!away) { bar?.remove(); return; }
  if (!bar) {
    bar = document.createElement("div");
    bar.id = "gpuArrived";
    bar.className = "gpu-arrived";
    bar.setAttribute("role", "alert");
    bar.innerHTML = '<span class="gpu-say"><b></b><small></small></span><button type="button"></button><button type="button" class="use"></button>';
    const [see, use] = bar.querySelectorAll("button");
    see.textContent = "Vedi";
    see.addEventListener("click", () => { SoundFX.click(); document.querySelector('nav [data-tab="server"], [data-tab="server"]')?.click(); tickGpuSearch(); $("gpuSearch")?.scrollIntoView({ block: "center" }); });
    use.addEventListener("click", () => pickGpu("use"));
    document.body.appendChild(bar);
  }
  if (bar.dataset.gpu !== s.arrived) { // another one may arrive while it is there
    bar.dataset.gpu = s.arrived;
    bar.querySelector("b").textContent = `È arrivata una ${s.arrived}`;
    bar.querySelector(".use").textContent = `Usa la ${s.arrived}`;
  }
  bar.querySelector("small").textContent = `scegli entro ${clock(s.until - t)}`;
}
