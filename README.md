# Arxell Speak

**In-progress refactor:** See [implementation plan and verified progress](docs/IMPLEMENTATION-PLAN.md).
Current source separates optional shortcut/desktop access from microphone/model
readiness, defaults spoken controls off for new settings, preserves history
retention on Restore defaults, and refuses to overwrite existing exports.
Older preview-artifact notes below describe those artifacts, not acceptance of
these source changes.

Current source also adds [hold-to-speak, CLI activation and tray controls](docs/ACTIVATION.md),
profile-scoped single-instance ownership, and more detailed delivery diagnostics.
Native Linux evidence is limited to the isolated GNOME Wayland/Ptyxis cases
recorded in the implementation plan; Windows/macOS acceptance is still pending.
Reproduced-and-fixed X11 Unicode delivery evidence is recorded in
[desktop delivery validation](docs/DESKTOP-DELIVERY-VALIDATION.md).

Local-first English dictation: a Rust/Tauri desktop host, a vanilla JavaScript
interface, and a pinned Parakeet speech model running through `transcribe.cpp`.

**Current candidate: 0.1.2-rc.6 — internal test preview.** This is not a public
production release. Automated tests, a native build, an installed-app test, and
microphone-to-destination acceptance are different kinds of evidence; none
substitutes for the others.

- [Internal preview installation and test checklist](docs/INTERNAL-PREVIEW.md)
- [Production-readiness backlog and remaining release gates](docs/PRODUCTION-READINESS.md)

## Current functionality

- Live microphone dictation with voice-activity detection, streaming text,
  silence-stop, explicit stop/cancel, and configurable spoken controls.
- Editable current transcript; copy, text-file export, and resume.
- Host-owned local transcript history with retention limits and paging.
- Host-owned draft checkpoints, atomic previous-transcript/new-draft
  transitions, and restoration of interrupted text. Recovery never restarts
  recording.
- One curated model, resumable download, SHA-256 verification, eager loading,
  and CPU/GPU selection.
- Configurable global shortcut and host-owned streaming delivery into an
  external application, subject to native access and destination checks.
- Optional authenticated loopback transcription API, disabled by default.

These features are implemented, not universally hardware-validated. Windows
and macOS microphone, permissions, installed operation, and cross-application
input remain platform acceptance work. Linux results do not establish that
other platforms or every application work.

## GPU compatibility

Desktop builds include GPU support, but do not require it for every session.
The independent headless worker defaults to a CPU-only build:

| Platform | Included GPU backend | Intended device families |
| --- | --- | --- |
| Windows / Linux | Vulkan | Compatible NVIDIA, AMD, and Intel discrete/integrated GPUs |
| macOS | Metal | Apple Silicon M-series GPUs |

The pinned Vulkan implementation requires a Vulkan 1.2-or-newer runtime and
16-bit storage-buffer support, as well as adequate available memory. Driver
capabilities and actual inference must be checked on each claimed GPU. No
minimum VRAM figure or certified GPU-model list has been established.

**Auto** tries the platform GPU and falls back to CPU if model loading fails.
**CPU only** and **GPU only** are available; GPU only reports an error rather
than falling back. Fallback does not guarantee recovery from a missing runtime
DLL or a driver crash. CUDA, ROCm, NPUs, multi-GPU pooling, and an in-app exact
GPU picker are not enabled in this application configuration. Intel Macs are
not an established support target.

Users need the appropriate graphics driver/runtime, not the development SDK.
Builders need Vulkan headers, the loader import library, and shader tools on
Windows/Linux; macOS uses its Metal toolchain.

## First run and model setup

The curated model is **Parakeet Unified English 0.6B Q4_K_M**, 477,274,496 bytes
(about 477 MB). Its expected SHA-256 is:

```text
a8bf3de2b393bd14ead5a858c3748d5e3b07a20fdeabdd3b498fba4f463fa929
```

On a new installed profile, the host downloads the model to its application-data
`models/` directory. The model is separate from the installer. The setup panel
shows download progress, verification, and model loading; cancellation retains
partial data, and retry resumes it when possible. Recording stays unavailable
until the model is loaded and the current enabled access requirements pass.

Download status is stored in the native host and can be queried after a WebView
reload. The host saves the default selection and initiates loading after a
successful transfer; it does not depend on a frontend completion listener. A
user-selected custom path is not silently replaced, including if it changes
while a transfer is running. A custom file must still match the curated model.

First-run internet access is required unless a verified model is already
available. Subsequent transcription is local; audio is not uploaded for
recognition. Real offline, disk-full, interrupted-transfer, and driver failure
acceptance remain part of the readiness backlog.

## Transcript recovery and privacy

While text is changing, checkpoint scheduling is throttled to 250 ms rather
than postponed until speech stops. The Rust host appends each checkpoint to a
local journal and acknowledges it only after flushing and `fsync`; the WebView is
not the durability boundary. This reduces but does not eliminate loss from an OS
crash or power failure, and checkpoints still held in memory can be lost.

Starting a different transcript archives the previous text and replaces the
current draft in **one journal record**. A failed host write blocks later
checkpoints from overwriting the previous recoverable draft and displays a
persistent **Retry saving** warning. Keep that window open and copy/export
important text if storage is failing. Pending writes held only in memory cannot
survive process termination.

Interrupted drafts are restored as text, not restarted recordings. A native
process/session identity distinguishes a WebView reload of a running session
from a new process, avoiding a duplicate archive for the same session.

History is local host storage in the app-data directory (a JSONL journal,
`0600` on Unix). Audio is not saved by the app. Hiding history does not stop
saving it.
Retention defaults to 10 archived transcripts; unlimited history is paged and
still capped at 10,000 entries. Reducing retention permanently deletes older
entries. Existing WebView IndexedDB history is imported once; if that read fails,
the old database is preserved and new history continues in the host store.
**Known limitations:** a colliding export filename reports an error rather than
offering Save As, and OS-crash/power-loss acceptance is still pending. See the
readiness checklist.

## Cross-application typing and permissions

Only stable recognition text is sent to the dedicated desktop delivery worker;
tentative text stays in Arxell. The worker binds one destination, checks focus,
and stops after an ambiguous insertion instead of replaying potentially
already-delivered text. It does not use the clipboard or automatically send
Enter. Already-delivered text is not erased when a session is cancelled.

- **Windows:** UI Automation and Unicode `SendInput`; password and elevated
  destinations are refused where detectable. Real application testing is pending.
- **macOS:** Accessibility permission is required for external typing, plus
  microphone access for recording. Packaged permission testing is pending.
- **Linux / Wayland:** in-app dictation and direct accessibility edits do not
  need keyboard access. For editors or terminals that require keyboard input,
  select **Grant access** under **Settings → Shortcuts & delivery** and approve
  the **Allow remote interaction** dialog. Arxell does not request keyboard
  access at startup. Global shortcut authorization is separate. When the
  compositor supports remote keyboard state via EIS, Arxell checks that state
  rather than relying on the shortcut-release event. On older portals without
  EIS, keyboard delivery still requires the shortcut release to be reported.
  EIS keyboard delivery can type characters available on the active keyboard
  layout; if a character cannot be typed, the full transcript stays in Arxell.
- **Linux / X11:** keyboard delivery requires the explicit in-app X11 setting;
  there is no equivalent system consent dialog.

External and terminal typing currently default to enabled. Terminal input cannot
reliably identify every secure prompt or application input mode. Use only an
intended disposable input area when testing. On platforms that require desktop
access, disable external typing if access is unavailable. Clear an unavailable
shortcut to use the microphone button instead.

## Build from source

For GUI-independent CPU transcription and the local worker, see
[Headless core and worker](docs/HEADLESS.md).
For opt-in authenticated loopback REST, see [REST API](docs/REST-API.md).
Optional pinned-TLS peers and remote-only builds: [LAN mode](docs/LAN.md).
Optional offline-verified model directories: [Model bundles](docs/MODEL-BUNDLES.md).

Use Rust, Node.js/npm for packaging, CMake, and the platform's Tauri/native build
prerequisites. Dependencies are pinned by the workspace `Cargo.lock` and
`package-lock.json`; native engine code is pinned to `transcribe.cpp` v0.4.1.

### Linux development

Install the Linux Tauri dependencies and the XKB development library
(`libxkbcommon-dev` on Ubuntu).

```bash
npm ci
./dev-build.sh check
./dev-build.sh build
./dev-build.sh run
./dev-build.sh test
./dev-build.sh lint
```

The helper keeps build output in `.local/target/` and uses existing local shader
tools when present. It exports a checkout-local `ARXELL_MODEL` path for development;
that is intentionally different from an installed first-run profile. Do not
use that environment override when testing automatic installed-model setup.

Linux packages:

```bash
./dev-build.sh package           # .deb and AppImage
./dev-build.sh package deb
```

Artifacts are in `.local/target/release/bundle/`. Debian dependencies are derived
from the executable using `dpkg-shlibdeps`. A package built on a newer Linux
release is not automatically compatible with older distributions. Prior local
packages do not establish that this candidate is install-tested.

### Windows internal preview

With MSVC C++ Build Tools, Rust, Node/npm, CMake, a Vulkan SDK, and an installed
SPIRV-Headers CMake package available:

```powershell
.\scripts\build-windows-preview.ps1 -VulkanSdk '<SDK directory>' -SpirvHeaders '<headers prefix>' -TargetDirectory '<clean candidate build directory>'
```

Pin SPIRV-Headers to commit `6efe5ae6b7c6ad29da3f2cc3f164b9c3d72b78b1`
(the Linux CI pin) and install its headers/CMake package with CMake to the chosen
prefix. The older Vulkan SDK alone does not provide that package. Use a dedicated
clean target for the first candidate build: copied CMake caches can retain
absolute paths to a different SDK or Windows account. Windows execution policy
may require an explicitly approved process-scoped script invocation; the helper
does not change persistent execution policy.

The script sets build environment variables only for its process, runs Windows
Rust tests, and uses Tauri to produce an unsigned x64 NSIS installer. It writes
`preview-artifacts/` with an explicitly named internal-preview installer,
installation notes, SHA-256 checksums, and a build receipt. It does not install
system SDKs or drivers. Source-snapshot builds can include `SOURCE-INFO.json`
with the baseline commit and per-file hashes; a dirty worktree must not be
mislabelled as an unmodified commit.

This preview uses the existing application identifier and data locations. It
is **not an isolated side-by-side product**. Back up existing data and close
older instances before installing or launching it.

### CI status and limitations

The build workflow tests/builds Linux, Windows, and macOS. The release workflow
can create draft packages, but is not a complete release-quality gate. The
GPU-mandatory baseline passed Linux/macOS CI; its Windows job was cancelled
during SDK installation. The local workflow changes replace the SDK installer
with pinned archive extraction; they still require validation in CI.

There is no published release established by this repository review. A previous
Windows release executable had no GPU features in its build fingerprint and
must not be treated as evidence for the current Vulkan candidate.

## Automated checks

```bash
./dev-build.sh test
./dev-build.sh lint
PATH="$HOME/.cargo/bin:$PATH" cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
node --test tests/*.test.mjs
/usr/bin/python3 scripts/test-ui.py
```

The UI runner requires system Python GTK3/WebKit2 4.1 bindings and `broadwayd`.
It uses temporary storage, an isolated display, and mock native IPC: no
microphone, real model download, OS consent, or keyboard input. Its recovery
checks cover continuous updates, live WebView reload, interrupted-session
restoration, atomic transaction rollback, failed-write retry, and download
snapshot/cancel/retry/verify/load/ready presentation.

Native destination fixtures in `tests/desktop-field.py` and
`tests/desktop-electron.py` are separate, explicitly isolated tests. Ordinary
Rust tests leave desktop-dependent input tests ignored. Do not run those
fixtures against personal applications or interpret mock UI checks as native
keyboard evidence.

The end-to-end Wayland test exercises real GNOME shortcut authorization and
activation, audio capture through a private PipeWire source, production
recognition, the Arxell WebView transcript, and real keyboard delivery to a
GTK4/VTE terminal (or Ptyxis with `--terminal ptyxis`) with no shell attached.
It checks that text reaches the terminal while dictation is still active and
compares the final PTY bytes to
Arxell's transcript. The cases include releasing either key first with
`Ctrl+Space`, a second modified shortcut, and holding Ctrl down after the
shortcut releases. A missing shortcut-release event alone must not block
EIS delivery; a held modifier must not send any keys.

```bash
./dev-build.sh build
/usr/bin/python3 tests/wayland-terminal-e2e.py
```

This opt-in test needs GNOME Shell with headless support, the GNOME portal and
shortcut provider, `dbus-daemon`, AT-SPI, PipeWire with its ALSA plugin,
WirePlumber, Python D-Bus bindings, and GTK4/VTE 3.91 typelibs (or Ptyxis,
which doesn't need the typelibs). Use `--dbus-daemon` or `--vte-typelib-dir`
for tools outside standard paths, and
`--case` to run a single scenario. No permission is granted and no input is
sent on your real desktop. Use `--help` for the app/model/backend options.

For recorded-audio engine checks, `src-tauri/examples/` contains batch and
streaming smoke tools. These do not establish microphone latency or the full
installed user workflow.

## Source layout

- `src-tauri/src/`: capture, recognition, model storage, settings, IPC/API,
  setup, shortcuts, and delivery; OS adapters are in `platform/`.
- `ui/`: interface, history/recovery, shortcut recorder, and setup presentation.
- `tests/`: unit and isolated GUI/native fixtures.
- `scripts/`: packaging and isolated test helpers.
- `docs/PRODUCTION-READINESS.md`: authoritative backlog, not completed acceptance.

Do not remove the local API or spoken controls just because a historical review
proposed it; those remain explicit product-scope decisions.
