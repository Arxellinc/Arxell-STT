# Production readiness — prioritized checklist

## Current source refactor

See [IMPLEMENTATION-PLAN.md](./IMPLEMENTATION-PLAN.md) for sequential work and
test evidence. Stage 1 now separates normal utterance silence from cue timing,
defaults spoken controls off for new settings, separates optional permissions
from core recording readiness, preserves retention on reset, and refuses export
overwrite. Installed-artifact and native-platform acceptance below remain open;
historical preview notes are not a description of every current source behavior.

Stage 2 source now includes profile ownership/CLI activation, hold-to-speak,
tray controls and one host lifecycle controller. Stage 3 has structured delivery
diagnostics, focus-event-assisted Linux discovery and layout-aware AltGr planning.
See the implementation plan for the seven recorded isolated Wayland/Ptyxis test
cases and the native combinations still unvalidated. No relaxed destination or
modifier safeguards are accepted merely because a review proposed them.

Production-ready means a normal user can install Arxell Speak, reach working
dictation, use it repeatedly without losing text or typing into the wrong place,
and recover from failures without developer help. Passing unit tests alone is
not enough.

This is the agreed starting backlog, ordered by priority. It consolidates the
previous plans and usability findings without treating every historical proposal
as mandatory. Product-scope decisions remain open where explicitly noted.

## How to track progress

- `[ ]` means acceptance is still pending, even if some implementation exists.
- `[x]` means the stated task has been completed and its evidence recorded.
- Keep implementation, automated testing, hardware validation, and release status
  separate. A passing mock or compile check is not native-delivery evidence.
- Platform-specific requirements apply to every platform advertised as supported;
  a narrower first release is acceptable if its limits are explicit.

## Current investigation — first ten items

The checklist above and below remains authoritative; these observations are not
acceptance. Native tests must use isolated profiles and preserve existing data.

1. **Baseline:** commits are on the remote, but the older test logs and installers
   still need to be identified and preserved; do not assume local logs are durable.
2. **Scope:** supported platforms, automatic submission, spoken controls and API
   remain product decisions; do not remove features without an explicit decision.
3. **Release evidence:** the GPU-enabled CI run for `51f1fb8` passed Linux and
   macOS but its Windows job was still waiting at Vulkan SDK installation when
   checked. A target dependency feature does not prove a working runtime GPU or
   that a packaged installer includes its runtime dependencies.
4. **Draft recovery:** the Rust host now owns the draft and history in a JSONL
   journal, and archive/new-draft transitions are one record. Reopen, corrupt
   line, failed-write and WebView-reload regressions pass. Killing a packaged app
   mid-dictation and power-loss acceptance are still pending.
5. **Storage failures:** transcript commands return after flush/`fsync` or return
   an error; the WebView queue keeps the failed checkpoint at its head until an
   explicit retry. A startup journal failure is reported while dictation remains
   usable. A failed legacy IndexedDB read preserves the old database but does not
   import it. Native disk-full, permission and endurance tests remain open.
6. **Export/reset:** collision-safe export (`create_new`) and retention-preserving
   Reset defaults are implemented and covered by Rust/UI regressions. Save As for
   a colliding export is not implemented.
7. **Single instance:** implemented with an OS file lock on the resolved config
   directory and authenticated loopback IPC; a real subprocess ownership test
   passes. Installer-level multi-launch acceptance remains platform testing.
8. **Delivery safety:** platform adapters require native field-by-field tests;
   no compile or model smoke test establishes safe destination delivery.
9. **Readiness:** inspect and test the native gate as well as the UI before
   changing requirements; an in-app path must not bypass recording safeguards.
10. **Onboarding:** test permission denial and retry on native desktops, including
    headless hosts through an appropriate interactive session; Xvfb alone does not
    demonstrate a normal user's permission experience.

**Historical first-run finding (rc.4):** auto-download could start before UI
listeners, and the setup panel's progress/cancel/retry controls were unwired.
The rc.5 changes below address those source/UI gaps. A seeded API transcription
or mock GUI test is still not proof of the unmodified installed first-run GUI,
real network cancellation/resume, microphone input, or delivery.

## Windows external typing — current release blocker

Reported symptom: external typing stopped in multiple Windows apps, including
Notepad and Firefox, while Arxell continued transcribing. This is separate from
the rc.6 desktop-input setup failure. Source review found that
Windows could acknowledge a batch as soon as its text appeared and record a
caret that had not advanced yet. The next validation could then mistake the
provider catching up for a user moving the cursor. It also retained live UIA
ranges across batches instead of an immutable caret position.

The source now polls for the exact insertion and resulting caret for controls
that expose both through UI Automation. Value-only controls still use exact
value acknowledgement. Terminal typing is unchanged. If the destination
changes or acknowledgement remains uncertain, delivery stops without retry;
recognition can still finish in Arxell. Automated regressions simulate the
value appearing before the caret, then verify that another batch is accepted
at the correct position. This is not yet confirmation of the reported failure
in the original target app.

- [ ] Test an installed candidate on Windows 11 in non-elevated Notepad and in
  the originally affected app/field. Dictate several phrases with short pauses,
  enough to see several live updates and exceed 64 characters. Compare the full
  destination with the Arxell transcript after shortcut stop, including the last
  words. Repeat without restarting Arxell.
- [ ] Repeat in the middle of existing text. Verify that no existing text is
  replaced, then move the caret or focus between phrases and verify that typing
  stops with no replay or retargeting. Confirm the full transcript remains in Arxell.
- [ ] If it still fails, record the build ID, target app/field, exact delivery
  message, and how the session was started and stopped. The delivery failure
  appears as a short sentence on the left of the footer, with the reason on
  hover; it survives WebView reload and clears at the next session. Don't
  include dictated or pre-existing field text in reports.

## Windows setup correction — 0.1.2-rc.6

Build identity: `internal-preview-windows-com-1`. A user reported installed
Windows 11 setup failing with `RPC_E_CHANGED_MODE` (`0x80010106`) at desktop
input. The source reused blocking-pool threads for microphone and desktop
checks, while CPAL keeps a thread-local STA and UI Automation requests MTA.

Desktop verification now owns a fresh OS thread for the complete MTA/UIA
lifetime and returns only a plain result. The apartment guard is not Send/Sync,
failed initialization is never balanced with CoUninitialize, and readiness,
password/elevation refusals, focus checks and input policy remain unchanged.
Windows regressions exercise actual CPAL initialization and deterministic pool
reuse, repeated STA/MTA calls and reference-count balance without recording or
sending input. See the candidate evidence for executed checks; installed Windows
11 confirmation and safe destination delivery are still acceptance items.

## Internal preview work — 0.1.2-rc.5

Build identity: `internal-preview-recovery-1`. This is an unsigned internal test
candidate, not a production release. The checklist below remains authoritative;
its broad acceptance items are deliberately not checked off by these changes.

Implemented and covered by targeted automated regressions:

- Live-text checkpoints use a 250 ms throttle (not a reset-on-every-update
  debounce), plus best-effort flush on page hide. The Rust host acknowledges a
  checkpoint only after appending, flushing and `fsync`ing its journal. OS-crash
  and power-loss acceptance remains pending.
- Previous transcript archive and new current draft are one journal record.
  Write errors leave the old draft/history unchanged. Failed recovery writes
  block later writes until explicit retry and show a persistent warning rather
  than silently overwriting the previous draft. Trim, clear and legacy import
  compact through a synced temporary file and rename.
- Existing WebView IndexedDB history is imported once and deleted only after the
  host acknowledges the import. A failed legacy read leaves the old database in
  place, and new text continues in the host store.
- A native process/session identity prevents duplicate archives when the
  WebView reloads during a session. Interrupted text is restored without
  restarting recording. Saved revisions prevent an old terminal snapshot from
  erasing a cancelled resume's original text or post-stop edits on reload.
  Comprehensive OS-crash/endurance acceptance is pending.
- Model download status is a versioned native snapshot as well as events.
  Completion saves the default selection and initiates loading in the host,
  independent of frontend listeners. A late custom-path selection is preserved.
- The first-run panel handles download/cancel/retry/verification/loading/ready,
  including a missed initial event or WebView reload. Native transfer failure,
  disk-full, and installed Windows acceptance remain separate tests.
- README guidance now describes the actual GPU build policy and current preview,
  and references retained documents rather than removed planning files.

Reproducible local checks: `./dev-build.sh test`, `./dev-build.sh lint`,
`cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check`,
`node --test tests/*.test.mjs`, and `/usr/bin/python3 scripts/test-ui.py`.
The GUI runner isolates display/storage and uses mock native IPC. Its reload and
aborted-transaction checks do not establish power-loss durability or native
microphone/keyboard behavior. Windows build and test evidence belongs in the
candidate's `BUILD-INFO.json`; no Windows acceptance is implied here.

Still open in particular: single-instance ownership, initial-storage-load failure
recovery, export collisions, reset/retention warnings, readiness separation,
real desktop-input validation, clean-machine dependencies, signing, upgrades,
and the final installed-artifact acceptance checklist. Do not remove API or
spoken controls without an explicit scope decision.

## Priority 0 — Establish a trustworthy release baseline

### 1. Put the current project under version control and preserve the baseline

- [x] Initialize this checkout on `main` and configure the GitHub remote.
- [x] Commit the current source, lockfiles, build scripts, and retained documentation.
- [x] Exclude models, credentials, personal settings/history, and build output.
- [x] Verify the initial baseline is available on GitHub.
- [ ] Preserve relevant test evidence and existing installers separately.

**Evidence:** initial local commit `ac34025` (`Initial Arxell Speak baseline`);
remote: <https://github.com/Arxellinc/Arxell-STT>. The outdated documents were
intentionally removed before the baseline commit. Local test logs and installers
are not included in Git.

**Done when:** every subsequent change is reviewable and reversible.

### 2. Freeze the production scope and support targets

Agree explicitly on:

- [ ] Core workflow: local English dictation → transcript/history → optional external typing.
- [ ] No automatic submission.
- [ ] Operating systems, architectures, desktops, and application types supported by the first release.
- [ ] Whether API access and spoken controls are being removed, as proposed.

**Recommendation:** simplify to the core workflow and validate Linux first.
Windows/macOS can follow; they must not be advertised as supported solely because
their adapters compile.

### 3. Establish one authoritative release checklist

- [ ] Validate retained user guidance against the actual installed preview; the README has been reconciled with rc.5 source, not yet with every platform's installed behavior.
- [ ] Separate implemented, automatically tested, hardware-validated, and released work.
- [ ] Record each remaining blocker with its acceptance test.
- [ ] Run a fresh baseline suite before changing behavior.

**Done when:** there is one reliable answer to “what works, what fails, and what
blocks release?” This file is the starting checklist, not proof of acceptance.

## Priority 1 — Prevent data loss and unsafe behavior

### 4. Make active transcripts crash-recoverable

- [ ] Checkpoint live text at a bounded interval.
- [ ] Make current-draft/archive transitions non-destructive.
- [ ] Recover interrupted sessions after reload or restart.
- [ ] Prevent duplicate archives during recovery.

**Acceptance:** killing an isolated app mid-dictation recovers the latest
checkpoint and preserves the previous transcript.

### 5. Make storage failures survivable

- [ ] Handle host journal open, write, compaction, quota, and disk-full failures
      (implementation and mock failure paths exist; native failures still need
      acceptance).
- [ ] Preserve the previous transcript if archiving fails.
- [ ] Keep dictation, copying, and export usable when history is unavailable.
- [ ] Surface a persistent recovery action rather than a transient footer error.

### 6. Fix destructive export and reset behavior

- [ ] Prevent silent overwrite when two exports receive the same filename.
- [ ] Provide a normal Save As workflow, or at minimum collision-safe file creation.
- [ ] Stop Restore defaults from silently pruning history.
- [ ] Clearly confirm intentional retention reductions and deletions.

### 7. Enforce single-instance ownership

- [ ] Allow only one process per profile to own recording, shortcuts, and settings writes.
- [ ] Bring the existing instance forward on a second launch.
- [ ] Define behavior when an old version is running during an upgrade.
- [ ] Isolate developer/test profiles from personal data.

### 8. Audit keyboard delivery safety before relaxing constraints

Verify:

- [ ] Password/secure/elevated-field refusal where detectable.
- [ ] Exact destination binding and stopping on focus changes.
- [ ] Physical modifier handling, especially on Wayland and terminals.
- [ ] No Enter, control-character, or accidental submit injection.
- [ ] No automatic replay after ambiguous delivery.

**Important:** do not implement historical constraint-relaxation proposals
unchanged. A quiet period does not prove modifiers were released, and final
acknowledgement cannot undo text sent to the wrong field. Each relaxation needs
its own safety justification and test.

Terminal support must state its limits: accessibility cannot reliably identify
every secure prompt or application input mode.

## Priority 2 — Get the real dictation workflow working reliably

### 9. Separate in-app readiness from external-delivery readiness

- [ ] Require only microphone access and a loaded model for in-app dictation.
- [ ] Require the relevant destination access additionally for external typing.
- [ ] Do not let an unavailable global shortcut disable the microphone button.
- [ ] Leave in-app transcription usable when desktop permission is denied.

**Acceptance:** a user can decline desktop access and still dictate into Arxell.

### 10. Finish permission onboarding and recovery

- [ ] Explain why microphone, shortcut, and keyboard permissions are needed.
- [ ] Keep requests tied to deliberate user actions.
- [ ] Handle denial, cancellation, revocation, portal restart, and app restart.
- [ ] Show pending versus granted access truthfully.
- [ ] Ensure permission dialogs are visibly associated with Arxell.

### 11. Prove native delivery on the intended Linux desktop

The latest native keyboard fixture at the time this checklist was created is not
passing. Test separately:

- [ ] Wayland portal keyboard delivery.
- [ ] True X11/XTest delivery.
- [ ] Direct AT-SPI insertion.
- [ ] Text-only Electron/browser fields.

Diagnose failures by stage: destination discovery → focus verification → modifier
release → transport → acknowledgement. Keep fixtures isolated; do not modify
Opencode or bypass field verification to manufacture a pass.

### 12. Pass the actual microphone-to-destination acceptance test

With the user approving permissions:

- [ ] First dictation into a disposable field.
- [ ] Second session into the same field without restarting.
- [ ] Early stop using the shortcut.
- [ ] Cancel during recording.
- [ ] Move focus mid-session and verify delivery stops.
- [ ] Test an empty Opencode input without submission.

**Done when:** these work repeatedly on the release candidate, not just once on a
development build.

### 13. Make destination acquisition and partial-delivery recovery understandable

- [ ] Show whether Arxell is waiting for a destination, bound, delivering, or stopped.
- [ ] Prevent the click-mic/app-switch workflow from silently choosing an intermediate field.
- [ ] Distinguish acknowledged, undelivered, and uncertain text.
- [ ] Offer conservative recovery without duplicating already-delivered text.
- [ ] Define insertion spacing and selected-text behavior.

### 14. Complete shortcut correctness

- [ ] Display the desktop-assigned shortcut, not merely the requested value.
- [ ] Compare parsed shortcuts when detecting start/cancel conflicts.
- [ ] Warn before taking common typing/editing combinations globally.
- [ ] Validate repeated activation, holding, release, cancellation, and restart.
- [ ] Test non-US layouts and platform-specific modifiers.

### 15. Provide usable background feedback

- [ ] Make recording, stopping, completion, and delivery failure apparent while Arxell is not foreground.
- [ ] Provide an unmistakable stop/cancel path.
- [ ] Decide and document whether closing the window quits.
- [ ] Keep important failures persistent and actionable.

This does not necessarily require a tray application, but background use needs
feedback beyond an invisible footer.

## Priority 3 — Reduce complexity and finish everyday usability

### 16. Remove confirmed dead code and obsolete submission paths

- [ ] Delete unused legacy delivery/session/target modules after confirming references.
- [ ] Remove obsolete submit settings and machinery.
- [ ] Keep the active host-owned delivery worker as the single implementation.

**Done when:** the production delivery path has no automatic-submission mechanism.

### 17. Execute the approved scope reductions

If approved:

- [ ] Remove the local API listener, token handling, settings, and client example.
- [ ] Remove spoken-cue handling and its timing/phrase settings.
- [ ] Preserve silence-stop, shortcut stop, and explicit cancellation.
- [ ] Migrate existing settings safely.

These are product-scope choices, not prerequisites merely because a review
proposed them. If retained, they need complete production validation.

### 18. Simplify streaming only after measuring it

- [ ] Benchmark the proposed single streaming path on CPU and GPU.
- [ ] Preserve acceptable first-text latency, sustained throughput, and accuracy.
- [ ] Remove redundant modes/presets only when the replacement is demonstrated.
- [ ] Keep bounded capture, explicit overflow errors, and reliable finalization.

### 19. Finish model setup and repair

- [ ] Make Download → Verify → Load → Ready unambiguous.
- [ ] Offer repair for a corrupt model even when its size looks correct.
- [ ] Add a supported local-file browse/import workflow.
- [ ] Handle interrupted download, cancellation, offline operation, disk-full, and relaunch.
- [ ] Ensure installed operation does not depend on checkout paths.

### 20. Finish microphone selection and diagnosis

- [ ] Refresh devices and handle disconnect/reconnect and OS-default changes.
- [ ] Show input activity without saving audio.
- [ ] Negotiate supported formats rather than unnecessarily rejecting a device.
- [ ] Test built-in, USB, Bluetooth, and virtual inputs.
- [ ] Make silence, mute, permission failure, and device failure distinguishable.

### 21. Make settings transactional and truthful

- [ ] Validate inline and distinguish unsaved from effective values.
- [ ] Roll back rejected changes or block proceeding until resolved.
- [ ] Clearly identify next-session settings.
- [ ] Test persistence, migration, reset, and actual runtime effects.
- [ ] Reduce advanced controls to meaningful user decisions.

### 22. Finish history, privacy, formatting, and accessibility

- [ ] Provide a clear way to delete an individual entry and erase the current draft/history intentionally.
- [ ] Explain that hiding history does not stop storage.
- [ ] Decide whether a no-history session mode is required for the first release.
- [ ] Define multiline/tab behavior per supported destination without reintroducing submission.
- [ ] Verify keyboard-only use, screen-reader announcements, focus order, accessible help, scaling, and contrast.

Search, bulk export, and other convenience features can remain post-release
unless the chosen workflow requires them.

## Priority 4 — Establish real platform and performance evidence

### 23. Run a human speech and performance acceptance suite

Measure:

- [ ] Warm/cold startup and first stable/delivered text.
- [ ] CPU/GPU throughput and fallback.
- [ ] Technical vocabulary, punctuation, accents, and ordinary speech.
- [ ] False stops, thinking pauses, noise, and final-word preservation.
- [ ] Memory, backlog, idle load, and long sessions.

Set explicit pass/fail budgets. Correct misleading diagnostics so they distinguish
inference time, waiting, and capture backlog.

### 24. Run failure and endurance testing

Cover:

- [ ] Sleep/wake, lock/unlock, and shutdown during recording.
- [ ] Microphone loss and destination closure.
- [ ] Permission revocation and portal restart.
- [ ] Low memory, disk-full, slow providers, and GPU load failure.
- [ ] Rapid starts/stops and repeated sessions over extended use.

**Acceptance:** no unintended recording after wake, stuck lifecycle state,
unbounded growth, or unexplained transcript loss.

### 25. Validate every advertised platform/application combination

- [ ] Linux: each claimed desktop/session type and representative native, browser, Electron, and terminal targets.
- [ ] Windows: real UIA/SendInput behavior, elevation refusal, permissions, and installer operation.
- [ ] macOS: packaged microphone and Accessibility permissions, denial/recovery, native delivery, and signing requirements.
- [ ] Every advertised architecture and GPU backend.

The macOS microphone usage string exists in the current source; the remaining
task is packaged-app validation, not assuming the old metadata gap still exists.

## Priority 5 — Package, audit, and release

### 26. Make CI and release builds enforce the quality bar

- [ ] Run formatting, Clippy, Rust tests, JavaScript tests, and production builds.
- [ ] Build the actual shipping GPU configurations.
- [ ] Keep GUI/native checks available as isolated integration jobs or documented manual gates.
- [ ] Require validation before publishing; do not rely on compilation alone.
- [ ] Verify release workflow, build dependencies, version consistency, and artifact checksums.

### 27. Validate installers and distribution compatibility

- [ ] Choose and test minimum supported OS versions.
- [ ] Build Linux packages against an appropriate baseline; do not ship development-host ABI requirements as broad compatibility.
- [ ] Test `.deb`, AppImage, Windows, and macOS packages on clean machines as applicable.
- [ ] Test upgrade, uninstall/reinstall, moved executables, and retained models/settings/history.
- [ ] Complete signing/notarization for normal public distribution, or explicitly label limited unsigned previews.

### 28. Complete the security, privacy, and licence audit

- [ ] Review Tauri commands/capabilities and CSP.
- [ ] Audit dependencies, engine/model licences, redistribution rights, and notices.
- [ ] Verify logs and crash diagnostics exclude audio, transcript text, and credentials.
- [ ] Audit model-download integrity and settings-file handling.
- [ ] Review runtime-written launcher identity files and installed-app identity.
- [ ] Ensure packaged artifacts contain no tokens, personal data, fixtures, or scratch output.

### 29. Clean up the product tree and user documentation

- [ ] Move useful native/GUI fixtures into clearly developer-only locations; do not discard valuable regression tests simply to make the tree smaller.
- [x] Remove the outdated planning and incident documents from the initial Git baseline (user decision).
- [ ] Remove test titles and inconsistent release identity.
- [ ] Provide one current install/setup/permissions/troubleshooting guide.
- [ ] Publish the tested support matrix, English-only scope, privacy behavior, and known limits.
- [ ] Document a simple update and rollback policy.

### 30. Run final acceptance on the exact release artifacts

- [ ] Install the actual candidate package on a clean profile and an upgraded profile.
- [ ] Repeat the end-to-end workflow and relevant failure checks.
- [ ] Confirm the installed build identity matches the tested artifact.
- [ ] Publish only after its platform-specific gates pass.

**No rebuilding after final acceptance without revalidating the resulting artifact.**

## Recommended starting order

Start with items **1–3**, then the data-loss fixes in **4–7**, followed by the
readiness split in **9** and native delivery work in **10–12**. Item **8** remains
a prerequisite for relaxing delivery safeguards or claiming safe keyboard delivery.

The first release can be narrower than universal cross-platform support. It cannot
be narrower than truthful readiness, recoverable text, safe destination handling,
and repeatable real dictation on every platform we claim to support.
