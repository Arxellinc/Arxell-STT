# Windows Distribution Guide (SignPath & Microsoft Store)

This guide covers the two **\$0** Windows distribution channels prepared in this repository so end users get trusted installations without unsigned "Unknown publisher" SmartScreen warnings.

---

## 1. Free Code Signing for GitHub Releases (SignPath Foundation)

[SignPath Foundation](https://signpath.org/) provides free Windows code signing for qualifying public open-source repositories.

### Prerequisites (already in this repo)
- Public GitHub repo with OSI-approved license: [LICENSE](../LICENSE) (`AGPL-3.0-or-later`)
- Public Code Signing Policy: [docs/CODE-SIGNING-POLICY.md](CODE-SIGNING-POLICY.md)
- Public Privacy Policy: [PRIVACY.md](../PRIVACY.md)
- Release workflow support: [.github/workflows/release.yml](../.github/workflows/release.yml)

### Setup checklist
1. **Apply at [signpath.org](https://signpath.org/):**
   - Provide `https://github.com/Arxellinc/Arxell-STT`, license `AGPL-3.0-or-later`, and links to `docs/CODE-SIGNING-POLICY.md` and `PRIVACY.md`.
2. **Install the SignPath GitHub App** on `Arxellinc/Arxell-STT` when instructed by SignPath so it can verify GitHub Actions build provenance.
3. **Configure your SignPath project** (default slugs expected by `release.yml`, overridable via repo variables):
   - Project slug: `arxell-speak` (or set `SIGNPATH_PROJECT_SLUG`)
   - Signing policy slug: `release-signing` (or set `SIGNPATH_SIGNING_POLICY_SLUG`)
   - Artifact configuration: zip containing `*.exe` / `*.msi` Windows installers (`windows-installers.zip`)
4. **Add GitHub repository secrets & variables** (*Settings → Secrets and variables → Actions*):
   - **Secret:** `SIGNPATH_API_TOKEN`
   - **Variable:** `SIGNPATH_ORGANIZATION_ID`
   - *(Optional Variables)*: `SIGNPATH_PROJECT_SLUG`, `SIGNPATH_SIGNING_POLICY_SLUG`, `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG`
5. **Recommended GitHub hygiene:** Enable branch protection on `main` and tag protection on `v*` (SignPath reviews repository security posture).

Once `SIGNPATH_ORGANIZATION_ID` is set, `.github/workflows/release.yml` automatically switches the `windows-latest` job from unsigned uploads to SignPath-signed installer uploads.

---

## 2. Microsoft Store Distribution (Free MSIX)

Microsoft signs MSIX packages for free during Store certification, eliminating SmartScreen prompts from download #1 and providing automatic updates.

### Setup checklist
1. **Register a free individual developer account:**
   - Go to **[https://storedeveloper.microsoft.com](https://storedeveloper.microsoft.com)** (do not use legacy direct Partner Center signup links).
   - Sign in with a personal Microsoft Account and complete the automated photo ID check (**\$0 fee**).
2. **Create your app in Partner Center:**
   - Reserve the app name (**Arxell Speak**) and choose **MSIX or PWA app**.
   - Open **Product management → Product identity** and copy these three values:
     - `Package/Identity/Name` (e.g. `12345Publisher.ArxellSpeak`)
     - `Package/Identity/Publisher` (e.g. `CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX`)
     - `Package/Properties/PublisherDisplayName` (e.g. `Arxell`)
3. **Build a Store-ready `.msix` locally or in GitHub Actions:**
   - **Locally on Windows** (after building `arxell-speak.exe`):
     ```powershell
     .\scripts\build-msix.ps1 `
       -IdentityName "<Package/Identity/Name>" `
       -Publisher "<Package/Identity/Publisher>" `
       -PublisherDisplayName "<PublisherDisplayName>"
     ```
   - **In GitHub Actions:** Set these repository variables (*Settings → Secrets and variables → Actions → Variables*):
     - `MSIX_IDENTITY_NAME`
     - `MSIX_PUBLISHER`
     - `MSIX_PUBLISHER_DISPLAY_NAME`
     When all three are set, `.github/workflows/release.yml` automatically builds `Arxell-Speak_<version>_x64.msix` and attaches it as a workflow artifact (`windows-msix-x64`) on every `v*` release tag, ready to upload to Partner Center.
4. **Submit in Partner Center:**
   - Upload the generated `.msix` under **Packages**.
   - Set **Privacy policy URL** to `https://github.com/Arxellinc/Arxell-STT/blob/main/PRIVACY.md`.
   - Note in **Notes for certification** that Arxell Speak is a local speech-to-text dictation desktop app that uses `runFullTrust` for global shortcuts, UI Automation focus checks, and `SendInput` dictation into user-focused fields, and downloads open-weight speech models from Hugging Face on first run.

---

## 3. Immediate Free Extras
- **Microsoft Defender Security Intelligence submission:** After publishing any release installer, submit it as a *Software developer* at [https://www.microsoft.com/en-us/wdsi/filesubmission](https://www.microsoft.com/en-us/wdsi/filesubmission) to clear SmartScreen/Defender false positives proactively.
- **`winget`:** Once a release is live on GitHub, submit a manifest PR to `microsoft/winget-pkgs` so users can install cleanly via `winget install`.
