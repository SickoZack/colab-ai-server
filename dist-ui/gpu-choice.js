// Which GPUs may be asked for, and how: the window "GPU" of the page Server. The choice is the same on every device (preference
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

const manyGpus = (o) => (o?.gpus || []).length > 1;
/** Another line of the catalogue, as if it had been taken from a menu. */
function takeGpuOption(i) {
  const sel = $("selectGpu");
  if (i < 0 || !sel?.options[i] || sel.options[i].disabled || Number(sel.value) === i) return;
  sel.value = String(i);
  sel.dispatchEvent(new Event("change", { bubbles: true }));
  syncCustomSelects();
}
/** The way there was before one GPU alone was chosen: kept by name, the place in the list changes. */
function wayBefore() {
  const l = catalog.gpus, id = localStorage.getItem("gpuWay"), i = l.findIndex((o) => o.id === id && manyGpus(o));
  return i >= 0 ? i : l.findIndex((o) => o.parallel && !o.choose && manyGpus(o));
}
/** All those of the account: the longest line of the catalogue. */
const everyGpu = () => planGpus((catalog?.gpus || []).reduce((a, o) => ((o.gpus || []).length > (a?.gpus || []).length ? o : a), null));

function toggleGpu(g) {
  const opt = gpuOption(), all = everyGpu(), on = acceptedGpus(opt), was = on.includes(g);
  if (was && on.length === 1) { notify("Almeno una GPU deve restare accesa.", "info"); return; }
  SoundFX.click();
  const next = was ? on.filter((x) => x !== g) : [...on, g];
  // a line with one GPU only, or without this one: back to one that asks for them all
  if (!manyGpus(opt) || next.some((x) => !(opt.gpus || []).includes(x))) takeGpuOption(wayBefore());
  setGpusOff([...[...gpusOff].filter((x) => !all.some((a) => gpuName(a) === x)), ...all.filter((x) => !next.includes(x))], true);
  syncCustomSelects();
}

function gpuHint(opt, on) {
  if (opt.choose) return "Ti mostra le GPU man mano che arrivano e decidi tu. Intanto puoi chattare con un modello API.";
  if (on.length === 1) return `Chiede solo la ${on[0]} e aspetta in coda finché si libera.`;
  if (!opt.parallel) return "Le chiede una alla volta, dalla più potente: circa mezzo minuto per ognuna occupata.";
  return on.some((g) => gpuName(g) === "T4")
    ? "Le chiede insieme e tiene la più potente. La T4 solo se le altre sono occupate."
    : "Le chiede insieme e tiene la più potente. Se sono occupate, aspetta in coda.";
}

/** How much memory a GPU has, as the lines of the catalogue say it: a new one needs nothing here. */
function gpuSize(g) {
  const n = [...new Set((catalog?.gpus || []).filter((o) => o.gpus?.length === 1 && gpuName(o.gpus[0]) === gpuName(g)).map((o) => Number(/(\d+) ?GB/.exec(o.label)?.[1])).filter(Boolean))].sort((a, b) => a - b);
  return n.length > 1 ? `${n[0]}–${n[n.length - 1]} GB` : n.length ? `${n[0]} GB` : "";
}
/** A way of asking, in two lines. */
function gpuWay(o) {
  if (o.choose) return ["Scelgo io", "Ti mostro quelle che si liberano"];
  if (o.parallel) return ["Automatica", "Le chiede insieme e tiene la più potente"];
  if ((o.gpus || []).length === Math.max(...catalog.gpus.map((x) => (x.gpus || []).length))) return ["Una alla volta", "Parte dalla più potente"];
  return [o.label.replace(/\s*\(.*$/, ""), (o.gpus || []).join(" → ")];
}
/** What the page says next to "GPU": the ones that are on, or which ones it will ask for. */
function gpuSaid(s) {
  const short = (hw) => { const all = [...new Set((catalog?.gpus || []).flatMap((o) => o.gpus || []))]; return all.find((g) => String(hw || "").toUpperCase().includes(gpuName(g))) || String(hw || ""); };
  const second = typeof mediaSnap !== "undefined" && mediaSnap?.isRunning ? short(mediaSnap.activeHardware) : "";
  if (s?.activeHardware && (s.isRunning || s.isStarting || s.activeEndpoint)) return [short(s.activeHardware), second].filter(Boolean).join(" + ");
  const opt = gpuOption();
  if (!opt) return "—";
  const on = acceptedGpus(opt), all = manyGpus(opt) ? planGpus(opt) : [];
  if (!opt.choose && on.length === 1) { const w = (opt.gpus || []).length === 1 ? /\d+ ?GB/.exec(opt.label)?.[0] : ""; return twins(on[0]).length > 1 && w ? `Solo ${on[0]}, ${w}` : `Solo ${on[0]}`; }
  return on.length < all.length ? `${gpuWay(opt)[0]}: ${on.join(", ")}` : gpuWay(opt)[0];
}
/** The lines that ask for this GPU alone: more than one when it exists in two sizes. */
const twins = (g) => (catalog?.gpus || []).map((o, i) => [o, i]).filter(([o]) => o.gpus?.length === 1 && gpuName(o.gpus[0]) === gpuName(g));

function renderGpuChoice() {
  const box = $("gpuAccept"), opt = gpuOption(), all = everyGpu(), on = acceptedGpus(opt), here = Number($("selectGpu").value);
  if (!opt) return;
  if (manyGpus(opt)) localStorage.setItem("gpuWay", opt.id || "");
  const shown = !!snap?.eligibleGpus?.length && all.length > 1, way = manyGpus(opt) ? here : wayBefore();
  const key = JSON.stringify([shown, here, way, all, on, window.I18N?.lang]);
  if (box.dataset.key === key) return;
  box.dataset.key = key; box.hidden = !shown;
  const pressed = (e, x) => { e.type = "button"; e.setAttribute("aria-pressed", String(x)); return e; }, make = (html) => { const b = document.createElement("button"); b.innerHTML = html; return b; };
  // how to ask for them
  const ways = $("svWays"), l = catalog.gpus.map((o, i) => [o, i]).filter(([o]) => manyGpus(o)).sort(([a], [b]) => !!b.parallel - !!a.parallel || !!a.choose - !!b.choose);
  const list = l.filter(([, i]) => !$("selectGpu").options[i]?.disabled).map(([o, i]) => { const b = make('<span><b></b><small></small></span><i aria-hidden="true"></i>'), [n, t] = gpuWay(o); b.type = "button"; b.setAttribute("role", "option"); b.setAttribute("aria-selected", String(i === way)); b.querySelector("b").textContent = n; b.querySelector("small").textContent = t; b.addEventListener("click", () => { SoundFX.click(); takeGpuOption(i); }); return b; });
  again(ways, list);
  if (!shown) return;
  // which ones are fine
  const row = box.querySelector(".gpu-accept-row");
  row.style.setProperty("--k", all.length <= 4 ? all.length : Math.ceil(all.length / 2));
  again(row, all.map((g) => { const b = pressed(make("<b></b><small></small>"), on.some((x) => gpuName(x) === gpuName(g))); b.firstChild.textContent = g; b.lastChild.textContent = gpuSize(g); b.addEventListener("click", () => toggleGpu(g)); return b; }));
  // only one, and it exists in two sizes: any, or exactly this
  const two = on.length === 1 ? twins(on[0]) : [], pick = $("gpuVariant");
  pick.hidden = two.length < 2;
  if (two.length > 1) pick.replaceChildren(...[["Qualsiasi", way, manyGpus(opt)], ...two.map(([o, i]) => [/\d+ ?GB/.exec(o.label)?.[0] || o.label, i, i === here])].map(([t, i, y]) => { const b = pressed(document.createElement("button"), y); b.textContent = t; b.classList.toggle("on", y); b.addEventListener("click", () => { SoundFX.click(); takeGpuOption(i); }); return b; }));
  box.querySelector(".gpu-hint").textContent = gpuHint(opt, on);
}
/** The same tiles as before when they say the same things: what changes, changes colour and shape under the finger. */
function again(box, list) {
  const old = [...box.children];
  if (old.length === list.length && old.every((e, i) => e.textContent === list[i].textContent)) old.forEach((e, i) => { for (const a of ["aria-pressed", "aria-selected"]) if (list[i].hasAttribute(a)) e.setAttribute(a, list[i].getAttribute(a)); });
  else box.replaceChildren(...list);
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
    see.addEventListener("click", () => { SoundFX.click(); document.querySelector('nav [data-tab="server"], [data-tab="server"]')?.click(); Sheet.close(); tickGpuSearch(); $("gpuSearch")?.scrollIntoView({ block: "center" }); });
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
