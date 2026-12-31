// Local on-device voice dictation powered by Telegram's TinyASR (Apache-2.0).
// Works completely offline after the one-time ~34 MB language pack download, in both Chat and Bot.
(() => {
  const T = (s) => (window.I18N ? I18N.t(s) : s);
  const el = (id) => document.getElementById(id);
  const RATE = 16000;
  const CHUNK = 5120; // 320 ms at 16 kHz

  const MIC_SVG = `<svg class="ic" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 10a7 7 0 0 0 14 0"/><path d="M12 17v5M8 22h8"/></svg>`;
  const STOP_SVG = `<svg class="ic" width="18" height="18" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="6" y="6" width="12" height="12" rx="3"/></svg>`;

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

  const langNow = () => (window.I18N?.lang || "it").toLowerCase();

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
    const active = state === "listening";
    const busy = state === "preparing" || state === "finishing";
    btn.classList.toggle("live", active);
    btn.disabled = busy;
    btn.setAttribute("aria-pressed", active ? "true" : "false");
    const label = active ? T("Ferma dettatura") : busy ? T("Preparazione voce…") : T("Detta a voce");
    btn.setAttribute("aria-label", label);
    btn.title = label;
    btn.innerHTML = active ? STOP_SVG : MIC_SVG;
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
    queue = queue.then(async () => {
      if (state !== "listening") return;
      try {
        const res = await invoke("asr_push", { samplesB64: b64 });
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

  async function startAndroidMic() {
    const res = window.AndroidPowerBridge.voiceStart();
    if (res === "ok") return true;
    if (res === "ask") {
      const granted = await new Promise((resolve) => {
        permResolve = resolve;
        setTimeout(() => { if (permResolve) { permResolve(false); permResolve = null; } }, 30000);
      });
      if (!granted) throw new Error(T("Permesso microfono negato."));
      const retry = window.AndroidPowerBridge.voiceStart();
      if (retry === "ok") return true;
      throw new Error(retry.replace(/^err:/, "") || T("Impossibile avviare il microfono."));
    }
    throw new Error(String(res || "").replace(/^err:/, "") || T("Impossibile avviare il microfono."));
  }

  async function startDesktopMic() {
    if (!navigator.mediaDevices?.getUserMedia) {
      throw new Error(T("Microfono non disponibile su questo sistema."));
    }
    stream = await navigator.mediaDevices.getUserMedia({
      audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true },
      video: false,
    });
    const Ctx = window.AudioContext || window.webkitAudioContext;
    audioCtx = new Ctx();
    source = audioCtx.createMediaStreamSource(stream);
    processor = audioCtx.createScriptProcessor(4096, 1, 1);
    const srcRate = audioCtx.sampleRate || RATE;
    processor.onaudioprocess = (ev) => {
      if (state !== "listening") return;
      const mono = ev.inputBuffer.getChannelData(0);
      const resampled = resampleTo16k(mono, srcRate);
      pcmBuf.push(resampled);
      pcmLen += resampled.length;
      if (pcmLen >= CHUNK) flushDesktopPcm(false);
    };
    source.connect(processor);
    processor.connect(audioCtx.destination);
  }

  async function start() {
    if (state !== "idle") return;
    const lang = langNow();
    state = "preparing";
    updateBtn();
    try {
      const st = await invoke("asr_status", { lang });
      if (!st.ready) {
        showBar(T(`Scarico modello voce locale (~${st.sizeMb || 34} MB)…`), 0);
        await invoke("asr_prepare", { lang });
      }
      await invoke("asr_start", { lang });
      const box = el("chatInput");
      prefix = box ? box.value : "";
      queue = Promise.resolve();
      state = "listening";
      if (window.AndroidPowerBridge?.voiceStart) await startAndroidMic();
      else await startDesktopMic();
      if (state !== "listening") {
        stopMic();
        try { await invoke("asr_cancel"); } catch (_) {}
        return;
      }
      showBar(T("Ti ascolto… tocca di nuovo per fermare"));
      updateBtn();
      SoundFX?.click?.();
    } catch (e) {
      stopMic();
      try { await invoke("asr_cancel"); } catch (_) {}
      state = "idle";
      showBar("");
      updateBtn();
      notify(errText(e), "warn", 5000);
    }
  }

  async function stop(commit = true) {
    if (state !== "listening") return;
    flushDesktopPcm(true);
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

  function abortSync() {
    if (state !== "listening") return;
    state = "idle";
    prefix = "";
    stopMic();
    showBar("");
    updateBtn();
    invoke("asr_cancel").catch(() => {});
  }

  function toggle() {
    if (state === "idle") start();
    else if (state === "listening") stop(true);
  }

  // Android native callbacks
  window.onVoiceChunk = (b64) => pushB64(b64);
  window.onVoicePerm = (granted) => {
    if (permResolve) { const r = permResolve; permResolve = null; r(!!granted); }
  };

  window.Voice = { toggle, stop, abort: abortSync, active: () => state === "listening" };

  document.addEventListener("DOMContentLoaded", () => {
    const btn = el("btnVoice");
    if (btn) btn.addEventListener("click", toggle);
    // If the user sends the dictated message directly (Enter or Send button) or switches navigation tab,
    // close the mic synchronously in capture phase so late chunks never re-populate the cleared input box.
    el("btnSendChat")?.addEventListener("click", () => { if (state === "listening") abortSync(); }, true);
    el("chatInput")?.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing && state === "listening") abortSync();
    }, true);
    document.querySelector(".bottom-nav")?.addEventListener("click", (ev) => {
      if (ev.target.closest?.(".nav-btn") && state === "listening") abortSync();
    }, true);
    // Download progress from Rust
    if (typeof listen === "function") {
      listen("asr-progress", (ev) => {
        if (state !== "preparing") return;
        const p = ev.payload || {};
        if (p.stage === "extract") showBar(T("Preparazione modello voce…"), p.percent || 96);
        else if (p.stage === "load") showBar(T("Carico il modello voce…"), 98);
        else showBar(T("Scarico modello voce locale…"), p.percent || 0);
      });
    }
    // Pressing Escape cancels/stops recording cleanly
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape" && state === "listening") stop(true);
    });
  });
})();
