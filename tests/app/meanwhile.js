// Another device sends a chat while this one is in the middle of a sync (DRIVE=meanwhile, drive.py): it has to come, soon, and not
// to be lost under what is sent from here.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(80); } return false; };
  const has = (id) => savedChats.some((c) => c.id === id), quiet = () => till(() => !syncBusy);
  const add = async (title) => { savedChats.unshift({ id: "here-" + title.replace(" ", "-"), title, updatedAt: Date.now(), messages: [{ id: "u-" + title, role: "user", content: title }] }); await invoke("save_chats", { jsonData: JSON.stringify(savedChats) }); };
  try {
    switchToTab("chat"); await till(() => snap?.isSignedIn); await wait(1500); await quiet();
    await add("arm A"); await syncChatsNow(); await quiet(); // sent
    await syncChatsNow(); await quiet(); // read, and right after it changes there
    ok("a chat sent after this device had read comes by itself", await till(() => has("late-A")), savedChats.map((c) => c.id));
    await quiet(); await add("arm B"); await syncChatsNow(); await quiet();
    await add("more"); await syncChatsNow(); await quiet(); // this one has something to send, too
    ok("nor is it lost under what is sent from here", await till(() => has("late-B")), savedChats.map((c) => c.id));
    ok("and nothing of this device is lost", ["here-arm-A", "here-arm-B", "here-more", "late-A"].every(has), savedChats.map((c) => c.id));
    // asked while one is going on: done after it
    await quiet(); let n = 0; const was = adoptChats; adoptChats = (...a) => { n++; return was(...a); };
    const one = syncChatsNow(); syncChatsNow(); syncChatsNow(); await one; await till(() => n === 2, 6000); await wait(2500); await quiet();
    ok("what is asked during a sync is done after it, once", n === 2, n); adoptChats = was;
  } catch (e) { out.push("NO error → " + (e.stack || e)); }
  window.__report = out.join("\n");
})();
