// Painting the part of a photo that has to change: brush and rubber with mouse, pen or finger; two fingers or the wheel
// to get closer. MaskEditor.open(photo url, mask already painted) gives the mask as a PNG (white = to change), or null.
window.MaskEditor = (() => {
  const el = (id) => document.getElementById(id);
  const MAX = 1536; // side of the mask: enough for the edges, light to send
  let photo = null;     // the picture
  let paint = null;     // canvas of the mask: opaque where it changes
  let look = null;      // where the picture is on the screen: {x, y, k}
  let undo = [];        // states before each stroke
  let tool = "brush";
  let last = null;      // last point of the stroke being painted
  let spot = null;      // where the pointer is, for the ring of the brush
  let done = null;      // what to call at the end
  const fingers = new Map();
  let pinch = null;

  const canvas = () => el("stMaskCanvas");
  const radius = () => Math.max(3, Math.min(paint.width, paint.height) * (+el("stMaskSize").value) / 200);

  function fit() {
    const c = canvas(), box = el("stMaskView").getBoundingClientRect(), d = Math.min(2, devicePixelRatio || 1);
    c.width = Math.max(1, Math.round(box.width * d)); c.height = Math.max(1, Math.round(box.height * d));
    const k = Math.min(c.width / paint.width, c.height / paint.height);
    look = { k, x: (c.width - paint.width * k) / 2, y: (c.height - paint.height * k) / 2, min: k };
    draw();
  }
  let asked = 0;
  function draw() { if (!asked) asked = requestAnimationFrame(() => { asked = 0; if (photo && look) render(); }); }
  function render() {
    const c = canvas(), g = c.getContext("2d");
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, c.width, c.height);
    g.setTransform(look.k, 0, 0, look.k, look.x, look.y);
    g.imageSmoothingQuality = "high";
    g.drawImage(photo, 0, 0, paint.width, paint.height);
    g.globalAlpha = 0.62; g.drawImage(paint, 0, 0); g.globalAlpha = 1;
    if (spot && !pinch) {
      g.beginPath(); g.arc(spot.x, spot.y, radius(), 0, 7);
      g.lineWidth = 3 / look.k; g.strokeStyle = "rgba(0,0,0,.55)"; g.stroke();
      g.lineWidth = 1.5 / look.k; g.strokeStyle = "#fff"; g.stroke();
    }
  }
  const at = (e) => {
    const r = canvas().getBoundingClientRect(), d = canvas().width / r.width;
    return { x: ((e.clientX - r.left) * d - look.x) / look.k, y: ((e.clientY - r.top) * d - look.y) / look.k };
  };
  function stroke(p) {
    const g = paint.getContext("2d");
    g.globalCompositeOperation = tool === "erase" ? "destination-out" : "source-over";
    g.strokeStyle = g.fillStyle = "#ff6a1a";
    g.lineCap = g.lineJoin = "round"; g.lineWidth = radius() * 2;
    g.beginPath(); g.moveTo((last || p).x, (last || p).y); g.lineTo(p.x + 0.01, p.y); g.stroke();
    last = p; draw();
  }
  const state = () => { const c = document.createElement("canvas"); c.width = paint.width; c.height = paint.height; c.getContext("2d").drawImage(paint, 0, 0); return c; };
  function back() {
    const s = undo.pop();
    if (!s) return;
    const g = paint.getContext("2d");
    g.globalCompositeOperation = "source-over";
    g.clearRect(0, 0, paint.width, paint.height); g.drawImage(s, 0, 0);
    buttons(); draw();
  }
  function painted() {
    const c = document.createElement("canvas"); c.width = c.height = 64;
    const g = c.getContext("2d", { willReadFrequently: true });
    g.drawImage(paint, 0, 0, 64, 64);
    const d = g.getImageData(0, 0, 64, 64).data;
    for (let i = 3; i < d.length; i += 4) if (d[i] > 20) return true;
    return false;
  }
  function buttons() { el("stMaskUndo").disabled = !undo.length; el("stMaskDone").disabled = !painted(); }

  function zoom(cx, cy, by) {
    const k = Math.max(look.min, Math.min(look.min * 8, look.k * by)), f = k / look.k;
    look.x = cx - (cx - look.x) * f; look.y = cy - (cy - look.y) * f; look.k = k;
    keepIn(); draw();
  }
  function keepIn() { // the picture never leaves the view
    const c = canvas(), w = paint.width * look.k, h = paint.height * look.k;
    look.x = w <= c.width ? (c.width - w) / 2 : Math.min(0, Math.max(c.width - w, look.x));
    look.y = h <= c.height ? (c.height - h) / 2 : Math.min(0, Math.max(c.height - h, look.y));
  }
  const two = () => { const [a, b] = [...fingers.values()], r = canvas().getBoundingClientRect(), d = canvas().width / r.width; return { x: ((a.x + b.x) / 2 - r.left) * d, y: ((a.y + b.y) / 2 - r.top) * d, far: Math.hypot(a.x - b.x, a.y - b.y) * d }; };

  function wire() {
    const c = canvas();
    c.addEventListener("pointerdown", (e) => {
      if (e.button > 1) return;
      e.preventDefault(); c.setPointerCapture(e.pointerId);
      fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (fingers.size === 2) { // the second finger: closer or farther, and what the first one painted meanwhile goes away
        if (last) { last = null; back(); }
        pinch = two(); return;
      }
      if (fingers.size > 2) return;
      undo.push(state()); if (undo.length > 24) undo.shift();
      last = null; spot = at(e); stroke(spot);
    });
    c.addEventListener("pointermove", (e) => {
      if (fingers.has(e.pointerId)) fingers.set(e.pointerId, { x: e.clientX, y: e.clientY });
      if (pinch && fingers.size >= 2) {
        const n = two();
        look.x += n.x - pinch.x; look.y += n.y - pinch.y;
        zoom(n.x, n.y, n.far / Math.max(1, pinch.far)); pinch = n; return;
      }
      const rect = c.getBoundingClientRect(), d = c.width / rect.width;
      const toPt = (ev) => ({ x: ((ev.clientX - rect.left) * d - look.x) / look.k, y: ((ev.clientY - rect.top) * d - look.y) / look.k });
      spot = toPt(e);
      const all = e.getCoalescedEvents?.() || []; // the points between two frames: a smooth line
      if (last) for (const m of all.length ? all : [e]) stroke(toPt(m)); else draw();
    });
    const up = (e) => {
      if (!fingers.delete(e.pointerId)) return;
      if (fingers.size < 2) pinch = null;
      if (!fingers.size) { last = null; if (e.pointerType === "touch") spot = null; buttons(); draw(); }
    };
    c.addEventListener("pointerup", up); c.addEventListener("pointercancel", up);
    c.addEventListener("pointerleave", () => { if (!last) { spot = null; draw(); } });
    c.addEventListener("wheel", (e) => {
      e.preventDefault();
      const r = c.getBoundingClientRect(), d = c.width / r.width;
      zoom((e.clientX - r.left) * d, (e.clientY - r.top) * d, Math.exp(-e.deltaY * 0.0015));
    }, { passive: false });
    el("stMaskTool").querySelectorAll("button").forEach((b) => b.addEventListener("click", () => {
      tool = b.dataset.t;
      el("stMaskTool").querySelectorAll("button").forEach((x) => { x.classList.toggle("on", x === b); x.setAttribute("aria-pressed", String(x === b)); });
    }));
    el("stMaskUndo").addEventListener("click", back);
    el("stMaskClear").addEventListener("click", () => { undo.push(state()); paint.getContext("2d").clearRect(0, 0, paint.width, paint.height); buttons(); draw(); });
    el("stMaskCancel").addEventListener("click", () => el("stMask").close());
    el("stMaskDone").addEventListener("click", () => {
      const out = document.createElement("canvas"); out.width = paint.width; out.height = paint.height;
      const g = out.getContext("2d");
      g.drawImage(paint, 0, 0); g.globalCompositeOperation = "source-in"; g.fillStyle = "#fff"; g.fillRect(0, 0, out.width, out.height);
      g.globalCompositeOperation = "destination-over"; g.fillStyle = "#000"; g.fillRect(0, 0, out.width, out.height);
      const s = document.createElement("canvas"), k = Math.min(1, 320 / Math.max(paint.width, paint.height));
      s.width = Math.round(paint.width * k); s.height = Math.round(paint.height * k);
      s.getContext("2d").drawImage(paint, 0, 0, s.width, s.height);
      finish({ mask: out.toDataURL("image/png"), veil: s.toDataURL("image/png") });
      el("stMask").close();
    });
    el("stMask").addEventListener("close", () => finish(null)); // Esc and "Annulla" too
    window.addEventListener("resize", () => { if (el("stMask").open) fit(); });
  }
  function finish(v) { const f = done; done = null; if (!f) return; photo = paint = look = spot = last = null; undo = []; fingers.clear(); pinch = null; f(v); }

  let wired = false;
  /** `veil`: what was painted before on the same photo (a small picture, transparent where nothing changes). */
  async function open(url, veil) {
    const load = (src) => new Promise((ok, no) => { const im = new Image(); im.onload = () => ok(im); im.onerror = no; im.src = src; });
    photo = await load(url);
    if (!wired) { wired = true; wire(); }
    const k = Math.min(1, MAX / Math.max(photo.width, photo.height));
    paint = document.createElement("canvas");
    paint.width = Math.max(1, Math.round(photo.width * k)); paint.height = Math.max(1, Math.round(photo.height * k));
    if (veil) try { const v = await load(veil); paint.getContext("2d").drawImage(v, 0, 0, paint.width, paint.height); } catch (_) {}
    undo = [];
    el("stMask").showModal();
    fit(); buttons();
    return new Promise((ok) => { done = ok; });
  }
  return { open };
})();
