// Who makes pictures and videos with a key: for each provider the models the app found by itself (makers/studio.rs). They are
// asked for the first time they are needed, one provider at a time, and stay until the provider changes.
const Makers = (() => {
  const shelves = new Map(); // provider id → { mark, list, busy, error }
  const mark = (p) => `${p.base}|${p.hasKey}|${p.keyEnd}`;
  const tell = () => window.dispatchEvent(new Event("makers-changed"));

  async function load(p, again = false) {
    const had = shelves.get(p.id);
    if (had?.busy || (had?.mark === mark(p) && !had.error && !again)) return;
    const s = { mark: mark(p), list: had?.mark === mark(p) ? had.list : [], busy: true, error: "" };
    shelves.set(p.id, s);
    tell();
    try { s.list = (await invoke("studio_models", { pid: p.id, again })) || []; } catch (e) { s.error = errText(e); }
    s.busy = false;
    tell();
  }
  const of = (p) => { const s = shelves.get(p.id); return s?.mark === mark(p) ? s : null; };
  const list = (p, video) => (of(p)?.list || []).filter((m) => m.video === video);

  /** Dollars as people write them here: two figures are enough to choose. */
  function money(n) {
    const t = new Intl.NumberFormat(I18N.lang, { minimumFractionDigits: n >= 0.1 ? 2 : 0, maximumFractionDigits: n >= 0.1 ? 2 : n >= 0.01 ? 3 : 4 }).format(n);
    return I18N.lang === "en" ? `$${t}` : `${t} $`;
  }
  /** What a second of film, or a picture, costs in a size; without a size the least there is. 0 = nobody says it. */
  function price(prices, tier) {
    const l = Object.values(prices || {});
    if (!l.length) return 0;
    return (tier && (prices[String(tier).toLowerCase()] ?? prices[""])) || Math.min(...l);
  }
  return {
    load, of, list, money, price,
    loadAll: (again) => Providers.all().forEach((p) => load(p, again)),
    busy: () => Providers.all().some((p) => of(p)?.busy),
    find: (target, video) => { for (const s of shelves.values()) { const m = s.list.find((x) => x.target === target && x.video === video); if (m) return m; } return null; },
  };
})();
