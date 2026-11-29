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

## Commands and evidence

```sh
export PATH="$HOME/.cargo/bin:$PATH"
scripts/check.sh
cargo test -p arc-pdf-view page_view::tests::generation_mismatch_drops_stale_pixels --locked
cargo test -p arc-pdf-viewer actor::tests::actor_boundary_snapshots_are_send --locked
cargo test -p arc-pdf-view tool_state --locked
cargo test -p arc-pdf-view annotation_layer --locked
cargo test -p arc-pdf-engine annotation_render_appearance --locked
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

## Known boundaries

- The full P3 acceptance wording includes "scroll → zoom → select annotation
  → text edit → commit → save → reopen". This slice covers commit → save →
  reopen, generation-aware scroll/zoom rendering, and the minimal
  Read/Watermark tool/session loop, and annotation selection with AP raster
  rendering. Text editing and a drawn vector layer are not yet implemented.
- `Save` is wired through the toolbar button and the window key handler; a
  global GPUI action registration is still pending.
- Tool switching currently exposes Read and Watermark buttons only; markup,
  FillSign, redact, and prepare-form modes have enum values but no concrete
  tools or sessions yet.
- Two-stage resolution is a first-level implementation: preview cache lives on
  the document-scoped entity and tiles on page entities, but preview keys are
  still page-only; full `{page, scale bucket, theme, flags, generation}` keys
  remain P3 follow-up.
- The `PdfViewController` pipeline under `arc-pdf-viewer/controller` has its
  own generation-aware guard plumbing; the active GPUI window uses
  `arc-pdf-view::{PdfView, PageView}`.
- Full GPUI actor runtime tests remain blocked by the unvendored
  `gpui/test-support` dependency noted in P2.
