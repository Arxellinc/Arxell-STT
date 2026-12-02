import { clearHistory, deleteHistoryEntry, loadDraft, loadHistory, replaceDraft, saveDraft, trimHistory } from "./history.js";
import { ShortcutRecorder } from "./shortcut.js";
import { PermissionSetup } from "./setup.js";
import { TranscriptRecovery } from "./recovery.js";
import { ModelSetup } from "./model-setup.js";

const $ = (selector) => document.querySelector(selector);
const invoke = window.__TAURI__?.core?.invoke;

// Follow the desktop light/dark preference when Theme is set to Auto.
const darkPreference = window.matchMedia("(prefers-color-scheme: dark)");
let systemTheme = darkPreference.matches ? "dark" : "light";
let themeMode = "auto";
const NEUTRAL_ACCENTS = { 361: "black", 362: "dark-grey", 363: "light-grey", 364: "white", 365: "none" };
// null uses the active theme's default (black in dark mode, light grey in light mode).
let activeAccentValue = null;
function resolvedTheme() {
  return themeMode === "auto" ? systemTheme : themeMode;
}
function defaultAccentForTheme(theme) {
  return theme === "light" ? 363 : 361;
}
function applyAccentHue(hue) {
  let value;
  if (hue === null || hue === undefined || hue === "") {
    activeAccentValue = null;
    value = defaultAccentForTheme(resolvedTheme());
  } else {
    const numeric = Number(hue);
    value = Number.isFinite(numeric) ? Math.max(0, Math.min(365, Math.round(numeric))) : defaultAccentForTheme(resolvedTheme());
    activeAccentValue = value;
  }
  const neutral = NEUTRAL_ACCENTS[value];
  if (neutral) {
    document.documentElement.dataset.accent = neutral;
  } else {
    delete document.documentElement.dataset.accent;
    document.documentElement.style.setProperty("--hue", String(value));
  }
  const slider = document.getElementById("setting-accent_hue");
  if (slider) {
    if (!neutral) slider.value = String(value);
    slider.classList.toggle("neutral", Boolean(neutral));
  }
  document.querySelectorAll(".hue-chip").forEach((chip) => {
    chip.setAttribute("aria-pressed", String(Number(chip.dataset.accentValue) === value));
  });
}
function applyThemeMode(mode) {
  themeMode = mode === "dark" || mode === "light" ? mode : "auto";
  document.documentElement.dataset.theme = resolvedTheme();
  applyAccentHue(activeAccentValue);
}
async function syncSystemTheme() {
  const windowApi = window.__TAURI__?.window?.getCurrentWindow?.();
  if (windowApi) {
    try {
      const theme = await windowApi.theme();
      if ((theme === "dark" || theme === "light") && themeMode === "auto") {
        systemTheme = theme;
        applyThemeMode(themeMode);
        return;
      }
    } catch {}
  }
  if (themeMode === "auto") {
    systemTheme = darkPreference.matches ? "dark" : "light";
    applyThemeMode(themeMode);
  }
}
applyThemeMode("auto");
darkPreference.addEventListener("change", (event) => {
  if (themeMode !== "auto") return;
  systemTheme = event.matches ? "dark" : "light";
  applyThemeMode(themeMode);
});
(async () => {
  const windowApi = window.__TAURI__?.window?.getCurrentWindow?.();
  if (!windowApi) return;
  try {
    await syncSystemTheme();
    await windowApi.onThemeChanged(({ payload }) => {
      if (themeMode !== "auto" || (payload !== "dark" && payload !== "light")) return;
      systemTheme = payload;
      applyThemeMode(themeMode);
    });
  } catch {}
})();
const transcript = $("#transcript-text");
let configuration;
let initializing = true;
let active = false;
let pending = false;
let sessionId = 0;
let revision = 0;
let downloading = false;
let desktopAvailable = false;
let appBuild = "";
let modelState = "missing";
let modelCatalogue = [];
let loadedModelName = "";
let resumePrefix = "";
let resumeOriginal = "";
let saveTimer = 0;
let saveChain = Promise.resolve();
let settingsDirty = false;
let shortcutRecorder;
let permissionSetup;
let modelSetup;
let instanceId = "";
let draftSessionKey = "";
let restoredDraft;
let restoringSession = true;
const deferredSessionEvents = [];
let restartPending = false;
let restartInProgress = false;
let displayedSessionId = 0;
let resumingCurrent = false;
let historyCount = 50;
let historyVisible = false;
let historyChain = Promise.resolve();
let historyRender = 0;
const expandedHistory = new Set();

// Settings sections follow the Ubuntu Settings layout: title on the left,
// a rounded card of rows, and an optional advanced drawer per section.
const SECTIONS = [
  {
    id: "dictation",
    title: "Dictation",
    rows: [
      { path: "microphone", label: "Microphone", options: [["", "System default"]] },
      { path: "advanced.backend", label: "Hardware", options: [["Auto", "Auto · GPU preferred"], ["CpuOnly", "CPU only"], ["GpuOnly", "GPU only"]] },
      { path: "advanced.stream_preset", label: "Speed vs. accuracy", options: [["efficient", "Balanced"], ["responsive", "Fast"], ["accurate", "Accurate"]] },
      { path: "advanced.cues_enabled", label: "Voice commands", type: "checkbox" },
      { path: "advanced.smart_formatting", label: "Spoken punctuation & numbers", type: "checkbox" },
      { path: "advanced.spoken_submit_enabled", label: "Voice submit (press Enter)", type: "checkbox" },
      { path: "sounds_enabled", label: "Enable sounds", type: "checkbox" },
    ],
    advanced: [
      { path: "advanced.vad_gating", label: "Skip silence", type: "checkbox" },
      { path: "advanced.cue.end_phrase", label: "Finish phrase" },
      { path: "advanced.cue.submit_phrase", label: "Finish + submit phrase" },
      { path: "advanced.cue.cancel_phrase", label: "Cancel phrase" },
      { path: "advanced.cue.pre_gap_ms", label: "Pause before command (ms)", type: "number", min: 1, max: 119999, step: 1 },
      { path: "advanced.cue.confirm_ms", label: "Confirmation pause (ms)", type: "number", min: 2, max: 119999, step: 1 },
      { path: "advanced.cue.text_grace_ms", label: "Command recognition grace (ms)", type: "number", min: 0, max: 5000, step: 1 },
      { path: "advanced.cue.inactivity_ms", label: "Inactivity timeout (ms)", type: "number", min: 3, max: 120000, step: 1 },
      { path: "advanced.cue.max_cue_ms", label: "Maximum command duration (ms)", type: "number", min: 1, max: 10000, step: 1 },
      { path: "advanced.vad_threshold", label: "Voice detection sensitivity", type: "number", min: .05, max: .95, step: .05 },
      { path: "advanced.speech_hold_ms", label: "Speech hold (ms; adds pause delay)", type: "number", min: 0, max: 200, step: 16 },
      { path: "advanced.utterance_end_ms", label: "Utterance silence (ms; commands off)", type: "number", min: 250, max: 5000, step: 50 },
      { path: "advanced.max_session_seconds", label: "Maximum session (seconds)", type: "number", min: 10, max: 3600, step: 1 },
      { path: "advanced.idle_unload_seconds", label: "Unload after idle (seconds; 0 = never)", type: "number", min: 0, max: 3600, step: 1 },
      { path: "model_path", label: "Model file path" },
      { path: "advanced.diagnostics", label: "Metadata diagnostics (console only)", type: "checkbox" },
    ],
  },
  {
    id: "shortcuts",
    title: "Shortcuts & delivery",
    rows: [
      { path: "shortcut", label: "Dictation shortcut", placeholder: "Not set" },
      { path: "shortcut_mode", label: "Shortcut mode", options: [["toggle", "Press to start / stop"], ["hold", "Hold to speak · release to deliver"]] },
      { custom: "shortcut-permission" },
      { path: "cancel_key", label: "Cancel key", options: [["Escape", "Escape · in-app only"], ["Control+Escape", "Ctrl+Escape · global where supported"], ["Alt+Escape", "Alt+Escape · global where supported"]] },
      { path: "advanced.desktop_enabled", label: "Type into other apps", type: "checkbox" },
      { path: "advanced.x11_keyboard_enabled", label: "X11 keyboard delivery (no system permission exists)", type: "checkbox" },
      { custom: "desktop-permission" },
    ],
  },
  {
    id: "appearance-history",
    title: "Appearance & History",
    rows: [
      { path: "theme", label: "Theme", options: [["auto", "Auto (match system)"], ["dark", "Dark"], ["light", "Light"]] },
      { path: "accent_hue", label: "Accent color", type: "range", min: 0, max: 360, step: 1 },
      { path: "history_limit", label: "History limit", options: [["3", "3"], ["5", "5"], ["10", "10"], ["20", "20"], ["100", "100"], ["0", "Unlimited"]] },
      { custom: "clear-history" },
    ],
  },
  {
    id: "api",
    title: "Local API",
    rows: [{ path: "advanced.api_enabled", label: "Enable local API", type: "checkbox" }],
    advanced: [
      { path: "advanced.api_port", label: "Port", type: "number", min: 1024, max: 65535, step: 1 },
      { path: "advanced.api_max_seconds", label: "Maximum audio per request (seconds)", type: "number", min: 1, max: 600, step: 1 },
      { custom: "api-token" },
      { note: "Loopback only. Clients send audio; they cannot control desktop input. Token changes apply when saved." },
    ],
  },
];

// Brief hover descriptions explaining what each setting does and its runtime impact.
const TIPS = {
  microphone: "Audio input device used for dictation. Changing it applies on the next session.",
  "advanced.backend": "Auto uses your GPU (Vulkan/Metal) for low latency and falls back to CPU once if GPU load fails. Reloads the model when changed.",
  "advanced.stream_preset": "Trades latency for accuracy on Parakeet models: Fast streams with 0.72 s lookahead, Balanced uses 1.6 s for reliable punctuation, Accurate uses 2.1 s.",
  "advanced.vad_gating": "Decodes only when speech is detected. Cuts idle CPU/GPU usage and finalizes utterances cleanly at pauses.",
  "advanced.cues_enabled": "Enables pause-delimited voice commands (finish, cancel, scratch that, delete last word). Off by default so ordinary words never trigger commands.",
  "advanced.cue.end_phrase": "Spoken alone after a pause, ends the current dictation session cleanly without sending Enter.",
  "advanced.cue.submit_phrase": "Spoken alone after a pause, ends dictation (and presses Enter when Voice submit is enabled).",
  "advanced.cue.cancel_phrase": "Spoken alone after a pause, aborts dictation and discards the in-app transcript.",
  "advanced.cue.pre_gap_ms": "Minimum silence before a phrase can be treated as a voice command. Higher values prevent accidental triggers mid-sentence.",
  "advanced.cue.confirm_ms": "Silence required after a voice command before it triggers. Higher values reduce false triggers at the cost of slower stop response.",
  "advanced.cue.text_grace_ms": "Time to wait for final speech recognition before deciding a pause-delimited phrase is not a command.",
  "advanced.cue.inactivity_ms": "Automatically stops a dictation session after this many milliseconds of continuous silence.",
  "advanced.cue.max_cue_ms": "Maximum spoken duration for a command phrase; longer speech is always dictated as normal text.",
  "advanced.vad_threshold": "Voice activity sensitivity (0.05–0.95). Higher values ignore background noise but may clip soft voices; lower values catch quiet speech.",
  "advanced.speech_hold_ms": "Keeps recording active briefly after speech stops. Reduces mid-word clipping but adds the same delay to pause detection.",
  "advanced.utterance_end_ms": "Silence duration that finalizes an utterance when voice commands are off. Shorter values commit text faster; longer values allow thinking pauses.",
  "advanced.max_session_seconds": "Hard safety cap for one dictation session so an unattended microphone never records indefinitely.",
  "advanced.diagnostics": "Prints recognition timing, real-time factor, and buffer stats to the console for troubleshooting. No transcript text is logged.",
  model_path: "Filesystem path to a compatible GGUF speech model file (Parakeet or Moonshine Streaming). Changing it reloads the engine.",
  "advanced.idle_unload_seconds": "Frees RAM/VRAM by unloading the model after this many idle seconds (0 keeps it loaded for instant startup).",
  shortcut: "Global key or chord to start/stop dictation from any app. Click Record shortcut, press a function key or combination, then Stop recording. Clear to disable.",
  shortcut_mode: "Toggle starts on one press and stops on the next (or silence). Hold records only while held and delivers text on release.",
  "shortcut-permission": "Re-requests desktop global shortcut authorization if your shortcut stops working outside Arxell.",
  cancel_key: "Key that aborts the active session. Bare Escape works in-app only; modified Escape works globally where supported.",
  "advanced.desktop_enabled": "Streams committed dictation directly into the focused third-party app (including browsers, editors, and safe printable text in terminals). Turning this off keeps dictation strictly in-app.",
  "advanced.smart_formatting": "Converts spoken punctuation ('exclamation point', 'question mark', 'new line', 'new paragraph', 'open quote') and spoken numbers ('one two three', 'twenty five dollars') into symbols and digits.",
  "advanced.spoken_submit_enabled": "When Voice commands are enabled, saying 'send', 'submit', 'enter', 'send it', or 'send message' after a pause (followed by at least 1 s of silence) presses Enter in chat/web apps. Resuming speech cancels it; always blocked in terminals.",
  sounds_enabled: "Plays a short, gentle ascending chime when recording starts and a matching descending chime when recording stops.",
  "advanced.x11_keyboard_enabled": "Opt-in XTest keyboard delivery for X11 sessions (which have no system permission dialog). Focus is verified before each chunk.",
  "desktop-permission": "Grants system keyboard/accessibility access so Arxell can type into other apps.",
  history_limit: "Maximum past transcriptions stored locally on disk. Lowering this permanently trims older entries; Unlimited caps at 10,000.",
  "clear-history": "Permanently deletes all saved past transcriptions while leaving your current active draft untouched.",
  theme: "Choose Dark mode, Light mode, or Auto to match your system appearance.",
  accent_hue: "Sets the app's accent color (or grayscale preset) across the active transcript box, active controls, and action buttons. Defaults to Black in dark mode and Light grey in light mode.",
  "advanced.api_enabled": "Starts a local loopback-only WebSocket transcription server for developer tools. Clients cannot control desktop typing.",
  "advanced.api_port": "Localhost TCP port for the local API server. Applies when saved.",
  "advanced.api_max_seconds": "Maximum audio length accepted in a single local API request.",
  "api-token": "Bearer token required by local API clients. Regenerating immediately disconnects existing clients.",
};

const MODEL_TIPS = {
  "parakeet-unified-en-0.6b": "High-accuracy English model with strong automatic punctuation and modest system requirements. (Recommended)",
  "moonshine-streaming-small": "Fast, compact English streaming model (~199 MB). Great balance of speed and accuracy on laptops or CPU-only systems.",
  "moonshine-streaming-tiny": "Ultra-lightweight, very fast English streaming model (~50 MB). Best for older systems or low-power laptops; slightly lower accuracy than Parakeet.",
  "parakeet-tdt-0.6b-v3": "High-accuracy multilingual model supporting 25 European languages with automatic language detection and punctuation (~485 MB).",
};

const HELP_ICON_SVG = '<svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true"><circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" stroke-width="1.25"/><path fill="none" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" d="M6.2 6.2a1.9 1.9 0 1 1 2.7 1.7c-.6.3-.9.7-.9 1.3"/><circle cx="8" cy="11.4" r=".75" fill="currentColor"/></svg>';
const WARN_ICON_SVG = '<svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.4" stroke-linejoin="round" d="M8 2.2 14.2 13H1.8L8 2.2Z"/><path fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" d="M8 6.1v3.2"/><circle cx="8" cy="11.3" r=".75" fill="currentColor"/></svg>';

function attachHelp(labelElement, tipKey) {
  const tip = TIPS[tipKey];
  if (!tip) return;
  const badge = document.createElement("span");
  badge.className = "help-badge";
  badge.tabIndex = 0;
  badge.setAttribute("role", "img");
  badge.setAttribute("aria-label", tip);
  badge.dataset.tip = tip;
  badge.innerHTML = HELP_ICON_SVG;
  labelElement.append(badge);
}

function get(object, path) { return path.split(".").reduce((value, key) => value[key], object); }
function set(object, path, value) {
  const parts = path.split(".");
  const key = parts.pop();
  parts.reduce((value, key) => value[key], object)[key] = value;
}
function field(path) { return document.getElementById(`setting-${path}`); }

function controlRow(entry) {
  const row = document.createElement("div");
  row.className = "setting-row";

  if (entry.note) {
    const note = document.createElement("p");
    note.className = "card-note";
    note.innerHTML = entry.note;
    row.appendChild(note);
    return row;
  }
  if (entry.custom === "shortcut-permission") {
    row.id = "shortcut-permission-row";
    const label = document.createElement("span");
    label.textContent = "Global shortcut permission";
    attachHelp(label, "shortcut-permission");
    const button = document.createElement("button");
    button.type = "button";
    button.id = "shortcut-permission";
    button.textContent = "Authorize / retry";
    button.addEventListener("click", () => action(async () => {
      await flushSettings();
      await invoke("reauthorize_shortcut");
      message("Check the system shortcut permission dialog if one appears.");
    }));
    row.append(label, button);
    return row;
  }
  if (entry.custom === "desktop-permission") {
    const label = document.createElement("span");
    label.textContent = "System keyboard access";
    attachHelp(label, "desktop-permission");
    const actions = document.createElement("span");
    actions.className = "inline";
    actions.innerHTML = '<span id="desktop-keyboard-status" role="status"></span><button type="button" id="desktop-permission">Grant access</button><button type="button" id="desktop-refresh">Refresh status</button>';
    row.append(label, actions);
    return row;
  }
  if (entry.custom === "clear-history") {
    const label = document.createElement("span");
    label.textContent = "History";
    attachHelp(label, "clear-history");
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "Clear all";
    button.addEventListener("click", () => action(async () => {
      const confirmed = await confirmAction({
        title: "Clear transcription history",
        body: "Permanently delete all saved past transcriptions? Your current active transcript will be kept.",
        confirmLabel: "Clear all",
      });
      if (!confirmed) return;
      queueHistory(async () => {
        await clearHistory();
        expandedHistory.clear();
        historyCount = 50;
        await renderHistory();
        message("Transcription history cleared.");
      });
    }));
    row.append(label, button);
    return row;
  }
  if (entry.custom === "api-token") {
    const label = document.createElement("span");
    label.textContent = "Access token";
    attachHelp(label, "api-token");
    const actions = document.createElement("span");
    actions.className = "inline";
    actions.innerHTML = '<button type="button" id="copy-token">Copy token</button><button type="button" id="regenerate-token">Regenerate</button>';
    row.append(label, actions);
    return row;
  }

  const label = document.createElement("label");
  label.htmlFor = `setting-${entry.path}`;
  label.textContent = entry.label;
  attachHelp(label, entry.path);
  const control = document.createElement(entry.options ? "select" : "input");
  control.id = label.htmlFor;
  if (entry.options) {
    for (const [value, name] of entry.options) control.add(new Option(name, value));
  } else {
    control.type = entry.type ?? "text";
    if (control.type === "number" || control.type === "range") {
      Object.assign(control, { min: entry.min, max: entry.max, step: entry.step, required: true });
    }
    if (control.type === "text") {
      control.autocomplete = "off";
      control.spellcheck = false;
      if (entry.placeholder) control.placeholder = entry.placeholder;
    }
  }
  if (entry.path === "accent_hue") {
    control.className = "hue-slider";
    control.addEventListener("input", () => applyAccentHue(control.value));
    const wrap = document.createElement("div");
    wrap.className = "hue-control";
    const makeChip = (value, name, cls) => {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = `hue-chip ${cls}`;
      btn.dataset.accentValue = String(value);
      btn.setAttribute("aria-label", name);
      btn.setAttribute("aria-pressed", "false");
      btn.title = name;
      btn.addEventListener("click", () => {
        applyAccentHue(value);
        settingsDirty = true;
        scheduleSave();
      });
      return btn;
    };
    const noneChip = makeChip(365, "None (no box background or border)", "hue-chip-none");
    noneChip.innerHTML = '<svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><circle cx="8" cy="8" r="5.5" fill="none" stroke="currentColor" stroke-width="1.4"/><path fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" d="M4.2 11.8 11.8 4.2"/></svg>';
    wrap.append(
      makeChip(361, "Black theme", "hue-chip-black"),
      makeChip(362, "Dark grey theme", "hue-chip-dark-grey"),
      control,
      makeChip(363, "Light grey theme", "hue-chip-light-grey"),
      makeChip(364, "White theme", "hue-chip-white"),
      noneChip,
    );
    row.append(label, wrap);
  } else if (entry.path === "advanced.stream_preset") {
    const wrap = document.createElement("div");
    wrap.className = "control-with-badge";
    const note = document.createElement("span");
    note.id = "stream-preset-note";
    note.className = "warn-badge";
    note.tabIndex = 0;
    note.hidden = true;
    note.setAttribute("role", "img");
    const tip = "Not available for this model. Speed vs. accuracy applies to Parakeet models only; Moonshine uses fixed low-latency streaming.";
    note.setAttribute("aria-label", tip);
    note.dataset.tip = tip;
    note.innerHTML = WARN_ICON_SVG;
    wrap.append(control, note);
    row.append(label, wrap);
  } else if (entry.path === "shortcut") {
    row.classList.add("shortcut-row");
    const actions = document.createElement("div");
    actions.className = "shortcut-controls";
    const button = document.createElement("button");
    button.type = "button";
    button.id = "record-shortcut";
    button.textContent = "Record shortcut";
    button.setAttribute("aria-pressed", "false");
    button.setAttribute("aria-describedby", "shortcut-hint");
    control.setAttribute("aria-describedby", "shortcut-hint");
    actions.append(control, button);
    const hint = document.createElement("p");
    hint.id = "shortcut-hint";
    hint.className = "shortcut-hint";
    hint.setAttribute("role", "status");
    hint.hidden = true;
    hint.textContent = "";
    row.append(label, actions, hint);
  } else row.append(label, control);
  return row;
}

function renderSettings() {
  const host = $("#settings-groups");
  for (const section of SECTIONS) {
    const group = document.createElement("section");
    group.className = "group";
    group.id = `group-${section.id}`;

    const head = document.createElement("div");
    head.className = "group-head";
    const title = document.createElement("h2");
    title.textContent = section.title;
    head.append(title);

    const card = document.createElement("div");
    card.className = "card";
    const basic = document.createElement("div");
    basic.className = "basic-rows";
    for (const entry of section.rows) basic.append(controlRow(entry));
    card.append(basic);

    if (section.advanced?.length) {
      const drawer = document.createElement("div");
      drawer.className = "advanced-rows";
      drawer.hidden = true;
      for (const entry of section.advanced) drawer.append(controlRow(entry));
      const toggle = document.createElement("button");
      toggle.type = "button";
      toggle.className = "advanced-toggle";
      toggle.setAttribute("aria-expanded", "false");
      toggle.innerHTML = 'Show Advanced <svg class="chevron" viewBox="0 0 12 12" width="12" height="12" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" d="m3 4.5 3 3 3-3"/></svg>';
      toggle.addEventListener("click", () => {
        const open = drawer.hidden;
        drawer.hidden = !open;
        toggle.setAttribute("aria-expanded", String(open));
        toggle.firstChild.textContent = open ? "Hide Advanced " : "Show Advanced ";
      });
      head.append(toggle);
      card.append(drawer);
    }
    group.append(head, card);
    host.append(group);
  }
}
renderSettings();

// One lightweight tooltip reused by every setting title.
const tooltip = document.createElement("div");
tooltip.className = "tooltip";
tooltip.hidden = true;
document.body.append(tooltip);
function showTip(target) {
  const text = target.dataset.tip;
  if (!text) return;
  tooltip.textContent = text;
  tooltip.hidden = false;
  const rect = target.getBoundingClientRect();
  tooltip.style.left = `${Math.max(8, Math.min(rect.left, window.innerWidth - tooltip.offsetWidth - 8))}px`;
  const below = rect.bottom + 6;
  const above = rect.top - tooltip.offsetHeight - 6;
  tooltip.style.top = `${below + tooltip.offsetHeight > window.innerHeight - 8 && above >= 8 ? above : below}px`;
}
let pinnedTipTarget = null;
document.addEventListener("mouseover", (event) => {
  const target = event.target.closest?.("[data-tip]");
  if (target) showTip(target);
});
document.addEventListener("mouseout", (event) => {
  if (event.target.closest?.("[data-tip]") && !pinnedTipTarget) tooltip.hidden = true;
});
document.addEventListener("click", (event) => {
  const badge = event.target.closest?.("#model-help[data-tip]");
  if (badge) {
    event.stopPropagation();
    if (pinnedTipTarget === badge && !tooltip.hidden) {
      pinnedTipTarget = null;
      tooltip.hidden = true;
    } else {
      pinnedTipTarget = badge;
      showTip(badge);
    }
    return;
  }
  if (pinnedTipTarget) {
    pinnedTipTarget = null;
    tooltip.hidden = true;
  }
});
document.addEventListener("focusin", (event) => {
  const target = event.target.closest?.("[data-tip]");
  if (target) showTip(target);
});
document.addEventListener("focusout", (event) => {
  if (event.target.closest?.("[data-tip]") && !pinnedTipTarget) tooltip.hidden = true;
});
window.addEventListener("scroll", () => { pinnedTipTarget = null; tooltip.hidden = true; }, true);

const ALL_ROWS = SECTIONS.flatMap((section) => [...section.rows, ...(section.advanced ?? [])]).filter((entry) => entry.path);


let deliveryFailure = null;
let desktopPlatform = "";
let desktopKeyboardReady = false;
function message(text = "", error = false) {
  const failure = text ? null : deliveryFailure;
  const element = $("#message");
  element.textContent = failure?.message ?? text;
  element.title = failure?.detail || element.textContent;
  if (failure?.stage) {
    element.title += ` [${failure.stage}: ${failure.accepted_characters ?? 0} accepted by transport; ${failure.uncertain_characters ?? 0} uncertain; ${failure.unattempted_characters ?? 0} not attempted at failure]`;
  }
  element.hidden = !element.textContent;
  const dismiss = $("#message-dismiss");
  if (dismiss) dismiss.hidden = !element.textContent;
  const softNotice = Boolean(failure && failure.stage === "discovery" && !/grant (keyboard )?access|keyboard access/i.test(failure.detail || ""));
  element.classList.toggle("error", error || (Boolean(failure) && !softNotice));
  element.classList.toggle("notice", softNotice);
}
function showDeliveryFailure(failure = null) {
  const desktopDisabled = Boolean(configuration && !configuration.advanced?.desktop_enabled);
  const effective = desktopDisabled ? null : failure;
  deliveryFailure = effective;
  message();
  const panel = $("#delivery-panel");
  const text = $("#delivery-message");
  const grant = $("#delivery-grant-access");
  if (!panel || !text) return;
  const needsGrant = Boolean(
    effective && /grant (keyboard )?access|keyboard access/i.test(effective.detail || ""),
  );
  if (!needsGrant) {
    panel.hidden = true;
    text.textContent = "";
    if (grant) grant.hidden = true;
    syncTopBannersLayout();
    return;
  }
  text.textContent = effective.detail ? `${effective.message} ${effective.detail}` : effective.message;
  if (grant) {
    grant.hidden = false;
    grant.disabled = false;
  }
  panel.hidden = false;
  syncTopBannersLayout();
}
$("#message-dismiss")?.addEventListener("click", () => {
  if (deliveryFailure) showDeliveryFailure(null);
  else message("");
});
$("#recovery-dismiss")?.addEventListener("click", () => {
  const panel = $("#recovery-panel");
  if (panel) panel.hidden = true;
  syncTopBannersLayout();
});
$("#delivery-dismiss")?.addEventListener("click", () => {
  showDeliveryFailure(null);
});
function shortStateLabel(label) {
  const lower = String(label || "").toLowerCase();
  if (lower.startsWith("ready")) return "(ready)";
  if (lower.includes("listening") || lower.includes("active")) return "(listening)";
  if (lower.includes("loading")) return "(loading…)";
  if (lower.includes("starting")) return "(starting…)";
  if (lower.includes("stopping")) return "(stopping…)";
  if (lower.includes("finishing")) return "(finishing…)";
  if (lower.includes("cancell")) return "(cancelled)";
  if (lower.includes("setup")) return "(setup)";
  if (lower.includes("no model")) return "(no model)";
  if (lower.includes("error") || lower.includes("not ready") || lower.includes("failed")) return "(error)";
  return `(${lower || "status"})`;
}
function state(label, kind = "") {
  const light = $("#state-label");
  const text = $("#state-text");
  if (text) text.textContent = shortStateLabel(label);
  const tone = kind || (/loading|starting|stopping|finishing|cancell|preview/i.test(label)
    ? "warn"
    : /no model|not ready|error|setup|failed/i.test(label) ? "bad" : "ok");
  light.className = `status-light ${tone}`;
  light.title = label;
  light.setAttribute("aria-label", label);
}

// Ready means the model AND every enabled access requirement are verified.
function refreshStatus() {
  if (active) return; // a live session owns the status
  if (modelState === "loading") { state("Loading model", "warn"); return; }
  if (!permissionSetup?.ready) { state("Setup required", "warn"); return; }
  if (modelState === "ready") state(configuration?.advanced.desktop_enabled ? "Ready" : "Ready · in-app only", "ok");
  else state("No model loaded", "bad");
}

let modelHint = false;
function applyModelState(next, name) {
  loadedModel(name);
  modelState = next || "missing";
  modelSetup?.setModelState(modelState);
  if ((modelState === "missing" || modelState === "error") && !restartPending && !restartInProgress) {
    if (downloading) message("Downloading the speech model…"); // Progress lives in the setup panel.
    else message(modelState === "missing"
      ? "No model loaded. Use Download or Verify in Settings."
      : "Model failed to load. Check the file path in Settings.", true);
    modelHint = true;
  } else if (modelHint && !restartPending && !restartInProgress) {
    message();
    modelHint = false;
  }
  refreshStatus();
  controls();
}
function resizeTranscript() {
  if ($("#dictation").hidden) return;
  const following = transcript.scrollHeight - transcript.scrollTop - transcript.clientHeight < 30;
  transcript.style.height = "auto";
  const available = $("#dictation").clientHeight;
  const maximum = Math.max(93, available * (historyVisible ? .5 : 1) - 76);
  transcript.style.height = `${Math.min(transcript.scrollHeight, maximum)}px`;
  if (active && following) transcript.scrollTop = transcript.scrollHeight;
}

function applyTranscript(text) {
  const next = typeof text === "string" ? text : "";
  if (resumePrefix) {
    const addition = next.replace(/^\s+/, "");
    transcript.value = addition ? `${resumePrefix}${addition}` : resumePrefix;
  } else {
    transcript.value = next;
  }
  resizeTranscript();
}

function controls() {
  const record = $("#dictate");
  const canStart = Boolean(permissionSetup?.ready && modelState === "ready");
  record.disabled = !invoke || !configuration || initializing || pending || Boolean(shortcutRecorder?.locked) || (!active && !canStart);
  record.classList.toggle("active", active);
  record.setAttribute("aria-pressed", String(active));
  const label = active ? "Stop dictation" : "Start dictation";
  record.setAttribute("aria-label", label);
  record.title = label;
  $("#cancel").hidden = !active;
  $("#cancel").title = configuration?.advanced.desktop_enabled ? "Cancel: already typed desktop text will remain" : "Cancel dictation";
  const hasText = Boolean(transcript.value.trim());
  $("#copy").disabled = !hasText;
  $("#save").disabled = !hasText;
  const resume = $("#resume");
  resume.hidden = false;
  resume.disabled = !hasText || active || pending || initializing || !invoke || !configuration || !canStart;
  document.querySelectorAll(".history-resume").forEach((button) => {
    button.disabled = active || pending || initializing || !invoke || !configuration || !canStart;
  });
  transcript.readOnly = active;
  $("#settings-fields").disabled = active || initializing || !configuration || Boolean(permissionSetup?.busy);
  const headerModel = $("#loaded-model");
  if (headerModel) headerModel.disabled = active || pending || initializing || downloading || !invoke || !modelCatalogue.length || Boolean(permissionSetup?.busy);
  field("advanced.desktop_enabled").disabled = !desktopAvailable;
  const presetField = field("advanced.stream_preset");
  const presetNote = $("#stream-preset-note");
  if (presetField) {
    const selectedModel = findSelectedModel();
    const isMoonshine = Boolean(selectedModel?.id?.startsWith("moonshine") || /moonshine/i.test(configuration?.model_path || ""));
    presetField.disabled = isMoonshine;
    if (presetNote) presetNote.hidden = !isMoonshine;
  }
  if (!active) updateMicMeter(0);
  else {
    const meter = $("#mic-meter");
    if (meter) meter.hidden = false;
  }
  shortcutRecorder?.sync();
}

function stampTranscript(date = new Date().toISOString()) {
  const time = $("#timestamp");
  if (!time) return;
  const now = new Date(date);
  const two = (value) => String(value).padStart(2, "0");
  time.textContent = `${two(now.getMonth() + 1)}/${two(now.getDate())} ${two(now.getHours())}:${two(now.getMinutes())}`;
  time.dateTime = now.toISOString();
}

function closeModelMenu() {
  const menu = $("#model-menu");
  const trigger = $("#loaded-model");
  if (menu) menu.hidden = true;
  if (trigger) trigger.setAttribute("aria-expanded", "false");
}
function findSelectedModel() {
  if (!modelCatalogue.length) return null;
  const configured = (configuration?.model_path || "").trim();
  if (!configured) return modelCatalogue[0];
  const exact = modelCatalogue.find((model) => model.path === configured);
  if (exact) return exact;
  const base = configured.split(/[\\/]/).pop();
  return modelCatalogue.find((model) => model.path.split(/[\\/]/).pop() === base) ?? null;
}
function selectModelById(modelId) {
  closeModelMenu();
  if (!invoke || !modelId || modelId === "__custom__") return;
  const target = modelCatalogue.find((entry) => entry.id === modelId);
  if (!target) return;
  action(async () => {
    try {
      await flushSettings();
      const updated = await invoke("select_model", { modelId });
      configuration = updated;
      const advancedPath = field("model_path");
      if (advancedPath) advancedPath.value = configuration.model_path;
      await refreshCatalogue();
      await modelSetup.refresh();
      if (target.installed) {
        message(`Switching to ${target.name}…`);
      } else {
        message();
      }
    } catch (error) {
      syncModelDropdowns();
      throw error;
    }
  });
}
function syncModelDropdowns() {
  const trigger = $("#loaded-model");
  const menu = $("#model-menu");
  const selected = findSelectedModel();
  if (trigger) {
    const label = selected?.name || loadedModelName || "No model loaded";
    trigger.textContent = label;
    trigger.title = label;
  }
  const help = $("#model-help");
  if (help) {
    const tip = selected ? (MODEL_TIPS[selected.id] || "Custom local GGUF speech model.") : "";
    help.hidden = !tip;
    if (tip) {
      help.dataset.tip = tip;
      help.setAttribute("aria-label", tip);
    }
  }
  if (menu) {
    menu.replaceChildren();
    for (const model of modelCatalogue) {
      const item = document.createElement("button");
      item.type = "button";
      item.className = "model-option";
      item.setAttribute("role", "option");
      item.setAttribute("aria-selected", String(Boolean(selected && selected.id === model.id)));
      const name = document.createElement("span");
      name.className = "model-option-name";
      name.textContent = model.name;
      item.append(name);
      if (!model.installed) {
        const dl = document.createElement("span");
        dl.className = "model-option-download";
        dl.textContent = "Download Now ⤓";
        item.append(dl);
      }
      item.addEventListener("click", () => selectModelById(model.id));
      menu.append(item);
    }
  }
}
function loadedModel(name) {
  loadedModelName = name || "";
  syncModelDropdowns();
  if (!name) $("#backend").textContent = "";
}
function formatShortcut(value) {
  const parts = String(value || "").split("+").map((part) => {
    const trimmed = part.trim();
    if (desktopPlatform === "macOS" && /^super$/i.test(trimmed)) return "⌘";
    return trimmed;
  }).filter(Boolean);
  return parts.length ? parts.join(" + ") : "None";
}
function updateMicMeter(level = 0) {
  const meter = $("#mic-meter");
  if (!meter) return;
  meter.hidden = !active;
  if (!active) return;
  const weights = [0.55, 1.0, 0.85, 0.45];
  meter.querySelectorAll("i").forEach((bar, idx) => {
    const h = Math.max(3, Math.round(3 + level * weights[idx] * 11));
    bar.style.height = `${h}px`;
  });
}

function updateShortcutLabel() {
  const label = $("#shortcut-label");
  if (!label) return;
  const configured = Boolean(configuration?.shortcut?.trim());
  label.textContent = configured
    ? `Shortcut: ${formatShortcut(configuration.shortcut)}`
    : "No shortcut · set in Settings";
  label.classList.toggle("actionable", !configured);
  label.title = configured ? "Global dictation shortcut" : "Click to set a global shortcut in Settings";
}
$("#shortcut-label")?.addEventListener("click", () => {
  if (!configuration?.shortcut?.trim() && $("#settings").hidden) {
    $("#settings-toggle").click();
  }
});
let audioCtx = null;
function playCueSound(kind) {
  if (configuration?.sounds_enabled === false) return;
  try {
    const AudioCtor = window.AudioContext || window.webkitAudioContext;
    if (!AudioCtor) return;
    if (!audioCtx) audioCtx = new AudioCtor();
    if (audioCtx.state === "suspended") audioCtx.resume().catch(() => {});
    const now = audioCtx.currentTime + 0.005;
    // Short, chill two-note chime (~0.21 s): ascending on start, descending on stop.
    const notes = kind === "start"
      ? [[523.25, 0, 0.11], [698.46, 0.072, 0.135]]
      : [[659.25, 0, 0.10], [493.88, 0.072, 0.145]];
    const peak = kind === "start" ? 0.10 : 0.085;
    for (const [freq, offset, dur] of notes) {
      const osc = audioCtx.createOscillator();
      const gain = audioCtx.createGain();
      osc.type = "sine";
      osc.frequency.setValueAtTime(freq, now + offset);
      gain.gain.setValueAtTime(0.0001, now + offset);
      gain.gain.linearRampToValueAtTime(peak, now + offset + 0.012);
      gain.gain.exponentialRampToValueAtTime(0.0001, now + offset + dur);
      osc.connect(gain);
      gain.connect(audioCtx.destination);
      osc.start(now + offset);
      osc.stop(now + offset + dur + 0.01);
    }
  } catch { /* ignore when audio output is unavailable */ }
}
field("sounds_enabled")?.addEventListener("change", (event) => {
  if (event.currentTarget.checked) playCueSound("start");
});
field("advanced.spoken_submit_enabled")?.addEventListener("change", (event) => {
  if (event.currentTarget.checked) {
    const cues = field("advanced.cues_enabled");
    if (cues && !cues.checked) {
      cues.checked = true;
      message("Enabled Spoken controls for spoken submit.");
    }
  }
});
field("theme")?.addEventListener("change", (event) => {
  applyThemeMode(event.currentTarget.value);
});
function confirmAction({ title = "Confirm", body = "", confirmLabel = "Confirm" } = {}) {
  const dialog = $("#confirm-dialog");
  if (!dialog || typeof dialog.showModal !== "function") {
    return Promise.resolve(window.confirm(body));
  }
  $("#confirm-title").textContent = title;
  $("#confirm-body").textContent = body;
  $("#confirm-ok").textContent = confirmLabel;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      $("#confirm-ok").removeEventListener("click", onConfirm);
      $("#confirm-cancel").removeEventListener("click", onCancel);
      $("#confirm-close").removeEventListener("click", onCancel);
      dialog.removeEventListener("cancel", onDialogCancel);
      if (dialog.open) dialog.close();
      resolve(result);
    };
    const onConfirm = () => finish(true);
    const onCancel = () => finish(false);
    const onDialogCancel = (event) => { event.preventDefault(); finish(false); };
    $("#confirm-ok").addEventListener("click", onConfirm);
    $("#confirm-cancel").addEventListener("click", onCancel);
    $("#confirm-close").addEventListener("click", onCancel);
    dialog.addEventListener("cancel", onDialogCancel);
    if (!dialog.open) dialog.showModal();
  });
}
function closeMacosDesktopModal({ revert = false } = {}) {
  const dialog = $("#macos-permission-dialog");
  if (revert) {
    const input = field("advanced.desktop_enabled");
    if (input) input.checked = false;
  }
  if (dialog?.open) dialog.close();
}
function openMacosDesktopModal() {
  const dialog = $("#macos-permission-dialog");
  const confirmButton = $("#macos-permission-confirm");
  if (confirmButton) {
    confirmButton.textContent = desktopKeyboardReady ? "Enable" : "Enable & Request Access";
  }
  if (dialog && typeof dialog.showModal === "function") {
    if (!dialog.open) dialog.showModal();
  } else {
    settingsDirty = true;
    scheduleSave();
  }
}
field("advanced.desktop_enabled")?.addEventListener("change", (event) => {
  const input = event.currentTarget;
  if (!input.checked) {
    showDeliveryFailure(null);
    return;
  }
  if (desktopPlatform === "macOS") {
    event.stopPropagation();
    openMacosDesktopModal();
  }
});
$("#macos-permission-cancel")?.addEventListener("click", () => closeMacosDesktopModal({ revert: true }));
$("#macos-permission-close")?.addEventListener("click", () => closeMacosDesktopModal({ revert: true }));
$("#macos-permission-dialog")?.addEventListener("cancel", (event) => {
  event.preventDefault();
  closeMacosDesktopModal({ revert: true });
});
$("#macos-permission-confirm")?.addEventListener("click", () => action(async () => {
  closeMacosDesktopModal({ revert: false });
  settingsDirty = true;
  await enqueueSave({ announce: true, force: true });
  if (!desktopKeyboardReady && invoke) {
    message("Requesting Accessibility access. Complete the macOS prompt if one appears.");
    const status = await invoke("prepare_desktop");
    desktopKeyboardReady = Boolean(status.keyboard_ready);
    if (status.keyboard_ready) showDeliveryFailure(null);
    message(status.keyboard_ready ? "Accessibility access granted." : status.message);
    await permissionSetup?.refresh();
  }
}));
function showSettings() {
  for (const entry of ALL_ROWS) {
    if (entry.path === "accent_hue") continue;
    const raw = get(configuration, entry.path);
    if (entry.type === "checkbox") field(entry.path).checked = raw;
    else if (entry.path === "theme") field(entry.path).value = raw ?? "auto";
    else field(entry.path).value = raw;
  }
  applyThemeMode(configuration.theme ?? "auto");
  applyAccentHue(configuration.accent_hue);
  updateShortcutLabel();
  controls();
}
function readSettings() {
  const next = structuredClone(configuration);
  next.history_visible = historyVisible;
  for (const entry of ALL_ROWS) {
    const element = field(entry.path);
    const value = entry.path === "accent_hue" ? activeAccentValue
      : entry.path === "theme" ? (element.value || "auto")
      : entry.path === "shortcut" && shortcutRecorder?.recording ? configuration.shortcut
      : entry.type === "checkbox" ? element.checked : typeof get(next, entry.path) === "number" ? Number(element.value) : element.value.trim();
    set(next, entry.path, value);
  }
  return next;
}
function settingsNeedRestart(before, after) {
  return before.model_path !== after.model_path || before.advanced.backend !== after.advanced.backend;
}
function enqueueSave(options) {
  const run = saveChain.catch(() => {}).then(() => saveSettings(options));
  saveChain = run.catch(() => {});
  return run;
}
async function saveSettings({ announce = true, force = false } = {}) {
  if (!invoke || !configuration) return;
  if (active) throw new Error("Stop dictation before changing settings.");
  const next = readSettings();
  if (!force && JSON.stringify(next) === JSON.stringify(configuration)) {
    settingsDirty = false;
    if (announce) message("Settings saved.");
    return;
  }
  const desktopNewlyEnabled = !configuration.advanced.desktop_enabled && next.advanced.desktop_enabled;
  const microphoneChanged = configuration.microphone !== next.microphone;
  const restart = settingsNeedRestart(configuration, next);
  const previousRestart = restartPending;
  if (restart) restartPending = true;
  try {
    await invoke("save_settings", { settings: next });
  } catch (error) {
    restartPending = previousRestart;
    throw error;
  }
  const limitChanged = configuration.history_limit !== next.history_limit;
  const themeChanged = configuration.theme !== next.theme;
  configuration = next;
  if (!next.advanced.desktop_enabled) {
    showDeliveryFailure(null);
  }
  if (themeChanged && next.theme === "auto") {
    await syncSystemTheme();
  }
  if (limitChanged) queueHistory(async () => {
    await trimHistory(configuration.history_limit);
    await renderHistory();
  });
  updateShortcutLabel();
  if (JSON.stringify(readSettings()) === JSON.stringify(next)) settingsDirty = false;
  controls();
  await refreshCatalogue();
  await permissionSetup?.refresh();
  const desktopRequiresSetup = permissionSetup?.report?.checks.some(check => check.id === "desktop" && check.required && !check.ready);
  if (microphoneChanged || (desktopNewlyEnabled && desktopRequiresSetup)) {
    setTimeout(() => permissionSetup?.run(), 0);
  }
  if (announce) {
    message(restartPending
      ? "Settings saved · session will restart, please wait."
      : "Settings saved.");
  }
}
function scheduleSave() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(() => {
    saveTimer = 0;
    enqueueSave({ announce: true }).catch((error) => message(String(error), true));
  }, 250);
}
async function flushSettings() {
  if (settingsDirty || saveTimer) {
    clearTimeout(saveTimer);
    saveTimer = 0;
    await enqueueSave({ announce: true, force: true });
  } else {
    await saveChain;
  }
  if (!restartPending) return;
  restartPending = false;
  restartInProgress = true;
  message("Settings saved · session will restart, please wait.");
  invoke("preload_model").catch((error) => {
    restartInProgress = false;
    message(String(error), true);
  });
}
async function refreshCatalogue() {
  if (!invoke || !configuration) return;
  modelCatalogue = await invoke("model_catalogue").catch(() => modelCatalogue);
  syncModelDropdowns();
  controls();
}
async function action(fn) {
  try { await fn(); } catch (error) { message(String(error), true); }
}

shortcutRecorder = new ShortcutRecorder({
  input: field("shortcut"), button: $("#record-shortcut"), hint: $("#shortcut-hint"), fieldset: $("#settings-fields"),
  saved: () => configuration?.shortcut || "",
  begin: async () => { await flushSettings(); await invoke("begin_shortcut_capture"); },
  end: () => invoke("end_shortcut_capture"),
  commit: async () => { settingsDirty = true; await flushSettings(); },
  changed: controls,
  error: error => message(String(error), true),
});

permissionSetup = new PermissionSetup({
  invoke, before: flushSettings,
  changed: () => {
    refreshStatus(); controls();
    updateKeyboardStatus();
    syncTopBannersLayout();
    if (active && !pending && !permissionSetup.ready) stopSession();
  },
  notice: text => message(text),
  error: error => message(`Last setup attempt failed: ${error}`, true),
});
modelSetup = new ModelSetup({
  invoke, before: flushSettings,
  changed: () => { downloading = modelSetup.downloading || modelSetup.requesting; permissionSetup.render(); controls(); },
  error: error => message(String(error), true),
});
permissionSetup.model = modelSetup;
const recovery = new TranscriptRecovery({
  saveDraft, replaceDraft,
  error: error => {
    $("#recovery-panel").hidden = false;
    $("#recovery-message").textContent = `Local recovery could not be saved: ${error}. Keep this window open; copy or export important text, then retry.`;
    syncTopBannersLayout();
  },
  saved: () => {
    $("#recovery-panel").hidden = true;
    syncTopBannersLayout();
  },
});
$("#retry-recovery").addEventListener("click", () => recovery.retry());
window.addEventListener("pagehide", () => recovery.flush());
document.addEventListener("visibilitychange", () => { if (document.hidden) recovery.flush(); });

let pinnedOnTop = false;
let savedHistoryHeight = null;
let lastCompactTargetHeight = null;
const NO_HISTORY_HEIGHT = 210;

function topBannersHeight() {
  const container = $("#notifications");
  return container ? Math.ceil(container.getBoundingClientRect().height) : 0;
}
function syncTopBannersLayout() {
  if (!historyVisible && $("#settings")?.hidden && invoke) {
    const target = NO_HISTORY_HEIGHT + topBannersHeight();
    if (target !== lastCompactTargetHeight) {
      syncHistoryWindowHeight(false);
    }
  }
  resizeTranscript();
}

async function syncHistoryWindowHeight(showHistory) {
  if (!invoke || !$("#settings").hidden) return;
  const width = Math.max(window.innerWidth || 720, 360);
  try {
    if (!showHistory) {
      const targetHeight = NO_HISTORY_HEIGHT + topBannersHeight();
      if ((window.innerHeight || 0) > targetHeight + 40) {
        savedHistoryHeight = window.innerHeight;
      }
      lastCompactTargetHeight = targetHeight;
      await invoke("set_window_size", { width, height: targetHeight });
    } else {
      lastCompactTargetHeight = null;
      const height = Math.max(savedHistoryHeight || 520, 360);
      await invoke("set_window_size", { width, height });
    }
  } catch { /* ignore in browser preview or unsupported WM */ }
}

$("#pin-toggle")?.addEventListener("click", () => action(async () => {
  const next = !pinnedOnTop;
  if (invoke) {
    pinnedOnTop = await invoke("set_always_on_top", { pinned: next });
  } else {
    pinnedOnTop = next;
  }
  const btn = $("#pin-toggle");
  if (btn) {
    btn.setAttribute("aria-pressed", String(pinnedOnTop));
    btn.title = pinnedOnTop ? "Unpin from top" : "Keep on top";
  }
}));

$("#settings-toggle").addEventListener("click", () => {
  shortcutRecorder.cancel();
  const opening = $("#settings").hidden;
  $("#settings").hidden = !opening;
  $("#dictation").hidden = opening;
  $("#settings-toggle").setAttribute("aria-expanded", String(opening));
  if (opening) {
    refreshInputDevices().catch(() => {});
    if (!historyVisible && invoke) {
      const width = Math.max(window.innerWidth || 720, 480);
      invoke("set_window_size", { width, height: Math.max(savedHistoryHeight || 520, 440) }).catch(() => {});
    }
    return;
  }
  if (!historyVisible) syncHistoryWindowHeight(false);
  resizeTranscript();
  action(flushSettings);
});
$("#loaded-model")?.addEventListener("click", (event) => {
  event.stopPropagation();
  const menu = $("#model-menu");
  const trigger = $("#loaded-model");
  if (!menu || !trigger || trigger.disabled) return;
  const opening = menu.hidden;
  menu.hidden = !opening;
  trigger.setAttribute("aria-expanded", String(opening));
});
document.addEventListener("click", (event) => {
  if (!event.target.closest?.(".model-picker")) closeModelMenu();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape") {
    closeModelMenu();
    if (pinnedTipTarget) { pinnedTipTarget = null; tooltip.hidden = true; }
  }
});
$("#settings-form").addEventListener("change", (event) => {
  if (!event.target.closest?.("#settings-groups")) return;
  settingsDirty = true;
  scheduleSave();
});
$("#settings-form").addEventListener("submit", (event) => {
  event.preventDefault();
  action(flushSettings);
});
async function startSession(resume, entry) {
  if (!invoke || initializing || pending || active || shortcutRecorder?.locked || !permissionSetup.ready || modelState !== "ready") return;
  const prefix = entry?.text ?? transcript.value;
  resumingCurrent = resume && !entry;
  if (resume) {
    if (!prefix.trim()) return;
    resumePrefix = /\s$/.test(prefix) ? prefix : `${prefix} `;
    resumeOriginal = prefix;
  } else {
    resumePrefix = "";
    resumeOriginal = "";
  }
  pending = true;
  active = true;
  message();
  state("Starting");
  controls();
  try {
    const id = await invoke("start_dictation");
    sessionId = Math.max(sessionId, id);
  } catch (error) {
    active = false;
    resumePrefix = "";
    resumingCurrent = false;
    resumeOriginal = "";
    state("Not ready");
    message(String(error), true);
  } finally { pending = false; controls(); }
}

async function stopSession() {
  if (!invoke || pending || !active) return;
  pending = true;
  state("Stopping…");
  controls();
  try { await invoke("stop_dictation"); }
  catch (error) { state("Not ready"); message(String(error), true); }
  finally { pending = false; controls(); }
}

$("#dictate").addEventListener("click", () => { if (active) stopSession(); else startSession(false); });
$("#resume").addEventListener("click", () => startSession(true));
function cancelSession() {
  if (active && invoke) action(async () => { state("Cancelling…"); await invoke("cancel_dictation"); });
}
$("#cancel").addEventListener("click", cancelSession);
document.addEventListener("keydown", (event) => {
  const key = [event.ctrlKey ? "Control" : "", event.altKey ? "Alt" : "", event.key].filter(Boolean).join("+");
  if (active && !event.shiftKey && !event.metaKey && key === configuration?.cancel_key) { event.preventDefault(); cancelSession(); return; }
  if (event.key === "Escape" && !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey
      && !$("#settings").hidden && !shortcutRecorder?.recording && !document.querySelector("dialog[open]")) {
    event.preventDefault();
    $("#settings-toggle").click();
  }
});
transcript.addEventListener("input", () => { resizeTranscript(); controls(); scheduleDraft(); });
window.addEventListener("resize", resizeTranscript);
const CHECK_ICON_SVG = '<svg viewBox="0 0 24 24" width="15" height="15" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" d="M5 13l4 4L19 7"/></svg>';
const TRASH_ICON_SVG = '<svg viewBox="0 0 24 24" width="14" height="14" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d="M4 7h16M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2m-8 0 1 12a1 1 0 0 0 1 1h6a1 1 0 0 0 1-1l1-12"/></svg>';

function flashCopied(button) {
  if (!button) return;
  if (!button.dataset.origHtml) button.dataset.origHtml = button.innerHTML;
  clearTimeout(Number(button.dataset.copyTimer || 0));
  button.innerHTML = CHECK_ICON_SVG;
  button.classList.add("copied");
  button.dataset.copyTimer = String(setTimeout(() => {
    if (button.dataset.origHtml) button.innerHTML = button.dataset.origHtml;
    button.classList.remove("copied");
  }, 1200));
}

async function copyText(text, button = null) {
  if (!text) return;
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      flashCopied(button);
      message("Copied.");
      return;
    }
  } catch {}
  const selection = document.createElement("textarea");
  selection.value = text;
  selection.className = "sr-only";
  document.body.append(selection);
  selection.select();
  let copied = false;
  try { copied = document.execCommand("copy"); } catch {}
  selection.remove();
  message(copied ? "Copied." : "Clipboard unavailable.", !copied);
}
$("#copy").addEventListener("click", (event) => action(() => copyText(transcript.value, event.currentTarget)));
async function saveText(value) {
  const text = value.trim();
  if (!text) return;
  const now = new Date();
  const pad = (value) => String(value).padStart(2, "0");
  const filename = `arxell-${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}-${pad(now.getHours())}${pad(now.getMinutes())}${pad(now.getSeconds())}.txt`;
  const path = await invoke("save_transcript", { text, filename });
  message(`Saved to ${path}`);
}
$("#save").addEventListener("click", () => action(() => saveText(transcript.value)));
function updateKeyboardStatus() {
  const check = permissionSetup?.report?.checks.find(check => check.id === "desktop");
  if (!check || !configuration) return;
  const enabled = configuration.advanced.desktop_enabled;
  $("#desktop-keyboard-status").textContent = !enabled ? "Disabled" : check.ready ? "Granted" : !desktopAvailable ? "Unavailable" : check.required ? "Access required" : "Not granted (optional)";
  $("#desktop-keyboard-status").title = check.message;
  $("#desktop-permission").hidden = !enabled || check.ready || !desktopAvailable;
}
async function refreshDesktopStatus() {
  if (!invoke) return;
  const status = await invoke("desktop_status");
  desktopPlatform = status.platform || "";
  desktopKeyboardReady = Boolean(status.keyboard_ready);
  $("#desktop-keyboard-status").textContent = status.keyboard_ready ? "Granted" : status.permission_required ? "Access required" : "Unavailable";
  $("#desktop-keyboard-status").title = status.message;
  $("#settings-version").textContent = appBuild ? `Build ${appBuild}` : "";
  $("#desktop-permission").hidden = !status.permission_required || Boolean(configuration && !configuration.advanced.desktop_enabled);
  const x11Row = field("advanced.x11_keyboard_enabled")?.closest(".setting-row");
  if (x11Row) x11Row.hidden = status.platform !== "Linux / X11";
  const shortcutPermRow = $("#shortcut-permission-row");
  if (shortcutPermRow) shortcutPermRow.hidden = status.platform !== "Linux / Wayland";
  const pinToggle = $("#pin-toggle");
  if (pinToggle) pinToggle.hidden = status.platform === "Linux / Wayland";
  updateShortcutLabel();
  await permissionSetup.refresh();
  return status;
}
async function refreshInputDevices() {
  if (!invoke || !configuration) return;
  const select = field("microphone");
  if (!select) return;
  const current = select.value || configuration.microphone || "";
  const microphones = await invoke("input_devices").catch(() => []);
  while (select.options.length > 1) select.remove(1);
  for (const { name } of microphones) select.add(new Option(name, name));
  if (current && !microphones.some((m) => m.name === current)) {
    select.add(new Option(`${current} (unavailable)`, current));
  }
  select.value = current;
}
$("#desktop-refresh").addEventListener("click", () => action(refreshDesktopStatus));
$("#desktop-permission").addEventListener("click", (event) => action(async () => {
  const button = event.currentTarget;
  if (button.disabled || permissionSetup.busy) return;
  button.disabled = true;
  try {
    await flushSettings();
    message("Requesting keyboard access. Complete the system dialog if one appears.");
    const status = await invoke("prepare_desktop");
    desktopKeyboardReady = Boolean(status.keyboard_ready);
    if (status.keyboard_ready) showDeliveryFailure();
    message(status.keyboard_ready ? "Keyboard access granted." : status.message);
  } finally {
    button.disabled = false;
    await permissionSetup.refresh();
  }
}));
$("#delivery-grant-access")?.addEventListener("click", (event) => action(async () => {
  const button = event.currentTarget;
  if (button.disabled || permissionSetup.busy) return;
  button.disabled = true;
  try {
    await flushSettings();
    message("Requesting keyboard access. Complete the system dialog if one appears.");
    const status = await invoke("prepare_desktop");
    desktopKeyboardReady = Boolean(status.keyboard_ready);
    if (status.keyboard_ready) showDeliveryFailure();
    message(status.keyboard_ready ? "Keyboard access granted." : status.message);
  } finally {
    button.disabled = false;
    await permissionSetup.refresh();
  }
}));
$("#copy-token").addEventListener("click", () => action(async () => { await navigator.clipboard.writeText(configuration.advanced.api_token); message("API token copied."); }));
$("#regenerate-token").addEventListener("click", () => action(async () => {
  clearTimeout(saveTimer);
  saveTimer = 0;
  const next = readSettings();
  next.advanced.api_token = await invoke("new_api_token");
  await invoke("save_settings", { settings: next });
  configuration = next;
  settingsDirty = false;
  showSettings();
  message("New token saved. Existing API clients were disconnected.");
}));
$("#reset").addEventListener("click", () => action(async () => {
  const confirmed = await confirmAction({
    title: "Restore defaults",
    body: "Restore default settings? Your downloaded models, transcripts, and history retention will be kept.",
    confirmLabel: "Restore defaults",
  });
  if (!confirmed) return;
  clearTimeout(saveTimer);
  saveTimer = 0;
  configuration = await invoke("reset_settings");
  if (!configuration.advanced.desktop_enabled) showDeliveryFailure(null);
  settingsDirty = false;
  restartPending = false;
  restartInProgress = false;
  historyVisible = configuration.history_visible;
  updateHistoryVisibility();
  queueHistory(async () => { await trimHistory(configuration.history_limit); await renderHistory(); });
  showSettings();
  await syncSystemTheme();
  invoke("preload_model").catch(() => {});
  await permissionSetup.refresh();
  if (!permissionSetup.ready) setTimeout(() => permissionSetup.run(), 0);
  message("Defaults restored.");
}));

function queueHistory(work) {
  const run = historyChain.then(work);
  historyChain = run.catch((error) => message(`Could not save or load local history: ${error}`, true));
  return historyChain;
}
function currentEntry() {
  return { text: transcript.value, date: $("#timestamp").dateTime || new Date().toISOString(),
    sessionKey: draftSessionKey, revision, prefix: active ? resumePrefix : "", resumeOriginal: active ? resumeOriginal : "", interrupted: active };
}
function scheduleDraft() {
  recovery.checkpoint(currentEntry());
}
function beginTranscript(id) {
  const key = `${instanceId}:${id}`;
  const sameSession = key === draftSessionKey;
  const previous = currentEntry();
  const archive = !sameSession && !resumingCurrent && previous.text.trim() ? previous : null;
  if (sameSession) {
    resumePrefix = restoredDraft?.prefix || resumePrefix;
    resumeOriginal = restoredDraft?.resumeOriginal || resumeOriginal;
  } else {
    transcript.value = resumePrefix.trimEnd();
    if (!resumingCurrent) stampTranscript();
  }
  draftSessionKey = key;
  displayedSessionId = id;
  showDeliveryFailure();
  recovery.begin(archive, { ...currentEntry(), prefix: resumePrefix, resumeOriginal, interrupted: true }, configuration?.history_limit ?? 10);
  // Rendering is not part of the recovery transaction and must not block it.
  recovery.flush().then(saved => { if (saved && archive) queueHistory(() => renderHistory(true)); });
  resumingCurrent = false;
  resizeTranscript();
}
function updateHistoryVisibility(resize = false) {
  $("#history-panel").hidden = !historyVisible;
  $("#history-toggle").setAttribute("aria-pressed", String(historyVisible));
  $("#history-toggle").title = historyVisible ? "Hide history" : "Show history";
  if (resize) syncHistoryWindowHeight(historyVisible);
  resizeTranscript();
}
$("#history-toggle").addEventListener("click", () => {
  historyVisible = !historyVisible;
  updateHistoryVisibility(true);
  if (configuration && !active) scheduleSave();
});
$("#history-more").addEventListener("click", () => {
  historyCount += 50;
  queueHistory(() => renderHistory());
});
async function renderHistory(follow = false) {
  const generation = ++historyRender;
  const { entries, hasMore } = await loadHistory(historyCount);
  if (generation !== historyRender) return;
  const host = $("#history-list");
  const panel = $("#history-panel");
  const oldTop = panel.scrollTop;
  const fragment = document.createDocumentFragment();
  for (const entry of [...entries].reverse()) {
    const card = document.createElement("article");
    card.className = "transcript-bubble history-bubble";
    const time = document.createElement("time");
    time.className = "history-time";
    time.dateTime = entry.date;
    const date = new Date(entry.date);
    time.textContent = date.toLocaleString(undefined, { month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hour12: false });
    time.title = date.toLocaleString();
    const summary = document.createElement("button");
    summary.type = "button";
    summary.className = "history-summary";
    const lines = entry.text.trim().split(/\r?\n/);
    summary.textContent = lines[0] + (lines.length > 1 ? " …" : "");
    summary.title = "Expand or collapse transcription";
    const text = document.createElement("p");
    text.id = `history-text-${entry.id}`;
    text.className = "history-text";
    text.textContent = entry.text;
    text.hidden = !expandedHistory.has(entry.id);
    summary.setAttribute("aria-controls", text.id);
    summary.setAttribute("aria-expanded", String(!text.hidden));
    summary.addEventListener("click", () => {
      text.hidden = !text.hidden;
      summary.setAttribute("aria-expanded", String(!text.hidden));
      if (text.hidden) expandedHistory.delete(entry.id);
      else expandedHistory.add(entry.id);
    });
    const actions = document.createElement("div");
    actions.className = "transcript-actions";
    for (const [source, label, callback] of [
      ["resume", "Resume this transcription", () => startSession(true, entry)],
      ["save", "Save this transcription to file", () => saveText(entry.text)],
      ["copy", "Copy this transcription", (btn) => copyText(entry.text, btn)],
    ]) {
      const button = document.getElementById(source).cloneNode(true);
      button.removeAttribute("id");
      button.disabled = false;
      button.title = label;
      button.setAttribute("aria-label", label);
      if (source === "resume") button.classList.add("history-resume");
      button.addEventListener("click", (event) => action(() => callback(event.currentTarget)));
      actions.append(button);
    }
    const del = document.createElement("button");
    del.type = "button";
    del.className = "icon-button history-delete";
    del.title = "Delete this transcription";
    del.setAttribute("aria-label", "Delete this transcription");
    del.innerHTML = TRASH_ICON_SVG;
    del.addEventListener("click", () => {
      queueHistory(async () => {
        await deleteHistoryEntry(entry.id);
        expandedHistory.delete(entry.id);
        await renderHistory();
      });
    });
    actions.append(del);
    card.append(time, summary, actions, text);
    fragment.append(card);
  }
  host.replaceChildren(fragment);
  $("#history-more").hidden = !hasMore;
  if (follow) panel.scrollTop = 0;
  else panel.scrollTop = oldTop;
  controls();
}

function handleSessionEvent(payload) {
  if (payload.session_id < sessionId || (payload.revision && payload.revision <= revision)) return;
  if (payload.session_id > displayedSessionId) beginTranscript(payload.session_id);
  sessionId = payload.session_id;
  revision = payload.revision || revision;
  if (payload.kind === "state") {
    const wasActive = active;
    active = !["complete", "cancelled", "error"].includes(payload.state);
    if (payload.state === "listening") playCueSound("start");
    else if (wasActive && ["complete", "cancelled"].includes(payload.state)) playCueSound("end");
    if (!active) {
      resumePrefix = "";
      resumeOriginal = "";
      scheduleDraft();
      if (configuration && configuration.history_visible !== historyVisible) scheduleSave();
    }
    const labels = { loading: "Loading model", listening: "Listening", finalizing: "Finishing…", cancelled: "Cancelled", error: "Error" };
    if (payload.state === "complete") refreshStatus();
    else state(labels[payload.state] ?? payload.state, payload.state === "error" ? "bad" : "");
  } else if (["interim", "final"].includes(payload.kind)) {
    if (payload.kind === "final" && payload.action === "Cancel" && resumeOriginal) {
      transcript.value = resumeOriginal;
      resizeTranscript();
    } else applyTranscript(payload.text);
    scheduleDraft();
    if (!deliveryFailure && payload.kind === "final") {
      if (payload.action === "EndSubmit") message("No submission was sent.");
      if (payload.action === "Submitted") message("Destination activated.");
    }
  } else if (payload.kind === "delivery_failure") {
    showDeliveryFailure(payload);
  } else if (payload.kind === "delivery") {
    if (!deliveryFailure) message(payload.message);
  } else if (payload.kind === "backend") $("#backend").textContent = payload.backend;
  else if (payload.kind === "error" || (payload.kind === "warning" && !deliveryFailure)) message(payload.message, payload.kind === "error");
  controls();
}

async function init() {
  controls(); // No settings or shortcut capture before native setup completes.
  resizeTranscript();
  stampTranscript();
  if (!invoke) { initializing = false; state("Browser preview"); controls(); return; }
  try {
    await window.__TAURI__.event.listen("session-event", ({ payload }) => {
      if (restoringSession) deferredSessionEvents.push(payload);
      else handleSessionEvent(payload);
    });
    await window.__TAURI__.event.listen("model-state", ({ payload }) => {
      if (restartInProgress && ["ready", "error"].includes(payload.state)) {
        restartInProgress = false;
        if (payload.state === "ready") {
          applyModelState(payload.state, payload.name);
          message("Settings saved.");
          return;
        }
      }
      applyModelState(payload.state, payload.name);
    });
    await window.__TAURI__.event.listen("shortcut-captured", ({ payload }) => shortcutRecorder.capture(payload));
    await window.__TAURI__.event.listen("shortcut-capture-cancelled", () => shortcutRecorder.cancel());
    await window.__TAURI__.event.listen("shortcut-error", ({ payload }) => message(payload, true));
    await window.__TAURI__.event.listen("shortcut-status", ({ payload }) => message(payload));
    await window.__TAURI__.event.listen("session-level", ({ payload }) => updateMicMeter(Number(payload) || 0));
    await window.__TAURI__.event.listen("model-download", ({ payload }) => {
      modelSetup.update(payload);
      if (payload.state === "complete" && configuration) {
        action(async () => {
          configuration = await invoke("get_settings").catch(() => configuration);
          await refreshCatalogue();
        });
      }
    });
    await invoke("end_shortcut_capture"); // Recover cleanly from a WebView reload.
    const info = await invoke("app_info");
    desktopAvailable = info.desktop_available === true;
    appBuild = info.build_id || "";
    instanceId = info.instance_id || "unknown-process";
    await refreshDesktopStatus().catch((error) => message(String(error), true));
    configuration = await invoke("get_settings");
    await refreshInputDevices();
    historyVisible = configuration.history_visible ?? false;
    updateHistoryVisibility(true);
    showSettings();
    await queueHistory(async () => {
      const draft = await loadDraft();
      restoredDraft = draft;
      if (draft && !active && !sessionId) {
        transcript.value = draft.text;
        draftSessionKey = draft.sessionKey || "";
        stampTranscript(draft.date);
      }
      await trimHistory(configuration.history_limit ?? 10);
      await renderHistory();
    });
    modelCatalogue = await invoke("model_catalogue").catch(() => []);
    syncModelDropdowns();
    const runtime = await invoke("model_status");
    if (runtime.snapshot && runtime.snapshot.revision >= revision) {
      const snapshot = runtime.snapshot;
      sessionId = snapshot.session_id;
      revision = snapshot.revision;
      const snapshotActive = ["loading", "listening", "finalizing"].includes(snapshot.state);
      // A terminal snapshot contains only native recognition text, not an
      // original restored by Cancel or edits made after stopping. Keep a
      // completed checkpoint at this revision; replay only a newer snapshot.
      const savedTerminal = !snapshotActive && !restoredDraft?.interrupted
        && draftSessionKey === `${instanceId}:${snapshot.session_id}`
        && (restoredDraft?.revision ?? -1) >= snapshot.revision;
      if (savedTerminal) {
        displayedSessionId = snapshot.session_id;
      } else {
        if (snapshot.session_id > displayedSessionId) beginTranscript(snapshot.session_id);
        if (snapshot.state === "cancelled" && resumeOriginal) {
          transcript.value = resumeOriginal;
        } else if (snapshot.session_id || snapshot.text) {
          applyTranscript(snapshot.text);
        }
        if (!snapshotActive) { resumePrefix = ""; resumeOriginal = ""; }
      }
      showDeliveryFailure(snapshot.delivery_failure);
      active = snapshotActive;
      if (runtime.loaded_model) $("#backend").textContent = snapshot.backend || "";
      if (active) state("Dictation active");
      if (snapshot.session_id && !savedTerminal) scheduleDraft();
    }
    applyModelState(runtime.model_state, runtime.loaded_model);
    await modelSetup.refresh();
    if (info.warning) message(info.warning, true);
    else if (!deliveryFailure && restoredDraft?.interrupted && !active) message("Recovered an interrupted transcript. Recording was not restarted; review the text before resuming.");
    else if (!configuration.advanced.desktop_enabled && !deliveryFailure && desktopPlatform !== "macOS") message("External typing is off.");
    // Safety net: startup already preloads, but recover from a missed event.
    invoke("preload_model").catch(() => {});
  } catch (error) { state("Setup needed", "bad"); message(String(error), true); }
  restoringSession = false;
  deferredSessionEvents.splice(0).forEach(handleSessionEvent);
  initializing = false;
  resizeTranscript();
  controls();
  if (invoke) {
    modelSetup.startPolling();
    await permissionSetup.initialize();
  }
}
init();
