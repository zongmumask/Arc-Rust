#!/bin/sh
# Thin wrapper for users who prefer a .sh entry point.
# The implementation is Python so it works on macOS, Linux and Windows runners.
set -e
exec python3 "$(dirname "$0")/vendor-pdfium" "$@"
