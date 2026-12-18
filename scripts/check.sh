#!/bin/sh
# Local check entry point: PDFium artifact gate, Rust workspace checks and smoke test.
set -e
cd "$(dirname "$0")/.."

# Non-login shells (CI included) may not have cargo on PATH.
if [ -f "$HOME/.cargo/env" ]; then
  . "$HOME/.cargo/env"
fi
case ":$PATH:" in
  *":$HOME/.cargo/bin:"*) ;;
  *) PATH="$HOME/.cargo/bin:$PATH"; export PATH ;;
esac

# Fast source-only gate: formatting never needs a PDFium artifact.
cargo fmt --all -- --check

# P0/P1 CI gate: verify the frozen artifact (including the internal header
# mirror) before compiling against it.
python3 tools/check-pdfium-manifest.py --target macos_arm64

cargo check --workspace --locked
cargo test --workspace --locked

# P2 wrapper gate: the end-to-end open/render/text/commit/save/reopen/undo
# round trip is part of the workspace suite above; run it by name as an
# explicit, individually visible acceptance step.
cargo test -p arc-pdfium --locked \
  p2_open_render_text_commit_save_reopen_and_undo_round_trip -- --test-threads=1

# P3 reader gate: generation-aware cache invalidation and send-safe actor
# snapshots, named explicitly so regressions are visible in CI logs.
cargo test -p arc-pdf-canvas --locked generation_mismatch_drops_stale_pixels
cargo test -p arc-pdf-canvas tool_state --locked
cargo test -p arc-pdf-canvas annotation_layer --locked
cargo test -p arc-pdfium --locked annotation_render_appearance -- --test-threads=1
cargo test -p arc-pdf-worker --locked actor::tests::actor_boundary_snapshots_are_send
cargo test -p arc-pdf-worker --locked actor::tests::text_edit_inverse
cargo test -p arc-pdf-worker --locked cache::tests
cargo test -p arc-pdf-canvas --locked text_edit_session

# P1: every implemented extension entry point must survive into the ABI
# static archive. The dylib intentionally exports only arcpdf_* symbols.
cargo build -p arc-pdf-cabi --locked
python3 tools/check-extension-symbols.py target/debug/libarc_pdf_cabi.a
cargo test -p arc-pdf-cabi smoke_open_render_text_close --locked

cargo clippy --workspace --all-targets --locked -- -D warnings
