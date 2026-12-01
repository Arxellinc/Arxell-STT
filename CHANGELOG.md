# Changelog

All notable changes to **Arxell Speak** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.2] - 2026-12-01

### Added
- **Theme setting (`Auto`, `Dark`, `Light`):** Added a **Theme** selector above **Accent color** in **Settings → Appearance & History**, defaulting to **Auto (match system)** and syncing both the WebView and native window chrome (title bar) with the selected mode.
- **`None` accent preset:** Added a **None** option in the accent color picker that removes the active transcript box background and border.

### Changed
- **Window title bar shows version:** Replaced the redundant live dictation status in the top window title bar (already displayed in the bottom footer) with the app version (e.g. `Arxell Speak v0.3.2`). The system tray icon tooltip continues to report live status.
- **Adaptive default accent color:** Changed the default accent color from purple (`262`) to automatically match the active theme — **Black** in dark mode and **Light grey** in light mode — while preserving any explicitly chosen color or preset in existing settings.
- **Softer active transcript styling:** Softened the active transcript card border and contrast across color and neutral presets.

### Fixed
- **Windows external streaming stopping after a few words:**
  - Replaced per-character cross-process UI Automation focus calls (`GetFocusedElement` + `CompareElements`) and single-character `SendInput` loops with a single focus-validated atomic UTF-16 `SendInput` batch per chunk, and raised UIA timeouts from 300 ms to 1,000 ms.
  - Removed brittle full-document UIA readback (`DocumentRange.GetText` / `GetSelection` byte-for-byte acknowledgement and 60 ms polling) that aborted external typing on Windows 11 Notepad autocorrect, RichEdit UIA lag, text selections, or virtualized editors, while preserving foreground window/PID matching, bound-element focus verification, password refusal, elevation refusal, terminal guards, and modifier checks.
- **Streaming prefix revisions aborting external typing:**
  - Kept desktop-streamed text strictly monotonic across formatting and utterance finalization (`run_gated` and `run_continuous`) so minor punctuation, capitalization, or recognizer revisions no longer trigger an append-only ledger abort mid-session.
  - Aligned leading sentence capitalization between streaming and finalized smart formatting, and held back trailing context-guarded single punctuation words (`period`, `comma`, `colon`) until the following word disambiguates prose vs. punctuation.

[Unreleased]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.2...HEAD
[0.3.2]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.1...v0.3.2
