# Headless core and worker

The root Cargo workspace contains `voice-core`, `voice-daemon` (`voiced`), and
the existing `src-tauri` desktop app (the default member). `Cargo.lock` now lives
at the repository root. Existing desktop module paths re-export the extracted
code, preserving public imports and audio/inference behavior.

## Independent builds

```sh
# No GUI, microphone device libraries, GPU SDK or native inference dependency:
cargo test --locked -p voice-core -p voice-daemon --no-default-features

# CPU inference: requires a C/C++ toolchain and CMake, not Tauri/GTK/ALSA/Vulkan.
cargo build --locked -p voice-daemon
cargo run --locked -p voice-daemon -- probe
cargo run --locked -p voice-daemon -- transcribe tests/fixtures/jfk.wav

# Opt-in native fixture acceptance (requires the curated local model):
python3 tests/headless-worker.py --binary target/debug/voiced

# Explicit GPU builds (platform SDK/toolchain required):
cargo build --locked -p voice-daemon --features vulkan  # Linux/Windows
cargo build --locked -p voice-daemon --features metal   # macOS
```

`voice-core` has no default features. `capture` enables the existing CPAL
microphone adapter; `transcribe` enables the pinned transcribe.cpp adapter;
`vulkan`/`metal` add GPU support. Desktop builds explicitly retain capture and
their existing platform GPU backend. Selecting the desktop and daemon in the
same Cargo invocation unifies core features: use separate commands to verify
CPU-only/no-inference isolation. Mobile portability is not claimed.

## Commands

The following describes the default local provider. Explicit `--peer` builds/
commands route batch work remotely instead; see [LAN.md](./LAN.md).

Global options precede the command: `--model PATH`, `--backend cpu|auto|gpu`.
The default path is `$ARXELL_MODEL`, or `models/parakeet-unified-en-0.6b-Q4_K_M.gguf`
relative to the current directory. Only the existing curated size/SHA-256 is
accepted; this stage adds neither model downloads nor bundles. CPU is the worker
default. `gpu` fails if unavailable; `auto` retains the existing GPU-then-CPU
load policy. There is no mid-request retry or remote fallback.

- `probe`: JSON backend/device inventory; no model or microphone opened.
- `transcribe FILE.wav`: final text on stdout; backend/errors on stderr.
- `serve --stdio`: load one verified model, then process local JSONL requests:

```json
{"id":1,"file":"/absolute/path/audio.wav"}
```

Responses are `{"id":1,"text":"..."}` or `{"id":1,"error":"..."}`.
Malformed requests return a null ID. Unknown fields are rejected. An oversized
record terminates the worker without treating its tail as a new request. EOF
exits. Output failure terminates the worker; requests are not replayed.

`serve --http IP:port` is a separate, opt-in authenticated loopback REST mode;
see [REST-API.md](./REST-API.md) for its contract, credentials and stricter upload
limits. It is not enabled by stdio mode or desktop startup.

The default local stdio mode is a trusted pipe interface with filesystem access
as the invoking user, not an authenticated remote protocol. Without `--peer` it
opens no sockets. Neither provider mode captures
microphone audio, requests no desktop permissions, and writes no history or
settings. It does not install a background service. It can run alongside the
desktop but does not share its model instance or scheduling budget.

## Bounds and scheduling

- WAV only, 8–192 kHz, 1–8 channels; integer PCM/float decoded by `hound`, mixed
  to mono and resampled by the extracted desktop processor. Invalid/nonfinite
  input is refused. Sinc overshoot is clamped at the normalized PCM boundary.
- 128 MiB regular-file limit, 120-second audio limit, 16 KiB JSONL record limit.
- `Scheduler` admits one active inference request with no waiting queue; callers
  attempting concurrent admission get a busy error. The stdio adapter reads one
  request at a time and applies pipe backpressure, rather than buffering jobs.
- 180-second inference deadline cancels the same native token used by desktop
  stop/cancel paths. Cancellation is cooperative, not a hard process-kill bound;
  a provider or streaming source ignoring it can still stall. WAV decoding and
  initial model verification/loading are outside that inference deadline.
- Library audio/deadline settings must be positive and at most 600 seconds.
  Streaming PCM and text output are bounded; final text is capped at 2 MiB.
  A panic poisons model ownership rather than reusing uncertain provider state.

Desktop session ownership, interactive priority, transcript recovery, shortcuts,
and destination-safe delivery remain in the desktop host. They have not been
replaced by the worker scheduler. Loopback REST is Stage 6A; LAN integration is
available as an optional explicit-peer Stage 6B slice; see [LAN.md](./LAN.md).
Automatic discovery remains deferred. Optional verified model bundles are
[Stage 7A](./MODEL-BUNDLES.md); ONNX, TTS and wake word remain later Stage 7 work.
Native Windows/macOS acceptance remains
pending regardless of these independent headless tests.
