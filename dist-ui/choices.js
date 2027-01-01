// Choices of the user that are the same on every device: they travel with the other preferences (id "choice:<name>").
// What depends on the device (theme, size, refresh rate, vibration, folders) stays on it.
const CHOICES = {
  chatProfile: (v) => { chatProfile = v; },
  customSystemPrompt: (v) => { customSystemPrompt = v; },
  chatTemperature: (v) => { chatTemperature = temperatureFrom(v); },
  subagentsEnabled: (v) => { subagentsEnabled = v === "true"; if ($("chkSubagents")) $("chkSubagents").checked = subagentsEnabled; },
  autoCompact: (v) => { autoCompactOn = v !== "false"; updateContextMeter(); },
  soundEnabled: (v) => { soundEnabled = v !== "false"; updateSoundButton(); },
  smoothText: () => {},
  reasoningEffort: () => tellEffort(),
  recentModels: () => {},
  recentFilms: () => {},
  recentPictures: () => {},
  studioKind: () => {},
  voiceLang: () => { window.Settings?.sync(); window.VoiceLangs?.look(); },
  modelView: () => window.ModelSettings?.look(),
};
/** Changed here by the user: saved, and sent to the other devices. */
function setChoice(name, value) {
  if (localStorage.getItem(name) === String(value)) return;
  localStorage.setItem(name, String(value));
  invoke("prefs_put", { entry: { id: "choice:" + name, value: String(value) } }).then(() => { if (typeof scheduleSync === "function") scheduleSync(1500); }).catch(() => {});
}
/** Changed on another device. */
function applyChoices(prefs) {
  for (const p of prefs || []) {
    const name = p.id?.startsWith("choice:") ? p.id.slice(7) : "";
    if (!Object.hasOwn(CHOICES, name) || typeof p.value !== "string" || localStorage.getItem(name) === p.value) continue;
    localStorage.setItem(name, p.value);
    CHOICES[name](p.value);
  }
}
