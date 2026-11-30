# Voice pipeline implementation plan

Work proceeds in the order below. Checkboxes mean implemented and tested, not
native-platform acceptance. Existing uncommitted work is preserved; no bulk
rewrite or deletion of tests is part of this plan.

## Corrections to the review

The review is a proposal, not measured evidence. In particular:

- The current stream ends after **250 ms of detected silence**, not every
  250 ms of speech. Accuracy and latency effects require replay benchmarks.
- AT-SPI InsertText length semantics must be checked against the protocol and
  toolkit implementations; using UTF-8 byte length is not an established bug.
- Window/PID-only checks cannot protect against focus moving to another field
  or a password prompt within the same app. Keep exact-field safeguards where
  available. Transport acknowledgement is not application insertion evidence.
- Clipboard paste is neither universal nor safely restorable after a fixed
  delay. It must be explicit opt-in, avoid replay after uncertain delivery,
  and not overwrite a clipboard changed by the user. Do not silently add it.
- Missing shortcut-release evidence must not be replaced by a timeout that
  assumes physical modifiers are up. PTT does not eliminate all such races.
- macOS accessibility activation, event routing and signing concerns are test
  hypotheses, not proven first-run failures. Do not replace targeted input with
  global HID injection without native evidence.
- ONNX is a graph runtime, not a universal speech pipeline. Decoders, DSP,
  phonemizers, execution-provider support and model licences need individual
  validation. No blanket mobile CPU/memory/latency promises apply.
- A standard audio endpoint does not establish compatibility with a particular
  application's voice workflow; use client contract tests.

## Ordered work

1. **Core dictation reliability**
   - [x] Separate normal utterance endpointing from spoken-cue timing.
   - [x] Default spoken controls off; preserve explicit existing preferences.
   - [x] Make microphone/model readiness independent of optional desktop/shortcut access.
   - [x] Prevent export overwrite and retention loss from Restore defaults.
   - [x] Run Rust, JS and isolated UI regressions.
2. **Lifecycle and activation**
   - [x] Single-instance profile ownership and CLI/IPC toggle.
   - [x] PTT with explicit release/cancellation semantics and background feedback.
   - [x] One host session controller with typed activation commands; remove legacy code only after reference audit.
3. **Desktop delivery**
   - [x] Structured failure stages and accepted/uncertain/unattempted ledger.
   - [x] Linux event-assisted focus discovery with bounded fallback.
   - [x] XWayland parent support, keymap-aware planning and bounded batch preflight.
   - [ ] Faster IPC batching, only if native race tests justify reduced synchronization.
   - [ ] Explicit optional paste transport with conservative clipboard ownership.
   - [ ] Native disposable-field tests on Wayland/X11, Windows and macOS.
4. **Host-owned transcript persistence**
   - [x] Transactional native draft/history storage and IndexedDB migration.
   - [x] Preserve edit/resume/cancel/reload semantics and storage-failure recovery.
5. **Headless core extraction**
   - [x] Extract audio/contracts/inference adapters without Tauri/GTK dependencies.
   - [x] Optional inference backends, explicit capabilities and bounded scheduling.
   - [x] Headless daemon and independent tests/builds.
6. **Standard API and remote providers**
   - [x] Authenticated bounded multipart transcription REST, models and health (Stage 6A loopback subset).
   - [x] Explicit WAV/json/text contract tests; retain the existing desktop streaming extension. Other codecs/formats are explicitly unsupported.
   - [x] Optional TLS listener, explicit private-IP peers and out-of-band certificate/key pairing (Stage 6B explicit-peer slice).
   - [x] Batch remote STT routing with bounded deadlines/cancellation and no automatic replay or local fallback.
   - [ ] Automatic discovery, live remote streaming and desktop remote-provider settings (deferred; not implied by the explicit batch slice).
7. **Model bundles, ONNX, TTS and wake-word**
   - [x] Versioned, path-safe verified bundle manifests and capability checks (Stage 7A optional bundle slice for the validated Parakeet GGUF family).
   - [ ] One optional validated ONNX STT family before expanding model coverage.
   - [ ] One optional licensed native TTS pipeline plus standard speech REST endpoint.
   - [ ] Optional local wake-word/pre-roll with explicit always-listening consent.
8. **Release validation**
   - [ ] CI quality gates and clean-machine CPU/GPU packaging checks.
   - [ ] macOS signed/hardened microphone/Accessibility acceptance.
   - [ ] Performance, sleep/wake, permission revocation and endurance evidence.

Full duplex remains optional and outside the standard REST contract. A feature
is not complete merely because its trait, endpoint or placeholder exists.

### Lean-build constraint

New network/inference capabilities must not expand the default desktop runtime
or add always-running services. Prefer explicit configuration and reused
contracts/dependencies over background discovery, credential registries, SDKs
bundled into the app, or parallel inference architectures. Larger Stage 7
runtimes remain separate opt-ins, with one validated family and measured cost
before expansion; TTS and always-listening wake word are not default additions.
Do not add those features merely to satisfy the original proposal's checklist.

## Stage 1 evidence

- `./dev-build.sh test`: 135 passed, 4 native tests intentionally ignored.
- `./dev-build.sh lint`: passed (all targets, warnings denied).
- `node --test tests/recovery.test.mjs tests/shortcut.test.mjs`: 7 passed.
- `/usr/bin/python3 scripts/test-ui.py`: all four isolated WebKit/mock-IPC
  suites passed. These do not establish native desktop-input correctness.
- Formatting check also found pre-existing formatting differences in `live.rs`,
  `setup.rs`, `shortcuts.rs` and `ui.rs`; unrelated work was not reformatted.

Normal utterance silence now defaults to 1200 ms when spoken controls are off.
Existing explicitly enabled controls retain their short segmentation behavior;
no settings migration silently removes them. Export collisions now report an
error and retain the original file (Save As remains future work). Restore
defaults preserves retention and history visibility. Optional desktop access
is requested through Grant access rather than the core microphone setup check.

## Stage 2 implementation

- `instance.rs`: OS file locking on the resolved config directory before model,
  settings or shortcut side effects. Separate profiles are independent. The
  lock file is never unlinked while in use, and process death releases ownership.
  Authenticated loopback IPC has bounded messages and read deadlines; sent
  commands are never retried. Rust 1.89+ is now required for standard file locks.
- `activation.rs`, `session.rs`: typed local commands and a single host start,
  stop, cancel and held-release controller. Old workers finish before session ID
  replacement. A release from an old hold cannot stop a newer session.
- `shortcut_mode=hold`: release finalizes and then delivers text; no external
  updates while held. Spoken cues and inactivity-stop do not end a hold. The
  smaller of the configured limit and 60 seconds bounds a lost release signal.
  Toggle remains the default; existing explicit preferences are preserved.
- Tray menu: open/stop/cancel/quit, status tooltip and task-switcher title. Linux
  tray availability depends on the desktop and optional indicator runtime;
  missing runtime is checked before touching the upstream panic-prone loader.
  Closing the main window still quits; this is not a close-to-tray change.
- Bare Escape is no longer globally captured. Modified cancel shortcuts retain
  their existing platform-specific availability.
- Removed orphan `delivery.rs`, `submit.rs` and `target.rs` after reference audit.
  The old unused `SessionState` was replaced by the real host controller. Kept
  cue/segment helpers that are still used by live code or developer examples.
  Legacy submit preferences deserialize for compatibility but never send input.

### Evidence and remaining platform limits

Rust regressions cover cross-process profile exclusion, command forwarding,
authentication rejection, release scoping, stop versus cancel, PTT timing policy,
and settings defaults. All four isolated WebKit/mock-IPC suites and the JS suites
pass. Native Linux build and Clippy pass. Removed tests belonged to deleted
orphan implementations; they were not acceptance evidence for live delivery.

A real isolated GNOME Wayland/Ptyxis test passed hold-to-speak: captured fixture
audio reached both the WebView and shell-free PTY with identical 107-byte text,
and the PTY received nothing until the actual F8 release. This is one tested
desktop/terminal combination, not universal Linux support or real-mic evidence.
The earlier VTE attempt was blocked by a missing Vte-3.91 Python typelib; a prior
attempt timed out during shortcut authorization. These are retained limitations,
not successes. Windows/macOS native activation/tray/delivery remain unvalidated.

The full six-case native suite subsequently passed: function-key, chord,
modifier-first release, held-modifier refusal, alternate chord and hold-to-speak.
An additional native `ipc-toggle` case passed on the rebuilt source: a secondary
process forwarded `--toggle` without disrupting terminal delivery, `--stop`
finalized, and `--cancel` did not start another session. No shortcuts were
configured for the IPC case. Accepted terminal bytes matched the in-app text.

Older builds that do not implement profile locking must be closed before using
the new build. CLI forwarding requires the normal desktop environment; it is not
yet a headless daemon. Cold CLI invocations only open setup and never schedule a
future microphone start. Main-process errors reject forwarded commands rather
than opening a second owner.

## Stage 3 implementation in progress

Detailed reproduction, commands and safety limits:
[DESKTOP-DELIVERY-VALIDATION.md](./DESKTOP-DELIVERY-VALIDATION.md).

- Failure events now include discovery/validation/modifiers/recognition/insertion
  stage and accepted/uncertain/unattempted character counts. The footer tooltip
  exposes the counts. Terminal transport acceptance is **not** application
  readback; uncertain batches are never retried. Counts describe the text known
  at failure time, not future recognition updates.
- Linux focus-event identities are cached and tried before the bounded tree
  search. Every cached candidate still passes the same live focus, ancestry,
  ownership, selection and text checks. Late blur events cannot erase a newer
  focused object, and disconnect clears the hint.
- Portal parenting supports the actual Xlib/Xcb window ID when Arxell runs
  under XWayland on a Wayland desktop. The isolated XWayland-app/native-Wayland-PTY
  IPC-toggle scenario passed and asserts that the `x11:` parenting path ran.
- EIS planning simulates actual Shift/ISO_Level3_Shift keys and their combination
  in the supplied XKB layout. It does not guess that Ctrl+Alt means AltGr. German
  layout symbol regressions pass; real non-US-layout desktop tests remain open.
- macOS bundle configuration includes the hardened-runtime audio-input entitlement.
  This is packaging configuration, not a claim of signed-app acceptance.
- Reproduced and fixed X11 Unicode loss in a real Electron textarea on private
  Xvfb/Openbox. Temporary mappings now survive until field acknowledgement and
  restore on errors, use unused/unpressed keycodes, and avoid overwriting a newer
  mapping. Native CapsLock and German-layout/forced-acknowledgement-loss variants
  passed. A local ABI-correct XKB state structure avoids a pinned binding-layout
  error discovered while exercising CapsLock.
- Added 64-character preflight to X11 and Wayland EIS paths without reducing
  per-character focus/modifier checks or EIS synchronization. X11 terminals
  cannot acknowledge Unicode remapping, so unsupported batches are refused
  before sending their otherwise typeable prefixes.

**Intentionally held:** reducing per-character focus/modifier checks or removing
EIS synchronization without native race tests; clipboard-preserving paste without
ownership/format/restore-race tests; broad role-whitelist relaxation; replacing
macOS targeted event routing based on unverified first-run predictions. These
parts of the original review are not treated as mandatory changes.

### Stage 4 implementation

- `store.rs`: one JSONL journal in `app_data_dir/transcripts` is the source of
  truth. Draft checkpoints are acknowledged only after the append is flushed and
  `fsync`ed, so the WebView recovery queue retains a failed job instead of
  assuming an asynchronous write succeeded. Archive/new-draft transitions are a
  single record. History-wide operations (trim, clear, import) rewrite a synced
  temporary file and rename it, so a crash cannot expose a half-written snapshot.
- The journal is created `0600` and the directory `0700` on Unix, compacted at
  startup and after bounded growth, and replayed by skipping corrupt/unknown or
  partially written lines. A process-lifetime lock in the transcript directory
  prevents two profiles that resolve to the same app-data path from appending
  concurrently. Reads are paged from the replay and return the newest entries in
  chronological order. The UI's unlimited setting is still bounded at 10,000
  entries.
- New Tauri commands expose load/save-draft/replace/trim/clear/import. The
  WebView `history.js` is now a thin view over them and retains the existing
  serialized `TranscriptRecovery` queue, so a failed transition blocks later
  checkpoints until explicit retry.
- IndexedDB is read once, imported in order, and deleted only after the host
  acknowledges the durable import. If the legacy read fails, the original
  database is left intact, migration still marks the host usable, and new text
  goes to the host store. This is recorded as a manual-recovery fallback, not a
  claim that legacy data was imported.
- Regressions cover reopen/snapshot replay, corrupt/partial lines, retention,
  clear, paging, one-time import, oversized text rejection, Unix permissions,
  migration success/failure, and the existing edit/resume/cancel/reload/failed-write
  UI paths.

**Held:** killing the packaged app mid-dictation, real power-loss testing, and
Windows/macOS storage-path acceptance remain open.

### Current automated checks

- Rust: 142 passed, 4 native tests ignored by the unit suite (separate native
  evidence above). Includes a real subprocess holding the profile lock.
- Clippy: all targets, warnings denied, passed.
- JS: 9 tests passed (recovery, shortcut capture, and host-store migration). All
  four isolated WebKit/mock-IPC suites passed.
- Linux debug build passed. Formatting has been reconciled in touched Rust code.
- Signed installers, Windows/macOS native runs, non-US native Wayland layouts
  and clipboard experiments are not claimed as validated. XWayland parenting
  and German X11 layout evidence are narrow exceptions recorded above.
- The CapsLock Xvfb variant first failed through an XkbStateRec field-layout
  mistake; it now uses an ABI-correct local structure and passes with both
  `--caps-lock` and `--layout de --caps-lock --ack-loss`. One intermediate
  `lookup_mods`-based mask change was reverted after it failed the same
  fixture: effective event modifiers (`state.mods`) are required.

## Stage 5 implementation

- Root Cargo workspace: `voice-core`, `voice-daemon` and the existing desktop
  member. The existing lockfile moved to root; release settings remain unchanged.
  Desktop remains the default member. CI cache paths and workspace test/lint
  commands account for the split, so extracted tests are still run.
- Audio processing, capture contracts/timeline, microphone adapter, and the
  existing inference adapter moved to `crates/voice-core`. Desktop modules are
  compatibility re-exports, not duplicate implementations. GUI-owned sessions,
  activation, persistence, interactive priority, and delivery remain untouched
  by the structural extraction. Existing spoken-control/endpointing/PTT policy
  and destination safeguards are preserved.
- Optional core features separate CPAL capture, CPU inference, Vulkan and Metal.
  Desktop explicitly keeps its existing capture/platform GPU support; independent
  core tests can omit native inference and independent worker builds can omit
  both microphone and GPU libraries. Native example-only dependencies remain in
  desktop dev-dependencies. No ONNX or new model family was introduced.
- Backend-independent STT capabilities and cloneable cancellation contracts;
  native cancellation is forwarded to the original transcribe.cpp token, not
  replaced by a post-inference flag check. The headless scheduler admits one
  request, refuses concurrent requests without queueing, bounds PCM/text, and
  requests cooperative native cancellation at deadline. Poisoned providers are
  not reused. A source/backend ignoring cancellation cannot be forcibly stopped.
- `voiced probe`, `transcribe FILE.wav`, and `serve --stdio` work without a GUI.
  The worker accepts bounded local JSONL file requests, reuses one verified model,
  and returns one flushed response per request. WAV decode uses the extracted
  resampler, bounded file/duration/channel limits, and normalized finite samples.
  It opens no network socket, microphone, desktop integration or history store.
  It is not a system-service installer or a remote protocol. Details and commands:
  [HEADLESS.md](./HEADLESS.md).

### Stage 5 evidence and limits

- `./dev-build.sh test`: 152 passed (128 desktop, 21 core, 3 worker), the same
  4 native tests ignored. The 14 tests moved out of the desktop crate were retained;
  the lower desktop-only count does not represent deleted coverage.
- Independent no-inference and CPU-inference test commands each pass 21 tests
  (18 core without microphone support, 3 worker). These include deadline/native
  cancellation forwarding, busy refusal, invalid PCM/stream/text bounds, poisoned
  provider refusal, strict stdio records, WAV resampling and command contracts.
- Desktop/workspace and independent CPU/no-inference Clippy passed with warnings
  denied. Formatting, desktop Linux debug build and diff whitespace checks passed.
- All 9 JS tests and all four isolated WebKit/mock-IPC suites passed.
- `tests/headless-worker.py --binary target/debug/voiced` passed with the curated
  local model: CPU probe; real JFK fixture transcription; repeated stdio requests
  with identical batch results; malformed, unknown-field, missing-file and oversized
  record refusal. Captured stdout contained only text/JSON protocol output.
- Independent CPU dependency-tree inspection contains no Tauri/GTK/WebView/CPAL.
  `ldd target/debug/voiced` contains only C/C++ system/runtime libraries, not GUI,
  microphone or GPU runtime libraries. Separate invocations matter: Cargo unifies
  core features if the desktop is selected in the same command.
- CI now has a separate headless test/build/lint job without desktop/GPU package
  installation. This is configured, not claimed as a remotely completed CI run.

**Still open:** packaged/native Windows/macOS acceptance, post-extraction live
microphone/desktop-input acceptance, and all previously held delivery/storage
checks. Model loading/verification and WAV decoding are outside the inference
deadline. Desktop and standalone worker own independent model instances and do
not share GPU admission; cross-process coordination is not claimed.

## Post-extraction acceptance attempt

- Rebuilt the desktop successfully before the native rerun. The isolated Linux
  seven-case Wayland/Ptyxis runner was invoked but stopped at preflight because
  `dbus-daemon` is absent in this environment. Xvfb/Openbox are also unavailable
  for the true-X11 fixture. No system packages were installed, no test reached
  live microphone/typing, and this is not a new native pass. Earlier recorded
  evidence remains historical, not post-extraction acceptance.
- Windows/macOS native builds and installed acceptance were not run. Read-only
  access checks are not build evidence; coordinated native runs against an
  explicitly identified source snapshot remain required. Shared terminal panes
  were not used or interrupted. No workstation configuration was copied here.

## Stage 6A implementation — loopback REST subset

- `crates/voice-daemon/src/rest.rs`: explicit `voiced serve --http IP:port`,
  numeric loopback binds only, required environment-provided bearer key validated
  before model loading/listening. Authenticated `/health`, `/v1/models` and
  multipart `/v1/audio/transcriptions` use the Stage 5 provider/scheduler, not a
  second inference implementation. The desktop WebSocket API and its priority/
  cancellation/delivery behavior are unchanged; REST is a separate opt-in process.
- The verified curated model is the only listed model. WAV is decoded in memory
  through the shared processor; file names, MIME types and uploaded bytes cannot
  select filesystem paths. JSON/text responses and English input are supported.
  Unsupported codecs, languages, conditioning, timestamps, streaming options,
  duplicate and unknown parameters fail explicitly. No fabricated timestamps,
  model aliases, remote fallback, history writes or audio spool files.
- Bounded HTTP/1 connections/headers/body/fields, upload/inference deadlines,
  one transcription admission across upload/decode/inference and no waiting
  queue. Disconnect/timeout cancels the native token; the blocking worker owns
  admission until it actually exits. Failed native inference becomes unavailable
  until restart. HTTP errors are structured and sanitized. Equal-length key
  comparison is constant-time; strict loopback Host/Origin policy and no
  permissive CORS. Full contract and limits: [REST-API.md](./REST-API.md).
- HTTP is not enabled by desktop/stdio startup. No LAN binds, TLS trust, pairing,
  discovery or remote providers were introduced. Standard clients must disable
  their own automatic retries to preserve the server's no-replay behavior.

### Stage 6A verification

- Workspace Rust suite: 162 passed (128 desktop, 21 core, 13 worker), same 4
  native tests ignored. Independent no-inference tests: 31 passed (18 core,
  13 worker); independent CPU builds/tests and warnings-denied Clippy are checked
  separately so desktop GPU feature unification cannot mask CPU-only isolation.
- REST tests cover authentication, hostile Host/Origin, actual model/capability
  listing, WAV JSON/text, unknown/duplicate/unsupported parameters, upload and
  parameter bounds, overlength/truncated/nonfinite audio, stalled upload timeout,
  busy refusal, dropped-handler cancellation, model ownership and sanitized
  failure/unavailable behavior. No-inference tests use a deterministic fake STT
  provider, not a claim of native recognition accuracy.
- Real CPU HTTP acceptance with official OpenAI Node SDK 7.65.0 and JFK audio:
  model listing, multipart JSON/text, key/Origin/Host refusal, unsupported
  language/model/format, concurrent busy/no-queue response, client abort and
  subsequent successful reuse passed. `tests/rest-client.mjs` starts and stops
  only its own ephemeral loopback worker with a temporary in-memory key and
  client retries disabled. The SDK was installed outside the repository for
  this test. A first Host test used a header-normalizing `fetch`; it was corrected
  to send a real hostile HTTP Host header, which the server refuses.
  One intervening native run failed with a connection close after task-handle
  limits were tightened. Connection permits and completed-task accounting were
  separated and reaping tightened; the full native client suite subsequently
  passed. This is not a claim of sustained-load/endurance acceptance.
- All 9 JS tests and all four isolated WebKit/mock-IPC suites passed. Native
  desktop-input acceptance remains blocked/pending as recorded above; these UI
  tests do not substitute for it. New REST compatibility evidence is SDK-specific,
  not evidence for a particular application's complete voice workflow.

**At the end of Stage 6A:** Stage 6B (LAN/trust/discovery/remote providers), any additional
validated codecs/formats, application-specific voice integration, Stages 7–8,
and all previously open native/platform/storage acceptance. No LAN exposure is
authorized or enabled by Stage 6A alone. The explicit later opt-in is below.

## Stage 6B explicit-peer slice — optional, batch-only

- `voice-daemon`'s new `lan` Cargo feature contains TLS and peer routing. Default
  desktop and worker builds do not select it. A remote-only worker builds with
  `--no-default-features --features lan`, without native inference/capture/GUI.
  Rustls/ring and PEM parsing reuse existing Hyper and SHA-256; no second HTTP
  client library, discovery dependency or model runtime was added to defaults.
- `serve --lan IP:port --cert FILE --key FILE` is TLS-only and explicitly bound
  to a private/loopback address (including private overlay ranges). Plain HTTP
  still refuses non-loopback binds. No sockets, firewall rules, system trust
  anchors, shared-machine configuration or services are altered at startup by
  the default app. TLS keys/certificates are operator-provisioned, not generated
  or persisted by the application. Incoming private address checks supplement,
  never replace, bearer authentication.
- `--peer https://IP:port --peer-cert FILE --peer-sha256 HEX` explicitly chooses
  a single batch provider for file transcription, stdio or a local REST gateway.
  `ARXELL_PEER_TOKEN` is separate from the local gateway's `ARXELL_API_TOKEN`.
  A health/capability check sends no audio; credentials/audio are sent only after
  exact approved leaf pin plus normal IP identity/validity/signature checks.
  Changed/expired/wrong-name certificates fail closed. Trust confirmation and
  key transfer are manual/out-of-band; this is not automatic pairing or TOFU.
- Client connect/handshake/health/request/response bounds, active cancellation,
  bounded float-WAV encoding and one connection per request. No DNS, proxies,
  redirects, retries, local fallback, persistent pools or background scans.
  Existing provider/scheduler/REST code is shared. Desktop streaming and exact
  destination checks are unchanged; the GUI still uses local inference.
- Automatic discovery and remote streaming/settings are deliberately not part
  of this lean slice. ONNX, TTS and wake word were not pulled in as dependencies
  or started in the background. Usage/trust/limitations: [LAN.md](./LAN.md).

### Stage 6B evidence and limits

- Default workspace suite remains 162 Rust tests passed, 4 native tests ignored.
  Independent no-inference tests pass 31 tests. Optional remote-only `lan` tests
  pass 21 worker tests (39 with the core suite), using disposable local OpenSSL certificates and mock-STT
  servers (not additional inference runtimes).
- TLS tests verify pin, IP name and expiry validation, changed certificates
  before any HTTP request, wrong keys before model use, actual batch uploads,
  busy/error/redirect single-attempt behavior, in-flight connection cancellation
  and safe peer-runtime teardown from an async gateway context.
  Both default and optional remote-only warnings-denied Clippy are checked.
- `tests/lan-worker.py` passed with a real CPU TLS server and a separately built
  **remote-only** executable: JFK file transcription, absent local model, pinned
  capability probe, authenticated local REST gateway, wrong key/pin refusal and
  no plaintext downgrade. All listeners were ephemeral loopback sockets; no
  actual LAN interface was exposed. An initial plaintext-refusal assertion did
  not catch Python's `BadStatusLine` for a TLS alert; the harness now recognizes
  that non-HTTP refusal, and the full test passed.
  Gateway shutdown also has an explicit clean-exit assertion; its nested client
  runtime uses nonblocking shutdown rather than being synchronously dropped in
  an async server context.
- Dependency-tree checks: default desktop/default worker select no Rustls,
  Tokio-TLS, ring or PEM parser. Remote-only worker selects no transcribe.cpp,
  CPAL, GTK or Tauri. Its Linux `ldd` output contains only libc/libm/libgcc and
  the loader, not C++/GPU/GUI/audio/TLS shared libraries. These are graph/linkage
  facts, not a claimed binary-size, RSS, throughput or latency benchmark.
- CI has optional remote-only contract/lint commands, separate from the default
  desktop, and `scripts/check-lean-builds.py` guards those dependency boundaries
  in separate Cargo invocations to avoid accidental feature unification.
  Hosted CI execution and native Windows/macOS LAN/ACL builds remain
  pending. Existing native input/storage/packaging blockers remain open.
- All 9 JS tests and the four isolated WebKit suites passed again. The existing
  official OpenAI Node client fixture also passed against the loopback mode of
  the TLS-capable native worker, checking the retained Stage 6A contract.

**At the end of Stage 6B:** validate source/packaging on native platforms and keep Stage 7 model
bundles/providers small and independently optional. Discovery, remote streaming,
desktop remote settings, physical-LAN load/interrupt/revocation evidence and
Stages 7–8 are not claimed complete by these local TLS tests.

## Stage 7A implementation — optional verified model bundles

- `crates/voice-core/src/bundles.rs`: optional `bundles` feature in `voice-core`
  and `voice-daemon`, off by default in both crates and adding zero new external
  crates to `Cargo.lock`. Default desktop and default worker dependency graphs
  are unchanged and guarded by `scripts/check-lean-builds.py`.
- Versioned `manifest.json` (`schema_version: 1`) validates the canonical model
  identity (`parakeet-unified-en-0.6b`), pipeline (`transcribe-cpp/parakeet-buffered`),
  16 kHz mono English audio contract, batch/streaming capability flags, and
  single `model` artifact before opening weights. A manifest cannot self-approve
  new model bytes: declared size and SHA-256 must match the curated approval,
  and the artifact is then streamed through SHA-256 verification on every load
  (no size/mtime cache).
- Path and filesystem checks refuse traversal, absolute/drive/UNC/ADS paths,
  Windows device names (`CON`, `COM0`–`COM9`, `COM¹`–`COM³`, `LPT*`, etc.),
  leading/trailing spaces or trailing dots, symlinks (including trailing-slash
  root aliases), non-regular files, Windows reparse points, and group/world-writable
  bundle members on Unix.
- `voiced verify-bundle DIR` runs offline in a no-inference build (`--no-default-features --features bundles`)
  without compiling `transcribe-cpp`, `cpal`, `gtk`, `tauri`, or `rustls`.
  `voiced --bundle DIR` loads the verified bundle into `Engine::load_bundle` for
  `transcribe`, `serve --stdio`, `serve --http`, or `serve --lan`, refusing
  ambiguous combinations (`--model`, `--peer`, `probe`, `verify-bundle`) and
  never falling back to a legacy model path when a bundle is invalid.
- Checked-in example manifest: `docs/examples/parakeet.voicepack/manifest.json`;
  full contract and filesystem limitations: [MODEL-BUNDLES.md](./MODEL-BUNDLES.md).

### Stage 7A evidence and limits

- Core + worker unit tests with `bundles` enabled: 44 passed in no-inference
  mode (31 core, 13 worker) and 52 passed with `bundles,lan` (31 core, 21 worker).
  Default workspace suite passes 162 tests (4 native ignored).
- `tests/bundle-worker.py` passed with a separately built no-inference verifier
  binary and a CPU inference binary against a private `0600` copy of the curated
  Parakeet model (leaving the user's `0664` `models/` file untouched): offline
  `verify-bundle` report, real CPU JFK transcription via `--bundle`, unsupported
  pipeline refusal before weight mapping, path-traversal refusal, and 1-byte
  same-size weight corruption refusal even when `ARXELL_MODEL` points to a valid
  legacy model.
- Warnings-denied Clippy, rustfmt, `git diff --check`, and all four dependency
  boundary profiles in `scripts/check-lean-builds.py` passed.
- ONNX (`ort`), native TTS, and always-listening wake-word runtimes remain
  deliberately unadded to keep the build lean until a specific model family and
  product/licence scope are chosen. Windows/macOS native acceptance remains open.

## Stage 8 implementation — CI quality gates & Linux release packaging

- `scripts/check-release-meta.py`: stdlib-only guard verifying version consistency
  across `package.json`, `src-tauri/Cargo.toml`, and `src-tauri/tauri.conf.json`
  (plus optional `--tag v<version>` matching on release tags) and validating
  `src-tauri/Info.plist` (`NSMicrophoneUsageDescription`) and
  `src-tauri/entitlements.plist` (`com.apple.security.device.audio-input`) XML.
- `.github/workflows/build.yml`: added `check-release-meta.py`, JS unit tests
  (`recovery`, `shortcut`, `history-store`), combined `bundles,lan` no-inference
  tests/Clippy, warnings-denied desktop Clippy on Linux, Windows, and macOS, and
  Linux release `deb-depends.py` verification.
- `.github/workflows/release.yml`: added a `verify` pre-publish gate (`needs: verify`)
  running metadata/tag checks, `check-lean-builds.py`, `cargo fmt --check`, JS tests,
  and headless/optional-feature tests+Clippy; added per-platform workspace tests and
  Clippy before bundling; wired Linux (`ubuntu-22.04`) pre-build + `deb-depends.py`
  into `tauri-action` via `--config target/linux-package.json`.

### Stage 8 local evidence and remaining native gates

- `python3 scripts/check-release-meta.py` passed (`0.1.2-rc.6`). Both workflow files
  parsed as valid YAML.
- `./dev-build.sh package deb` built the stripped LTO release binary and packaged
  `Arxell Speak_0.1.2-rc.6_amd64.deb` (15.78 MiB) with `dpkg-shlibdeps`-derived
  runtime dependencies. `dpkg-deb -c` confirmed only `usr/bin/arxell-speak`, three
  hicolor icons, and `Arxell Speak.desktop` (no tokens, fixtures, or scratch files).
  Note: local packaging reflects the dev-host ABI (`libc6 >= 2.39`, `libssl4`);
  distributable Linux `.deb` builds must come from the `ubuntu-22.04` release job.
- Full local verification passed: `./dev-build.sh test` (162 passed, 4 native ignored),
  `./dev-build.sh lint`, `cargo fmt --all -- --check`, `scripts/check-lean-builds.py`
  (all 4 profiles), `bundles,lan` no-inference tests (52 passed) + Clippy, 9/9 JS
  unit tests, and all 4 isolated WebKit/mock-IPC UI suites (`scripts/test-ui.py`).

**Still open (external/manual native acceptance):** hosted CI execution on GitHub
Actions, clean-machine `.deb`/AppImage/Windows/macOS installer tests, signed/hardened
macOS microphone and Accessibility acceptance, Windows UIA/COM installed confirmation,
and physical-machine performance, sleep/wake, permission-revocation, and endurance runs.
