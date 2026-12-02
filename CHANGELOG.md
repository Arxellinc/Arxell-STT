# Changelog

All notable changes to **Arxell Speak** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.7] - 2026-12-02

### Changed
- **History collapsed by default & fluid layout:** Arxell Speak now opens in a compact single-box view with transcription history collapsed by default; when expanded, history grows only as needed (up to 55% of the window) so there is no empty gap below the active transcript.
- **macOS external typing defaults off:** `"Type into other apps"` now defaults to off on macOS (keeping Windows and Linux unchanged). Manually enabling it on macOS shows a short modal explaining why Accessibility permission is needed and prompts to grant it.

### Fixed
- **Dismissible notifications that push content down:** Added right-aligned dismiss (`×`) buttons to all top notification bars and the footer message bar, suppressed `"Desktop target unavailable"` whenever `"Type into other apps"` is disabled, and adjusted compact window height so top notifications push content down instead of clipping it.
- **Cross-platform UI polish:** Replaced `window.confirm()` calls with a themed confirmation modal for `WKWebView` compatibility, fixed live macOS Accessibility status detection, hid Wayland-only shortcut permission controls on macOS/Windows, rendered macOS `⌘` in shortcuts, allowed setup banner messages to wrap, refreshed microphones when opening Settings, and enabled `Escape` to close Settings.

## [0.3.6] - 2026-12-02

### Fixed
- **macOS bundle code signing and installation:**
  - Enabled ad-hoc bundle signing (`APPLE_SIGNING_IDENTITY="-"`) in CI and releases (with optional Apple Developer ID + notarization auto-enabled when secrets are configured), sealing `Info.plist`, app resources, and the `com.apple.security.device.audio-input` microphone entitlement and verifying with `codesign --verify --deep --strict`.
  - Added `install-macos.sh` and `SHA256SUMS-macos.txt` release assets for one-command SHA-256-verified Apple Silicon installation without browser quarantine, plus `xattr -cr` instructions for browser `.dmg` downloads.

## [0.3.5] - 2026-12-01

### Fixed
- **macOS release builds and runtime IPC stability:**
  - Linked Apple Clang's compiler runtime (`-fapple-link-rtlib`) on macOS so `ggml-metal` `@available(...)` availability checks (`___isPlatformVersionAtLeast`) link cleanly under `minimumSystemVersion: "11.0"`.
  - Set `minimumSystemVersion` to `11.0` for C++17 `std::filesystem` compatibility and reset accepted local IPC/API TCP sockets to blocking mode on macOS/BSD.
  - Hardened CI and release workflows so macOS `.app` and `.dmg` bundles are verified in CI and releases remain in draft until Linux, macOS, and Windows installers are all attached.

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

[Unreleased]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.7...HEAD
[0.3.7]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.6...v0.3.7
[0.3.6]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.5...v0.3.6
[0.3.5]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.2...v0.3.5
[0.3.2]: https://github.com/Arxellinc/Arxell-STT/compare/v0.3.1...v0.3.2
