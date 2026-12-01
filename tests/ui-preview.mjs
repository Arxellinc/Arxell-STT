// Isolated UI fixture. No microphone, downloads, API listener or desktop input.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";

const root = new URL("../ui/", import.meta.url);
const configuration = {
  version: 4, history_limit: 10, history_visible: true, theme: "auto", accent_hue: null, sounds_enabled: true, model_path: "/models/parakeet.gguf", microphone: "", shortcut: "",
  cancel_key: "Escape",
  advanced: {
    backend: "Auto", cues_enabled: true, vad_gating: true, vad_threshold: .5, speech_hold_ms: 0,
    max_session_seconds: 600, idle_unload_seconds: 0, stream_preset: "efficient", diagnostics: false,
    cue: { end_phrase: "over", submit_phrase: "out", cancel_phrase: "cancel", pre_gap_ms: 250, confirm_ms: 800, inactivity_ms: 3000, max_cue_ms: 2000, text_grace_ms: 1800 },
    api_enabled: false, api_port: 14321, api_token: "fixture-token-not-a-real-credential".repeat(2), api_max_seconds: 120,
    desktop_enabled: true, terminal_enabled: true, submit_enabled: true, submit_key: "Enter",
  },
};
const mock = `<script>
let config = JSON.parse(sessionStorage.getItem('fixture-settings') || 'null') || ${JSON.stringify(configuration)};
const listeners = new Map();
let id = Number(sessionStorage.getItem('fixture-last-session-id') || 0);
let shortcutCapture = false;
const setupMode = new URLSearchParams(location.search).get('setup');
const modelMode = new URLSearchParams(location.search).get('model');
let download = JSON.parse(sessionStorage.getItem('fixture-download') || 'null') || {revision:1,state:modelMode || 'idle',received:120,total:477,uses_default:true,selected:false,message:''};
let transcripts = JSON.parse(sessionStorage.getItem('fixture-transcripts') || 'null') || {draft:null,history:[],migrated:true,nextId:1};
const saveTranscripts = () => sessionStorage.setItem('fixture-transcripts', JSON.stringify(transcripts));
const clone = value => value === undefined ? null : structuredClone(value);
const draftText = entry => {
  if (!entry || typeof entry.text !== 'string') throw new Error('Invalid transcript draft');
  return entry;
};
window.testSeedHistory = (entries, draft = null) => {
  transcripts.history = entries.map((entry, index) => ({id:index+1, text:String(entry.text ?? ''), date:String(entry.date ?? '')}));
  transcripts.draft = draft ? clone(draftText(draft)) : null;
  transcripts.migrated = true;
  transcripts.nextId = transcripts.history.length + 1;
  saveTranscripts();
};
window.testDownloadSnapshot = download;
window.testSetDownload = (state, extra = {}) => testEmit('model-download', {...download, ...extra, state, revision:download.revision+1});
window.testMicReady = !setupMode;
window.testDesktopReady = !setupMode;
window.testMicrophoneHold = setupMode === 'pending';
window.testMicrophoneFail = setupMode === 'denied';
window.testModelState = sessionStorage.getItem('fixture-model-state') || (modelMode ? 'missing' : 'ready');
window.testEvents = [];
window.testEmit = (name, payload) => {
  if (name === 'model-state') { window.testModelState = payload.state; sessionStorage.setItem('fixture-model-state', payload.state); }
  if (name === 'model-download') { download = payload; window.testDownloadSnapshot = payload; sessionStorage.setItem('fixture-download',JSON.stringify(payload)); }
  if (name === 'session-event' && window.testSnapshot) {
    const snapshot = JSON.parse(sessionStorage.getItem('fixture-snapshot') || 'null') || {session_id:payload.session_id,revision:0,state:'listening',text:''};
    if (snapshot.session_id!==payload.session_id) delete snapshot.delivery_failure;
    snapshot.session_id=payload.session_id;
    if (payload.kind==='state') snapshot.state=payload.state;
    if (['interim','final'].includes(payload.kind)) snapshot.text=payload.text;
    if (payload.kind==='delivery_failure') snapshot.delivery_failure={message:payload.message,detail:payload.detail};
    snapshot.revision=payload.revision || snapshot.revision+1;
    sessionStorage.setItem('fixture-snapshot',JSON.stringify(snapshot));
  }
  (listeners.get(name) || []).forEach(fn => fn({payload}));
};
window.__TAURI__ = {
  event: { listen: async (name, fn) => { listeners.set(name, [...(listeners.get(name) || []), fn]); return () => {}; } },
  core: { invoke: async (name, args) => {
    window.testEvents.push({name, args});
    if (name === "app_info") return {desktop_available:true,instance_id:sessionStorage.getItem('fixture-instance') || 'fixture-process'};
    if (name === "model_download_status") return structuredClone(download);
    if (name === "download_model") { testSetDownload('starting'); return; }
    if (name === "cancel_download") { testSetDownload('cancelled'); return; }
    if (name === "prepare_desktop") {
      if (!config.advanced.desktop_enabled) throw new Error('Desktop delivery is disabled');
      if (window.testDesktopHold) await new Promise(resolve => { window.testCompleteDesktop = resolve; });
      if (window.testDesktopFail) throw new Error('System keyboard permission denied');
      window.testDesktopReady = true;
      return window.__TAURI__.core.invoke('desktop_status');
    }
    if (name === "desktop_status") return {supported:true, keyboard_ready:window.testDesktopReady, permission_required:!window.testDesktopReady, platform:"Linux / Wayland", message:"Mock backend: no desktop input is sent."};
    if (name === "setup_status") {
      const mic = window.testMicReady;
      const desktop = window.testDesktopReady;
      const checks = [
        {id:'microphone',label:'Microphone',required:true,ready:mic,message:mic?'Input checked':'Microphone access required'},
        {id:'desktop',label:'Typing into other applications',required:false,ready:desktop,message:desktop?'Input access verified':'System keyboard access is optional'},
        {id:'shortcut',label:'Global shortcut',required:Boolean(config.shortcut),ready:true,message:'Registered'},
        {id:'model',label:'Transcription model',required:true,ready:window.testModelState==='ready',message:window.testModelState==='ready'?'Loaded':'Model not loaded'},
      ];
      return {ready:checks.every(c=>!c.required||c.ready),busy:false,checks};
    }
    if (name === 'setup_permissions') {
      if (window.testMicrophoneHold) await new Promise(resolve => { window.testCompleteMicrophone = resolve; });
      if (window.testMicrophoneFail) throw new Error('Microphone permission denied or unavailable');
      window.testMicReady = true;
      return window.__TAURI__.core.invoke('setup_status');
    }
    if (name === "get_settings") return structuredClone(config);
    if (name === "save_settings") {
      if (window.testFailSave) { window.testFailSave = false; throw new Error("Shortcut unavailable or already in use"); }
      config = structuredClone(args.settings);
      sessionStorage.setItem('fixture-settings', JSON.stringify(config)); return;
    }
    if (name === "begin_shortcut_capture") {
      if (window.testBeginDelay) await new Promise(resolve => setTimeout(resolve, window.testBeginDelay));
      shortcutCapture = true; return;
    }
    if (name === "end_shortcut_capture") { shortcutCapture = false; return; }
    if (name === "input_devices") return [{name:"Test microphone"}];
    if (name === "model_catalogue") return [
      {id:"parakeet-unified-en-0.6b", name:"Parakeet Unified · English (Q4)", path:"/models/parakeet.gguf", size:477274496, installed: Boolean(window.__modelInstalled)},
      {id:"moonshine-streaming-small", name:"Moonshine Small · English (Q8)", path:"/models/moonshine-streaming-small-Q8_0.gguf", size:198506848, installed: false},
      {id:"moonshine-streaming-tiny", name:"Moonshine Tiny · English (Q8)", path:"/models/moonshine-streaming-tiny-Q8_0.gguf", size:50462816, installed: false},
      {id:"parakeet-tdt-0.6b-v3", name:"Parakeet Multi-language (Q4)", path:"/models/parakeet-tdt-0.6b-v3-Q4_K_M.gguf", size:485425504, installed: false},
    ];
    if (name === "select_model") {
      const catalogue = await window.__TAURI__.core.invoke("model_catalogue");
      const target = catalogue.find(m => m.id === args.modelId);
      if (!target) throw new Error("Unknown speech model: " + args.modelId);
      config.model_path = target.path;
      sessionStorage.setItem('fixture-settings', JSON.stringify(config));
      if (!target.installed) testSetDownload('starting');
      return structuredClone(config);
    }
    if (name === "model_status") return {loaded_model:'Parakeet Unified · English (Q4)', model_state:window.testModelState, snapshot:JSON.parse(sessionStorage.getItem('fixture-snapshot') || 'null')};
    if (name === "preload_model" || name === "reauthorize_shortcut") return;
    if (name === "start_dictation") {
      if (shortcutCapture) throw new Error("Finish recording the shortcut first");
      const ready = await window.__TAURI__.core.invoke('setup_status');
      if (!ready.ready) throw new Error('Setup required before dictating');
      ++id;
      sessionStorage.setItem('fixture-last-session-id', String(id));
      queueMicrotask(() => {
        testEmit("model-state", {name:"Parakeet Unified · English (Q4)", state:"ready"});
        testEmit("session-event", {session_id:id, kind:"state", state:"listening"});
        testEmit("session-event", {session_id:id, kind:"interim", text:"Test transcript"});
      });
      return id;
    }
    if (name === "stop_dictation" || name === "cancel_dictation") {
      testEmit("session-event", {session_id:id, kind:"final", action:name === "cancel_dictation" ? "Cancel" : null, text:name === "cancel_dictation" ? "" : "Test transcript."});
      testEmit("session-event", {session_id:id, kind:"state", state:name === "cancel_dictation" ? "cancelled" : "complete"});
      return;
    }
    if (name === "unload_model") { testEmit("model-state", {name:null, state:"missing"}); return; }
    if (name === "reset_settings") {
      config = structuredClone({...config, ...{
        microphone: "", shortcut: "", cancel_key: "Escape", history_limit: 10, history_visible: true,
        advanced: {...config.advanced, cues_enabled: true, backend: "Auto", desktop_enabled: true, terminal_enabled: true,
          cue: {...config.advanced.cue, end_phrase: "over", submit_phrase: "out", cancel_phrase: "cancel"}},
      }});
      sessionStorage.setItem('fixture-settings', JSON.stringify(config));
      return config;
    }
    if (name === "verify_model_file") return;
    if (name === "transcript_load") {
      const count = Math.max(1, Math.min(10000, Number(args?.count) || 1));
      const start = Math.max(0, transcripts.history.length - count);
      return {draft:clone(transcripts.draft), entries:clone(transcripts.history.slice(start)), hasMore:start > 0, migrated:transcripts.migrated};
    }
    if (name === "transcript_save_draft") {
      transcripts.draft = clone(draftText(args.entry));
      saveTranscripts();
      return;
    }
    if (name === "transcript_replace_draft") {
      const next = clone(draftText(args.next));
      const previous = args.previous ? clone(draftText(args.previous)) : null;
      if (previous?.text.trim()) {
        transcripts.history.push({id:transcripts.nextId++, text:previous.text, date:previous.date || ''});
        const limit = Number(args.limit) || 0;
        if (limit > 0 && transcripts.history.length > limit) transcripts.history.splice(0, transcripts.history.length - limit);
        if (transcripts.history.length > 10000) transcripts.history.splice(0, transcripts.history.length - 10000);
      }
      transcripts.draft = next;
      saveTranscripts();
      return;
    }
    if (name === "transcript_trim_history") {
      const limit = Number(args.limit) || 0;
      if (limit > 0 && transcripts.history.length > limit) transcripts.history.splice(0, transcripts.history.length - limit);
      saveTranscripts();
      return;
    }
    if (name === "transcript_clear_history") {
      transcripts.history = [];
      saveTranscripts();
      return;
    }
    if (name === "transcript_import") {
      if (transcripts.migrated || transcripts.draft || transcripts.history.length) throw new Error('Transcript storage already contains data; migration was not applied.');
      transcripts.draft = args.draft ? clone(draftText(args.draft)) : null;
      transcripts.history = (args.history || []).map((entry, index) => ({id:index+1, text:String(entry.text ?? ''), date:String(entry.date ?? '')}));
      transcripts.nextId = transcripts.history.length + 1;
      transcripts.migrated = true;
      saveTranscripts();
      return;
    }
    if (name === "save_transcript") return "/tmp/" + args.filename;
    throw new Error("Unimplemented fixture command: " + name);
  } }
};
</script>`;
const files = new Map([["/", "index.html"], ["/index.html", "index.html"], ["/main.js", "main.js"], ["/styles.css", "styles.css"], ["/history.js", "history.js"], ["/shortcut.js", "shortcut.js"], ["/setup.js", "setup.js"], ["/recovery.js", "recovery.js"], ["/model-setup.js", "model-setup.js"]]);
const server = createServer(async (request, response) => {
  const file = files.get((request.url || "/").split("?")[0]);
  if (!file) { response.writeHead(404).end(); return; }
  let body = await readFile(new URL(file, root), "utf8");
  if (file === "index.html") body = body.replace('<script type="module"', `${mock}<script type="module"`);
  response.writeHead(200, { "Cache-Control": "no-store", "Content-Type": file.endsWith(".js") ? "text/javascript" : file.endsWith(".css") ? "text/css" : "text/html" }).end(body);
});
server.listen(0, "127.0.0.1", () => console.log(`UI fixture: http://127.0.0.1:${server.address().port}`));
