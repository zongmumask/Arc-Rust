# P0 acceptance gate

Mirrors section 2 of `ArcPDF-macOS/docs/migration/cross-platform-architecture-migration.md`:
four-layer carriers (L1 static lib + frozen C headers, L2 FFI bindings, L3/L4 native
UI crates), frozen C ABI, an automated compile + smoke gate, injection points and
three execution domains. The gate itself enforces the **artifact + compile + smoke**
part; the ABI/injection/threading invariants live in the crate sources and are covered
by the workspace build/tests.

## What the gate checks

1. `tools/check-pdfium-manifest.py --target macos_arm64`: artifact manifest exists;
   `schema_version == 2`; PDFium revision/URL, GN args, patch list and HarfBuzz config
   match `pdfium/pdfium-revision.toml`; `manifest_sha256_source` matches the current
   revision TOML; the library and all 22 public headers hash-match; the source worktree
   recorded at build time has no changes other than deleted test PDFs from the minimal
   checkout. Missing artifact = failure. `--all` (the default) verifies every configured
   target and therefore fails until all targets are built; CI names one target.
2. `cargo check --workspace --locked`, `cargo test --workspace --locked`, then
   `cargo build -p arc-pdf-abi --locked` and
   `cargo test -p arc-pdf-abi smoke_open_render_text_close --locked` — the named
   smoke calls the exported C ABI entry `arcpdf_smoke`, which opens
   `artifacts/test-fixtures/smoke.pdf`, renders page 0, extracts text, and closes
   the document. See `docs/C_ABI_CONTRACT.md` for the frozen ABI surface.
3. `cargo clippy --workspace --all-targets --locked -- -D warnings`.
4. `.github/workflows/ci.yml` runs all of the above on `macos-15`, after
   `scripts/setup-dev.sh`, a `scripts/build-pdfium --target macos_arm64 --dry-run`
   plan check, a real `scripts/build-pdfium sync` and a real PDFium build with
   `gn`/`ninja` from Homebrew. Nothing is faked: artifacts are gitignored and rebuilt.

Exit codes for the manifest tool: 0 verified, 1 verification failure, 2 usage/config error.

## Run locally

```sh
scripts/setup-dev.sh
scripts/build-pdfium --target macos_arm64 --dry-run   # no gn/ninja needed
scripts/build-pdfium sync                             # first time / revision change
scripts/build-pdfium --target macos_arm64             # needs gn, ninja, clang++
python3 tools/check-pdfium-manifest.py --target macos_arm64
sh -n scripts/check.sh
scripts/check.sh
```

`scripts/check.sh` sources `$HOME/.cargo/env` and adds `$HOME/.cargo/bin` to `PATH`
for non-login shells.

## Known gaps

- `artifacts/` and `build/` are gitignored: CI must run `scripts/build-pdfium sync`
  and a real PDFium build. A fresh clone without this build cannot compile the
  FFI crates. This matches the "prebuilt artifact delivered out-of-band" model
  but requires the CI job to rebuild, as configured.
- The C ABI smoke covers open → render → extract text → close and version query.
  It does not exercise host-hook callbacks with a real platform recognizer;
  injection slots exist and are compiled into the ABI.
