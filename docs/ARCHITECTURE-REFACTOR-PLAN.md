# Recommended Refactor Blueprint: Lean Voice Engine + Thin Desktop Client

> This is the original architectural proposal, not a verified rewrite mandate.
> [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) supersedes its execution order
> and records corrections to unsupported claims and unsafe delivery assumptions.

Given the issues documented in [`CODEBASE-REVIEW.md`](./CODEBASE-REVIEW.md) and [`PLATFORM-DELIVERY-ISSUES.md`](./PLATFORM-DELIVERY-ISSUES.md)—combined with the broader goal of a lightweight, LLM-independent voice pipeline that works locally or across a LAN and integrates cleanly with standard tools like OpenCode—**a structural workspace refactor (keeping ~30% of current code and rewriting the engine/API/delivery boundaries) is clearly better than continuing to patch the current monolith.**

---

## 1. What to Keep vs. What to Rewrite

| Subsystem | Action | Rationale |
| :--- | :--- | :--- |
| `mic.rs` + `audio.rs` (CPAL + Rubato + VAD framing) | **Keep & extract** | Clean, bounded, deterministic resampling and framing. Extend with a 500 ms lock-free pre-roll ring buffer for wake-word/PTT triggers. |
| `model_store.rs` (Resumable HTTP Range + SHA-256) | **Keep & generalize** | Generalize from one hardcoded Parakeet GGUF constant to declarative **Model Bundles** (`manifest.json` + weights + tokens). |
| `ui/` visual design (HTML/CSS layout) | **Keep & thin out** | Clean, lightweight UI; strip IndexedDB recovery/history and 33-flag state machine out of JS and make the UI a stateless view over Rust state. |
| `delivery.rs`, `submit.rs`, `target.rs`, `session.rs`, `segmenter.rs`, `segments.rs`, `cue.rs`, `gate.rs` | **Delete (~2,200 LOC)** | Dead modules + fragile spoken-cue machinery that causes the 250 ms stream-shattering bug and accidental session wipes. |
| `platform/*` + `desktop.rs` (Full-document accessibility readback) | **Rewrite (~1,200 LOC -> ~500 LOC)** | Replace 512-node AT-SPI BFS, per-char D-Bus/EIS syncs, and whole-document `GetText` checks with **Window/PID Focus Guard + Batched Keystroke / Clipboard-Preserving Fast Paste**. |
| `host_api.rs` + `engine.rs` | **Rewrite into `voice-core` + `voiced`** | Replace proprietary loopback-only WebSocket and single-GGUF lock-in with **OpenAI-compatible HTTP REST** (`/v1/audio/transcriptions`, `/v1/audio/speech`) + swappable ONNX / GGML providers (local or LAN). |

---

## 2. Target Cargo Workspace Architecture

Split the single `src-tauri` crate into a clean 3-crate Cargo workspace so the voice engine has **zero dependency on Tauri, GTK, or WebView**:

```text
arxell-stt/
├── crates/
│   ├── voice-core/        # Pure Rust library (Desktop, Headless Linux, iOS/Android via UniFFI/C-ABI)
│   │   ├── audio/         # CPAL/miniaudio capture + playback, Rubato resampler, 500ms ring buffer
│   │   ├── providers/     # Trait-based VAD, WakeWord, STT, TTS (Local ONNX, Local GGML, Remote LAN)
│   │   ├── bundles/       # Declarative Model Bundle loader, downloader & SHA-256 cache
│   │   ├── pipeline/      # Single clean Session Actor (Idle -> Listening -> Finalizing)
│   │   └── server/        # Axum HTTP + WS server (OpenAI REST API + low-latency streaming WS + mDNS)
│   │
│   ├── voice-daemon/      # Tiny CLI & headless LAN server binary (`voiced`)
│   │                      # `voiced serve --lan`, `voiced transcribe file.wav`, `voiced dictate`
│   │
│   └── desktop-io/        # OS integration crate (Linux Wayland/X11, macOS, Windows)
│                          # Focus Guard, Batched Unicode/EIS/XTest Injector, Fast-Paste, PTT/Toggle Hotkeys
│
├── src-tauri/             # Thin Tauri v2 GUI shell + SQLite/JSONL history + Tray / Floating Pill
└── ui/                    # Stateless ~350-line vanilla JS frontend driven by Rust snapshots
```

### Why this split pays off immediately
1. **Testable without a GUI or compositor:** `voice-daemon` (`voiced`) can be tested, benchmarked, and run as a background service on Linux/macOS/Windows—or on a headless GPU server—without spinning up WebKitGTK or GNOME Shell.
2. **Mobile & embedded ready:** `voice-core` compiles cleanly to Android (`aarch64-linux-android`) and iOS (`aarch64-apple-ios`) via C-ABI / `UniFFI`.
3. **Eliminates split-brain state:** One Rust `SessionActor` owns session state, SQLite/JSONL transcript history, and draft recovery. Closing the main window to the system tray never loses a transcript or interrupts shortcuts.

---

## 3. Standard API First (OpenCode & Ecosystem Compatibility)

As noted, full-duplex WebSockets are useful as an *advanced* transport, **but standard developer tools like OpenCode, Continue, Aider, LibreChat, and CLI scripts expect the standard OpenAI Audio REST API**.

Build the HTTP server (`axum` on `tokio`, which is already in the dependency tree) around **two tiers**:

### Tier 1: Standard OpenAI-Compatible REST (Primary External Boundary)
- `POST /v1/audio/transcriptions`
  - Accepts standard `multipart/form-data` (`file` in WAV, OGG/Opus, WebM, MP3, FLAC, or PCM + `model`, `language`, `response_format=json|text|verbose_json`).
  - Decodes/resamples in-memory via `symphonia` + `rubato` and runs through the loaded `SttProvider` (either locally or forwarded transparently to a LAN `voiced` server).
- `POST /v1/audio/speech`
  - Accepts `{ "model": "kokoro-en", "input": "...", "voice": "af_heart", "response_format": "wav|opus|pcm" }`.
  - Streams synthesized TTS audio chunks back with low time-to-first-byte.
- `GET /v1/models` & `GET /health`
  - Reports loaded/available STT & TTS model bundles and active compute backend (CPU, Vulkan, Metal, CUDA, CoreML, or LAN peer).

**Auth & LAN policy:**
- Loopback (`127.0.0.1` / `::1`) can optionally run withoutOrigin-header blocks so local Electron/Tauri/browser apps (like OpenCode desktop) connect effortlessly using a standard `Bearer` API key (or unauthenticated loopback if user-configured).
- LAN binding (`0.0.0.0` / Tailscale interface) is opt-in (`--lan` or Settings toggle), requires Bearer token auth, and advertises via mDNS (`_arxell-voice._tcp.local`).

### Tier 2: Streaming Extension (`/v1/audio/transcriptions/stream` WebSocket)
- Used by Arxell's own desktop dictation client, mobile thin clients, and LAN node-to-node offloading when live partial words (`interim` / `committed`) are wanted during speech.
- Sends `16 kHz PCM16` or `Opus` frames upstream and receives `{ "committed": "...", "tentative": "..." }` JSON frames downstream.

---

## 4. Unifying Local & LAN Compute Providers (STT, TTS, VAD)

Define three minimal async/streaming traits in `voice-core`:

```rust
pub trait VadProvider: Send {
    fn is_speech(&mut self, pcm_16k: &[f32]) -> Result<f32, VoiceError>; // probability 0.0..=1.0
    fn reset(&mut self);
}

pub trait SttProvider: Send {
    fn transcribe_batch(&self, pcm_16k: &[f32]) -> Result<Transcript, VoiceError>;
    fn start_stream(&self) -> Result<Box<dyn SttStream>, VoiceError>;
}

pub trait TtsProvider: Send {
    fn synthesize_stream(
        &self,
        text: &str,
        voice: &str,
        on_chunk: &mut dyn FnMut(&[f32], u32) -> bool,
    ) -> Result<(), VoiceError>;
}
```

Every stage has two implementations behind the exact same trait:
1. **`LocalProvider`** (in-process inference via ONNX Runtime or GGML).
2. **`RemoteLanProvider`** (forwards audio/text to a LAN `voiced` instance over HTTP/WebSocket, with automatic fallback to `LocalProvider` if the LAN host is unreachable).

**Practical hybrid topology:**
- **Wake Word + VAD (`earshot` or Silero VAD ONNX)** always run locally on the edge device (<2 MB RAM, <1% CPU) together with a **500 ms pre-roll circular buffer**, so silent room audio never crosses Wi-Fi.
- **STT & TTS** run either locally (e.g., quantized INT8 Moonshine / Parakeet / Piper / Kokoro on a laptop/phone) or on a LAN GPU rig (e.g., Parakeet 0.6B/1.1B + Kokoro/F5-TTS on a gaming PC).

---

## 5. Swappable Models via ONNX Runtime (`ort`) + Model Bundles

To make swapping STT, TTS, VAD, and Wake-Word models effortless without hardcoded SHA-256s or model-specific Rust forks:

### Primary Framework: ONNX Runtime (`ort` crate) with Dynamic / Optional GPU Execution Providers
- **Why ONNX over GGML as the primary voice runtime:**
  - Speech architectures vary wildly (Conformer-CTC, FastConformer-TDT, Whisper encoder-decoder, SenseVoice, Kokoro StyleTTS2, Piper VITS, Silero VAD, openWakeWord). Nearly **all** of them publish official or `sherpa-onnx` INT8/FP16 ONNX exports, whereas GGML requires hand-written C++ graph implementations per model family.
  - Hardware acceleration works across **CoreML** (macOS/iOS Neural Engine), **DirectML** (Windows AMD/Intel/NVIDIA without Vulkan driver headaches), **CUDA/ROCm**, **NNAPI** (Android), and **CPU (AVX2/NEON)**—and missing GPU runtimes never prevent binary startup when loaded dynamically.
- **Keep `transcribe-cpp` as an optional Cargo feature / backend:** Because `SttProvider` is a trait, `transcribe.cpp` can remain an optional backend if 4-bit GGUF quantization on Vulkan/Metal proves faster for a specific model, without locking the application to a single GGUF file.

### Self-Contained Model Bundles (`*.voicepack` directory)
Replace hardcoded `DEFAULT_MODEL_SHA256` checks with a `manifest.json` inside each model folder:
```json
{
  "id": "parakeet-tdt-0.6b-v2-int8",
  "kind": "stt",
  "pipeline": "nemo-transducer",
  "sample_rate": 16000,
  "files": {
    "encoder": { "path": "encoder.int8.onnx", "sha256": "..." },
    "decoder": { "path": "decoder.int8.onnx", "sha256": "..." },
    "tokens":  { "path": "tokens.txt", "sha256": "..." }
  }
}
```
- Integrity is verified **on download/import** (and cached via file size + `mtime`), eliminating the 477 MB full-disk read on every startup while allowing users to install, swap, or drop in custom STT and TTS packs freely.

---

## 6. Multi-Trigger Activation Architecture

Feed all activation triggers into one `TriggerController` backed by the 500 ms pre-roll ring buffer:
1. **Push-to-Talk Hotkey (Recommended default for external typing):** Hold shortcut -> capture speech (including 150 ms pre-roll so early syllables aren't clipped) -> release shortcut -> finalize & inject via Fast Paste or batched keystrokes.
2. **Toggle Hotkey:** Press to start streaming; press again (or hit 1.5–2.5 s VAD silence timeout) to finish.
3. **Local Wake Word (Optional):** Lightweight ONNX wake-word model (`openWakeWord` / `microWakeWord`) scanning 80 ms frames from the local ring buffer when enabled; transitions immediately to `Listening` on trigger.
4. **IPC / CLI / HTTP Trigger:** `voiced trigger toggle` (lets Linux Wayland users on *any* compositor—Sway, Hyprland, KDE, GNOME, Cosmic, Niri—bind native compositor keybinds like `binds { Mod+Space { spawn "voiced" "trigger" "toggle"; } }` with **zero XDG GlobalShortcuts portal friction**!).

*(Note how huge #4 is on Linux: supporting `arxell-speak --toggle` / Unix socket IPC over single-instance means Linux tiling-WM and Wayland users always have a 100% bulletproof native hotkey path even when `xdg-desktop-portal` shortcuts misbehave!)*

---

## 7. Pragmatic Execution Roadmap

### Phase 1 — Stabilize Core Dictation & Fix Linux/macOS Delivery (Fastest High-Impact Wins)
1. **Fix `run_gated` 250 ms stream-shattering bug** (`live.rs:604`): Use a dedicated `utterance_end_ms` (e.g., 1,200–1,500 ms silence with 160 ms speech hold) instead of `cue.pre_gap_ms`.
2. **Delete dead modules & spoken-cue defaults**: Remove `delivery.rs`, `submit.rs`, `target.rs`, `session.rs`, `segmenter.rs`, `segments.rs`, and disable/remove `cue.rs` + `gate.rs`.
3. **Decouple Setup Gate (`setup.rs`)**: Allow in-app dictation whenever Mic + Model are ready; never disable the record button due to unconfigured/denied shortcuts or external desktop access.
4. **Replace Full-Document Readback Delivery (`desktop-io`)**:
   - Implement Window/PID Focus Guard + **Clipboard-Preserving Fast Paste** + **Batched Keystroke Injection** (single `SendInput` slice on Windows; `kCGHIDEventTap` + `kCGEventSourceStatePrivate` + `AXManualAccessibility` + `entitlements.plist` on macOS; cached `linux_focus` target + batched EIS/XTest + Level-3 `AltGr` + XWayland parent fix on Linux).
   - Add **Push-to-Talk** mode and single-instance CLI toggle (`arxell-speak --toggle` / `--ptt`).
5. **Move Transcript Storage & Recovery to Rust** (SQLite/JSONL) and enforce single-instance lock.

### Phase 2 — Extract `voice-core` + `voiced` & Standardize OpenAI API
1. Extract audio, VAD, model bundles, and STT traits into `crates/voice-core` + `crates/voice-daemon`.
2. Replace `host_api.rs` with `axum`-based **OpenAI-compatible `/v1/audio/transcriptions`** (supporting WAV/OGG/WebM/MP3/PCM + LAN auth + mDNS discovery) so **OpenCode** and other local tools can use Arxell as a drop-in STT server locally or across the LAN.

### Phase 3 — Multi-Model ONNX (`ort`) & TTS Pipeline
1. Add ONNX Runtime (`ort`) backend supporting swappable STT packs (Parakeet INT8, Moonshine, SenseVoice, Whisper) and TTS packs (Kokoro-82M, Piper) via `manifest.json` Model Bundles.
2. Expose `POST /v1/audio/speech` and `RemoteLanProvider` routing so any low-power laptop or mobile client can mix-and-match local VAD/wake-word with local or LAN-accelerated STT and TTS.
