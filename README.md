# Arxell Speak

**Fast, private voice dictation for your desktop.**

Arxell Speak turns your voice into text and types it straight into whatever app you're using — notes, browsers, chat, email, editors, or terminals. Everything runs locally on your own computer. No cloud accounts, no subscriptions, and your audio never leaves your machine.

[**Download the latest release**](https://github.com/Arxellinc/Arxell-STT/releases) · [**Changelog**](CHANGELOG.md)

---

## Why Arxell Speak

- **Type anywhere with your voice:** Trigger dictation from any app with a global shortcut — either press to start/stop or hold to speak — and watch your words stream right where your cursor is, without overwriting your clipboard.
- **Private by default:** Speech recognition runs entirely on your device. Audio is processed in memory and never uploaded or saved.
- **Fast on GPU, reliable on CPU:** Uses your GPU automatically (Vulkan on Windows/Linux, Metal on macOS) for low-latency transcription, and falls back to CPU whenever needed.
- **Natural text, less editing:** Automatically handles punctuation, capitalization, and spoken numbers, with optional voice commands for finishing, undoing, or submitting text.
- **Choose the right model for your machine:** Comes with curated Parakeet and Moonshine models you can switch between anytime — from a lightweight model for older laptops to high-accuracy English and 25-language multilingual models.
- **Never lose a thought:** Keeps an editable draft and local history of your recent dictations, even if an app loses focus or you close the window.
- **Fits your workspace:** Supports Auto, Dark, and Light themes, customizable accent colors, subtle start/stop chimes, and an always-on-top pin.

## Getting started

1. Download the installer for **Windows**, **macOS**, or **Linux** from [GitHub Releases](https://github.com/Arxellinc/Arxell-STT/releases).
   - **macOS (Apple Silicon) recommended one-line install** (verifies SHA-256 and avoids browser quarantine warnings):
     ```sh
     curl -fsSL https://github.com/Arxellinc/Arxell-STT/releases/latest/download/install-macos.sh | sh
     ```
     If you download the `.dmg` in a browser instead, drag **Arxell Speak.app** to **Applications** and clear macOS quarantine once:
     ```sh
     xattr -cr "/Applications/Arxell Speak.app"
     ```
2. Open Arxell Speak — on first launch, it automatically downloads the default speech model (an internet connection is only needed for model downloads).
3. Pick a global shortcut in **Settings**, click into any text field, and start talking.

## Building from source

Arxell Speak is built with Rust, Tauri, and `transcribe.cpp` (with Vulkan on Windows/Linux and Metal on macOS).

- **Linux:** `npm ci && ./dev-build.sh build` (or `./dev-build.sh package` for `.deb` / AppImage)
- **Windows / macOS:** Install Rust, CMake, and platform GPU/Tauri build tools (see [.github/workflows/build.yml](.github/workflows/build.yml)), then run `cargo tauri build`

## Documentation

For technical details, headless usage, and advanced workflows:

- [Shortcuts, hold-to-speak & CLI controls](docs/ACTIVATION.md)
- [Headless transcription & local worker](docs/HEADLESS.md)
- [Local REST API](docs/REST-API.md) · [LAN mode](docs/LAN.md) · [Offline model bundles](docs/MODEL-BUNDLES.md)
- [Privacy policy](PRIVACY.md) · [Code signing policy](docs/CODE-SIGNING-POLICY.md) · [Changelog](CHANGELOG.md)

## License

Licensed under the [GNU Affero General Public License v3.0](LICENSE) (`AGPL-3.0-or-later`). Free for personal and commercial use; modified distributions and networked services must remain open source under the same license.
