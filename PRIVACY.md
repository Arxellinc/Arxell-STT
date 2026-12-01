# Privacy Policy — Arxell Speak

**Effective date:** 2026-12-01

Arxell Speak is designed to run completely locally on your device. We do not collect, sell, share, or transmit your personal data.

## Data we do not collect
- **No audio uploads or recordings:** Microphone audio is processed in memory on your device for speech recognition and is never uploaded to any server or saved to disk.
- **No transcript uploads:** Dictated text stays on your device.
- **No telemetry or analytics:** Arxell Speak does not include analytics, crash-reporting uploads, advertising SDKs, or user accounts.

## Local data stored on your device
To function between launches, Arxell Speak stores the following files locally in your operating system's application-data directory:
- **Settings** (selected microphone, shortcut, theme, model path, preferences).
- **Transcript drafts and history** (a local journal you can view, export, trim, or permanently clear at any time in Settings).
- **Downloaded speech model files** (stored in the local `models/` directory).

## Network access
Arxell Speak makes network connections only in the following explicit cases:
1. **Speech model downloads:** On first launch (or when you select a new model in the header picker), Arxell Speak downloads the chosen open-weight GGUF model file from Hugging Face (`huggingface.co`) and verifies its SHA-256 checksum locally. Once downloaded, dictation works offline.
2. **Optional local/LAN API (disabled by default):** If you explicitly enable the local API in Settings, Arxell Speak binds an authenticated loopback HTTP/WebSocket endpoint (`127.0.0.1`) on your machine (or pinned-TLS peers if you explicitly configure LAN mode).

## Contact
If you have questions about this privacy policy, please open an issue at [https://github.com/Arxellinc/Arxell-STT/issues](https://github.com/Arxellinc/Arxell-STT/issues).
