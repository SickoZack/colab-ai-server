// Talking with the agent, in the real app: a question is said by the voice of the app, heard by its ears, answered by the pretend
// model and read aloud; then one speaks over it. Nothing is heard: the loudspeaker is a pretend one.
// VOICES=<folder with tts/ and asr/> tests/app/run.sh <program> tests/app/talk.js
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 700)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(40); } return false; };
  const Off = window.OfflineAudioContext || window.webkitOfflineAudioContext;
  const played = [];
  let off = false, mics = 0; // is the loudspeaker given back, how many times the microphone was opened
  window.AudioContext = window.webkitAudioContext = class {
    resume() { off = false; } suspend() { off = true; } decodeAudioData(b) { return new Off(1, 1, 22050).decodeAudioData(b); }
    createBufferSource() { const n = { connect() {}, start() { const p = { secs: n.buffer.duration, whole: false }; played.push(p); n.t = setTimeout(() => { p.whole = true; n.onended?.(); }, n.buffer.duration * 1000); }, stop() { clearTimeout(n.t); } }; return n; }
  };
  /** A sentence as the microphone gives it: 16 kHz, a third of a second at a time, then silence. */
  async function voice(text, quiet = 1.6) {
    const b64 = await invoke("tts_speak", { text, lang: "it" }), b = await new Off(1, 1, 22050).decodeAudioData(Uint8Array.from(atob(b64), (c) => c.charCodeAt(0)).buffer);
    const o = new Off(1, Math.ceil((b.duration + quiet) * 16000), 16000), n = o.createBufferSource(); n.buffer = b; n.connect(o.destination); n.start();
    const pcm = (await o.startRendering()).getChannelData(0), l = [];
    for (let i = 0; i < pcm.length; i += 5120) { const u = new Uint8Array(new Int16Array(pcm.slice(i, i + 5120).map((v) => Math.max(-1, Math.min(1, v)) * 32767)).buffer); let s = ""; u.forEach((x) => (s += String.fromCharCode(x))); l.push(btoa(s)); }
    return l;
  }
  const say = async (l, pace = 320) => { for (const c of l) { window.onVoiceChunk(c); await wait(pace); } };
  try {
    I18N.setLang("it"); switchToTab("chat"); setPerm("auto"); startNewChat(); await till(() => snap?.activeUrl && !$("btnSendChat").disabled);
    const b = $("btnSendChat");
    ok("with nothing written the button is for talking", b.dataset.mode === "talk" && b.getAttribute("aria-label") === "Parla con l'agente", [b.dataset.mode, b.getAttribute("aria-label")]);
    $("chatInput").value = "x"; $("chatInput").dispatchEvent(new Event("input")); ok("with something written it sends", b.dataset.mode === "send", b.dataset.mode);
    $("chatInput").value = ""; $("chatInput").dispatchEvent(new Event("input"));
    const st = await invoke("tts_status", { lang: "it" }); ok("the voice is there", st.ready && st.engine === "piper", st);
    const question = await voice("Dimmi come stai oggi."), over = await voice("No, aspetta un momento, voglio un'altra cosa."), echo = await voice("la casa bianca sul mare");
    window.AndroidPowerBridge = { ...(window.AndroidPowerBridge || {}), voiceStart: () => (mics++, "ok"), voiceStartTalk: () => (mics++, "ok"), voiceStop() {} }; // the microphone is this file
    b.click(); ok("it listens", await till(() => Talk.state() === "listen"), [Talk.state(), document.querySelector(".confirm-msg")?.textContent]);
    ok("the bar says so", !$("talkBar").hidden && /Ti ascolto/.test($("talkText").textContent) && $("voiceBar").hidden, $("talkText").textContent);
    ok("the button of the dictation is not lit", !$("btnVoice").classList.contains("live"));
    await say(question);
    ok("what was said is sent, without touching anything", await till(() => chatHistory.some((m) => m.role === "user" && /come stai/i.test(m.content)), 9000), [chatHistory, $("talkText").textContent]);
    ok("the answer is read", await till(() => played.length > 0, 15000), [Talk.state(), chatHistory.at(-1)?.content]);
    ok("then it listens again", await till(() => Talk.state() === "listen", 40000), Talk.state());

    // over its voice: its own words that come back are not an order, ours are
    Talk.close(); startNewChat(); played.length = 0; b.click(); await till(() => Talk.state() === "listen");
    const long = "La casa bianca sul mare ha una porta rossa e due finestre grandi. ".repeat(6);
    $("chatInput").value = "rich " + JSON.stringify(long); await sendChat();
    ok("a long answer is read while it is written", await till(() => Talk.state() === "speak" && played.length > 0, 15000), Talk.state());
    await say(echo); ok("its own voice does not stop it", Talk.state() === "speak", [Talk.state(), $("talkText").textContent]);
    const n = chatHistory.filter((m) => m.role === "user").length, t0 = Date.now();
    const talking = say(over); ok("who speaks over it stops it", await till(() => Talk.state() !== "speak", 6000), [Talk.state(), $("talkText").textContent]);
    const after = Date.now() - t0, began = played.length; await wait(700); ok("and nothing more is said", played.length === began && !Talk.test.queue.length, played.length - began); await talking;
    ok("and what they say arrives", await till(() => chatHistory.filter((m) => m.role === "user").length > n || steerQueue.length || JSON.stringify(chatHistory).includes("altra cosa"), 9000), chatHistory.map((m) => m.content.slice(0, 80)));
    out.push(`ok (stopped after ${after} ms of speech)`);
    Talk.close(); ok("closed, nothing is left", $("talkBar").hidden && Talk.state() === "off" && off && !Voice.active() && await invoke("asr_finish") === "", Talk.state());

    // given up while the ears are getting ready: the microphone does not open by itself afterwards
    const ready = () => Promise.race([wait(4000), new Promise((r) => { const o = new MutationObserver(() => { if ($("btnVoice").disabled) { o.disconnect(); r(true); } }); o.observe($("btnVoice"), { attributes: true }); })]); // it can last a few thousandths of a second
    startNewChat(); mics = 0; b.click(); const early = await ready(); Talk.close(); await wait(1500);
    ok("closed while it gets ready, the microphone stays closed", early && !mics && !$("btnVoice").disabled && Talk.state() === "off", [early, mics, Talk.state()]);
    b.click(); await ready(); Talk.close(); b.click();
    ok("closed and opened again at once, it listens once", await till(() => Talk.state() === "listen", 9000) && mics === 1, [mics, Talk.state()]); await wait(800);
    ok("and goes on listening", Talk.state() === "listen" && mics === 1 && !$("talkBar").hidden, [mics, Talk.state()]);
    startNewChat(); ok("a new chat from one still empty closes it", Talk.state() === "off" && $("talkBar").hidden, Talk.state());
    mics = 0; b.click(); await ready(); startNewChat(); await wait(1200); ok("also while it gets ready", Talk.state() === "off" && !mics && $("talkBar").hidden, [mics, Talk.state()]);
    $("btnVoice").click(); document.querySelector('.bottom-nav .nav-btn:not(.active)').click(); await wait(1200);
    ok("the dictation too, if one goes to another page", !mics && !Voice.active() && $("voiceBar").hidden, mics);
    switchToTab("chat"); $("btnVoice").click(); ok("and then it works", await till(() => Voice.active(), 6000) && mics === 1, mics); Voice.abort();
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
