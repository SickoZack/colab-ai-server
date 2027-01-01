// The bot (src-tauri/src/bot.rs): an agent one writes to like to a person, the same on all the devices of the user. Its page
// is its chat; next to it what it has to do and when, and behind the gear where it lives, who thinks and its habits. The chat is
// kept by the app and not by the page: here it is shown, in the panel of the other chats.
window.Bot = (() => {
  const CHAT = "bot-main", WAIT = "bot-wait";
  const el = (id) => document.getElementById(id);
  const phone = () => !!window.AndroidPowerBridge;
  const T = (s) => (window.I18N ? I18N.t(s) : s);
  const svg = (d, n = 20) => `<svg class="ic" width="${n}" height="${n}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  const BELL = '<path d="M18 8a6 6 0 0 0-12 0c0 7-3 8-3 8h18s-3-1-3-8M10.3 20a2 2 0 0 0 3.4 0"/>', BOLT = '<path d="M13 3L5 14h6l-1 7 8-11h-6z"/>', EYE = '<path d="M2 12s3.6-6.5 10-6.5S22 12 22 12s-3.6 6.5-10 6.5S2 12 2 12z"/><circle cx="12" cy="12" r="2.8"/>', PLUS = '<path d="M12 5v14M5 12h14"/>';
  const OFF = '<path d="M12 3v9M6.3 7.3a8 8 0 1 0 11.4 0"/>', MOON = '<path d="M20 14.5A8 8 0 1 1 9.5 4a6.5 6.5 0 0 0 10.5 10.5z"/>', CHIP = '<rect x="6" y="6" width="12" height="12" rx="2.5"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>', FOLDER = '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>', GLOBE = '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3.5 3 14.5 0 18M12 3c-3 3.5-3 14.5 0 18"/>';
  const TALK = '<path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/>', LIST = '<path d="M9 6h11M9 12h11M9 18h11M4.5 6h.01M4.5 12h.01M4.5 18h.01"/>', GEAR = '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/>';
  const PHONE = '<rect x="7" y="2.5" width="10" height="19" rx="2.5"/><path d="M11 18.5h2"/>', PC = '<rect x="3" y="4" width="18" height="12" rx="2.5"/><path d="M8 20h8M12 16v4"/>', RACK = '<rect x="3.5" y="4" width="17" height="7" rx="2"/><rect x="3.5" y="13" width="17" height="7" rx="2"/><path d="M7.5 7.5h.01M7.5 16.5h.01"/>', SPARK = '<path d="M12 3c.6 4.8 3.2 7.4 8 8-4.8.6-7.4 3.2-8 8-.6-4.8-3.2-7.4-8-8 4.8-.6 7.4-3.2 8-8z"/>', BRAIN = '<path d="M12 5a3 3 0 0 0-5.8 1A3.4 3.4 0 0 0 4 12a3.4 3.4 0 0 0 2.6 5A3 3 0 0 0 12 18zM12 5a3 3 0 0 1 5.8 1A3.4 3.4 0 0 1 20 12a3.4 3.4 0 0 1-2.6 5A3 3 0 0 1 12 18z"/>', BIN = '<path d="M4 7h16M9 7V4h6v3M6.5 7l1 13h9l1-13"/>';
  /** What bot/hands.rs says: { device, home, here, homeOn, places: [{ id, os, name, server, seen, me }], settings, tasks: [{ …, next, last,
   *  said, failed }], doing, doingOs, backup, grants, asks, folder, knows, unread } */
  let data = null;
  let loading = null;
  let doings = 0; // what it is doing comes with an event: what was read before it says nothing about that
  let view = "chat"; // "chat" | "tasks" | "set"

  // ---------------------------------------------------------------- what the app says
  const cards = () => JSON.stringify((data?.tasks || []).map((t) => [t.id, t.title, t.on, t.next, t.failed]));
  /** What its chat looks like with these messages: the same mark, the same page (chat-live.js). */
  const mark = (l) => `${cards()}|${!!saved.waiting}|${data?.doing || ""}|${l.map((m) => [m.id, m.failed ? 0 : (m.content || "").length, !!m.failed, !!m.halted, (m.toolSteps || []).length].join("·")).join("|")}`;
  async function load() {
    if (loading) { loading.again = true; return loading.done; } // what has changed meanwhile is read after
    const me = (loading = {});
    me.done = (async () => {
      const had = cards(), told = doings;
      try {
        const s = await invoke("bot_state");
        if (s?.settings) {
          if (told !== doings && data) [s.doing, s.doingOs] = [data.doing, data.doingOs];
          data = s;
          render();
          alarm();
          if (here() && cards() !== had) renderChat(true);
        }
      } catch (_) {}
      loading = null;
      if (me.again) await load();
    })();
    return me.done;
  }
  /** The alarm of the phone follows the tasks, and Android notification permission is requested if the bot is already on (e.g. synced from PC). */
  let askedNotices = false;
  const alarm = () => {
    window.AndroidPowerBridge?.botAlarm?.(String(Math.round(data?.next || 0)), !!data?.settings.on, !data?.here);
    if (data?.settings.on && !askedNotices) {
      askedNotices = true;
      window.AndroidPowerBridge?.askNotices?.();
    }
  };
  async function save(change) {
    try { data = await invoke("bot_set", { settings: { ...data.settings, ...change } }); } catch (e) { notify(errText(e)); }
    render(); alarm();
    if (typeof scheduleSync === "function") scheduleSync(1500);
  }
  /** The first time: it thinks with the model of the chat, else with the one that is there. */
  async function anyBrain() {
    if (!data) await load();
    if (!data?.settings) return false;
    if (data.settings.brain) return true;
    const at = window.apiTarget && !window.apiTarget.isImage ? Providers.target() : "";
    await save({ brain: at || (chatSnap()?.isRunning || !Providers.count() ? "gpu" : "") });
    return !!data?.settings?.brain;
  }
  async function turn(on) {
    if (on) { await anyBrain(); window.AndroidPowerBridge?.askNotices?.(); }
    await save({ on });
    if (on && !data.settings.brain) chooseBrain();
  }

  // ---------------------------------------------------------------- words
  const locale = () => I18N.locale;
  const hour = (d) => d.toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" });
  const dayName = (n, how = "short") => new Date(2024, 0, n).toLocaleDateString(locale(), { weekday: how }); // the 1st of January 2024 was a Monday
  // "today at 8", "every day at 8"
  const AT = { it: " alle ", en: " at ", es: " a las ", ru: " в ", zh: " ", ja: " " };
  const at = (day, h) => `${day}${AT[window.I18N?.lang] ?? AT.it}${h}`;
  function moment(ms) {
    const d = new Date(ms), day = (x) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime(), far = Math.round((day(d) - day(new Date())) / 864e5);
    const day_ = far === 0 ? T("oggi") : far === 1 ? T("domani") : far === -1 ? T("ieri") : d.toLocaleDateString(locale(), { weekday: Math.abs(far) < 7 ? "long" : undefined, day: "numeric", month: "short" });
    return at(day_, hour(d));
  }
  function whenText(w) {
    if (w.at) return moment(w.at);
    if (w.every) return w.every % 60 ? T(`ogni ${w.every} minuti`) : w.every === 60 ? T("ogni ora") : T(`ogni ${w.every / 60} ore`);
    const days = w.days || [];
    if (!days.length || days.length === 7) return at(T("ogni giorno"), w.time);
    if (days.join() === "1,2,3,4,5") return at(T("dal lunedì al venerdì"), w.time);
    return at(days.map((d) => dayName(d)).join(", "), w.time);
  }
  /** A device of the user, in words: "sul telefono", "il PC"… */
  const kindOf = (p) => (p?.os === "android" ? "phone" : p?.server ? "server" : "pc");
  const ON = { phone: "Sul telefono", pc: "Sul PC", server: "Sul server" }, THE = { phone: "il telefono", pc: "il PC", server: "il server" }, TO = { phone: "al telefono", pc: "al PC", server: "al server" };
  const homePlace = () => data.places.find((p) => p.id === data.home) || { os: data.doingOs || "linux" };
  /** The model behind a choice, in words. */
  const brainOf = (t) => Team.known(t);

  // ---------------------------------------------------------------- the top: who it is, where it is, the two pages
  /** [state, words] under its name. */
  function status() {
    const s = data.settings, home = kindOf(homePlace());
    if (data.doing) {
      if (data.doingOs) return ["busy", T(`${data.doing === "→" ? "Lo passo" : "Ci pensa"} ${(data.doing === "→" ? TO : THE)[home]}…`)];
      return ["busy", data.doing === "…" ? T("Sta scrivendo…") : `${T("Al lavoro:")} ${T(data.doing)}`];
    }
    if (!s.on) return ["off", T("Spento: scrivigli e si accende")];
    if (!data.here && !data.homeOn) return ["away", T({ phone: "Il telefono è spento: rispondo da qui", pc: "Il PC è spento: rispondo da qui", server: "Il server è spento: rispondo da qui" }[home])];
    const b = s.brain ? brainOf(s.brain) : null;
    return ["", [T(data.here && !phone() ? "Su questo PC" : ON[data.here ? "phone" : home]), b?.name || T("manca il modello")].join(" · ")];
  }
  function top() {
    const [state, words_] = status(), on = data.settings.on;
    const tab = (v, icon, name) => `<button type="button" role="tab" data-view="${v}" class="${view === v ? "selected" : ""}" aria-selected="${view === v}" aria-label="${name}" title="${name}">${svg(icon, 18)}<span>${name}</span></button>`;
    return `<div class="bot-top${on ? " on" : ""}${state === "busy" ? " busy" : ""}"><span class="bot-face" aria-hidden="true"><i></i><i></i></span><span class="bot-who"><b><span data-no-i18n>Prometio</span><i class="bot-beta">Beta</i></b><small class="${state}" data-no-i18n>${escapeHtml(words_)}</small></span>
      <span class="set-seg bot-views" role="tablist" aria-label="Bot">${tab("chat", TALK, "Chat")}${tab("tasks", LIST, "Compiti")}</span><button type="button" class="icon-btn${view === "set" ? " selected" : ""}" data-view="set" aria-pressed="${view === "set"}" aria-label="Impostazioni del bot" title="Impostazioni del bot">${svg(GEAR)}</button></div>${stopped()}`;
  }
  /** On a phone the system can keep the bot from working: said at once, with the way to change it. */
  function stopped() {
    const why = data.settings.on ? window.AndroidPowerBridge?.botStopped?.() : "";
    if (!why) return "";
    const [name, sub] = why === "battery" ? ["Android può bloccare le notifiche", "Con l'app chiusa Android può fermare il bot: metti la batteria di Prometio su «Senza restrizioni»"] : ["Le notifiche sono spente", "Il bot non ha modo di avvisarti: accendile"];
    return `<div class="set-box bot-stopped"><button type="button" class="set-row" data-act="fix" data-why="${why}"><span class="bot-kind">${svg(BELL)}</span><span class="set-row-main"><b>${name}</b><small>${sub}</small></span><span class="set-row-val">Apri</span></button></div>`;
  }
  /** From one of its pages to another. */
  function go(v) {
    if (v === view) return;
    view = v;
    render();
    switchToTab("bot");
    if (v !== "chat") el("botBody").parentElement.scrollTop = 0;
  }

  // ---------------------------------------------------------------- what it has to do
  const IDEAS = [
    { t: "Notizie del mattino", s: "ogni giorno alle 8", icon: BOLT, task: { title: "Notizie del mattino", what: "Cerca le notizie più importanti di oggi: tre dall'Italia, tre dal mondo, due di tecnologia. Una riga per notizia.", when: { time: "08:00" } } },
    { t: "Promemoria", s: "all'ora che dici tu", icon: BELL, task: { remind: true, title: "", what: "", when: {} } },
    { t: "Tieni d'occhio", s: "un prezzo, una pagina, un'uscita", icon: EYE, task: { title: "", what: "", news: true, when: { every: 180 } } },
    { t: "Riassunto della settimana", s: "la domenica sera", icon: BOLT, task: { title: "Riassunto della settimana", what: "Cerca le novità più importanti della settimana su: ", when: { time: "19:00", days: [7] } } },
  ];
  function row(t) {
    const state = t.failed ? "Non riuscito" : t.trouble ? "Riprova da solo" : "", when = t.on ? whenText(t.when) : T(t.when.at ? "Fatto" : "In pausa");
    const next = t.on && t.next && !t.when.at ? ` · ${T("prossimo")} ${moment(t.next)}` : "";
    return `<div class="set-row bot-task${t.on ? "" : " off"}"><button type="button" class="bot-open" data-task="${escapeHtml(t.id)}"><span class="bot-kind">${svg(t.remind ? BELL : t.news ? EYE : BOLT)}</span><span class="set-row-main"><b data-no-i18n>${escapeHtml(t.title)}</b><small data-no-i18n>${escapeHtml(when + next)}</small>${state || t.said ? `<small class="bot-last${state ? " bad" : ""}" data-no-i18n>${escapeHtml(state ? `${T(state)}${t.trouble ? `: ${T(t.trouble)}` : ""}` : t.said)}</small>` : ""}</span></button><label class="bot-switch"><input type="checkbox" role="switch" data-on="${escapeHtml(t.id)}"${t.on ? " checked" : ""} aria-label="${escapeHtml(t.title)}"><span class="hub-switch" aria-hidden="true"></span></label></div>`;
  }
  function list() {
    const l = data.tasks.slice().sort((a, b) => (b.on - a.on) || (a.next || 9e15) - (b.next || 9e15) || (b.last || 0) - (a.last || 0));
    const add = `<button type="button" class="bot-new" data-act="new">${svg(PLUS, 16)}<span>Nuovo</span></button>`;
    const some = l.length ? `<div class="set-box">${l.map(row).join("")}</div>` : `<p class="bot-hint bot-none">Puoi anche chiederglielo in chat: «ogni mattina alle 8 dimmi le notizie».</p>`;
    const ideas = l.length < 3 ? `<h2 class="set-cap">Qualche idea</h2><div class="bot-ideas">${IDEAS.slice(0, l.length ? 2 : 4).map((x, i) => `<button type="button" data-idea="${i}">${svg(x.icon)}<b>${x.t}</b><small>${x.s}</small></button>`).join("")}</div>` : "";
    return `<div class="bot-cap"><h2 class="set-cap">Cosa deve fare</h2>${add}</div>${some}${ideas}`;
  }

  // ---------------------------------------------------------------- behind the gear
  const flip = (id, icon, on, name, sub) => `<label class="set-row"><span class="bot-kind">${svg(icon)}</span><span class="set-row-main"><b>${name}</b><small>${sub}</small></span><input type="checkbox" role="switch" id="${id}"${on ? " checked" : ""}><span class="hub-switch" aria-hidden="true"></span></label>`;
  const press = (act, icon, name, sub, val = "") => `<button type="button" class="set-row" data-act="${act}"><span class="bot-kind">${svg(icon)}</span><span class="set-row-main"><b>${name}</b><small>${sub}</small></span>${val ? `<span class="set-row-val">${val}</span>` : ""}</button>`;
  function brains() {
    const s = data.settings, api = s.brain && s.brain !== "gpu" ? s.brain : data.lastApi || "", a = api ? brainOf(api) : null, g = brainOf("gpu");
    const tile = (id, on, title, name, sub) => `<button type="button" class="bot-brain${on ? " selected" : ""}" data-act="${id}" aria-pressed="${on}"><small>${title}</small><b${name ? " data-no-i18n" : ""}>${escapeHtml(name || "Scegli un modello")}</b><span>${escapeHtml(sub)}</span></button>`;
    const b = data.backup ? brainOf(data.backup) : null;
    return `<h2 class="set-cap">Con cosa ragiona</h2><div class="bot-brains" role="group" aria-label="Con cosa ragiona">${tile("api", !!s.brain && s.brain !== "gpu", "Modello API", a?.name, a ? `${a.where}${a.free ? " · gratis" : ""}` : "sempre pronto, a consumo")}${tile("gpu", s.brain === "gpu", "Server Colab", g.on ? g.name : "", g.on ? g.where : "ora è spento")}</div>
      <div class="set-box"><button type="button" class="set-row" data-act="backup"><span class="set-row-main"><b>Modello di riserva</b><small>${b ? `Se finiscono i crediti o non risponde: ${escapeHtml(b.name)}, ${escapeHtml(b.where)}` : "Se finiscono i crediti o non risponde, continua lui"}</small></span><span class="set-row-val">${b ? "Cambia" : "Scegli"}</span></button></div>`;
  }
  /** Where it lives: one of the devices of the user. */
  function homes() {
    const l = data.places.slice().sort((a, b) => b.me - a.me || b.seen - a.seen);
    const name = (p) => (p.me ? T(phone() ? "Questo telefono" : "Questo PC") : `${T({ phone: "Telefono", pc: "PC", server: "Server" }[kindOf(p)])}${p.name ? ` ${p.name}` : ""}`);
    const sub = (p) => p.id === data.home && !p.me && !data.homeOn ? "Adesso è spento: ci pensa il telefono" : { phone: "Lavora agli orari giusti, anche con l'app chiusa", pc: "Lavora finché il PC è acceso", server: "Sempre acceso, senza finestra" }[kindOf(p)];
    const one = (p) => `<button type="button" class="set-row bot-place" role="radio" aria-checked="${p.id === data.home}" data-home="${escapeHtml(p.id)}"><span class="bot-kind">${svg({ phone: PHONE, pc: PC, server: RACK }[kindOf(p)])}</span><span class="set-row-main"><b data-no-i18n>${escapeHtml(name(p))}</b><small>${sub(p)}</small></span><i class="bot-radio" aria-hidden="true"></i></button>`;
    return `<h2 class="set-cap">Dove vive</h2><div class="set-box" role="radiogroup" aria-label="Dove vive">${l.map(one).join("")}${press("server", PLUS, "Usa un tuo server", "Un computer sempre acceso, anche senza schermo")}</div><p class="bot-hint">Lì fa i suoi lavori e risponde a quello che scrivi da tutti i dispositivi. I promemoria suonano ovunque.</p>`;
  }
  function ways() {
    const s = data.settings, h = (n) => `${String(n).padStart(2, "0")}:00`, pick = (id, v) => `<select id="${id}" aria-label="${id === "botFrom" ? "Dalle" : "Alle"}">${Array.from({ length: 24 }, (_, i) => `<option value="${i}"${i === v ? " selected" : ""}>${h(i)}</option>`).join("")}</select>`;
    const wake = `<div class="set-row bot-wake"><span class="bot-kind">${svg(SPARK)}</span><span class="set-row-main"><b>Si fa vivo da solo</b><small>${["Scrive solo quando gli scrivi tu, o per i compiti", "Quattro volte al giorno guarda se c'è qualcosa di utile da dirti", "Ogni ora guarda se c'è qualcosa di utile da dirti"][s.wake]}</small></span><span class="set-seg" role="radiogroup" aria-label="Si fa vivo da solo">${["Mai", "A volte", "Spesso"].map((n, i) => `<button type="button" role="radio" data-wake="${i}" class="${i === s.wake ? "selected" : ""}" aria-checked="${i === s.wake}">${n}</button>`).join("")}</span></div>${s.wake ? `<div class="set-row bot-list"><textarea id="botList" rows="2" maxlength="2000" aria-label="Cosa guardare ogni volta" placeholder="Cosa guardare ogni volta (facoltativo): il meteo per sabato, l'uscita di un disco…">${escapeHtml(s.list || "")}</textarea></div>` : ""}`;
    const l = [flip("botOn", OFF, s.on, "Bot acceso", s.on ? "Risponde, ricorda e lavora da solo" : "Spento: non fa niente da solo"), wake,
      flip("botQuiet", MOON, s.quiet, "Silenzio di notte", "I promemoria suonano sempre, il resto arriva senza rumore"),
      s.quiet ? `<div class="set-row bot-hours"><span>Dalle</span>${pick("botFrom", s.from)}<span>alle</span>${pick("botTo", s.to)}</div>` : ""];
    // what is of this device only
    if (phone()) l.push(flip("botComputer", CHIP, s.computer, "Programmi dal telefono", s.computer ? "Per grafici, PDF e video: li fa su un piccolo computer di Colab, che si spegne da solo" : "Per grafici, PDF e video, su un piccolo computer di Colab senza GPU"));
    else if (data.here) l.push(flip("botStay", PC, data.stays, "Resta attivo a finestra chiusa", data.stays ? "Chiudi la finestra e lui continua. La riapri dall'icona vicino all'orologio" : "Adesso chiudere la finestra ferma anche il bot"),
      flip("botStarts", BOLT, data.starts, "Parte con il computer", "Si avvia da solo quando accendi il PC, senza aprire la finestra"));
    const own = [press("knows", BRAIN, "Cosa sa di te", data.knows ? (data.knows === 1 ? "1 ricordo" : `${data.knows} ricordi`) : "Ancora niente: impara parlando con te", "Apri"),
      `<button type="button" class="set-row" data-act="home"><span class="bot-kind">${svg(FOLDER)}</span><span class="set-row-main"><b>La sua cartella</b><small data-no-i18n>${escapeHtml(phone() ? "Bot" : data.folder)}</small></span>${phone() ? "" : '<span class="set-row-val">Apri</span>'}</button>`,
      press("clear", BIN, "Ricomincia da capo", "Vuota la chat su tutti i dispositivi. I ricordi e i compiti restano")];
    if (!phone() && data.here && data.stays && s.on) own.push(press("quit", OFF, "Esci del tutto", "Chiude Prometio, bot compreso, fino alla prossima apertura"));
    // "read:/home/x/Foto" = a folder, else a site
    const may = data.grants.map((g) => { const f = g.startsWith("read:"), name = f ? g.slice(5) : g; return `<div class="set-row"><span class="bot-kind">${svg(f ? FOLDER : GLOBE)}</span><span class="set-row-main"><b data-no-i18n>${escapeHtml(f ? name.split(/[\\/]/).pop() || name : name)}</b><small>${f ? "Può leggere questa cartella" : "Può collegarsi a questo sito"}</small></span><button type="button" class="btn-mini" data-forget="${escapeHtml(g)}">Togli</button></div>`; }).join("");
    const beta = `<p class="bot-hint bot-foot">Il bot è in versione beta: può sbagliare o saltare un orario. Per le cose importanti tieni anche un'altra sveglia.</p>`;
    return `<h2 class="set-cap">Come lavora</h2><div class="set-box">${l.join("")}</div>${data.asks ? `<p class="bot-hint">Con il permesso «Chiedi» ti domanda un sì prima di cambiare ogni file.</p>` : ""}<h2 class="set-cap">Le sue cose</h2><div class="set-box">${own.join("")}</div>${may ? `<h2 class="set-cap">Cosa può fare senza chiedere</h2><div class="set-box">${may}</div>` : ""}${beta}`;
  }
  function render() {
    if (!data) return;
    for (const id of ["botTopChat", "botTopPage"]) {
      const box = el(id);
      if (box && paint(box, top()) && box.dataset.wired !== "1") { box.dataset.wired = "1"; box.addEventListener("click", onClick); }
    }
    const box = el("botBody");
    if (box && view !== "chat" && paint(box, view === "set" ? homes() + brains() + ways() : list()) && box.dataset.wired !== "1") {
      box.dataset.wired = "1";
      box.addEventListener("click", onClick);
      box.addEventListener("change", onChange);
    }
    waiting();
    dot();
  }
  function onClick(e) {
    const b = e.target.closest("button");
    if (!b) return;
    SoundFX.click();
    if (b.dataset.view) return go(b.dataset.view === "set" && view === "set" ? "chat" : b.dataset.view);
    if (b.dataset.task) return edit(data.tasks.find((t) => t.id === b.dataset.task));
    if (b.dataset.home) return move(b.dataset.home);
    if (b.dataset.wake) return save({ wake: +b.dataset.wake });
    if (b.dataset.forget) { invoke("bot_forget", { what: b.dataset.forget }).then((d) => { data = d; render(); }).catch((e) => notify(errText(e))); return; }
    if (b.dataset.idea) return edit({ on: true, days: [], ...IDEAS[b.dataset.idea].task }, true);
    const act = b.dataset.act;
    if (act === "new") edit({ on: true, remind: false, title: "", what: "", when: {} });
    else if (act === "gpu") { if (data.settings.brain !== "gpu") save({ brain: "gpu" }); else if (!brainOf("gpu").on) switchToTab("server"); }
    else if (act === "api") { if (data.lastApi && data.settings.brain === "gpu") save({ brain: data.lastApi }); else chooseBrain(b); }
    else if (act === "backup") Providers.chooseBackup(b);
    else if (act === "fix") window.AndroidPowerBridge?.openAppSettings?.(b.dataset.why);
    else if (act === "home") openHome();
    else if (act === "knows") Settings.open("chat");
    else if (act === "server") howServer();
    else if (act === "clear") askConfirm(T("Vuoto la chat del bot su tutti i dispositivi? I ricordi e i compiti restano."), T("Vuota")).then((y) => { if (y) invoke("bot_unsay", { ids: null }).then(() => go("chat")); });
    else if (act === "quit") askConfirm(T("Chiudo Prometio del tutto? Il bot si ferma fino a quando lo riapri."), T("Esci del tutto")).then((y) => { if (y) invoke("bot_quit"); });
  }
  const openHome = () => { if (phone()) notify("I file che fa li trovi nelle sue risposte, e lui li ritrova da una volta all'altra.", "ok", 4500); else openLocalPath(data.folder).catch((e) => notify(errText(e), "warn")); };
  const chooseBrain = (anchor = el("botBody").querySelector('[data-act="api"]') || el("chatInput")) => Picker.open({ anchor, cur: data.settings.brain || null, done: (v) => save({ brain: v || "gpu" }) });
  async function move(id) {
    if (id === data.home) return;
    const p = data.places.find((x) => x.id === id);
    await save({ home: id, on: true });
    notify(p.me ? "Il bot adesso vive qui." : kindOf(p) === "phone" ? "Il bot adesso vive sul telefono." : "Fatto. Lì Prometio deve essere aperto: poi può restare a finestra chiusa.", "ok", 5000);
    if (typeof lookSoon === "function") lookSoon(1500);
  }
  /** A computer without a screen: the same program, in a terminal. */
  function howServer() {
    const line = (c) => `<div class="bot-cmd"><code data-no-i18n>${escapeHtml(c)}</code><button type="button" class="btn-mini" data-copy="${escapeHtml(c)}">Copia</button></div>`;
    if (!el("botServer")) {
      document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="botServer" hidden><div class="card hub-sheet-card bot-sheet" role="dialog" aria-modal="true" aria-labelledby="botServerTitle"><div class="hub-sheet-head"><div class="hub-sheet-name" id="botServerTitle">Il bot su un tuo server</div><button type="button" class="btn-mini" data-act="close">Chiudi</button></div><div class="bot-steps"></div></div></div>`);
      const sheet = el("botServer");
      sheet.addEventListener("click", (e) => {
        if (e.target === sheet || e.target.closest('[data-act="close"]')) { sheet.hidden = true; return; }
        const c = e.target.closest("[data-copy]");
        if (c) { navigator.clipboard?.writeText(c.dataset.copy); c.textContent = T("Copiato"); setTimeout(() => (c.textContent = T("Copia")), 1400); }
      });
      document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !sheet.hidden) { e.preventDefault(); sheet.hidden = true; } });
    }
    el("botServer").querySelector(".bot-steps").innerHTML = `<p>Va bene un computer Linux sempre acceso: un mini PC in casa o un piccolo server in rete. Non si apre nessuna porta: i tuoi dispositivi si parlano attraverso il tuo Google Drive.</p>
      <ol><li><b>Installa Prometio</b> con il pacchetto .deb della pagina GitHub.${line("sudo apt install ./prometio-beta-*-linux.deb")}</li>
      <li><b>Avvialo senza finestra</b> ed entra con lo stesso account Google: ti dà un indirizzo e ti chiede un codice.${line("colab-ai-server --server")}</li>
      <li><b>Fallo partire da solo</b> con il computer.${line("colab-ai-server --server --install")}</li></ol>
      <p>Al primo avvio il bot va a vivere lì, con i tuoi modelli, i compiti e i ricordi. Lo ritrovi in questa lista.</p>`;
    el("botServer").hidden = false;
  }
  async function onChange(e) {
    const c = e.target;
    if (c.id === "botOn") return turn(c.checked);
    if (c.id === "botQuiet") return save({ quiet: c.checked });
    if (c.id === "botComputer") return useComputer(c);
    if (c.id === "botList") return save({ list: c.value });
    if (c.id === "botStay") { try { await invoke("window_close_set", { stays: c.checked }); } catch (x) { notify(errText(x), "warn"); } return load(); }
    if (c.id === "botStarts") { try { data = await invoke("bot_starts", { on: c.checked }); } catch (x) { notify(errText(x), "warn"); } return render(); }
    if (c.id === "botFrom" || c.id === "botTo") return save({ [c.id === "botFrom" ? "from" : "to"]: +c.value });
    const t = data.tasks.find((x) => x.id === c.dataset.on);
    if (!t) return;
    // once, and its moment is over: when, then?
    if (c.checked && t.when.at && t.when.at < Date.now()) { c.checked = false; return edit({ ...t, on: true, when: {} }); }
    put({ ...t, on: c.checked });
  }
  /** It spends a little of the user's units: said before, once. */
  async function useComputer(c) {
    if (c.checked && !(await askConfirm(T("Quando gli serve un programma, il bot accende da solo un piccolo computer Linux di Colab, senza GPU, e lo spegne appena ha finito. Consuma circa 0,08 unità l'ora, solo mentre lavora. Vede solo la cartella del bot."), T("Va bene")))) { c.checked = false; return; }
    save({ computer: c.checked });
  }
  async function put(t) {
    const { id = "", title = "", what, remind = false, when, on, news = false } = t;
    try { data = await invoke("bot_put", { task: { id, title, what, remind, when, on, news } }); } catch (e) { notify(errText(e), "warn"); return false; } finally { render(); alarm(); }
    if (typeof scheduleSync === "function") scheduleSync(1500);
    if (here()) renderChat(true); // the cards of the tasks are in the chat too
    return true;
  }

  // ---------------------------------------------------------------- one task
  const pad = (n) => String(n).padStart(2, "0");
  const localValue = (d) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  let draft = null;
  function edit(task) {
    if (!task) return;
    const soon = new Date(Date.now() + 36e5);
    soon.setMinutes(0, 0, 0);
    draft = { ...task, when: { ...task.when }, how: task.when?.at ? "once" : task.when?.every ? "every" : task.when?.time ? "day" : task.remind ? "once" : "day", at: localValue(task.when?.at ? new Date(task.when.at) : soon), time: task.when?.time || "08:00", days: [...(task.when?.days || [])], every: task.when?.every || 180 };
    if (!el("botSheet")) {
      document.body.insertAdjacentHTML("beforeend", `<div class="hub-sheet" id="botSheet" hidden><form class="card hub-sheet-card bot-sheet" role="dialog" aria-modal="true" aria-labelledby="botSheetTitle"><div class="hub-sheet-head"><div class="hub-sheet-name" id="botSheetTitle"></div><button type="button" class="btn-mini" data-act="close">Chiudi</button></div><div id="botForm"></div></form></div>`);
      const sheet = el("botSheet"), form = sheet.firstElementChild;
      sheet.addEventListener("click", (e) => { if (e.target === sheet || e.target.closest('[data-act="close"]')) close(); });
      form.addEventListener("submit", (e) => { e.preventDefault(); store(); });
      form.addEventListener("click", onForm);
      form.addEventListener("input", (e) => { const f = e.target.dataset.f; if (f) draft[f] = e.target.type === "checkbox" ? e.target.checked : e.target.value; });
      document.addEventListener("keydown", (e) => { if (e.key === "Escape" && !sheet.hidden && !Picker.isOpen()) { e.preventDefault(); close(); } });
    }
    el("botSheetTitle").textContent = task.id ? "Modifica" : "Nuovo compito";
    paintForm();
    el("botSheet").hidden = false;
    if (!task.id && matchMedia("(pointer: fine)").matches) el("botWhat").focus();
  }
  const close = () => { el("botSheet").hidden = true; draft = null; };
  function paintForm() {
    const d = draft, seg = (f, l) => `<span class="set-seg bot-seg" role="radiogroup">${l.map(([v, name]) => `<button type="button" role="radio" data-set="${f}" data-v="${v}" class="${String(d[f]) === String(v) ? "selected" : ""}" aria-checked="${String(d[f]) === String(v)}">${name}</button>`).join("")}</span>`;
    const EVERY = [[15, "15 minuti"], [30, "30 minuti"], [60, "1 ora"], [120, "2 ore"], [180, "3 ore"], [360, "6 ore"], [720, "12 ore"]];
    if (!EVERY.some(([n]) => n === +d.every)) EVERY.push([+d.every, +d.every % 60 ? `${d.every} minuti` : `${d.every / 60} ore`]);
    const when = d.how === "once" ? `<input type="datetime-local" data-f="at" value="${escapeHtml(d.at)}" aria-label="Quando">`
      : d.how === "every" ? `<div class="set-chips">${EVERY.sort((a, b) => a[0] - b[0]).map(([n, name]) => `<button type="button" class="bot-chip${n === +d.every ? " selected" : ""}" data-set="every" data-v="${n}">${name}</button>`).join("")}</div>`
      : `<div class="bot-day"><input type="time" data-f="time" value="${escapeHtml(d.time)}" aria-label="Ora" required><div class="bot-days" role="group" aria-label="Giorni">${[1, 2, 3, 4, 5, 6, 7].map((n) => { const on = !d.days.length || d.days.includes(n); return `<button type="button" data-day="${n}" class="${on ? "selected" : ""}" aria-pressed="${on}" aria-label="${dayName(n, "long")}" data-no-i18n>${dayName(n, "narrow")}</button>`; }).join("")}</div></div>`;
    el("botForm").innerHTML = `${seg("remind", [[false, "Un lavoro"], [true, "Un promemoria"]])}
      <p class="bot-hint">${d.remind ? "All'ora giusta ti mostra queste parole, anche senza rete e senza modello." : "Lo fa l'agente da solo: cerca sul web, legge pagine e file, poi ti scrive."}</p>
      <textarea id="botWhat" data-f="what" rows="3" maxlength="4000" placeholder="${d.remind ? "Per esempio: compra il pane" : "Per esempio: guarda se è uscita una nuova versione di llama.cpp e dimmi cosa cambia"}">${escapeHtml(d.what)}</textarea>
      <input type="text" data-f="title" maxlength="60" value="${escapeHtml(d.title)}" placeholder="Nome breve (facoltativo)" autocomplete="off">
      <div class="field-label">Quando</div>${seg("how", [["once", "Una volta"], ["day", "A un'ora"], ["every", "Ogni tanto"]])}${when}
      ${d.remind ? "" : `<label class="hub-ftoggle"><span class="hub-ftxt"><b>Solo se c'è qualcosa di nuovo</b><small>altrimenti non ti disturba</small></span><input type="checkbox" role="switch" data-f="news"${d.news ? " checked" : ""}><span class="hub-switch" aria-hidden="true"></span></label>`}
      <div class="bot-acts">${d.id ? `<button type="button" class="btn-chip bot-del" data-do="del">Elimina</button>${!d.remind ? `<button type="button" class="btn-chip" data-do="try">Prova adesso</button>` : ""}` : ""}<button type="submit" class="btn-primary">${d.id ? "Salva" : "Affidaglielo"}</button></div>`;
  }
  function onForm(e) {
    const b = e.target.closest("button");
    if (!b || !draft) return;
    if (b.dataset.set) { SoundFX.click(); draft[b.dataset.set] = b.dataset.v === "true" ? true : b.dataset.v === "false" ? false : b.dataset.v; paintForm(); }
    else if (b.dataset.day) {
      const n = +b.dataset.day, now = draft.days.length ? draft.days : [1, 2, 3, 4, 5, 6, 7];
      const l = now.includes(n) ? now.filter((x) => x !== n) : [...now, n].sort();
      draft.days = l.length === 7 || !l.length ? [] : l;
      SoundFX.click(); paintForm();
    } else if (b.dataset.do === "del") del(draft.id);
    else if (b.dataset.do === "try") tryNow(draft.id);
  }
  async function store() {
    const d = draft, what = d.what.trim();
    if (!what) { notify(d.remind ? "Scrivi che cosa ti deve ricordare." : "Scrivi che cosa deve fare.", "warn", 3000); el("botWhat").focus(); return; }
    const when = d.how === "once" ? { at: new Date(d.at).getTime() } : d.how === "every" ? { every: +d.every } : { time: d.time, days: d.days };
    if (d.how === "once" && !(when.at > Date.now())) { notify("Quel momento è già passato: scegline uno che deve ancora venire.", "warn", 3500); return; }
    if (!data) await load();
    // the first task switches the bot on
    if (!data?.settings?.on && !d.id) await turn(true);
    if (await put({ ...d, what, title: d.title.trim(), when, on: true })) { close(); notify(`${T(d.id ? "Salvato" : "Ci penso io")}: ${whenText(when)}`, "ok", 3000); }
  }
  async function del(id) {
    if (!(await askConfirm(T("Elimino questo compito?"), T("Elimina")))) return;
    try { data = await invoke("bot_remove", { id }); } catch (e) { notify(errText(e)); }
    close(); render(); alarm();
    if (typeof scheduleSync === "function") scheduleSync(1500);
    if (here()) renderChat(true);
  }
  async function tryNow(id) {
    close();
    go("chat");
    invoke("bot_try", { id }).then((r) => { if (!r) notify("Niente di nuovo da dire: in un giorno normale non ti avrebbe disturbato.", "ok", 5000); else if (r === "there") lookSoon?.(800); }).catch((e) => notify(errText(e), "warn"));
  }

  // ---------------------------------------------------------------- its chat, in the panel of the chats
  /** The chat of the bot is the one in the panel: the model in use is the one of the bot. */
  const here = () => currentChatId === CHAT;
  const inView = () => here() && chatInView() && view === "chat";
  /** "" = the GPU, as for the other chats; null = never chosen. */
  const target = () => { const b = data?.settings.brain; return b === "gpu" ? "" : b || null; };
  let saved = { messages: [], live: [], waiting: false };
  let before; // the chat that was open
  /** The panel goes from the chat of the user to the one of the bot, and back. */
  function mode(on) {
    if (on === here()) return;
    if (on) {
      before = currentChatId;
      showChat({ id: CHAT, title: "Bot", messages: saved.messages.map((m) => ({ ...m, kept: true })) }); // already the ones of the app: nothing to draw twice
      Promise.resolve().then(Pages.rest).then(refresh);
    } else showChat(savedChats.find((c) => c.id === before) || (before && aside.has(before) ? { id: before, messages: [] } : null));
  }
  function openChat() { view = "chat"; render(); switchToTab("bot"); }

  /** What the app has of the chat. The answers being written stay as they are on the screen. */
  let asking = null;
  async function refresh() {
    if (asking) { asking.again = true; return asking.done; }
    const me = (asking = {});
    me.done = (async () => {
      try {
        const c = await invoke("bot_chat");
        if (Array.isArray(c?.messages)) { saved = c; show(); }
      } catch (_) {}
      asking = null;
      if (me.again) await refresh();
    })();
    return me.done;
  }
  const look = (m) => [m.id, (m.content || "").length, m.failed, m.isStreaming, (m.toolSteps || []).length].join("·");
  function show() {
    dot();
    if (!here()) return;
    const was = new Map(chatHistory.map((m) => [m.id, m])), sig = chatHistory.map(look).join("|");
    const l = saved.messages.map((m) => {
      if (m.failed) m = { ...m, content: T(m.content) }; // why it did not succeed is said by the app
      const old = was.get(m.id);
      if (!old) return { ...m, isStreaming: false, kept: true };
      // it was being written here: the whole one takes its place, what the user has opened stays open
      return !old.kept || look(old) !== look({ ...m, isStreaming: false }) ? { ...m, isStreaming: false, kept: true, openSteps: old.openSteps, openThinks: old.openThinks, timelineCollapsed: old.timelineCollapsed } : old;
    });
    const there = new Set(l.map((m) => m.id));
    l.push(...chatHistory.filter((m) => m.isStreaming && m.id !== WAIT && !there.has(m.id)));
    for (const x of saved.live || []) if (!l.some((m) => m.id === x.state.messageId)) l.push({ ...fresh({ id: x.state.messageId, chat: x.chat }), ...taken(x.state) });
    const news = l.filter((m) => !was.has(m.id));
    // just ended here: only what goes around it is missing (its tasks, a second try, the hour)
    const around = l.some((m) => was.has(m.id) && m.kept && !was.get(m.id).kept && (m.own || m.failed || m.halted || (m.toolSteps || []).some((s) => s.kind === "bot")));
    chatHistory = l;
    waiting();
    if (around || chatHistory.map(look).join("|") !== sig) {
      renderChat(true);
      const mine = news.findLast((m) => m.role === "user" && Date.now() - m.at < 4000);
      if (mine) Motion.rise(document.querySelector(`#chatMessages [data-msg-id="${mine.id}"]`));
      window.ChatStatus?.sync?.();
    }
    updateSendButton();
    read();
  }
  /** An answer that begins. */
  const fresh = (m) => ({ id: m.id, chat: m.chat, role: "assistant", content: "", images: [], files: [], sources: [], toolSteps: [], createdFiles: [], timeline: [], reasoning: "", isStreaming: true, startedAt: Date.now(), model: m.model || "", title: m.title || "", own: m.chat === "bot-job", at: m.at || Date.now(), device: m.device || "", remote: m.id === WAIT || !!m.device });
  const taken = (s) => ({ content: s.content || "", reasoning: s.reasoning || "", toolSteps: s.toolSteps || [], sources: s.sources || [], timeline: (s.toolSteps || []).map((x) => ({ t: "step", id: x.id })) });
  function begins(m) {
    if (!here() || chatHistory.some((x) => x.id === m.id)) return;
    chatHistory = [...chatHistory.filter((x) => x.id !== WAIT), fresh(m)];
    renderChat(true);
    updateSendButton();
  }
  /** Between the question and the first word: a line that says what is going on. */
  function waiting() {
    if (!here() || !data) return;
    const i = chatHistory.findIndex((m) => m.id === WAIT), busy = chatHistory.some((m) => m.isStreaming && m.id !== WAIT);
    // only after a question: what comes after an answer is not awaited
    const talk = (data.doing === "…" || data.doing === "→") && chatHistory.findLast((m) => m.id !== WAIT)?.role === "user", words_ = talk && !busy ? status()[1] : "";
    if (!words_) { if (i >= 0) { chatHistory.splice(i, 1); renderChat(true); updateSendButton(); } return; }
    if (i >= 0 && chatHistory[i].toolSteps[0].label === words_) return;
    const m = { ...fresh({ id: WAIT }), startedAt: chatHistory[i]?.startedAt || Date.now(), toolSteps: [{ id: "w", kind: "wait", label: words_, done: false }], timeline: [{ t: "step", id: "w" }] };
    if (i >= 0) chatHistory[i] = m; else chatHistory.push(m);
    renderChat(true);
    updateSendButton();
  }
  /** An answer being written where the bot lives, seen from here (chat-remote.js). */
  function remote_(d) {
    if (!data || d.device === data.device) return;
    const l = (d.chats || []).filter((c) => /^bot-/.test(c.chat?.id));
    for (const c of l) {
      const s = c.state;
      if (s.done || saved.messages.some((m) => m.id === s.messageId)) continue;
      begins({ id: s.messageId, chat: c.chat.id, device: d.device });
      const m = here() && chatHistory.find((x) => x.id === s.messageId);
      if (!m) continue;
      const had = m.content.length;
      m.heardAt = Date.now();
      Object.assign(m, taken(s), { isStreaming: true });
      if (had && m.content.length > had && m._shown == null) { m._shown = had; smoothText(m); }
      patchStreamingMessage(m.id);
      updateSendButton();
    }
    // over there, or not heard any more: the whole one comes with the chat
    const at = new Set(l.filter((c) => !c.state.done).map((c) => c.state.messageId));
    if (chatHistory.some((m) => m.device === d.device && m.isStreaming && !at.has(m.id))) lookSoon?.(1500);
  }
  /** Heard from nobody for a while: it does not turn for ever. */
  setInterval(() => {
    if (!here()) return;
    const lost = chatHistory.filter((m) => m.isStreaming && m.device && Date.now() - (m.heardAt || m.startedAt) > 40000);
    if (lost.length) { chatHistory = chatHistory.filter((m) => !lost.includes(m)); refresh().then(() => { renderChat(true); updateSendButton(); }); }
  }, 5000);

  /** From the message box. */
  async function send() {
    if (window.Voice?.active?.()) await window.Voice.stop(true);
    const box = el("chatInput"), text = box.value.trim(), busy = answering();
    if (busy && !text && !pendingAttachments.length) return stop();
    if (!text && !pendingAttachments.length) return;
    if (attachmentsBusy()) return notify("Attendi che gli allegati siano pronti (cerchio completato), poi invia.", "info", 4000);
    if (!(await anyBrain())) { notify("Prima scegli con quale modello deve ragionare.", "warn", 4000); return chooseBrain(box); }
    if (text && onlyYes(text)) return;
    const asked = openPermission();
    const usable = pendingAttachments.filter((a) => a.status !== "error");
    const images = activeModelHasVision() ? usable.flatMap((a) => (a.kind === "image" && a.dataUrl ? [a.dataUrl] : (a.images || []).map((im) => im.dataUrl))) : [];
    const files = usable.filter((a) => a.kind !== "image" && (a.textContent || "").trim()).map((a) => ({ name: a.name, textContent: a.textContent, localPath: a.localPath || "" }));
    if (!text && !images.length && !files.length) return notify("Il suo modello non vede le immagini: scrivigli anche due parole.", "warn", 4000);
    box.value = "";
    box.dispatchEvent(new Event("input", { bubbles: true }));
    pendingAttachments = [];
    renderAttachments();
    chatAutoStick = true;
    SoundFX.send();
    if (!data?.settings?.on) window.AndroidPowerBridge?.askNotices?.();
    try { await invoke("bot_say", { text, images, files }); if (asked) wordsInstead(asked); await refresh(); } catch (e) { box.value = text; notify(errText(e), "warn"); }
    if (!data?.here && typeof lookSoon === "function") lookSoon(2500);
  }
  async function say(text) {
    openChat();
    el("chatInput").value = text;
    el("chatInput").dispatchEvent(new Event("input", { bubbles: true }));
    await send();
  }
  function stop() {
    for (const m of chatHistory.filter((x) => x.isStreaming && !x.stopping)) {
      m.stopping = true;
      const chat = m.chat || CHAT, at = m.device || (m.id === WAIT && data?.doingOs ? data.home : "");
      (at ? invoke("live_ask", { device: at, order: { chat, kind: "stop" } }) : invoke("stop_chat_stream", { chatId: chat })).catch((e) => notify(errText(e), "warn"));
    }
    updateSendButton();
  }
  /** Yes or no to a question: here, or to the device that is asking. */
  function answerStep(id, allow) {
    const m = chatHistory.find((x) => x.isStreaming && x.device && (x.toolSteps || []).some((s) => String(s.detail || "").startsWith(id)));
    if (!m) return invoke("tool_approval_answer", { id, allow }).catch(() => {});
    lookSoon?.(700);
    return invoke("live_ask", { device: m.device, order: { chat: m.chat, kind: "allow", id, yes: allow } }).catch((e) => notify(errText(e), "warn"));
  }

  // ---------------------------------------------------------------- around the messages
  function welcome(box) {
    delete box.dataset.first; // the chat does not believe that what is here is still its own first page (app.js)
    const b = data?.settings.brain ? brainOf(data.settings.brain) : null;
    const idea = (icon, t, s, words_, now) => `<button type="button" data-words="${escapeHtml(words_)}"${now ? " data-now" : ""}>${svg(icon)}<b>${t}</b><small>${s}</small></button>`;
    box.innerHTML = `<div class="bot-hello"><span class="bot-face" aria-hidden="true"><i></i><i></i></span><h2>Ciao, sono qui.</h2><p>Scrivimi come a una persona: cerco sul web, lavoro sui file, ti ricordo le cose. Continuo anche quando chiudi l'app.</p>${b ? "" : `<button type="button" class="btn-chip accent" data-act="api">Scegli con quale modello ragiono</button>`}
      <div class="bot-ideas">${idea(BELL, "Ricordami una cosa", "all'ora che dici tu", `${T("Ricordami tra un'ora di")} `)}${idea(BOLT, "Notizie ogni mattina", "alle 8, in poche righe", T("Ogni mattina alle 8 dimmi le notizie più importanti, in poche righe"), true)}${idea(EYE, "Tieni d'occhio", "un prezzo, una pagina, un'uscita", `${T("Tieni d'occhio")} `)}${idea(TALK, "Cosa sai fare?", "te lo racconto io", T("Cosa sai fare per me? Dimmelo in breve, con tre esempi"), true)}</div></div>`;
    box.firstElementChild.addEventListener("click", (e) => {
      const c = e.target.closest("button");
      if (!c) return;
      SoundFX.click();
      if (c.dataset.act) return chooseBrain(c);
      const input = el("chatInput");
      input.value = c.dataset.words;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      if ("now" in c.dataset) send(); else { input.focus(); input.setSelectionRange(input.value.length, input.value.length); }
    });
  }
  const dayOf = (ms) => { const d = new Date(ms); return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime(); };
  /** What comes before a message: the day when it changes, and what made the bot write. */
  function above(box, m, i) {
    const p = chatHistory[i - 1];
    if (m.at && (!p?.at || dayOf(p.at) !== dayOf(m.at))) {
      const far = Math.round((dayOf(Date.now()) - dayOf(m.at)) / 864e5), d = new Date(m.at);
      const name = far <= 0 ? T("oggi") : far === 1 ? T("ieri") : d.toLocaleDateString(locale(), far < 7 ? { weekday: "long" } : { day: "numeric", month: "long" });
      box.insertAdjacentHTML("beforeend", `<div class="bot-date" data-no-i18n>${escapeHtml(name)}</div>`);
    }
    if (m.role !== "assistant" || !m.own) return;
    const t = data?.tasks.find((x) => x.id === m.task), icon = m.remind ? BELL : m.title ? BOLT : SPARK;
    const tag = document.createElement(t ? "button" : "div");
    tag.className = `bot-tag${m.remind ? " ring" : ""}`;
    tag.innerHTML = `${svg(icon, 15)}<b${m.title ? " data-no-i18n" : ""}>${escapeHtml(m.title || "Di sua iniziativa")}</b>${m.isStreaming ? "" : `<span data-no-i18n>${escapeHtml(hour(new Date(m.at)))}</span>`}`;
    if (t) { tag.type = "button"; tag.addEventListener("click", () => { SoundFX.click(); edit(t); }); }
    box.appendChild(tag);
  }
  /** What comes after it: the tasks it has made, and a second try when it did not succeed. */
  function below(box, m, i) {
    const last = i === chatHistory.length - 1;
    if (m.role === "assistant" && !m.isStreaming) {
      const ids = new Set((m.toolSteps || []).filter((s) => s.kind === "bot" && /^(Dà|Cambia)/.test(s.label)).flatMap((s) => [...String(s.detail || "").matchAll(/- id ([0-9a-f]{32})/g)].map((x) => `botTask:${x[1]}`)));
      const l = (data?.tasks || []).filter((t) => ids.has(t.id));
      if (l.length) {
        const card = document.createElement("div");
        card.className = "set-box bot-card";
        card.innerHTML = l.map(row).join("");
        card.addEventListener("click", onClick);
        card.addEventListener("change", onChange);
        box.appendChild(card);
      }
      if (last && !m.own && (m.failed || m.halted)) box.appendChild(retry("Riprova"));
    } else if (m.role === "user" && last && saved.waiting && !data?.doing && Date.now() - m.at > 3000) box.appendChild(retry("Rispondi adesso"));
  }
  function retry(name) {
    const b = document.createElement("button");
    b.type = "button"; b.className = "bot-again"; b.innerHTML = `${svg('<path d="M21 12a9 9 0 1 1-2.6-6.4L21 8M21 3v5h-5"/>', 16)}<span>${name}</span>`;
    b.addEventListener("click", () => { b.disabled = true; SoundFX.click(); invoke("bot_again").then(refresh).catch((e) => notify(errText(e), "warn")); });
    return b;
  }
  /** The row under a message of the user. */
  function tools(m) {
    const r = document.createElement("div");
    r.className = "user-tools";
    r.append(bin(m));
    return r;
  }
  const bin = (m) => toolButton("trash", "Elimina", () => { SoundFX.click(); unsay(m); });
  async function unsay(m) {
    chatHistory = chatHistory.filter((x) => x.id !== m.id);
    renderChat(true);
    await invoke("bot_unsay", { ids: [m.id] }).catch((e) => notify(errText(e), "warn"));
  }

  /** A tap on a message shows what can be done with it: in a chat that never ends a row of buttons under each one is too much. */
  function acts(e) {
    if (!here() || e.target.closest("a, button, summary, input, label, pre, .bot-card") || String(getSelection())) return;
    const m = e.target.closest(".msg"), was = m?.classList.contains("acts");
    document.querySelectorAll("#chatMessages .acts").forEach((x) => x.classList.remove("acts"));
    if (m && !was) m.classList.add("acts");
  }

  /** Something to read, on the button of the bar. */
  const unread = () => saved.messages.some((m) => m.role === "assistant" && m.own && m.at > (saved.read || 0));
  function dot() { document.querySelector('.nav-btn[data-tab="bot"]')?.classList.toggle("news", unread() && !inView()); }
  function read() {
    if (!inView() || !document.hasFocus() || !saved.messages.some((m) => m.at > (saved.read || 0))) return;
    saved.read = Math.max(...saved.messages.map((m) => m.at || 0));
    invoke("bot_read").catch(() => {});
    dot();
  }

  // ---------------------------------------------------------------- from the app and from the phone
  /** After the chats and the providers are there. */
  async function start() {
    await listen("bot-changed", () => { load(); refresh(); });
    await listen("bot-doing", ({ payload: p }) => { doings++; if (data) { data.doing = p?.title || ""; data.doingOs = p?.os || ""; render(); updateKeepAlive(snap || {}); } if (!p?.title) refresh(); });
    await listen("bot-begins", (e) => begins(e.payload));
    await listen("bot-asks", () => { if (!inView() && document.hasFocus()) notify("Prometio aspetta un tuo sì.", "warn", 15000, openChat); });
    el("chatMessages").addEventListener("click", acts);
    await load();
    await refresh();
    fromNotice();
  }
  let lastResumeAt = 0;
  for (const ev of ["visibilitychange", "focus"]) (ev === "focus" ? window : document).addEventListener(ev, () => {
    if (document.hidden) return;
    const now = Date.now();
    if (now - lastResumeAt < 600) return;
    lastResumeAt = now;
    load(); refresh();
  });
  window.addEventListener("backupchange", () => load());
  window.onBotWorked = () => { load(); refresh(); };
  /** Where a notification wants to go: the bot, or a chat at work on the computer. */
  function fromNotice() { const at = window.AndroidPowerBridge?.takeOpen?.() || ""; if (at === "bot") openChat(); else if (at.startsWith("chat:")) openAfar(at.slice(5)); }
  window.onOpenBot = () => { if (data) fromNotice(); }; // else start() finds it
  window.addEventListener("langchange", () => { for (const id of ["botBody", "botTopChat", "botTopPage"]) { const b = el(id); if (b) b.drawnHtml = ""; } render(); if (here()) renderChat(true); });
  /** The home has been switched on or off (chat-remote.js looks now and then). */
  function homeIs(on) { if (data && on != null && !data.here && data.homeOn !== on) load(); }
  return {
    homeIs, start, load, render, refresh, mode, openChat, openHome, here, target, say, send, stop, answerStep, edit, welcome, above, below, tools, bin, go,
    remote: remote_, view: () => view, waiting: () => !!data?.doing && !!data.doingOs, isChat: (id) => /^bot-/.test(id || ""), home: () => data?.folder || "", place: () => (data && !data.here && data.homeOn ? kindOf(homePlace()) : ""),
    choose: async (v) => { await save({ brain: v || "gpu" }); Providers.refresh(); }, state: () => data, messages: () => saved.messages, mark,
  };
})();
