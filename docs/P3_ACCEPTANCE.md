# P3 acceptance gate — reader migration (first vertical slice)

Mirrors §5 and §10 of `ArcPDF-macOS/docs/migration/cross-platform-architecture-migration.md`.
This document records the first P3 slice landed on `Arc-Rust`: a reader-side
save action with the visible-page/active-session provider, plus explicit
content-generation gating in the preview and tile pipeline. It is not yet the
full Swift P3 surface (see Known boundaries).

## Invariants implemented in this slice

- **Visible-page + active-session provider**: `PdfView::commit_data` is the
  single UI-side bridge used by save. It includes only pages intersecting the
  strict visible rect and only non-empty sessions.
- **Single-active-session rule**: `PdfView::set_active_session` keeps at most
  one non-empty session globally, matching Swift `PageView`.
- **Current page rule**: the first page whose top edge crosses the viewport
  midline, with strict-visible fallback.
- **Content generation fence**: `DocumentInfo`, `EditSnapshot`, and
  `RenderGuard` carry `ContentGeneration`. The actor checks the guard before
  and immediately before FPDF work; a generation change drops stale queued
  renders. GPUI views invalidate cached preview/tile pixels whose generation
  is older than the current document generation.
- **Reader save action**: the PDF window toolbar and platform+S invoke the
  same `PdfWindow::save` path. It captures the UI-side session list, calls the
  P2 single write entry on the actor, then feeds the returned content
  generation back into `PdfView` so stale cache entries are dropped. Save
  status (`Idle`/`Saving`/`Saved(n)`/`Failed(error)`) is shown in the toolbar.
- **Commit-all hook**: `PdfWindow::commit_active_sessions` drains visible
  sessions and commits them on the actor without writing. Tool changes and
  page teardown can call this before the P2 write path.
- **Annotation selection and representation**: annotation snapshots now carry a
  stable `(page, index)` identity and rect. The navigation list emits typed
  `SelectAnnotation { page, index, preserve_session }`; `PdfView` records the
  selection as UI state and emits `AnnotationSelected`. `annotation_layer.rs`
  selects bitmap vs vector representation by subtype and lifecycle (draft is
  always vector) and provides an idempotent layer key. Actor
  `RenderAnnotation` renders the AP through `FPDFAnnot_RenderToBitmap` with a
  generation guard and returns only a send-safe raster.
- **Tool/Session state machine**: `crates/arc-pdf-view/src/tool_state.rs`
  models the six Swift `WorkMode` raw values, one active session, and the
  `switch_tool` order (clear alignment → commit non-empty session → end empty
  session → dismiss panel/clear selection → deactivate old tool → activate
  new tool). `PdfWindow` exposes Read/Watermark toolbar buttons that commit
  the active session on the actor before refreshing the view generation;
  ESC cancels the active session on the actor via `EndSession` before
  returning to read mode, so a draft is never persisted.
- **Undo replay stays dirty**: `DocumentEditor::undo`/`redo` mark the document
  dirty so a later save persists the replayed state.
- **Global GPUI actions**: `pdf::Save`, `pdf::ReadTool`, `pdf::WatermarkTool`
  and `pdf::CancelTool` are declared in `arc-pdf-ui` and handled on the PDF
  window root. The app binds `cmd/ctrl-s` and `escape` (with a `pdf` key
  context); the window key handler remains as a fallback.
- **Annotation layer painting**: selecting an annotation from the navigation
  list emits its subtype and rect in the typed event; `PdfView` renders the AP
  on the actor for bitmap-represented subtypes and paints the raster above
  page content. Layer creation is idempotent via `AnnotationLayerKey` plus a
  pending marker, and generation changes clear all layers.
- **Full-parameter preview keys**: `PreviewKey` encodes `{page, scale bucket,
  flags (theme/annotations/forms), content generation}`; both reader pipelines
  use it. `PreviewCache` keeps the Swift 1 GB WebP FIFO policy (reads never
  touch insertion timestamps, one oldest entry evicted per over-budget insert)
  and exposes `retain_generation` / `remove_page` for invalidation.
- **Preview write-back**: the active `PdfView` owns the document-scoped cache;
  a cache hit decodes on the UI thread without enqueuing an actor render, and
  a completed render writes compressed WebP bytes back under its full key.
  Requests whose generation changed while queued are dropped before publish.
- **Scale/generation-aware tile keys**: `PageView::TileKey` now includes the
  quantised `ScaleBucket` and `ContentGeneration`, so zooming or editing can
  never leave a stale tile painted above the fresh preview.
- **Stale completion fence**: preview requests carry their in-flight
  generation; a late completion from an older generation cannot clear the
  state of a newer request.

## Commands and evidence

```sh
export PATH="$HOME/.cargo/bin:$PATH"
scripts/check.sh
cargo test -p arc-pdf-view page_view::tests::generation_mismatch_drops_stale_pixels --locked
cargo test -p arc-pdf-runtime cache --locked
cargo test -p arc-pdf-runtime actor::tests::actor_boundary_snapshots_are_send --locked
cargo test -p arc-pdf-view tool_state --locked
cargo test -p arc-pdf-view annotation_layer --locked
cargo test -p arc-pdf-engine annotation_render_appearance --locked
cargo test -p arc-pdf-core --locked
cargo test -p arc-pdf-engine --locked p3_text_edit_extract_mutate_writeback_and_reopen_round_trip -- --test-threads=1
cargo test -p arc-pdf-runtime --locked text_edit_inverse
cargo test -p arc-pdf-view --locked text_edit_session
```

- `page_view::tests::generation_mismatch_drops_stale_pixels` verifies that a
  generation change clears preview pixels, the in-flight flag and its guard.
- `actor::tests::actor_boundary_snapshots_are_send` verifies that editor
  snapshots crossing the actor boundary are `Send`.
- `annotation_layer::tests` verifies subtype-driven representation choice and
  idempotent layer keys.
- `annotation::tests::annotation_render_appearance_produces_transparent_raster`
  exercises the real `FPDFAnnot_RenderToBitmap` path with a newly-created
  annotation and checks the returned raster shape. AP generation for a fresh
  annotation is still a follow-up seam.
- `tool_state::tests` covers Swift-compatible raw `WorkMode` values,
  commit-before-switch, empty-session cleanup without commit, and ESC ending
  the session before clearing the mode. `actor::Request::EndSession` gives the
  same cancel semantics on the engine side.
- `scripts/check.sh` runs the P0/P1/P2 gates plus workspace check, test and
  clippy; `cargo clippy --workspace --all-targets --locked -- -D warnings`
  remains green.

- **L2 text model + engine write-back (first half of the text-edit slice)**:
  `arc-pdf-core::TextModel` encodes `CharacterInfo` (raw charcode as primary
  key, semantic spans for ligatures, soft/hard line breaks) and
  `TextObjectInfo` with explicit half-open ranges, enforcing the
  order-isomorphic invariant from §5.9. `arc-pdf-engine::extract_text_model`
  reads real page objects through the text extension APIs and
  `apply_text_model_and_generate_content` writes charcodes back via
  `FPDFTextObj_SetCharcodesWithKerning2` on the **same** page handle as
  `FPDFPage_GenerateContent` (separate handles reparse and lose the edit).
  `TextEditSnapshot`/`TextModelCommand` provide symmetric undo/redo.
  Evidence: `p3_text_edit_extract_mutate_writeback_and_reopen_round_trip`
  passes extract → mutate → write-back → save → reopen → undo → redo on the
  real smoke fixture.
- **Actor text-edit command**: `EditCommand::EditText(TextEdit)` carries
  before/after `TextModel` snapshots across the worker boundary. The actor
  exposes `extract_text(page)` (async, so the UI never waits on the engine
  thread), and `WatermarkSession`/`commands_for` route text edits through the
  same four-phase commit + symmetric undo/redo path as watermarks.
  `TextEdit::is_empty` compares semantic strings so no-op sessions are fenced.
- **Text-edit UI slice**: `ToolKind::Text` + the Text toolbar button create a
  session from an async `TextModel` snapshot. `TextEditSession` owns the
  immutable before/working models, exposes dynamic `isEmpty` and a save-zero
  hook (`mark_saved` after a successful single-entry write, fixing §8's stale
  Save-button state). Enter commits the session through the actor; Esc ends
  it without persisting; typing replaces the first glyph's raw charcode in
  the working model. Evidence: `text_edit_inverse_swaps_before_and_after_models`
  and `text_edit_session::tests` (dynamic isEmpty + save-zero hook).
- **Still pending for full text editing**: full caret/selection edit view
  (the current surface replaces the first glyph only), hit-testing a clicked
  paragraph to select which text object to edit, async real font metrics,
  and reflow (line wrapping / spacing / hard-break cleanup).

## Known boundaries

- The full P3 acceptance wording includes "scroll → zoom → select annotation
  → text edit → commit → save → reopen". This slice covers commit → save →
  reopen, generation-aware scroll/zoom rendering, and the minimal
  Read/Watermark tool/session loop, and annotation selection with both AP
  raster rendering and native vector rendering (ink/shape geometry from the
  annotation dictionary/AP, rebuilt per zoom). A minimal text-edit slice is
  wired, but the full caret/selection editor, hit-testing to choose the edited
  paragraph, font metrics and reflow are still pending.
- Tool switching exposes Read, Watermark and Text; markup, FillSign, redact,
  and prepare-form modes have enum values but no concrete tools or sessions.
- The text-edit UI currently edits the first glyph of the current page's
  first text object; it is a vertical slice proving the commit/save/undo
  chain, not the full Swift text editor.
- The `ReadingController` pipeline under `arc-pdf-runtime/controller` shares the
  same `PreviewCache` implementation; the active GPUI window uses
  `arc-pdf-view::{PdfView, PageView}`.
- Full GPUI actor runtime tests remain blocked by the unvendored
  `gpui/test-support` dependency noted in P2.
