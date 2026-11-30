# Arxell Speak 0.1.2-rc.6 — Internal Test Preview

**Unsigned internal evaluation build. Not a production release.**

Expected Settings build ID: `internal-preview-windows-com-1`.
The window title includes **Internal Test Preview**.

## Windows desktop-input setup fix

This candidate addresses the rc.5 setup failure `0x80010106`
(`RPC_E_CHANGED_MODE`). The microphone library can leave a pooled thread in a
single-threaded COM apartment. Desktop-input verification now creates and
releases UI Automation on a fresh, dedicated multi-threaded COM thread instead
of trying to change the pooled thread's mode. COM ownership is thread-bound;
no failed initialization is treated as success or uninitialized on its behalf.

Regression tests reproduce the old failure after real CPAL device lookup on a
single-thread blocking pool, verify repeated setup with STA and MTA callers,
and check balanced COM initialization. These checks do not record audio or send
keyboard input. Installed Windows 11 setup and destination typing still need
the acceptance checks below; test execution evidence accompanies the artifact.

## Before installation

- Intended preview target: Windows x64. Windows 10/11 compatibility still needs
  installed-app validation; a successful build is not a support certification.
- Use a disposable test profile/machine where possible. This candidate uses the
  existing `dev.arxell.speak` identifier and application-data locations; it is
  not an isolated side-by-side install. Back up existing settings and history.
- Close all previous Arxell Speak instances. Single-instance enforcement is
  still pending, so do not run old and new versions together.
- Have a supported graphics driver with Vulkan 1.2+ and 16-bit storage support,
  Microsoft Edge WebView2, and the Microsoft Visual C++ x64 runtime available.
  The Vulkan development SDK is **not** an end-user requirement. Missing native
  runtime DLLs can prevent launch before CPU fallback is possible.
- Allow approximately 477 MB for the separate model download, plus working
  memory and installation space. First-run model download requires internet.

The installer is named:

```text
Arxell-Speak-0.1.2-rc.6-internal-preview-windows-x64-setup.exe
```

Compare its SHA-256 to `SHA256SUMS.txt`, for example:

```powershell
Get-FileHash .\Arxell-Speak-0.1.2-rc.6-internal-preview-windows-x64-setup.exe -Algorithm SHA256
```

The hash establishes transfer identity, not publisher trust. This preview is not
code-signed. Do not disable Windows security protections to install it. If an
unexpected warning or dependency failure appears, record it and stop for review.
Copy the installer to a local folder before running it.

## First-run checks

Record each outcome; none of these is assumed to pass because the installer built.

- [ ] App opens and displays the expected version/build ID.
- [ ] A clean profile automatically starts the model download without a source checkout.
- [ ] Progress and Cancel are visible in the setup panel.
- [ ] Cancel stops the transfer; Retry resumes partial data where possible.
- [ ] A network interruption produces a useful error and retry path.
- [ ] Verification and loading are distinct; recording is unavailable until Ready.
- [ ] Relaunch during a partial download recovers/resumes appropriately.
- [ ] A custom model-path choice is not silently replaced.
- [ ] With external typing enabled, microphone and desktop-input setup complete without `0x80010106`.
- [ ] Repeat setup and relaunch; the desktop-input requirement stays correctly gated.
- [ ] Microphone setup succeeds or reports a useful denial/device error.

A verified download is not proof that GPU loading or dictation works. In Auto,
the recognizer can fall back to CPU; record the **actual** backend/device shown.
Use GPU only for a separate check that cannot silently pass through CPU fallback.
NVIDIA, AMD, and Intel use Vulkan in this build. CUDA/ROCm and NPUs are not enabled.

## Dictation and recovery checks

Use non-sensitive sample speech; do not record passwords or personal information.

- [ ] Dictate into Arxell, stop, edit, copy, and export the result.
- [ ] Start a second session; the previous transcript is archived once.
- [ ] Resume a current transcript; cancellation keeps the original text.
- [ ] In a disposable test profile, end the process during ongoing dictation;
  reopen and check that the latest completed checkpoint is restored as text.
- [ ] Recovery does not automatically restart the microphone or replay desktop input.
- [ ] Repeat after a long session and check the final words are preserved.

Checkpoint scheduling targets 250 ms while text changes. Storage transaction
latency and OS flushing add to that; this is not a zero-loss power-failure
promise. If **Local recovery could not be saved** appears, keep the window open,
copy/export the text, and use **Retry saving** after storage is available. Queued
in-memory writes cannot survive process termination.

## External typing checks

Begin with a disposable non-elevated Notepad field, not a terminal or a real
message/command. External and terminal typing currently default to enabled.
You can disable external typing for in-app-only evaluation. The current setup
gate still requires all enabled access features, including a configured shortcut.

- [ ] First and second sessions type only into the intended field.
- [ ] Shortcut stop and explicit cancellation work repeatedly.
- [ ] Moving focus stops delivery rather than retargeting it.
- [ ] Password/elevated fields are refused where detectable.
- [ ] No Enter/automatic submission is sent.
- [ ] A delivery failure retains the full transcript in Arxell without replaying uncertain text.

Do not infer terminal secure-prompt safety from these checks. Accessibility
cannot reliably describe every terminal prompt or input mode.

## Known outstanding work

Native Windows/macOS microphone and desktop-input acceptance, a fully separated
in-app readiness path, broad GPU/driver compatibility, OS-crash durability,
single-instance ownership, comprehensive storage/endurance testing, collision-safe
export, reset/retention warnings, and installer upgrade/uninstall behavior remain
open. Export can overwrite a same-named file, and Restore defaults can prune
history to its default retention. Do not test destructive actions on valuable data.

`BUILD-INFO.json` identifies the source snapshot and installer checksum. Its
build/test results are not installed-app or native-input acceptance evidence.
Consult `PRODUCTION-READINESS.md` in the source repository for the full backlog.
