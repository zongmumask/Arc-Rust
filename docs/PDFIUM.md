# PDFium Build and Integration

## Strategy

ArcPDF uses **prebuilt PDFium core + consumer-side extension source**. This is
the same high-level strategy as ArcPDFium, without CocoaPods or XCFramework
coupling.

- The PDFium core is built infrequently per target.
- Arc extensions are compiled in Rust-side crates (`ffi/arc-pdfium-ext`, later).
- Public-style C ABI is preferred for extensions.
- B/C-layer extensions are bound to a specific `pdfium.revision` through the manifest.

## Source of truth

`pdfium/pdfium-revision.toml` records:

- PDFium URL and pinned revision.
- HarfBuzz dependency placeholder (disabled in Phase 1-A).
- Common GN args and platform-specific GN args.
- Full target matrix: macOS, Windows, Linux, Android, iOS.
- Artifact layout.

Implemented targets:

```text
macos_arm64   libpdfium.a    (host: macOS)
macos_x86_64  libpdfium.a    (host: macOS)
windows_x86_64 pdfium.lib    (host: Windows)
windows_arm64  pdfium.lib    (host: Windows)
linux_x86_64  libpdfium.a    (host: Linux)
linux_arm64   libpdfium.a    (host: Linux, use_lld=false)
```

Android and iOS targets remain reserved. GN args follow the static-build
parameters used by `bblanchon/pdfium-binaries` (`steps/05-configure.sh`):
`pdf_is_complete_lib=true`, `pdf_use_partition_alloc=false`,
`use_custom_libcxx=false`, `clang_use_chrome_plugins=false` on Windows/Linux,
and `use_lld=false` for linux-arm64. `scripts/build-pdfium` refuses to
cross-build these targets on the wrong host; use the per-OS CI jobs.

Other targets are reserved and must fail loudly rather than silently produce
wrong artifacts.

## Directory layout

```text
pdfium/
  pdfium-revision.toml
  README.md
  patches/
scripts/
  build-pdfium
artifacts/pdfium/<target>/
  include/
  libpdfium.a / pdfium.lib   (per-target lib_filename)
  internal_headers/          (691 headers, compiled by arc-pdfium-ext)
  manifest.json
```

## Commands

```sh
scripts/setup-dev.sh
scripts/build-pdfium --list-targets
scripts/build-pdfium --target macos_arm64 --dry-run
scripts/build-pdfium --check-tools
scripts/build-pdfium --manifest-info
```

The script performs real source sync, checked-in patch application, GN
generation, ninja builds, artifact collection and SHA-256 manifest writes on
the host OS matching the target. `--dry-run` prints the plan without requiring
gn/ninja or a checkout and is what the cross-platform CI jobs validate.

Windows/Linux prerequisites (not installed by this repo) mirror
`pdfium-binaries/steps/01-install.sh` and `04-install-extras.sh`: depot_tools,
gn, ninja, a C++ toolchain, and on Linux `g++`/`pkg-config` plus the PDFium
sysroot via `build/install-build-deps.sh --no-prompt` and
`build/linux/sysroot_scripts/install-sysroot.py --arch=<cpu>`. On Windows the
bundled SDK/toolchain must be available in the build environment.

## CI

`.github/workflows/ci.yml` has three jobs:

1. `p0-gate` (macOS): builds `macos_arm64`, verifies its manifest, and runs
   the full `scripts/check.sh` smoke/test/clippy gate.
2. `pdfium-artifacts`: builds each implemented target on a matching host
   (`macos-15` / `windows-2022` / `ubuntu-22.04`), verifies the manifest, and
   uploads `artifacts/pdfium/<target>` as a GitHub Actions artifact. Linux
   installs the Debian sysroot via `install-sysroot.py` before building.
3. `cross-platform-check`: downloads each Windows/Linux artifact, verifies it,
   and runs `cargo check` + clippy with `ARCPDF_PDFIUM_TARGET=<target>`.
   Native linking tests run only when the artifact architecture matches the
   runner.

## Deferred: release-channel slice strategy

**Decision (deferred)**: the macOS PDFium artifact shape depends on the
distribution channel. App Store / general installer builds need a universal
(fat) `libpdfium.a` containing arm64 + x86_64; dmg / direct per-architecture
distribution can consume single-slice libraries and does not need `lipo`.

This affects the future `macos_universal` target, how CI names artifacts, and
which artifact each release profile selects. Recorded now to avoid baking a
single-slice assumption into the build system; implementation is out of scope
for the current P1 cross-platform work. Keep `macos_arm64` and
`macos_x86_64` as independent targets until the release-channel decision is
made.

## Future phases

- Implement the release-channel slice strategy (universal vs per-arch
  macOS artifacts) when the App Store / dmg packaging work starts.
- Android and iOS target implementation with their dedicated GN toolchains.
