#!/bin/bash
# Build native Linux packages for arc-pdf-app: deb, AppImage, rpm and pacman.
# Expects the release binary to already exist for $RUST_TARGET.
set -euo pipefail
cd "$(dirname "$0")/.."

: "${RELEASE_VERSION:?RELEASE_VERSION is required}"
: "${ARCPDF_PDFIUM_TARGET:=linux_x86_64}"
RUST_TARGET="${RUST_TARGET:-x86_64-unknown-linux-gnu}"

case "$ARCPDF_PDFIUM_TARGET" in
  linux_x86_64)
    ARCHIVE_SUFFIX="linux-x86_64"
    DEB_ARCH="amd64"
    RPM_ARCH="x86_64"
    APPIMAGE_ARCH="x86_64"
    PACMAN_ARCH="x86_64"
    ;;
  linux_arm64)
    ARCHIVE_SUFFIX="linux-arm64"
    DEB_ARCH="arm64"
    RPM_ARCH="aarch64"
    APPIMAGE_ARCH="aarch64"
    PACMAN_ARCH="aarch64"
    ;;
  *)
    echo "Unsupported Linux target: $ARCPDF_PDFIUM_TARGET" >&2
    exit 1
    ;;
esac

BIN_NAME="arc-pdf-app"
OUT_DIR="dist/release"
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"
BUILD_DIR="$OUT_DIR/.build"
mkdir -p "$BUILD_DIR"

BIN_SRC="target/${RUST_TARGET}/release/${BIN_NAME}"
if [ ! -f "$BIN_SRC" ]; then
  echo "Missing release binary: $BIN_SRC" >&2
  exit 1
fi

PKG_BASE="arc-pdf-${RELEASE_VERSION}-${ARCHIVE_SUFFIX}"
DEB_FILE="${PKG_BASE}.deb"
APPIMAGE_FILE="${PKG_BASE}.AppImage"
RPM_FILE="${PKG_BASE}.rpm"
PACMAN_FILE="${PKG_BASE}.pkg.tar.zst"

DESKTOP_FILE="$BUILD_DIR/arc-pdf.desktop"
cat > "$DESKTOP_FILE" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Arc PDF
Comment=PDF reader and editor
Exec=arc-pdf-app
Icon=arc-pdf
Terminal=false
Categories=Office;Viewer;
DESKTOP

write_checksum() {
  local file="$1"
  (cd "$OUT_DIR" && sha256sum "$file" > "$file.sha256")
}

# .deb
DEB_ROOT="$BUILD_DIR/deb"
mkdir -p \
  "$DEB_ROOT/DEBIAN" \
  "$DEB_ROOT/usr/share/arc-pdf/bin" \
  "$DEB_ROOT/usr/share/applications" \
  "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps" \
  "$DEB_ROOT/usr/bin"
install -m755 "$BIN_SRC" "$DEB_ROOT/usr/share/arc-pdf/bin/$BIN_NAME"
ln -sf "/usr/share/arc-pdf/bin/$BIN_NAME" "$DEB_ROOT/usr/bin/$BIN_NAME"
install -m644 "$DESKTOP_FILE" "$DEB_ROOT/usr/share/applications/arc-pdf.desktop"
install -m644 assets/AppIcon.png "$DEB_ROOT/usr/share/icons/hicolor/512x512/apps/arc-pdf.png"
cat > "$DEB_ROOT/DEBIAN/control" <<CONTROL
Package: arc-pdf
Version: ${RELEASE_VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Maintainer: Arc PDF <noreply@example.com>
Description: Arc PDF reader and editor
 Arc PDF is a native PDF reader and editor.
CONTROL
dpkg-deb --root-owner-group --build "$DEB_ROOT" "$OUT_DIR/$DEB_FILE"

# AppImage
APPDIR="$BUILD_DIR/appimage/arc-pdf.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps"
install -m755 "$BIN_SRC" "$APPDIR/usr/bin/$BIN_NAME"
install -m644 "$DESKTOP_FILE" "$APPDIR/usr/share/applications/arc-pdf.desktop"
install -m644 assets/AppIcon.png "$APPDIR/usr/share/icons/hicolor/512x512/apps/arc-pdf.png"
cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/arc-pdf-app" "$@"
APPRUN
chmod +x "$APPDIR/AppRun"
ln -sf usr/share/applications/arc-pdf.desktop "$APPDIR/arc-pdf.desktop"
ln -sf usr/share/icons/hicolor/512x512/apps/arc-pdf.png "$APPDIR/arc-pdf.png"
TOOL="$BUILD_DIR/appimagetool-${APPIMAGE_ARCH}.AppImage"
curl -fsSL "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-${APPIMAGE_ARCH}.AppImage" -o "$TOOL"
chmod +x "$TOOL"
ARCH="$APPIMAGE_ARCH" "$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT_DIR/$APPIMAGE_FILE"

# .rpm
RPM_TOP="$(pwd)/$BUILD_DIR/rpmbuild"
mkdir -p "$RPM_TOP/BUILD" "$RPM_TOP/BUILDROOT" "$RPM_TOP/RPMS" "$RPM_TOP/SOURCES" "$RPM_TOP/SPECS" "$RPM_TOP/SRPMS"
cp "$BIN_SRC" "$RPM_TOP/SOURCES/$BIN_NAME"
cp "$DESKTOP_FILE" "$RPM_TOP/SOURCES/arc-pdf.desktop"
cp assets/AppIcon.png "$RPM_TOP/SOURCES/arc-pdf.png"
cat > "$RPM_TOP/SPECS/arc-pdf.spec" <<SPEC
Name:           arc-pdf
Version:        ${RELEASE_VERSION}
Release:        1
Summary:        Arc PDF reader and editor
License:        MIT
URL:            https://github.com/zongmumask/Arc-Rust
BuildArch:      ${RPM_ARCH}

%description
Arc PDF is a native PDF reader and editor.

%install
mkdir -p %{buildroot}/usr/share/arc-pdf/bin
mkdir -p %{buildroot}/usr/share/applications
mkdir -p %{buildroot}/usr/share/icons/hicolor/512x512/apps
mkdir -p %{buildroot}/usr/bin
install -m 755 %{_sourcedir}/arc-pdf-app %{buildroot}/usr/share/arc-pdf/bin/arc-pdf-app
ln -sf /usr/share/arc-pdf/bin/arc-pdf-app %{buildroot}/usr/bin/arc-pdf-app
install -m 644 %{_sourcedir}/arc-pdf.desktop %{buildroot}/usr/share/applications/arc-pdf.desktop
install -m 644 %{_sourcedir}/arc-pdf.png %{buildroot}/usr/share/icons/hicolor/512x512/apps/arc-pdf.png

%files
/usr/bin/arc-pdf-app
/usr/share/arc-pdf/bin/arc-pdf-app
/usr/share/applications/arc-pdf.desktop
/usr/share/icons/hicolor/512x512/apps/arc-pdf.png
SPEC
rpmbuild -bb --define "_topdir $RPM_TOP" "$RPM_TOP/SPECS/arc-pdf.spec"
RPM_OUTPUT=$(find "$RPM_TOP/RPMS" -type f -name '*.rpm' -print -quit)
if [ -z "$RPM_OUTPUT" ]; then
  echo "rpmbuild did not produce an rpm" >&2
  exit 1
fi
mv "$RPM_OUTPUT" "$OUT_DIR/$RPM_FILE"

# Arch pacman package
PACMAN_ROOT="$BUILD_DIR/pacman"
mkdir -p \
  "$PACMAN_ROOT/usr/share/arc-pdf/bin" \
  "$PACMAN_ROOT/usr/share/applications" \
  "$PACMAN_ROOT/usr/share/icons/hicolor/512x512/apps" \
  "$PACMAN_ROOT/usr/bin"
install -m755 "$BIN_SRC" "$PACMAN_ROOT/usr/share/arc-pdf/bin/$BIN_NAME"
ln -sf "/usr/share/arc-pdf/bin/$BIN_NAME" "$PACMAN_ROOT/usr/bin/$BIN_NAME"
install -m644 "$DESKTOP_FILE" "$PACMAN_ROOT/usr/share/applications/arc-pdf.desktop"
install -m644 assets/AppIcon.png "$PACMAN_ROOT/usr/share/icons/hicolor/512x512/apps/arc-pdf.png"
PACMAN_SIZE=$(du -sb "$PACMAN_ROOT" | cut -f1)
cat > "$PACMAN_ROOT/.PKGINFO" <<PKGINFO
pkgname = arc-pdf
pkgver = ${RELEASE_VERSION}-1
pkgdesc = Arc PDF reader and editor
builddate = $(date +%s)
packager = Arc PDF CI <noreply@example.com>
size = ${PACMAN_SIZE}
url = https://github.com/zongmumask/Arc-Rust
license = MIT
arch = ${PACMAN_ARCH}
PKGINFO
tar --use-compress-program zstd -cf "$OUT_DIR/$PACMAN_FILE" -C "$PACMAN_ROOT" .PKGINFO usr

for file in "$DEB_FILE" "$APPIMAGE_FILE" "$RPM_FILE" "$PACMAN_FILE"; do
  write_checksum "$file"
done

rm -rf "$BUILD_DIR"
echo "Packaged: $OUT_DIR/$DEB_FILE"
echo "Packaged: $OUT_DIR/$APPIMAGE_FILE"
echo "Packaged: $OUT_DIR/$RPM_FILE"
echo "Packaged: $OUT_DIR/$PACMAN_FILE"
