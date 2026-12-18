# arc-pdfium-ext

Consumer-side PDFium extensions migrated from `Arc-PDFium/Extensions` (the set
validated in Arc-macOS): 22 C++ sources, 23 headers, 169 exported C entry points.
Sources are copied verbatim from the validated revision; do not edit them
without also updating the upstream Arc-PDFium extension set.

## Build contract

- `build.rs` compiles all `cpp/*.cpp` with `cc` (`-std=c++20`, no exceptions or
  RTTI) against the internal header mirror exported with the prebuilt artifact
  (`artifacts/pdfium/<target>/internal_headers`), using the same include layout
  as the old podspec: extension headers, internal core headers, public C headers,
  FreeType and HarfBuzz headers. Consumers do not need a live PDFium checkout.
  HarfBuzz symbols are already contained in `libpdfium.a` from
  `arc-pdfium-sys`, so no separate HarfBuzz library is linked.
- Bindings for the pure-C `_ext.h` headers are generated with bindgen against
  the public headers in `artifacts/pdfium/<target>/include`.
- `ARCPDF_PDFIUM_TARGET` selects the artifact (default `macos_arm64`). Run
  `scripts/build-pdfium --target <target>` first: the build exports a complete
  internal header mirror and records every header SHA-256 in the artifact
  manifest, which is verified by `tools/check-pdfium-manifest.py`.
- Apple builds link CoreText/CoreFoundation/CoreGraphics for
  `fpdf_font_ext.cpp`'s CoreText path.

## Known caveats

- `FPDFExt_TextPage_GetEmbeddedFont` is declared in `fpdf_page_extract_ext.h`
  but had no implementation in the legacy extension set; no symbol exists.
- `fpdf_font_subset.cpp` requires HarfBuzz headers; they are included in the
  exported internal header mirror, so a fresh clone only needs the prebuilt
  artifact (not a source checkout).
- Internal C++ headers and `#define private public` in two helper sources tie
  B/C-layer extensions to the pinned PDFium revision. The build manifest pins
  every mirror header; `tools/check-extension-symbols.py` revalidates all 168
  implemented entry points against the linked archive when upgrading.
