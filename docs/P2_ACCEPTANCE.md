# P2 acceptance gate — ArcPDFKit wrapper layer

Mirrors §4, §7 and §10 of `ArcPDF-macOS/docs/migration/cross-platform-architecture-migration.md`.
P2 is the L2 wrapper semantics layer: document/page/touch wrappers, dirty and
generation tracking, the four-phase session commit, undo/redo commands, an
atomic single write entry, and send-safe snapshots across the actor boundary.
P3 UI work (Tool/Session views, dual annotation representations, text editing
UI) is explicitly out of scope here.

## Implemented contracts

- `arc-pdf-engine`:
  - `DocumentEditor` owns dirty flags (`annotations`, `content_streams`,
    `document_structure`), generation counter, undo/redo stacks, and session
    slots. The generation increments on every mutation and is sent with save
    results.
  - `save::save_document` binds `FPDF_FILEWRITE` / `FPDF_SaveAsCopy` from the
    exported `fpdf_save.h`, writes to a same-directory temp file, flushes and
    `sync_all`s it, atomically renames over the destination and syncs the
    parent. Failed saves return `EngineError` and keep dirty state.
  - Content-stream dirty pages are regenerated with `FPDFPage_GenerateContent`
    before writing (two-channel persistence).
  - `CommitGate` enforces one commit per session; `PdfSession` defines
    `isEmpty` → `captureCommitData` → `performCommit` →
    `registerCommitUndo` → `cleanup`. Undo registration happens only in the
    model-side phase, never inside the engine segment.
  - `UndoStack` holds symmetric undo/redo commands; `undo()`/`redo()` install
    the engine executor document only for the duration of replay.
- `ffi/arc-pdfium-sys`: bindgen includes `fpdf_save.h`; all FPDF calls remain
  inside the process-wide reentrant `with_pdfium` boundary.
- `arc-pdf-viewer`: `PdfiumActor` exposes `begin_session`, `commit_session`,
  `save`, `undo`, `redo` and `edit_snapshot`. The worker owns the `Document`
  and returns only `EditCommand`, `EditSnapshot`, `SaveReport` and
  `UndoStatus` values; no raw PDFium handle crosses the actor boundary.
  `WatermarkSession` is a concrete snapshot-only session used by the save
  path. `actor::tests::actor_boundary_snapshots_are_send` asserts that the
  boundary types are `Send`.

## Commands and evidence

```sh
export PATH="$HOME/.cargo/bin:$PATH"
scripts/check.sh
cargo test -p arc-pdf-engine --locked \
  p2_open_render_text_commit_save_reopen_and_undo_round_trip -- --test-threads=1
```

`p2_open_render_text_commit_save_reopen_and_undo_round_trip` is the acceptance
test. It uses `artifacts/test-fixtures/smoke.pdf` and a `tempfile::tempdir()`;
it does not touch user file directories. It proves:

1. open fixture → render first page → extract text;
2. a watermark envelope is committed through the four-phase session protocol;
3. a repeated `commit_session` on the same slot is a no-op;
4. `commit_sessions_then_save` writes an atomically renamed PDF in the temp
   directory and clears dirty flags;
5. reopening the saved PDF shows the committed watermark;
6. `undo()` removes the watermark from the live in-memory document and
   `redo()` restores it symmetrically.

Failure evidence: `save::tests::save_failure_is_reported_without_overwriting_destination`
calls the real save path with a destination whose parent does not exist,
asserts a `create temp file failed` error and confirms a pre-existing sentinel
file is untouched. Commit/undo/session semantics are additionally covered by
`session::tests::commit_happens_at_most_once_and_cleanup_runs` and
`undo::tests::undo_redo_are_symmetrical_and_idempotent_at_empty`.

`scripts/check.sh` includes the workspace test suite (with the P2 engine test),
the P0/P1 artifact and extension-symbol gates, the C ABI smoke, and
`cargo clippy --workspace --all-targets --locked -- -D warnings`.

## Known boundaries

- The C ABI (`arcpdf_*`) is intentionally unchanged in P2: the four-phase
  commit and save are Rust actor APIs. Exposing them through C would require a
  version bump of the frozen ABI and is deferred.
- The actor integration is verified by a compile-time `Send` assertion for the
  snapshot types plus the engine end-to-end test; a full GPUI-actor runtime
  test needs `gpui/test-support`, whose transitive `futures-concurrency`
  dependency is not vendored in this workspace, so adding it would break the
  locked offline build.
- `cleanup()` is a no-op for the current snapshot-only `WatermarkSession`;
  future sessions with transient view state must implement it and call
  `DocumentEditor::cleanup_session`.
- Annotation and page-object mutations still come through the watermark
  command path; a full annotation builder and content-stream edit UI are P3.
- Directory fsync is best-effort via `File::open(parent).sync_all()`; std has
  no portable directory handle. The temp file is fully `sync_all`ed before
  rename, and the destination is never overwritten on failure.
- The C ABI smoke remains P0-only (open → render → text → close); P2 evidence
  is the Rust engine test above.
- P3 adds the reader-side save action and generation-aware cache invalidation;
  see `docs/P3_ACCEPTANCE.md`.
