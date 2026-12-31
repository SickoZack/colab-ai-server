// The screen of the agent, beside the chat: the program with a window that it is trying, live. Who looks at it can use it
// too, with the mouse and the keyboard over the picture. The user's own screen has nothing to do with it (screen.rs).
const AgentScreen = (() => {
  const W = 1280, H = 800;
  let screens = [], open = false, watch = null, paint = null, mark = 0, still = 0, hands = Promise.resolve();
  const hidden = new Set(); // the chats where it was put away by hand: it does not come back by itself
  const mine = () => screens.find((s) => s.chat === currentChatId);

  /** Is there a screen? Asked only while a program is being tried. */
  async function look() {
    clearTimeout(watch);
    screens = await invoke("agent_screens").catch(() => []);
    for (const c of [...hidden]) if (!screens.some((s) => s.chat === c)) hidden.delete(c);
    draw();
    if (screens.length) watch = setTimeout(look, 900);
  }
  function draw() {
    const s = mine(), btn = $("btnScreen");
    btn.hidden = !s;
    btn.classList.toggle("br-shown", open);
    if (!s) { if (open) show(false); return; }
    const title = s.title || I18N.t("Schermo dell'agente");
    if ($("spTitle").textContent !== title) $("spTitle").textContent = title;
    $("spTitle").toggleAttribute("data-no-i18n", !!s.title);
    if (!open && !hidden.has(s.chat) && s.windows && innerWidth > 900) show(true);
  }
  function show(on) {
    if (on === open) return;
    open = on;
    if (on && bpOpen) invoke("agent_browser_dock", { action: "hide" }).catch(() => {}); // one panel at a time
    $("screenPanel").hidden = !on;
    document.querySelector(".app-shell").classList.toggle("browser-open", on || bpOpen);
    $("btnScreen").classList.toggle("br-shown", on);
    clearTimeout(paint);
    frameSeq++;
    mark = 0;
    if (on) frame(frameSeq);
    requestAnimationFrame(bpNarrow);
  }
  let frameSeq = 0;
  /** The picture, only when it has changed; slower and slower while nothing moves. */
  async function frame(seq = frameSeq) {
    clearTimeout(paint);
    const s = mine();
    if (!open || !s || seq !== frameSeq) return;
    if (!document.hidden) {
      try {
        const b = await invoke("agent_screen_frame", { chat: s.chat, have: mark });
        if (seq !== frameSeq || !open) return;
        const v = new DataView(b instanceof ArrayBuffer ? b : new Uint8Array(b).buffer);
        if (v.byteLength > 8) {
          const pic = await createImageBitmap(new Blob([new Uint8Array(v.buffer, 8)], { type: "image/png" }));
          if (seq !== frameSeq || !open) { pic.close(); return; }
          mark = v.getUint32(0, true); still = 0;
          $("spCanvas").getContext("2d").drawImage(pic, 0, 0);
          pic.close();
          pointer(v.getUint16(4, true), v.getUint16(6, true));
        } else still += 1;
      } catch (_) { still += 5; }
    }
    if (open && seq === frameSeq) paint = setTimeout(() => frame(seq), still < 12 ? 70 : still < 40 ? 180 : 400);
  }
  function pointer(x, y) {
    const m = $("spMouse");
    m.toggleAttribute("hidden", !unfinished(currentChatId)); // the agent's, while it works (a drawing has no `hidden` of its own)
    m.style.left = `${(x / W) * 100}%`;
    m.style.top = `${(y / H) * 100}%`;
  }

  // ---------------------------------------------------------------- the hands of the user
  let moving = null;
  function act(what) {
    const s = mine();
    if (!s) return;
    still = 0;
    hands = hands.then(() => invoke("agent_screen_do", { chat: s.chat, what })).catch(() => {});
    clearTimeout(paint); frameSeq++; const seq = frameSeq; paint = setTimeout(() => frame(seq), 40);
  }
  function at(e) {
    const r = $("spCanvas").getBoundingClientRect();
    return { x: Math.round(((e.clientX - r.left) * W) / r.width), y: Math.round(((e.clientY - r.top) * H) / r.height) };
  }
  const mods = (e) => (e.shiftKey ? 1 : 0) + (e.ctrlKey ? 4 : 0) + (e.altKey ? 8 : 0);
  /** A key as the screen wants it: a sign to write, or the name of a key with what is held down. */
  function key(e) {
    if (["Shift", "Control", "Alt", "Meta", "AltGraph", "CapsLock", "Dead", "Process", "Unidentified"].includes(e.key)) return null;
    const sign = [...e.key].length === 1;
    if (sign && !(e.ctrlKey || e.metaKey || e.altKey) || sign && e.getModifierState("AltGraph")) return { do: "type", text: e.key };
    const held = [e.ctrlKey && "ctrl", e.altKey && "alt", e.metaKey && "super", e.shiftKey && "shift"].filter(Boolean);
    return { do: "key", text: [...held, e.key === " " ? "space" : e.key].join("+") };
  }
  function wire() {
    const c = $("spCanvas");
    let heldBtn = 0, heldAt = { x: 0, y: 0 };
    const release = (e) => {
      if (!heldBtn) return;
      const b = heldBtn; heldBtn = 0;
      const hasPos = e && Number.isFinite(e.clientX) && (e.clientX || e.clientY);
      act({ do: "up", button: b, ...(hasPos ? at(e) : heldAt) });
    };
    c.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      c.focus({ preventScroll: true });
      c.setPointerCapture(e.pointerId);
      const p = at(e); heldBtn = e.button + 1; heldAt = p;
      act({ do: "down", button: heldBtn, mods: mods(e), ...p });
    });
    c.addEventListener("pointerup", release);
    c.addEventListener("pointercancel", release);
    c.addEventListener("lostpointercapture", release);
    c.addEventListener("pointermove", (e) => {
      const p = at(e), first = !moving;
      moving = p;
      if (first) setTimeout(() => { const q = moving; moving = null; act({ do: "move", ...q }); }, 30); // the last place counts
    });
    c.addEventListener("contextmenu", (e) => e.preventDefault());
    c.addEventListener("wheel", (e) => {
      e.preventDefault();
      act({ do: "wheel", down: Math.sign(e.deltaY), right: Math.sign(e.deltaX), ...at(e) });
    }, { passive: false });
    c.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && e.shiftKey) { c.blur(); $("spHide").focus(); return; } // the way out for who has only the keyboard
      const k = key(e);
      if (!k) return;
      e.preventDefault(); e.stopPropagation();
      act(k);
    });
    const away = () => { release(null); const s = mine(); if (s) hidden.add(s.chat); show(false); };
    $("spHide").addEventListener("click", away);
    // closing would take the program away from the agent: while it works, × only hides
    $("spClose").addEventListener("click", async () => {
      const s = mine();
      if (s && unfinished(s.chat)) { away(); notify("Schermo nascosto: l'agente continua a usarlo. Per rivederlo premi lo schermo nella chat.", "info", 5000); return; }
      show(false);
      if (s) await invoke("agent_screen_close", { chat: s.chat }).catch(() => {});
      look();
    });
    $("btnScreen").addEventListener("click", () => {
      const s = mine();
      if (open) { away(); return; }
      if (s) hidden.delete(s.chat);
      show(true);
    });
    listen("chat-delta", (ev) => { if (ev?.payload?.toolStep?.kind === "window") look(); });
  }
  return { wire, look, hide: () => show(false), draw, get open() { return open; } };
})();
