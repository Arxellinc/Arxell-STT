# Arxell Speak — Codebase & Architecture Review

> **Implementation correction:** This initial review includes unverified platform
> claims and overbroad recommendations. Consult
> [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) for corrections and verified
> implementation progress. Do not treat every proposed removal or safety
> relaxation below as an approved implementation requirement.

This review covers the current `0.1.2-rc.6` (`src-tauri/` + `ui/`) implementation, focusing on structural, reliability, performance, and product-level issues rather than cosmetic nitpicks.

Companion documents:
- **[`docs/PLATFORM-DELIVERY-ISSUES.md`](./PLATFORM-DELIVERY-ISSUES.md)** — Root-cause analysis of Linux external streaming failures, macOS pre-test blockers, and Windows delivery fragility.
- **[`docs/ARCHITECTURE-REFACTOR-PLAN.md`](./ARCHITECTURE-REFACTOR-PLAN.md)** — Recommended workspace refactor / rewrite blueprint for a decoupled, OpenAI-compatible, local/LAN voice engine (`voiced`) and thin desktop client.

---

## Executive Assessment

The project has several strong foundations worth keeping:
- **Clean audio capture & resampling (`src-tauri/src/mic.rs`, `src-tauri/src/audio.rs`):** Bounded `sync_channel` packet handoff out of the real-time `cpal` callback, deterministic `rubato` sinc downsampling to 16 kHz, filter-tail flushing on stop, and lightweight `earshot` VAD framing are well-implemented and well-tested.
- **Resumable model transfer (`src-tauri/src/model_store.rs`):** HTTP `Range` resume, `.part` staging, atomic rename, and SHA-256 verification are solid.
- **Thoughtful safety intent:** Avoiding accidental shell `Enter` execution, respecting Windows STA/MTA COM apartment rules (`platform/windows.rs`), and keeping dependencies lean.

However, **the application as a whole is fighting its own architecture**:
1. **External text delivery is built on an unworkable invariant** (synchronous full-document accessibility readback after every 64-character batch), which breaks in real Linux apps, rich code editors (Monaco/CodeMirror), unconfigured Electron apps, and untested macOS targets.
2. **VAD-gated streaming shatters recognition every 250 ms** due to spoken-cue timing leaking into normal utterance segmentation.
3. **Two competing architectures coexist in `src-tauri/src`**, leaving ~2,200 lines of dead modules and spoken-cue machinery that degrade everyday dictation.
4. **The engine, model store, local API, and WebView UI are tightly coupled** to a single hardcoded GGUF file, a proprietary loopback-only WebSocket protocol incompatible with tools like OpenCode, and browser-side IndexedDB state choreography.

---

## Major Findings

### 1. Critical Bug: VAD-Gated Mode Shatters Streaming Recognition Every 250 ms

In `src-tauri/src/live.rs` (`run_gated`, enabled by default via `vad_gating: true`), utterance boundaries are computed from the spoken-cue `pre_gap_ms` setting **even when spoken cues are disabled** (`cues_enabled: false`):

```rust
// src-tauri/src/live.rs:604
let boundary = cue.pre_gap_ms.clamp(1, cue.confirm_ms.saturating_sub(1));
```

Because `cue.pre_gap_ms` defaults to **250 ms** (`src-tauri/src/cue.rs:74`) and `speech_hold_ms` defaults to **0 ms** (`src-tauri/src/settings.rs:220`):
- **Every natural 250 ms micro-pause** between clauses—or even between words—triggers `utterance_ended()` (`live.rs:718`).
- `run_gated` immediately exits `engine.run_stream_cancellable()`, calls `stream.finalize()`, **destroys the 5.6-second Parakeet left-context window (`left_ms: 5_600` in `engine.rs:368`)**, and starts a brand-new cold stream on the next syllable.
- **Impact on accuracy & UX:**
  - Cross-phrase context is constantly wiped, causing mid-sentence capitalization resets, degraded homophone resolution, erratic punctuation, and clipped word tails.
  - Every 250 ms pause pays a synchronous `stream.finalize()` stall before new audio is decoded.
  - Segment 0 runs with `Responsive` (`560 ms` chunk) and segment 1+ switches to `Efficient` (`1,040 ms` chunk, `live.rs:651`), meaning a brief breath 400 ms into speaking immediately bumps lookahead latency to 1.2 seconds with zero acoustic history.

**Fix:** Decouple VAD utterance endpointing from spoken-cue gaps. Normal VAD-gated dictation should keep a single Parakeet stream alive across natural pauses up to **1.2–2.0 seconds** (with ~150–200 ms of speech hangover/hold), only finalizing when the speaker genuinely stops a thought or hits the 20–30 second segment cap.

---

### 2. Spoken Controls ("over", "out", "cancel") Add ~1,200 Lines of Complexity and Dangerous Defaults

Spoken controls (`cues_enabled: true` by default in `settings.rs:225`) permeate `cue.rs`, `gate.rs`, `live.rs` (`run_gated` + `run_continuous`), and `desktop.rs` (`safe_committed`):
- **Accidental destructive behavior:** Because `cancel_phrase` defaults to `"cancel"` (`cue.rs:79`), if a user pauses 250 ms, says *"cancel"* (e.g., dictating a note or prompt about a cancel button), and pauses 800 ms to think, `CueAction::Cancel` fires (`live.rs:522`, `563`) and **discards the entire session transcript (`String::new()`)**. Similarly, pausing and saying *"over"* or *"out"* prematurely terminates dictation.
- **Artificial streaming lag:** `desktop::safe_committed()` (`desktop.rs:176-204`) withholds trailing committed words from external typing whenever they share a prefix with `"over"`, `"out"`, or `"cancel"`.
- **Dead "submit" half-feature:** `submit_phrase` (`"out"`) resolves to `CueAction::EndSubmit`, which never submits anything (`live.rs:523` -> `ui/main.js:985` displays `"No submission was sent"`), confusing users while keeping all the pause/grace validation constraints alive in `settings.rs:263-301`.

**Recommendation:** Remove spoken radio cues (`cue.rs`, `gate.rs`, `safe_committed`, and the 8 cue settings in UI) completely. Silence timeout, Push-to-Talk release, and shortcut toggle cover session stopping cleanly without false-positive word triggers.

---

### 3. ~1,000 Lines of Dead Architecture Modules Masked by Crate-Wide `#[allow(dead_code)]`

`src-tauri/src/lib.rs:1-30` places `#[allow(dead_code)]` on **eight top-level modules**, hiding an entire superseded architecture that is still compiled and tested but never called by the application:

| Module | Lines | Status in Production |
| :--- | ---: | :--- |
| `src-tauri/src/delivery.rs` | 222 | **Unused** (superseded by `desktop.rs`). |
| `src-tauri/src/submit.rs` | 184 | **Unused** (automatic submission was abandoned, though `SubmitKey` / `submit_enabled` remain in `Settings`). |
| `src-tauri/src/target.rs` | 58 | **Unused** (only referenced by dead `delivery.rs` / `submit.rs`). |
| `src-tauri/src/session.rs` | 107 | **Unused** (`SessionState` transitions are not used by `live.rs` or `app.rs`). |
| `src-tauri/src/segmenter.rs` | 225 | **Unused** outside standalone examples/tests. |
| `src-tauri/src/segments.rs` | 158 | **Unused** in production (`live.rs:28` imports it under `#[cfg(test)]` only). |
| `Destination::activate()` (`linux.rs:491`) | 23 | **Unused** AT-SPI `DoAction` remnant. |

Removing `#[allow(dead_code)]` and deleting these orphaned modules immediately cuts ~1,000 lines of maintenance surface and clarifies which code paths actually ship.

---

### 4. Hardcoded Single-Model Lock-In and Fragile GPU Build/Load Coupling

1. **Custom models are impossible despite the `model_path` setting:**
   `live::load_cached()` (`src-tauri/src/live.rs:397-401`) calls `Engine::load_verified(path, DEFAULT_MODEL_SHA256, Some(DEFAULT_MODEL_SIZE), ...)`, enforcing the exact byte size and SHA-256 of `parakeet-unified-en-0.6b-Q4_K_M.gguf` on **every** path. Selecting a `Q8_0` quantization, a multilingual Parakeet model, or a Whisper model via `model_path` or `ARXELL_MODEL` always fails hash verification—and even if verification were bypassed, `engine.rs:366` hardcodes `StreamExtension::ParakeetBuffered`.
2. **Full 477 MB SHA-256 re-read on every cold model load:**
   Because `load_verified` hashes the entire 477 MB file synchronously before `Model::load_with` (`engine.rs:265`), every startup (and every reload after `idle_unload_seconds`) reads ~477 MB from disk twice—once for SHA-256, once for GGUF loading. Hash verification belongs at download/import time (with `(mtime, size)` fast-check on load, and explicit **Verify / Repair** in Settings).
3. **Mandatory Vulkan link dependency risks startup crashes on bare Windows/Linux systems:**
   `Cargo.toml:31-47` forces Vulkan into every Linux/Windows binary. On Windows (`build.rs:19`), linking directly against `vulkan-1.lib` means a machine without `vulkan-1.dll` installed (e.g., clean Windows VMs, older Intel iGPU drivers, Windows ARM/Enterprise images) fails **OS loader initialization before `main()` runs**, preventing `BackendPreference::Auto` or `CpuOnly` from ever falling back to CPU.

---

### 5. Local API (`host_api.rs`) Cannot Interoperate with OpenCode or Standard Clients

`src-tauri/src/host_api.rs` implements a custom, single-purpose loopback server with major ecosystem and architectural limitations:
- **Proprietary protocol:** Accepts only WebSocket connections at `/v1/stream` streaming normalized `f32le` 16 kHz mono frames and literal `"end"` text messages. Standard tools (OpenCode, Continue, Aider, Home Assistant, OpenAI SDKs) expect **OpenAI-compatible HTTP REST** (`POST /v1/audio/transcriptions` with `multipart/form-data` WAV/WebM/OGG/MP3/PCM, and `POST /v1/audio/speech` for TTS).
- **Blocks browser/Electron/WebView clients:** `authorized()` (`host_api.rs:175`) rejects any request carrying an `Origin` header (`!request.headers().contains_key("origin")`), breaking local Electron/Tauri/browser integrations even when they supply a valid `Bearer` token.
- **Cannot serve LAN devices:** Hardcodes `Ipv4Addr::LOCALHOST` and rejects any `Host` header other than `127.0.0.1` / `localhost` (`host_api.rs:72, 158-160`), preventing a powerful desktop from serving STT/TTS to a laptop or phone on the local network.
- **Blocking thread-per-socket design alongside Tokio:** Despite already bundling `tokio`, `host_api.rs` uses a non-blocking `std::net::TcpListener` polling every `50 ms` (`line 111`) and spawns dedicated 8 MiB OS threads (`line 100`). Worse, `Engine` is behind a single `Mutex<ModelCache>` (`host_api.rs:222`), so only one client can transcribe at a time and any interactive shortcut immediately preempts/aborts in-flight API calls.

---

### 6. Setup Gate Falsely Blocks In-App Dictation

`src-tauri/src/setup.rs:34-126` bundles **Microphone**, **Model**, **Global Shortcut**, and **External Desktop Typing** into a single all-or-nothing `ensure_ready()` gate:
- On **Windows and macOS**, `desktop_enabled` defaults to `true` and `keyboard_access_is_optional()` is `false` (`platform/mod.rs:34-44`). If macOS Accessibility is not yet granted—or if a user declines it because they only want to dictate inside the Arxell window and click Copy—**the in-app Microphone button is completely disabled**.
- On **any platform**, if a configured global shortcut conflicts with another app or Wayland's `GlobalShortcuts` portal is unavailable (e.g., compositors without that portal), `shortcut` is marked `required: true, ready: false` (`setup.rs:80-81`), **disabling the in-app Microphone button** until the user opens Settings and clears the shortcut string.
- Every startup runs `setup_permissions` (`ui/setup.js:74`), which opens the microphone stream, reads a frame, and closes it (`mic::check_input`)—causing Bluetooth headsets on macOS/Windows/Linux to briefly glitch into low-quality HFP/SCO telephony profile every time the app launches, even if the user hasn't started dictating.

**Fix:** Separate **Core Dictation Readiness** (Model Ready + Mic Available) from **Optional Feature Readiness** (External Typing Status + Global Shortcut Status). Degrade gracefully to in-app dictation with a clear status badge instead of locking the record button.

---

### 7. State Sprawl and WebView-Owned Persistence (`AppState` + `ui/main.js` + IndexedDB)

State management is split across two complex, loosely synchronized layers:
- **Rust (`src-tauri/src/app.rs:86-109`):** `AppState` holds **21 independent `Mutex` and `Atomic` fields** with manual lock ordering rather than a single actor/command loop owning session lifecycle.
- **Frontend (`ui/main.js`, `ui/recovery.js`, `ui/history.js`):** `ui/main.js` (~1,105 lines) tracks **33 module-level mutable `let` flags** (`initializing`, `active`, `pending`, `restoringSession`, `restartPending`, `restartInProgress`, `resumingCurrent`, etc.), runs two continuous `1500 ms` polling intervals (`ui/setup.js:77`, `ui/model-setup.js:78`) on top of Tauri events, and owns **all transcript history and crash-recovery checkpoints in browser IndexedDB**.

**Why IndexedDB in the WebView is the wrong home for transcripts:**
1. Dictation is primarily a **background / global-shortcut workflow**. Relying on a backgrounded or minimized WebView to receive IPC events and commit throttled 250 ms IndexedDB transactions means OS WebView suspension, window close-to-tray, or headless/CLI operation breaks history and recovery.
2. Roughly ~400 lines of subtle frontend synchronization (`instance_id`, `savedTerminal`, `deferredSessionEvents`, `TranscriptRecovery` queue blocking) exist only to reconcile Rust's in-memory `SessionSnapshot` with WebView IndexedDB across reloads.
3. Moving transcript history & draft checkpointing into **Rust** (SQLite or atomic append-only JSONL in `app_data_dir` with `0600` permissions) makes the Rust host the single source of truth, survives WebView reloads/crashes trivially, and fixes two open production blockers at the same time:
   - **Restore defaults pruning history** (`ui.rs:575` + `ui/main.js:842` silently resets `history_limit` to 10 and deletes older entries).
   - **Export filename collisions** (`ui.rs:465` overwrites same-second exports without `create_new(true)` or a Save-As dialog).

**Implementation status:** draft and history now live in the Rust JSONL journal
(`store.rs`); the WebView pages them and imports old IndexedDB once. Export
collisions are refused (Save As remains future work), and Restore defaults keeps
retention. See Stage 4 in `IMPLEMENTATION-PLAN.md`.

---

### 8. Missing Single-Instance Guard and Background Dictation UX

- **No single-instance lock:** Launching Arxell Speak twice shares `settings.json`, IndexedDB, global shortcuts, and `parakeet-...gguf.part` downloads concurrently (`model_store.rs` only guards within a single process), corrupting partial downloads or fighting over global hotkeys. Adding `tauri-plugin-single-instance` (or an OS file lock in `app_data_dir`) is essential.
- **Toggle-only shortcuts & zero background feedback:**
  - Shortcuts only support press-to-start / press-to-stop toggling (`shortcuts.rs:159`). Adding **Push-to-Talk (Hold to Speak, Release to Insert)** is both the most natural developer workflow and eliminates nearly all modifier-release race conditions during text injection (see `docs/PLATFORM-DELIVERY-ISSUES.md`).
  - **Implementation status:** profile ownership/IPC and hold-to-speak are now
    implemented; see Stage 2 and `ACTIVATION.md`.
  - While dictating into another window, Arxell provides no unobtrusive visual indicator (floating mini-pill or tray icon) and no optional subtle audio earcon on start/stop/error—so users cannot tell if dictation is listening, finalizing, or stopped due to a delivery error without switching windows.
