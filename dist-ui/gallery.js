// Gallery in the chat's left panel: every picture and video made (Colab GPU or API provider), newest first,
// grouped by day. The list comes from the gallery index, synced with Drive (sync.rs): items made on another
// device show a cloud mark and are downloaded when opened. Thumbnails load only when they scroll into view.
(() => {
  const el = (id) => document.getElementById(id);
  const esc = (t) => String(t ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  const isVid = (n) => /\.(mp4|webm|mov)$/i.test(n || "");
  let items = [];
  let loaded = false;
  let io = null;
  // the studio module is a top-level const (not on window)
  const studio = () => (typeof Studio !== "undefined" ? Studio : null);

  function dayLabel(ts) {
    const d = new Date(ts);
    const today = new Date(); today.setHours(0, 0, 0, 0);
    const day = new Date(d); day.setHours(0, 0, 0, 0);
    const diff = Math.round((today - day) / 86400000);
    if (diff === 0) return "Oggi";
    if (diff === 1) return "Ieri";
    return d.toLocaleDateString(undefined, { day: "numeric", month: "long", year: d.getFullYear() === today.getFullYear() ? undefined : "numeric" });
  }
  const tsOf = (it) => it.updatedAt || (it.saved_ts ? it.saved_ts * 1000 : 0);

  function render() {
    const box = el("dgScroll");
    if (!box) return;
    el("dgEmpty").hidden = items.length > 0;
    box.querySelectorAll(".dg-day, .dg-grid").forEach((x) => x.remove());
    io?.disconnect();
    io = new IntersectionObserver((entries) => {
      for (const e of entries) {
        if (!e.isIntersecting) continue;
        io.unobserve(e.target);
        const img = e.target.querySelector("img");
        if (studio()?.thumbUrl) studio().thumbUrl(e.target.dataset.name).then((u) => { img.src = u; e.target.classList.add("ready"); }).catch(() => e.target.classList.add("missing"));
      }
    }, { root: box, rootMargin: "300px 0px" });
    let day = "", grid = null;
    const frag = document.createDocumentFragment();
    for (const it of [...items].sort((a, b) => tsOf(b) - tsOf(a))) {
      const d = dayLabel(tsOf(it));
      if (d !== day) {
        day = d;
        const h = document.createElement("div");
        h.className = "dg-day";
        h.textContent = d;
        frag.appendChild(h);
        grid = document.createElement("div");
        grid.className = "dg-grid";
        frag.appendChild(grid);
      }
      const b = document.createElement("button");
      b.type = "button";
      b.className = "dg-item";
      b.dataset.name = it.name;
      b.title = it.prompt || it.name;
      b.innerHTML = `<img alt="${esc((it.prompt || "").slice(0, 80))}" decoding="async">` +
        (isVid(it.name) ? `<span class="dg-badge dg-play"><svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5v14l11-7z"/></svg></span>` : "") +
        (it.local === false ? `<span class="dg-badge dg-cloud" title="Su Drive: si scarica quando lo apri"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 18a4.5 4.5 0 0 1-.6-9A6 6 0 0 1 18 9.5 4 4 0 0 1 17.5 18z"/></svg></span>` : "");
      grid.appendChild(b);
      io.observe(b);
    }
    box.appendChild(frag);
    const n = items.length;
    el("dgNote").textContent = n ? `${n} ${n === 1 ? "elemento" : "elementi"} · sincronizzati con Drive su tutti i tuoi dispositivi` : "Immagini e video generati, su tutti i tuoi dispositivi";
  }

  async function load() {
    try { items = await invoke("media_local_list"); } catch (_) { items = []; }
    loaded = true;
    render();
  }

  function setTab(t) {
    const gal = t === "gallery";
    localStorage.setItem("drawerTab", t);
    el("drawerTabChats").classList.toggle("selected", !gal);
    el("drawerTabGallery").classList.toggle("selected", gal);
    el("drawerTabChats").setAttribute("aria-selected", String(!gal));
    el("drawerTabGallery").setAttribute("aria-selected", String(gal));
    el("drawerPaneChats").hidden = gal;
    el("drawerPaneGallery").hidden = !gal;
    document.querySelector(".chat-drawer")?.classList.toggle("wide", gal);
    if (gal && !loaded) load();
  }

  function wire() {
    if (!el("drawerTabGallery")) return;
    el("drawerTabChats").addEventListener("click", () => { setTab("chats"); try { SoundFX.click(); } catch (_) {} });
    el("drawerTabGallery").addEventListener("click", () => { setTab("gallery"); load(); try { SoundFX.click(); } catch (_) {} });
    el("dgScroll").addEventListener("click", (e) => {
      const b = e.target.closest(".dg-item");
      if (!b) return;
      try { SoundFX.click(); } catch (_) {}
      studio()?.openViewer(b.dataset.name, b);
    });
    // the studio refreshed its list (new picture, deletion, sync): same list here
    window.addEventListener("gallery-changed", (e) => { items = e.detail || []; loaded = true; if (!el("drawerPaneGallery").hidden) render(); });
    setTab(localStorage.getItem("drawerTab") === "gallery" ? "gallery" : "chats");
  }
  window.ChatGallery = { reload: load };
  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", wire);
  else wire();
})();
