// Before every other script: what depends on the device, on the keyboard and on the mouse, once for the whole app.
(function () {
  // The theme that was chosen, before the page is drawn: no flash of the other one while the app opens (then applyTheme in app.js)
  try {
    const theme = localStorage.getItem("appTheme") === "light" ? "light" : "dark", scheme = document.querySelector('meta[name="color-scheme"]');
    document.documentElement.dataset.theme = theme;
    if (scheme) scheme.content = theme;
  } catch (_) {}

  // Android shows the app's native objects to every frame of the page, also to the closed box of a page written by the
  // model: they answer only to the word that this page alone receives (Door in MainActivity.kt).
  const word = window.__bridgeKey ?? "";
  try { delete window.__bridgeKey; } catch (_) {}
  for (const name of ["AndroidFileBridge", "AndroidPowerBridge", "AndroidAgentBrowser"]) {
    const door = window[`__${name}`];
    if (!door) continue;
    const can = {};
    for (const m of JSON.parse(door.names(word))) can[m] = (...a) => JSON.parse(door.call(word, m, JSON.stringify(a))).v;
    window[name] = Object.freeze(can);
  }

  // Chinese, Japanese, Korean…: while a word is being composed Enter, Esc and the arrows belong to the keyboard, not to the
  // app (an Android keyboard "composes" every word: there the code of the key is enough)
  addEventListener("keydown", (e) => {
    if (e.keyCode === 229 || (e.isComposing && !window.AndroidPowerBridge)) e.stopImmediatePropagation();
  }, true);

  // A press that starts inside a window and ends outside of it (selecting some text) is not a click on what is behind
  let pressed = null;
  addEventListener("pointerdown", (e) => { pressed = e.target; }, true);
  addEventListener("click", (e) => {
    const t = e.target;
    if (!e.detail || !pressed || pressed === t || !(t instanceof Element) || !t.contains(pressed)) return;
    if (coversAll(t)) e.stopImmediatePropagation();
  }, true);
  const coversAll = (e) => getComputedStyle(e).position === "fixed" && e.clientWidth >= innerWidth - 2 && e.clientHeight >= innerHeight - 2;

  // Android, the Back key: closes the window, the menu or the list in front. false: nothing is open
  let before = null;
  window.__back = () => {
    const box = document.querySelector("dialog[open]"); // these close by themselves only for a real key
    if (box) { box.close(); return true; }
    const front = [...document.querySelectorAll(".dd-menu.open")].find((m) => m.getClientRects().length) || document.elementsFromPoint(innerWidth / 2, innerHeight / 2).find(coversAll);
    if (!front || front === before) return false; // it did not close the last time: no trap
    const key = new KeyboardEvent("keydown", { key: "Escape", code: "Escape", keyCode: 27, bubbles: true, cancelable: true });
    (document.activeElement || document.body).dispatchEvent(key);
    if (key.defaultPrevented) { before = null; return true; } // it went back by one step, and can again (the Settings)
    before = front;
    setTimeout(() => { before = front.isConnected && !front.hidden && front.getClientRects().length && getComputedStyle(front).visibility !== "hidden" ? front : null; }, 450);
    return true;
  };
})();
