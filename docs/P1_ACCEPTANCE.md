# P1 acceptance gate — ArcPDFium integration

Mirrors section 3 of `ArcPDF-macOS/docs/migration/cross-platform-architecture-migration.md`:
prebuilt PDFium + consumer-side extensions, internal header mirror shipped with
the artifact, process-wide executor, representative core-extension calls from Rust.

## What is enforced

1. **Artifact + header mirror** — `tools/check-pdfium-manifest.py --target <target>`
   verifies revision, GN args, patches, library hash, 22 public header hashes,
   and all 691 exported internal header hashes against
   `pdfium/pdfium-revision.toml`. `scripts/build-pdfium` exports the mirror on
   every real build; `ffi/pdfium-ext/build.rs` refuses artifacts without it.
2. **Consumer needs no source checkout** — extension build scripts include only
   `artifacts/pdfium/<target>/internal_headers` and `.../include`. Verified by
   renaming `build/pdfium` away and rebuilding `arc-pdfium-ext` successfully.
3. **Symbol contract** — `tools/check-extension-symbols.py target/debug/libarc_pdf_cabi.a`
   checks all 168 implemented extension entry points against `nm -gU`.
   `FPDFExt_TextPage_GetEmbeddedFont` is declared upstream but has never had an
   implementation; it is an explicit, documented exception.
4. **Representative extension calls from Rust** —
   `cargo test -p arc-pdfium --locked` runs:
   - `watermark_extension_add_read_remove_round_trip` (B-layer ext, add → read envelope → remove)
   - `search_extension_finds_fixture_text` (FPDFText_FindStart/Next/Close)
   - annotation/form/layer/watermark wrappers exercised against a real PDF
5. **Executors** — process-global reentrant serial boundary tests in
   `arc-pdfium/src/serial.rs`; the single FIFO PDFium actor in
   `arc-pdf-worker/src/actor.rs`.

## Run locally

```sh
scripts/check.sh                    # includes all gates above
python3 tools/check-pdfium-manifest.py --target macos_arm64
python3 tools/check-extension-symbols.py target/debug/libarc_pdf_cabi.a
cargo test -p arc-pdfium --locked
```

## Known gaps

- Only `macos_arm64` has a prebuilt artifact; the other configured targets are
  reserved and must be built with `scripts/build-pdfium --target <name>`.
- The C ABI smoke does not exercise watermark add/read/remove directly; the
  Rust engine round-trip test is the representative extension call evidence.
- P2 adds the save/undo/session loop; see `docs/P2_ACCEPTANCE.md`.
