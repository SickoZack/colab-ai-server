// Local on-device voice dictation powered by Telegram's TinyASR (Apache-2.0).
// Works completely offline after the one-time ~34 MB language pack download, in both Chat and Bot.
(() => {
  const T = (s) => (window.I18N ? I18N.t(s) : s);
  const el = (id) => document.getElementById(id);
  const RATE = 16000;
  const CHUNK = 5120; // 320 ms at 16 kHz

  const MIC_SVG = `<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 10a7 7 0 0 0 14 0"/><path d="M12 17v5M8 22h8"/></svg>`;
// While it listens: a sound wave that follows the voice. Not a square: that one, right beside, stops the chat.
  const WAVE = [6, 12, 18, 12, 6];
  const WAVE_SVG = `<svg class="ic voice-wave" width="22" height="22" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">${WAVE.map((h, i) => `<rect x="${1.75 + i * 4.5}" y="${12 - h / 2}" width="2.5" height="${h}" rx="1.25"/>`).join("")}</svg>`;
  const levels = WAVE.map(() => 0);
  /** How loud the last piece of voice was: the middle bar has it at once, the outer ones a moment later. */
  function showLevel(int16) {
    const waves = [...document.querySelectorAll(".voice-wave")].filter((w) => !w.closest("[hidden]")), bars = waves.length;
    if (!bars || document.hidden) return;
    let sum = 0, n = 0;
    for (let i = 0; i < int16.length; i += 8) { const v = int16[i] / 32768; sum += v * v; n++; }
    const loud = n ? Math.min(1, Math.sqrt(Math.sqrt(sum / n)) * 1.9) : 0;
    [levels[0], levels[1], levels[2]] = [levels[1], levels[2], loud];
    [levels[3], levels[4]] = [levels[1], levels[0]];
    for (const w of waves) w.querySelectorAll("rect").forEach((b, i) => { b.style.transform = `scaleY(${(0.4 + 0.6 * levels[i]).toFixed(2)})`; });
  }

  let state = "idle"; // "idle" | "preparing" | "listening" | "finishing"
  let prefix = "";
  let queue = Promise.resolve();
  let stream = null;
  let audioCtx = null;
  let processor = null;
  let source = null;
  let pcmBuf = [];
  let pcmLen = 0;
  let permResolve = null;
  let sentence = 0; // which one `ear` is hearing: what comes late of the one before is not of this
  let turn = 0; // which opening of the microphone: one that was given up does not open it when its download ends
  let ear = null; // who talks with the agent (talk.js) gets what is heard, instead of the message box

  /** The language one speaks: the one chosen for the voice, or the one of the app. */
  const langNow = () => (localStorage.getItem("voiceLang") || window.I18N?.lang || "it").toLowerCase().split(/[-_]/)[0];

  function showBar(text, pct = -1) {
    const bar = el("voiceBar");
    if (!bar) return;
    if (!text) { bar.hidden = true; return; }
    bar.hidden = false;
    const t = el("voiceBarText"), p = el("voiceBarPct");
    if (t) t.textContent = text;
    if (p) {
      if (pct >= 0) { p.hidden = false; p.textContent = `${pct}%`; }
      else p.hidden = true;
    }
  }

  function updateBtn() {
    const btn = el("btnVoice");
    if (!btn) return;
    const active = state === "listening" && !ear;
    const busy = state === "preparing" || state === "finishing";
    btn.classList.toggle("live", active);
    btn.disabled = busy;
    btn.setAttribute("aria-pressed", active ? "true" : "false");
    const label = active ? T("Ferma dettatura") : busy ? T("Preparazione voce…") : T("Detta a voce");
    btn.setAttribute("aria-label", label);
    btn.title = label;
    btn.innerHTML = active ? WAVE_SVG : MIC_SVG;
    if (active) levels.fill(0);
  }

  function applyText(spoken) {
    const box = el("chatInput");
    if (!box) return;
    const clean = (spoken || "").trim();
    const sep = prefix && clean && !/\s$/.test(prefix) ? " " : "";
    box.value = prefix + sep + clean;
    box.dispatchEvent(new Event("input", { bubbles: true }));
  }

  function int16ToB64(int16) {
    const bytes = new Uint8Array(int16.buffer, int16.byteOffset, int16.byteLength);
    let bin = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(bin);
  }

  function resampleTo16k(float32, srcRate) {
    if (srcRate === RATE) return float32;
    const ratio = srcRate / RATE;
    const outLen = Math.max(1, Math.round(float32.length / ratio));
    const out = new Float32Array(outLen);
    for (let i = 0; i < outLen; i++) {
      const idx = i * ratio;
      const i0 = Math.floor(idx);
      const i1 = Math.min(i0 + 1, float32.length - 1);
      const frac = idx - i0;
      out[i] = float32[i0] * (1 - frac) + float32[i1] * frac;
    }
    return out;
  }

  function pushB64(b64) {
    if (state !== "listening" || !b64) return;
    const of = sentence;
    queue = queue.then(async () => {
      if (state !== "listening") return;
      try {
        const res = await invoke("asr_push", { samplesB64: b64 });
        if (ear) { if (state === "listening" && res && of === sentence) ear(res); return; }
        if (state === "listening" && res && typeof res.text === "string" && res.text) {
          applyText(res.text);
        }
      } catch (_) {}
    });
  }

  function flushDesktopPcm(force = false) {
    while (pcmLen >= CHUNK || (force && pcmLen > 0)) {
      const take = Math.min(pcmLen, CHUNK);
      const out = new Int16Array(take);
      let off = 0;
      while (off < take && pcmBuf.length) {
        const head = pcmBuf[0];
        const need = take - off;
        if (head.length <= need) {
          for (let i = 0; i < head.length; i++) {
            const v = Math.max(-1, Math.min(1, head[i]));
            out[off++] = v < 0 ? Math.round(v * 32768) : Math.round(v * 32767);
          }
          pcmBuf.shift();
        } else {
          for (let i = 0; i < need; i++) {
            const v = Math.max(-1, Math.min(1, head[i]));
            out[off++] = v < 0 ? Math.round(v * 32768) : Math.round(v * 32767);
          }
          pcmBuf[0] = head.subarray(need);
        }
      }
      pcmLen -= take;
      pushB64(int16ToB64(out));
      if (force) break;
    }
  }

  function stopMic() {
    try { window.AndroidPowerBridge?.voiceStop?.(); } catch (_) {}
    if (processor) { try { processor.disconnect(); } catch (_) {} processor = null; }
    if (source) { try { source.disconnect(); } catch (_) {} source = null; }
    if (audioCtx) { try { audioCtx.close(); } catch (_) {} audioCtx = null; }
    if (stream) { try { stream.getTracks().forEach((t) => t.stop()); } catch (_) {} stream = null; }
    pcmBuf = [];
    pcmLen = 0;
  }

  async function startAndroidMic(me) {
    const begin = () => (ear && window.AndroidPowerBridge.voiceStartTalk ? window.AndroidPowerBridge.voiceStartTalk() : window.AndroidPowerBridge.voiceStart());
    const res = begin();
    if (res === "ok") return true;
    if (res === "ask") {
      const granted = await new Promise((resolve) => {
        permResolve = resolve;
        setTimeout(() => { if (permResolve === resolve) { permResolve = null; resolve(false); } }, 30000);
      });
      if (me !== turn) return false;
      if (!granted) throw new Error(T("Permesso microfono negato."));
      const retry = begin();
      if (retry === "ok") return true;
      throw new Error(retry.replace(/^err:/, "") || T("Impossibile avviare il microfono."));
    }
    throw new Error(String(res || "").replace(/^err:/, "") || T("Impossibile avviare il microfono."));
  }

  async function startDesktopMic(me) {
    if (!navigator.mediaDevices?.getUserMedia) {
      throw new Error(T("Microfono non disponibile su questo sistema."));
    }
    const got = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
      video: false,
    });
    if (me !== turn) { got.getTracks().forEach((t) => t.stop()); return false; }
    stream = got;
    const Ctx = window.AudioContext || window.webkitAudioContext;
    audioCtx = new Ctx();
    source = audioCtx.createMediaStreamSource(stream);
    processor = audioCtx.createScriptProcessor(4096, 1, 1);
    const srcRate = audioCtx.sampleRate || RATE;
    processor.onaudioprocess = (ev) => {
      if (state !== "listening") return;
      const mono = ev.inputBuffer.getChannelData(0);
      const resampled = resampleTo16k(mono, srcRate);
      showLevel(resampled.map((v) => v * 32768));
      pcmBuf.push(resampled);
      pcmLen += resampled.length;
      if (pcmLen >= CHUNK) flushDesktopPcm(false);
    };
    source.connect(processor);
    processor.connect(audioCtx.destination);
    return true;
  }

  /** True = it is listening. */
  async function start() {
    if (state !== "idle") return false;
    const lang = langNow(), me = ++turn;
    state = "preparing";
    updateBtn();
    try {
      const st = await invoke("asr_status", { lang });
      if (me !== turn) return false;
      if (!st.ready) {
        if (!ear) showBar(T(`Scarico modello voce locale (~${st.sizeMb || 34} MB)…`), 0);
        await invoke("asr_prepare", { lang });
        if (me !== turn) return false;
      }
      await invoke("asr_start", { lang });
      if (me !== turn) { if (state === "idle") await invoke("asr_cancel"); return false; }
      const box = el("chatInput");
      prefix = box ? box.value : "";
      queue = Promise.resolve();
      state = "listening";
      if (!(await (window.AndroidPowerBridge?.voiceStart ? startAndroidMic(me) : startDesktopMic(me))) || me !== turn) return false;
      showBar(ear ? "" : T("Ti ascolto… tocca di nuovo per fermare"));
      updateBtn();
      SoundFX?.click?.();
      return true;
    } catch (e) {
      if (me !== turn) return false;
      stopMic();
      try { await invoke("asr_cancel"); } catch (_) {}
      ear = null;
      state = "idle";
      showBar("");
      updateBtn();
      notify(errText(e), "warn", 5000);
      return false;
    }
  }

  async function stop(commit = true) {
    if (state !== "listening") return;
    flushDesktopPcm(true);
    turn++;
    state = "finishing";
    stopMic();
    showBar(commit ? T("Rifinisco la trascrizione…") : "");
    updateBtn();
    try {
      await queue;
      if (commit) {
        const finalText = await invoke("asr_finish");
        if (finalText) applyText(finalText);
      } else {
        await invoke("asr_cancel");
      }
    } catch (_) {
    } finally {
      state = "idle";
      showBar("");
      updateBtn();
      el("chatInput")?.focus?.();
    }
  }

  /** Closed at once, also while it is still getting ready. */
  function abortSync() {
    ear = null;
    if (state !== "listening" && state !== "preparing") return;
    turn++;
    if (permResolve) { permResolve(false); permResolve = null; }
    state = "idle";
    prefix = "";
    stopMic();
    showBar("");
    updateBtn();
    invoke("asr_cancel").catch(() => {});
  }

  /** Listens for who talks with the agent: `fn` gets { text, ended } at every piece. True = it is listening. */
  async function listenFor(fn) {
    if (state !== "idle") return false;
    ear = fn;
    return start();
  }
  /** A new sentence: what was heard until now is over, the microphone stays open. */
  function again() {
    if (!ear || state !== "listening") return;
    sentence++;
    queue = queue.then(() => (ear ? invoke("asr_start", { lang: langNow() }) : null)).catch(() => {});
  }
  /** The sentence is over: all of it, read again from the beginning to the end, while the next one is already listened to. */
  function take() {
    sentence++;
    const t = queue.then(() => invoke("asr_finish")).catch(() => "");
    queue = t.then(() => (ear ? invoke("asr_start", { lang: langNow() }) : null)).catch(() => {});
    return t;
  }
  function toggle() {
    if (ear) { window.Talk?.close(); return; }
    if (state === "idle") start();
    else if (state === "listening") stop(true);
  }

  // Android native callbacks
  window.onVoiceChunk = (b64) => {
    pushB64(b64);
    if (state !== "listening" || !b64) return;
    try { const t = atob(b64), v = new Int16Array(t.length >> 1); for (let i = 0; i < v.length; i++) v[i] = t.charCodeAt(2 * i) | (t.charCodeAt(2 * i + 1) << 8); showLevel(v); } catch (_) {}
  };
  window.onVoicePerm = (granted) => {
    if (permResolve) { const r = permResolve; permResolve = null; r(!!granted); }
  };

  window.Voice = { lang: langNow, toggle, stop, abort: abortSync, active: () => state === "listening" && !ear, listen: listenFor, again, take, hang: abortSync };

  document.addEventListener("DOMContentLoaded", () => {
    const btn = el("btnVoice");
    if (btn) btn.addEventListener("click", toggle);
    // If the user sends the dictated message directly (Enter or Send button) or switches navigation tab,
    // close the mic synchronously in capture phase so late chunks never re-populate the cleared input box.
    el("btnSendChat")?.addEventListener("click", () => { if (state === "listening" && !ear) abortSync(); }, true);
    el("chatInput")?.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing && state === "listening" && !ear) abortSync();
    }, true);
    document.querySelector(".bottom-nav")?.addEventListener("click", (ev) => {
      if (ev.target.closest?.(".nav-btn") && !ear) abortSync();
    }, true);
    // Download progress from Rust
    if (typeof listen === "function") {
      listen("asr-progress", (ev) => {
        if (state !== "preparing" || ear) return;
        const p = ev.payload || {};
        if (p.stage === "extract") showBar(T("Preparazione modello voce…"), p.percent || 96);
        else if (p.stage === "load") showBar(T("Carico il modello voce…"), 98);
        else showBar(T("Scarico modello voce locale…"), p.percent || 0);
      });
    }
    // Pressing Escape cancels/stops recording cleanly
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape" && state === "listening" && !ear) stop(true);
    });
  });
})();
