# Code Signing Policy

This document describes the code signing policy for **Arxell Speak** (`https://github.com/Arxellinc/Arxell-STT`).

## Signing provider
Official Windows release binaries and installers for Arxell Speak use free code signing provided by [SignPath.io](https://signpath.io/), with a certificate issued by the [SignPath Foundation](https://signpath.org/) (once onboarding is active). Microsoft Store releases are packaged as MSIX and signed by Microsoft during Store certification. macOS releases are bundle-signed in GitHub Actions (ad-hoc `-` with verified `codesign` integrity and `SHA256SUMS-macos.txt`, or `Developer ID Application` + Apple notarization when Apple Developer secrets are configured).

## Scope & build provenance
- **Open-source license:** Arxell Speak is licensed under the [GNU Affero General Public License v3.0](../LICENSE) (`AGPL-3.0-or-later`). All source code is publicly hosted at [https://github.com/Arxellinc/Arxell-STT](https://github.com/Arxellinc/Arxell-STT).
- **Automated builds only:** Signed binaries are built exclusively by official GitHub Actions workflows (`.github/workflows/release.yml`) from tagged releases (`v*`) on `main`. Local developer builds are never signed with release certificates.
- **No third-party re-signing:** Only Arxell Speak executables and installers built from this repository are submitted for signing.

## Team roles
- **Maintainers / Committers:** Project maintainers with write access to `Arxellinc/Arxell-STT`.
- **Approvers:** Authorized project maintainers who review release signing requests in SignPath using multi-factor authentication (MFA) before release certificates are applied.
- **Reviewers:** Code changes are verified via automated tests, Clippy lints, formatting checks, and manifest metadata verification before release tags are created.

## Privacy
Arxell Speak processes speech entirely on-device and collects no user telemetry. See [PRIVACY.md](../PRIVACY.md) for full details.
