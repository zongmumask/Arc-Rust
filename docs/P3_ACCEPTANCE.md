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
- **Undo replay stays dirty**: `DocumentEditor::undo`/`redo` mark the document
  dirty so a later save persists the replayed state.

## Commands and evidence

```sh
export PATH="$HOME/.cargo/bin:$PATH"
scripts/check.sh
cargo test -p arc-pdf-view page_view::tests::generation_mismatch_drops_stale_pixels --locked
cargo test -p arc-pdf-viewer actor::tests::actor_boundary_snapshots_are_send --locked
```

- `page_view::tests::generation_mismatch_drops_stale_pixels` verifies that a
  generation change clears preview pixels, the in-flight flag and its guard.
- `actor::tests::actor_boundary_snapshots_are_send` verifies that editor
  snapshots crossing the actor boundary are `Send`.
- `scripts/check.sh` runs the P0/P1/P2 gates plus workspace check, test and
  clippy; `cargo clippy --workspace --all-targets --locked -- -D warnings`
  remains green.

## Known boundaries

- The full P3 acceptance wording includes "scroll → zoom → select annotation
  → text edit → commit → save → reopen". This slice covers commit → save →
  reopen and the generation-aware scroll/zoom render pipeline. Annotation
  selection, dual AP/vector representations, Tool/Session UI, and text editing
  are not yet implemented.
- `Save` is wired through the toolbar button and the window key handler; a
  global GPUI action registration is still pending.
- `commit_active_sessions` is available as an API but is not yet called by a
  tool-switch action (no tool switch exists yet).
- Two-stage resolution is a first-level implementation: preview cache lives on
  the document-scoped entity and tiles on page entities, but preview keys are
  still page-only; full `{page, scale bucket, theme, flags, generation}` keys
  remain P3 follow-up.
- The `PdfViewController` pipeline under `arc-pdf-viewer/controller` has its
  own generation-aware guard plumbing; the active GPUI window uses
  `arc-pdf-view::{PdfView, PageView}`.
- Full GPUI actor runtime tests remain blocked by the unvendored
  `gpui/test-support` dependency noted in P2.
