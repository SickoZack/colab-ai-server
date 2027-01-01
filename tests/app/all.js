// The functions no other test calls: each one is asked for real, in the app of the test (no account, no GPU), and must do its work or
// say in words why it cannot. Files, models, skills, plugins, keys, the server without an account, the bot, the window.
(async () => {
  const wait = (ms) => new Promise((r) => setTimeout(r, ms)), out = [];
  const ok = (name, v, more = "") => out.push(`${v ? "ok" : "NO"} ${name}${v ? "" : " → " + JSON.stringify(more).slice(0, 600)}`);
  const till = async (f, ms = 20000) => { const t = Date.now(); while (Date.now() - t < ms) { if (await f()) return true; await wait(60); } return false; };
  const part = async (name, f) => { try { await f(); } catch (e) { ok(name, false, e?.message || e); } };
  /** It must refuse, and with words a person understands. */
  const no = async (name, c, a, re) => { let said; try { await invoke(c, a); said = null; } catch (e) { said = String(e?.message || e); } ok(name, said && said.length > 8 && !/panicked|unwrap|undefined|missing required|invalid args|not found$/i.test(said) && (!re || re.test(said)), said); };
  const b64 = (s) => btoa(unescape(encodeURIComponent(s))), ZIP = "UEsDBBQAAAAAAExPm10ry/5FEgAAABIAAAANAAAAbm90ZXMvb25lLnR4dGhlbGxvIGZyb20gdGhlIHppcFBLAwQUAAAAAABMT5tdYxi3NgUAAAAFAAAABgAAAHR3by5tZCMgVHdvUEsBAhQDFAAAAAAATE+bXSvL/kUSAAAAEgAAAA0AAAAAAAAAAAAAAIABAAAAAG5vdGVzL29uZS50eHRQSwECFAMUAAAAAABMT5tdYxi3NgUAAAAFAAAABgAAAAAAAAAAAAAAgAE9AAAAdHdvLm1kUEsFBgAAAAACAAIAbwAAAGYAAAAAAA==";
  setTimeout(() => { window.__report ||= `${out.join("\n")}\nNO it stopped here`; }, 82000);
  try {
    I18N.setLang("it"); await till(() => snap?.activeUrl); setPerm("full");
    const ws = await invoke("get_workspace_dir"), base = snap.activeUrl, state = async () => { const s = await invoke("get_initial_state"); return s.snapshot; };

    await part("catalogue", async () => {
      const c = await invoke("get_catalog"), list = c.models || Object.values(c).find(Array.isArray);
      ok("the catalogue has its models", list?.length > 0 && c.gpus.length > 2, [list?.length, c.gpus?.length]);
      const m = list.find((x) => x.category === "llm"), i = list.find((x) => x.category !== "llm") || m;
      await invoke("set_selected_model", { modelId: m.id }); ok("a model is chosen", (await state()).selectedModelId === m.id, m.id);
      await invoke("set_selected_gpu", { index: 1 }); ok("a GPU is chosen", (await state()).selectedGpuIndex === 1); await invoke("set_selected_gpu", { index: 0 });
      const mp = await invoke("media_model_profile", { modelId: i.id }).catch(String); ok("the profile of a picture model, or why there is none", !!mp && !/panicked/.test(String(mp)), mp);
      await invoke("model_settings_put", { entry: { id: m.id, quant: "Q4_K_M" } }); ok("the settings of a model are kept", JSON.stringify(await invoke("model_settings_get", { modelId: m.id, id: m.id }).catch((e) => String(e))).includes("Q4_K_M"));
      await invoke("model_settings_put", { entry: { id: m.id, deleted: true } }).catch(() => {});
    });

    await part("files", async () => {
      const p = await invoke("save_attachment_copy", { name: "prova àè.txt", dataBase64: b64("ciao dal file") }); ok("a file attached is saved in the folder", /prova/.test(p), p);
      const [f] = await invoke("read_local_files", { paths: [p] }); ok("and read again", f?.textContent === "ciao dal file" && /prova/.test(f.name), f);
      const z = await invoke("extract_zip_attachment", { name: "a.zip", dataBase64: ZIP }); ok("a zip is opened and read", /hello from the zip/.test(JSON.stringify(z)), z);
      await no("a zip that is not one", "extract_zip_attachment", { name: "b.zip", dataBase64: b64("not a zip") });
      const other = `${ws}/sotto`; await invoke("list_folders", { path: ws }).catch(() => {});
      const set = await invoke("set_workspace_dir", { path: other }).catch((e) => String(e)); ok("another work folder", /sotto/.test(set) && /sotto/.test(await invoke("get_workspace_dir")), set); await invoke("set_workspace_dir", { path: ws });
      ok("the log can be read", typeof (await invoke("read_diagnostic_logs", { maxLines: 20 })) === "string");
      const u = await invoke("undo_last_agent_edit", { messageIds: [] }).catch((e) => String(e)); ok("nothing to undo is said", String(u).length > 3, u);
    });

    await part("skills", async () => {
      const s = await invoke("skill_put", { skill: { name: "prova-mia", description: "A test", body: "Do it well.", files: [], enabled: true }, old: null }); ok("a skill is made", s.name === "prova-mia", s);
      const has = async (n) => JSON.stringify(await invoke("skills_list")).includes(n); ok("and is in the list", await has("prova-mia"));
      await invoke("skill_put", { skill: { ...s, name: "prova-nuova" }, old: "prova-mia" }); ok("with another name it is not there twice", (await has("prova-nuova")) && !(await has('"prova-mia"')));
      const t = await invoke("skill_import", { text: "---\nname: portata\ndescription: From a text\n---\nHello.", url: null, zip: null, name: null }); ok("one is brought in from a text", t.name === "portata" && /Hello/.test(t.body), t);
      for (const n of ["prova-nuova", "portata"]) await invoke("skill_delete", { name: n }); ok("deleted", !(await has("prova-nuova")) && !(await has('"portata"')));
    });

    await part("plugins", async () => {
      const id = await invoke("plugin_put", { id: null, name: "Finto", target: `${base}/nothing`, secret: null, enabled: true, trust: false, free: false }), its = async () => JSON.stringify(await invoke("plugins_list"));
      ok("a plugin is added", (await its()).includes(id), id); await invoke("plugin_set", { id, enabled: false }); ok("and switched off", /"enabled":false/.test(await its()), await its());
      await no("one that does not answer says so", "plugin_test", { id }); await invoke("plugin_delete", { id }); ok("and deleted", !(await its()).includes("Finto"));
    });

    await part("keys", async () => {
      ok("a search key is kept", (await invoke("set_search_api_key", { key: "not-a-real-key-000" })) === true && (await invoke("has_search_api_key")) === true); await invoke("set_search_api_key", { key: "" }); ok("and taken away", (await invoke("has_search_api_key")) === false);
      await invoke("set_hf_token", { token: "" }); await invoke("set_civitai_token", { token: "" }); ok("empty tokens are taken away without a word", true);
    });

    await part("no account", async () => {
      await invoke("refresh_status").catch(() => {}); ok("not signed in is not a mistake", (await state()).isSignedIn === false);
      await no("a GPU without an account", "start_or_switch_server", { modelId: null, gpuIndex: null, gpus: null, slot: "media" }, /[Aa]cce|Google|account/);
      await no("no search of a GPU to choose for", "pick_gpu", { what: "keep" }); await no("a wrong sign-in code", "finish_oauth", { code: "wrong" });
      for (const c of ["sync_chats", "sync_look", "sync_remote_stamp", "drive_folder_link"]) { const r = await invoke(c).then((x) => ["fine", x], (e) => ["said", String(e)]); ok(`${c} without an account`, r[0] === "fine" || (r[1].length > 8 && !/panicked/.test(r[1])), r); }
      await invoke("live_share", { on: false }); const l = await invoke("live_ask", { device: "x", order: { chat: "c", kind: "stop" } }).then(() => "", String); ok("another device that is not there", typeof l === "string", l);
      await invoke("stop_server", { slot: "media" }).catch(() => {}); await invoke("sign_out"); ok("signing out", (await state()).isSignedIn === false);
      const ts = await invoke("tailscale_local_status"); ok("Tailscale: how it is", ts && typeof ts === "object", ts);
      ok("updates: what is known", !!(await invoke("update_state")));
    });

    await part("pictures", async () => {
      ok("the word of the gallery", /^[0-9a-f]{32}$/.test(await invoke("gallery_word"))); await no("a picture that is not there", "media_gallery_path", { name: "none.png" }); await no("no server for pictures", "media_api", { path: "system_stats" });
      const lo = { id: "lora|http://x.test/a.safetensors", url: "http://x.test/a.safetensors", file: "a.safetensors", family: "sdxl", updatedAt: Date.now() };
      ok("a LoRA is kept", JSON.stringify(await invoke("lora_library_put", { entry: lo })).includes("a.safetensors")); await wait(20); const gone = await invoke("lora_library_put", { entry: { ...lo, deleted: true } }); ok("and taken away", !gone.some((x) => !x.deleted && x.file === "a.safetensors"), gone);
    });

    await part("bot", async () => {
      await invoke("providers_put", { provider: { id: "t", name: "Test", base, key: "", models: ["boss", "alpha"], ctxManual: 60000 } }); await Providers.load(); await Providers.choose("t|boss");
      const d = await invoke("bot_put", { task: { id: "", device: "", title: "Prova", what: "Say hello", remind: false, on: true, news: false, when: { time: "08:00", days: [] } } }), t = d.tasks.find((x) => x.title === "Prova");
      ok("a task", !!t, d.tasks); const r = await invoke("bot_try", { id: t.id }); ok("tried now", r === null || typeof r === "object" || typeof r === "string", r);
      ok("removed", !(await invoke("bot_remove", { id: t.id })).tasks.some((x) => x.id === t.id)); ok("a permission taken back", !(await invoke("bot_forget", { what: "read:/nothing" })).grants.includes("read:/nothing"));
      /* on Windows a test does not write in the registry */ const s = await invoke("bot_starts", { on: true }); ok("it starts with the computer, and then stays without the window", (s.starts === true || /Windows/.test(navigator.userAgent)) && s.stays === true, [s.starts, s.stays]); const e = await invoke("bot_starts", { on: false }); await invoke("window_close_set", { stays: false }); ok("and not any more", e.starts === false && !(await invoke("window_close")).stays);
    });

    await part("chat", async () => {
      switchToTab("chat"); startNewChat(); $("chatInput").value = "slow 220 uno"; await sendChat(); await till(() => messagesOf().at(-1)?.content?.length > 4);
      ok("words added while it writes are taken", typeof (await invoke("queue_chat_message", { chatId: currentChatId, text: "in breve" })) === "boolean"); ok("answer now", (await invoke("answer_now", { chatId: currentChatId }).then(() => true, (e) => String(e).length > 5)) === true);
      await till(() => !answering()); const id = chatHistory.at(-1).id; ok("who answered", [null, "boss"].includes(await invoke("answer_model", { messageId: id }).then((x) => (x == null ? null : /boss/.test(x) ? "boss" : x))));
      for (let i = 0; i < 5; i++) { $("chatInput").value = `hello ${i}`; await sendChat(); await till(() => !answering()); }
      const c = await invoke("compact_chat_context", { request: chatRequest(), chatId: currentChatId, used: null }); ok("the memory of a chat is made", /## Obiettivo/.test(c.memory), c);
      await invoke("forget_answers", { messageIds: [id] });
    });

    await part("browser", async () => {
      await invoke("open_agent_browser", { url: `${base}/page/one` }).catch(() => {}); await wait(1500); await invoke("agent_browser_seen", { on: true });
      ok("the page again, and the one before", (await invoke("agent_browser_go", { what: "reload" }).then(() => true, (e) => String(e).length > 5)) && (await invoke("agent_browser_go", { what: "back" }).then(() => true, (e) => String(e).length > 5)));
    });

    await part("a page made here", async () => {
      const p = await invoke("save_attachment_copy", { name: "pagina.html", dataBase64: b64("<title>Mia</title><h1>Ciao</h1>") });
      const t = await invoke("try_page", { path: p }).then(() => "", String); ok("is tried in the panel", !t || (t.length > 8 && !/panicked/.test(t)), t);
    });

    // models from the web: only where there is one
    await part("models from the web", async () => {
      const repo = "unsloth/Qwen3-0.6B-GGUF", r = await Promise.race([invoke("hub_inspect", { repo }).then((x) => ({ x }), (e) => ({ e: String(e) })), wait(20000).then(() => ({ e: "slow" }))]);
      if (!r.x) return ok(`no web here, the models are left out (${r.e.slice(0, 160)})`, r.e.length > 3, r);
      ok("a model is looked at", /Q4_K_M/.test(JSON.stringify(r.x)), Object.keys(r.x)); const a = await invoke("hub_add", { repo, mmprojOverride: null }), has = async () => JSON.stringify(await invoke("hub_list")).includes(repo); ok("and added", await has(), a);
      const id = (a.id || a.model?.id || JSON.stringify(a).match(/custom_[a-z0-9_]+/)?.[0]); await invoke("hub_remove", { id, bin: true }); const bin = JSON.stringify(await invoke("hub_bin")); ok("in the bin", bin.includes(id), bin.slice(0, 300));
      await invoke("hub_restore", { id }); ok("back from the bin", await has()); await invoke("hub_remove", { id, bin: true }); await invoke("hub_forget", { id }); ok("deleted for good", !(await has()) && !JSON.stringify(await invoke("hub_bin")).includes(id));
      const m = await invoke("hub_inspect_media", { repo: "stabilityai/sdxl-turbo", kindHint: null, source: null }).then((x) => x, (e) => String(e)); ok("a picture model is looked at", typeof m === "object" ? !!m.arch || !!m.backend : m.length > 8, m);
      if (m.supported) {
        const file = m.defaultFile || m.variants?.[0]?.file, add = await invoke("hub_add_media", { spec: { ...m, file } }), at = add.id || add.model?.id || JSON.stringify(add).match(/custom_[a-z0-9_]+/)?.[0];
        ok("and added", !!at && JSON.stringify(await invoke("hub_list")).includes(at), add); await invoke("hub_remove", { id: at, bin: false }); ok("and removed", !JSON.stringify(await invoke("hub_list")).includes(at));
      }
      // a table: no column narrower than its words, and what does not fit scrolls
      const tb = document.createElement("div"); tb.className = "md-body"; tb.style.width = "330px"; renderMarkdownInto(tb, "| | Morning (from 8:00 to 12:30) | Afternoon |\n|---|---|---|\n| **1 – Museum** | Old harbour / ferry to the island | Gardens 14:00-16:30 |\n\n| City | Jan | Feb | Mar | Apr | May | Total |\n|---|--:|--:|--:|--:|--:|--:|\n| San Marino | 1,210 | 1,198 | 1,260 | 1,244 | 1,301 | 11,213 |");
      const host = document.querySelector("#chatMessages").appendChild(Object.assign(document.createElement("div"), { className: "msg assistant" })); host.append(tb); switchToTab("chat"); await wait(100);
      const [w1, w2] = tb.querySelectorAll(".table-wrap"), tall = (w) => Math.max(...[...w.querySelectorAll("td")].map((x) => x.offsetHeight));
      ok("a table on a narrow screen", tall(w1) < 110 && w1.scrollWidth <= w1.clientWidth + 1 && tall(w2) < 80 && w2.scrollWidth > w2.clientWidth, [tall(w1), w1.scrollWidth, w1.clientWidth, tall(w2), w2.scrollWidth]); host.remove();
      const find = (adds, kind = "image", source = "hf") => invoke("hub_search", { query: "", sort: "downloads", kind, cursor: null, source, uncensored: false, adds });
      const [models, adds, videos] = await Promise.all([find(false), find(true), find(true, "video")]);
      ok("the search keeps models and additions apart", models.items.length > 20 && models.items.every((m) => !m.addOn) && models.leftOut > 0 && adds.items.length > 20 && adds.items.every((m) => m.addOn) && videos.items.length > 10, [models.items.filter((m) => m.addOn).map((m) => m.repo), adds.items.filter((m) => !m.addOn).map((m) => m.repo), videos.items.length]);
      ok("most LoRAs say which model they are for", adds.items.concat(videos.items).filter((m) => m.addOn === "lora" && m.forModel).length > adds.items.concat(videos.items).filter((m) => m.addOn === "lora").length * 0.7, adds.items.filter((m) => !m.forModel).map((m) => m.repo));
      ok("a LoRA is known by its file", (await invoke("lora_inspect", { url: "https://huggingface.co/latent-consistency/lcm-lora-sdxl" })).isLora === true);
      ok("may this repo be read", typeof (await invoke("hf_access", { repo })) === "boolean");
    });
    // a GPU is on, and the window is closed "leaving it on": with the choice on the app stays
    await part("closing", async () => { await invoke("window_close_set", { stays: true }); await invoke("force_close_app", { stopGpu: false, quit: false }); await wait(400); ok("the window goes, the app stays", (await invoke("window_close")).stays === true); await invoke("window_close_set", { stays: false }); });
  } catch (e) { out.push(`NO error: ${e} ${e?.stack || ""}`); }
  window.__report = out.join("\n");
})();
