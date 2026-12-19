#!/bin/bash
# Build a distributable Linux tar.gz for arc-pdf-app.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${RELEASE_VERSION:?RELEASE_VERSION is required}"
: "${ARCPDF_PDFIUM_TARGET:=linux_x86_64}"
RUST_TARGET="${RUST_TARGET:-x86_64-unknown-linux-gnu}"
BIN_NAME="arc-pdf-app"
OUT_DIR="dist/release"
rm -rf "$OUT_DIR"
PKG_NAME="arc-pdf-${RELEASE_VERSION}-${ARCPDF_PDFIUM_TARGET}"
STAGE="$OUT_DIR/$PKG_NAME"
BIN_SRC="target/${RUST_TARGET}/release/${BIN_NAME}"
ARCHIVE="$OUT_DIR/$PKG_NAME.tar.gz"

if [ ! -f "$BIN_SRC" ]; then
  echo "Missing release binary: $BIN_SRC" >&2
  exit 1
fi

rm -rf "$STAGE"
mkdir -p "$STAGE/bin" "$STAGE/share/doc/arc-pdf"
install -m755 "$BIN_SRC" "$STAGE/bin/$BIN_NAME"
[ -f LICENSE ] && install -m644 LICENSE "$STAGE/share/doc/arc-pdf/" || true
mkdir -p "$STAGE/share/applications" "$STAGE/share/icons/hicolor/512x512/apps"
install -m644 assets/AppIcon.png "$STAGE/share/icons/hicolor/512x512/apps/arc-pdf.png"
cat > "$STAGE/share/applications/arc-pdf.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Arc PDF
Comment=PDF reader and editor
Exec=arc-pdf-app
Icon=arc-pdf
Categories=Office;Viewer;
DESKTOP

cat > "$STAGE/README.txt" <<TXT
Arc PDF ${RELEASE_VERSION} (${ARCPDF_PDFIUM_TARGET})

Run:
  ./bin/${BIN_NAME} [optional.pdf]

This is a minimal tarball distribution. Platform-native .deb/.rpm packaging
can be added once the app metadata and runtime dependencies are finalized.
TXT

mkdir -p "$OUT_DIR"
rm -f "$ARCHIVE" "$ARCHIVE.sha256"
tar -C "$OUT_DIR" -czf "$ARCHIVE" "$PKG_NAME"
(cd "$OUT_DIR" && sha256sum "$PKG_NAME.tar.gz" > "$PKG_NAME.tar.gz.sha256")
echo "Packaged: $ARCHIVE"
