// The mascot is one, with a seat in every page; windows are born where one has touched; an empty chat after the bot is a chat again.
(async () => {
  const out = [], ok = (n, v, more) => out.push(`${v ? "ok" : "NO"} ${n}${v ? "" : ` ${JSON.stringify(more ?? "")}`}`), W = (ms) => new Promise((r) => setTimeout(r, ms)), $1 = (s) => document.querySelector(s);
  const until = async (f, ms = 5000) => { for (const t = performance.now(); performance.now() - t < ms;) { if (f()) return true; await W(50); } return false; };
  // a system without movement (the Windows machines of GitHub): it is at its new seat at once, and windows do not grow
  const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const drawn = () => [...document.querySelectorAll("svg.dm")].filter((e) => e.getClientRects().length).length, go = (t) => $1(`.nav-btn[data-tab="${t}"]`).click();
  const at = { server: ".status-card .logo", chat: ".welcome-top .logo", hub: "#seatHub", media: "#mediaEmpty .logo, #seatMedia, .brand-dot" };
  /** While `f` goes on, at every frame painted: is it seen twice, over the bot, over a panel, or found all at once somewhere else? */
  async function seen(f, ms = 900) {
    const bad = [], ch = new MessageChannel(), on = (r) => r.right > 2 && r.left < innerWidth - 2; let last = null, go = true, at = 0; // when the frame began: what is painted is of that moment
    ch.port1.onmessage = () => {
      const l = [...document.querySelectorAll("svg.dm")].filter((e) => e.getClientRects().length && getComputedStyle(e).visibility !== "hidden"), t = at;
      if (l.length > 1) bad.push(`${l.length} of them`);
      if (!l[0]) { last = null; return; }
      const r = l[0].getBoundingClientRect(), now = { t, x: r.left + r.width / 2, y: r.bottom, w: r.width, on: on(r) }, d = last && Math.hypot(now.x - last.x, now.y - last.y);
      if (!still && last && (last.on || now.on) && d > 40 + 2.4 * (t - last.t)) bad.push(`${Math.round(d)} px in ${Math.round(t - last.t)} ms`);
      last = now;
    };
    (function look() { if (!go) return; at = performance.now(); requestAnimationFrame(look); ch.port2.postMessage(0); })();
    await f(); await W(ms); go = false;
    return bad;
  }
    try {
  await until(() => window.Mascot && document.querySelector(".welcome-top"));
  for (const t of ["server", "hub", "media", "chat"]) {
    go(t);
    ok(`${t}: it is there`, await until(() => Mascot.where === t && Mascot.el.closest(at[t])), [Mascot.where, Mascot.el.parentNode?.className]);
    ok(`${t}: only one`, drawn() === 1, drawn());
  }
  let bad = await seen(() => go("bot")); ok("to the bot: it jumps away in one go", !bad.length, bad.slice(0, 4));
  ok("bot: it is not there", await until(() => Mascot.where === "bot" && !Mascot.el.isConnected), Mascot.where);
  ok("bot: the bot has its own face", !!$1("#tab-chat .bot-face, #tab-bot .bot-face"));
  go("chat"); ok("back in an empty chat: the page of the chat, not the one of the bot", await until(() => $1("#chatMessages .welcome-top") && !$1("#chatMessages .bot-hello")), $1("#chatMessages").firstElementChild?.className);
  bad = await seen(async () => { for (const [t, ms] of [["hub", 90], ["bot", 170], ["server", 240], ["media", 60], ["chat", 300], ["bot", 130], ["chat", 210], ["hub", 340], ["server", 0]]) { go(t); await W(ms); } });
  ok("pages one after the other: it never appears somewhere else", !bad.length, bad.slice(0, 6));
  notify("A word that passes over it", "info", 1200); await W(80); bad = await seen(async () => { go("hub"); await W(500); go("server"); await W(200); go("hub"); await W(120); go("server"); });
  ok("a toast over its seat is not a panel: it jumps as always", !bad.length && Mascot.where === "server" && !Mascot.el.closest(".sky"), [bad.slice(0, 4), Mascot.where]);
  go("server"); await W(60); go("hub"); await W(40); go("chat"); ok("pages in a hurry: the last one, and nothing left over", await until(() => Mascot.where === "chat" && Mascot.el.closest(at.chat)) && !document.querySelector(".page-copy") && !$1(".main-area").style.transform, [Mascot.where, document.querySelectorAll(".page-copy").length]);
  for (const [name, tab, button, panel] of [["GPU", "server", "#ddGpuBtn", "#svGpu > .sv-card"], ["model", "server", "#ddModelBtn", "#svModel > .sv-card"], ["thinking", "chat", "#effortBtn", "#effortMenu"], ["tools", "chat", "#btnTools", "#toolsPop"]]) {
    go(tab); await W(900);
    const b = $1(button);
    if (!b?.getClientRects().length) { ok(`${name}: no button here`, true); continue; }
    const r = b.getBoundingClientRect(), x = r.left + r.width * .3, y = r.top + r.height / 2;
    b.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, clientX: x, clientY: y })); b.click(); await W(900);
    const p = $1(panel), q = p?.getBoundingClientRect(), [ox, oy] = p ? getComputedStyle(p).transformOrigin.split(" ").map(parseFloat) : [];
    ok(`${name}: the window is born under the finger`, q?.width && (still || (Math.abs(q.left + ox - x) < 26 && Math.abs(q.top + oy - y) < 42)), q && [q.left + ox, x, q.top + oy, y]);
    if (Sheet.front) Sheet.close(); else document.body.click(); await W(300);
  }
  // a page is found again where it was left, and the one mascot is still one
  go("server"); await W(900);
  const page = $1("#tab-server"), room = Math.round((page.scrollHeight - page.clientHeight) * .7); // not the very end: a line may come or go meanwhile
  if (room > 60) { page.scrollTop = room; await W(200); go("chat"); await W(900); ok("away from the bottom of a page: only one", drawn() === 1, drawn()); go("server"); await W(900); ok("a page is found where it was left", Math.abs(page.scrollTop - room) < 3, [page.scrollTop, room]); page.scrollTop = 0; }
  // the state of the server, however long: a short title, the rest below, all inside its tile
  const long = "● LLM · QWEN4 35B ATTIVO SU NVIDIA A100-SXM4-40GB · CLOUDFLARE LIMITA I TUNNEL, RIPROVO TRA 90S...", [title, more] = stateOf(long);
  ok("a long state is told in two", title.length < 24 && more.includes("A100") && more.includes("90"), [title, more]);
  const badge = $1("#statusBadge"), card = badge.closest(".card").getBoundingClientRect(), was = badge.textContent;
  Details.say(badge, "Server spento per inattività da molto, molto tempo", true); await W(150);
  const over = () => [...badge.querySelectorAll("*")].filter((e) => { const r = e.getBoundingClientRect(); return r.width && (r.right > card.right - 4 || r.left < card.left); }).length;
  ok("while it turns no letter leaves the tile", over() === 0, over()); ok("and it ends as plain text", await until(() => !badge.querySelector("*")), badge.innerHTML.slice(0, 80));
  Details.say(badge, was, true); await W(1500); go("chat"); await until(() => Mascot.where === "chat");
  // on a touch screen a thing touched must not stay lit as if a mouse were on it
  const lit = []; for (const sheet of document.styleSheets) { try { (function look(rules, safe) { for (const r of rules) { const here = safe || /hover:\s*hover/.test(r.conditionText || r.media?.mediaText || ""); if (r.selectorText?.includes(":hover") && !here) lit.push(r.selectorText); if (r.cssRules) look(r.cssRules, here); } })(sheet.cssRules, false); } catch (_) {} }
  ok("nothing stays lit after a touch", !lit.length, lit.slice(0, 5));
  const home = Mascot.el.parentNode; bad = await seen(() => $1("#btnMoreMenu").click());
  ok("settings: it stays where it is, under them", !bad.length && Mascot.el.parentNode === home && !$1("#setSheet svg.dm"), [bad.slice(0, 4), Mascot.el.parentNode?.className]);
  bad = await seen(() => Settings.close()); ok("and it is there when they are closed", !bad.length && Mascot.where === "chat" && Mascot.el.parentNode === home, [bad.slice(0, 4), Mascot.where]);
  // a chat deleted from its panel: nothing flies over the panel
  const talk = { id: "of-the-mascot", title: "A test", updatedAt: Date.now(), messages: [{ role: "user", content: "Hello" }, { role: "assistant", content: "Hello." }] };
  savedChats = [talk, ...savedChats]; showChat(talk);
  ok("a chat with messages: it peeps out from behind the box", await until(() => Mascot.el.closest("#seatChat")), Mascot.el.parentNode?.className);
  // the fade above the box is of the box, and under it: one that is stuck in the chat is drawn over its head by WebKit
  const fade = getComputedStyle($1(".composer-wrap"), "::before"), layer = (e, p) => +getComputedStyle(e, p).zIndex;
  ok("nothing of the chat is drawn over its head", getComputedStyle($1("#chatScroll"), "::after").content === "none" && /gradient/.test(fade.backgroundImage) && fade.display !== "none" && layer($1(".composer-wrap"), "::before") < layer($1("#seatChat")), [fade.content, fade.display, fade.zIndex, $1("#seatChat").className]);
  const first = $1("#chatMessages .msg"); go("bot"); await W(1100); go("chat"); await W(1100);
  ok("to the bot and back: the chat is the same, not made again", $1("#chatMessages .msg") === first && currentChatId === "of-the-mascot", [currentChatId, $1("#chatMessages").textContent.slice(0, 60)]);
  openChatDrawer(); await W(500); let flew = 0; const eye = setInterval(() => { if (Mascot.el.closest(".sky")) flew++; }, 8);
  ChatFolders.drop("of-the-mascot"); await W(900); clearInterval(eye);
  ok("a chat deleted: it does not fly over the open panel", !flew && Mascot.el.closest(at.chat), [flew, Mascot.el.parentNode?.className]);
  ok("panels and windows are over it", +getComputedStyle($1(".sky")).zIndex < Math.min(+getComputedStyle($1("#chatDrawerBackdrop")).zIndex, +getComputedStyle($1("#browserPanel")).zIndex || 99)); closeChatDrawer(); await W(400);
  // opened and closed in a hurry: the last one counts, and it is never left behind
  Settings.open(); Settings.close(); await W(500); ok("opened and closed at once: closed", $1("#setSheet").hidden && !$1("#setSheet").classList.contains("open"), $1("#setSheet").className);
  Settings.open(); await W(300); Settings.close(); await W(60); Settings.open(); await W(700); ok("closed and opened at once: open", !$1("#setSheet").hidden && $1("#setSheet").classList.contains("open"), $1("#setSheet").className);
  Settings.close(); await W(120); go("server"); await W(80); go("chat"); ok("and it is in its place", await until(() => Mascot.where === "chat" && Mascot.el.closest(at.chat)) && drawn() === 1, [Mascot.where, drawn()]);
  Mascot.el.dispatchEvent(new MouseEvent("click", { bubbles: true })); ok("touched, it plays", Mascot.el.dataset.face === "smile", Mascot.el.dataset.face);
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
