# Release

This document describes the GitHub Actions release flow for Arc PDF.

## Triggers

- **Tag push**: pushing a tag like `v0.1.0` triggers `.github/workflows/release.yml`.
- **Manual dispatch**: run the `Release` workflow from GitHub Actions with:
  - `tag`: required, e.g. `v0.1.0`
  - `create_release`: whether to create/update a draft GitHub Release

Day-to-day CI stays in `.github/workflows/ci.yml`. Release packaging is separate.

## What the workflow does

1. **Prepare**: validates the tag, resolves `version`, and looks for
   `docs/releases/<tag>.md`.
2. **Build matrix**: builds PDFium and `arc-pdf-app` on macOS, Windows, and
   Linux runners.
3. **Package**: runs the platform packaging script:
   - `scripts/package-macos.sh`
   - `scripts/package-windows.ps1`
   - `scripts/package-linux.sh`
4. **Checksums**: each package gets a `.sha256` file.
5. **Draft Release**: uploads assets to a GitHub draft release. Maintainers
   review assets and notes before clicking Publish.

## Release notes

Add release notes at `docs/releases/<tag>.md`, for example
`docs/releases/v0.1.0.md`. If the file is missing, the workflow falls back to
GitHub-generated notes.

## Signing / notarization

Signing is optional in CI and controlled by secrets:

- macOS: `MACOS_SIGNING_IDENTITY`, `MACOS_NOTARY_PROFILE`
- Windows: `WINDOWS_CERT_THUMBPRINT`, `WINDOWS_TIMESTAMP_URL`

If secrets are not configured, packages are produced for validation but should
be treated as unsigned/unnotarized artifacts.

## Local packaging

After building a release binary for the target:

```sh
# macOS
RELEASE_VERSION=0.1.0 ARCPDF_PDFIUM_TARGET=macos_arm64 RUST_TARGET=aarch64-apple-darwin   bash scripts/package-macos.sh

# Linux
RELEASE_VERSION=0.1.0 ARCPDF_PDFIUM_TARGET=linux_x86_64 RUST_TARGET=x86_64-unknown-linux-gnu   bash scripts/package-linux.sh
```

```powershell
# Windows
$env:RELEASE_VERSION='0.1.0'
$env:ARCPDF_PDFIUM_TARGET='windows_x86_64'
$env:RUST_TARGET='x86_64-pc-windows-msvc'
./scripts/package-windows.ps1
```

## Current package formats

- macOS: `.zip` containing `Arc PDF.app`
- Windows: `.zip` containing `arc-pdf-app.exe`
- Linux: `.tar.gz` containing `bin/arc-pdf-app`

These are minimal, automation-friendly formats. Native installer formats
(DMG/MSI/DEB/RPM/AppImage) can replace them once branding, signing, and runtime
dependencies are finalized.
