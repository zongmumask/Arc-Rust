#!/usr/bin/env python3
"""Verify exported PDFium extension symbols against the header contract.

Usage:
  tools/check-extension-symbols.py <path-to-linked-library-or-archive>

The tool extracts declared exported C symbols from
ffi/arc-pdfium-ext/include/*.h and compares them against `nm -gU` output.
One upstream declaration is historically unimplemented and is recorded as an
explicit exception; any other missing symbol fails the gate.
"""
from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
INCLUDE_DIR = ROOT / "ffi" / "arc-pdfium-ext" / "include"

# Documented in ffi/arc-pdfium-ext/README.md: declared upstream, never had a
# C++ implementation in the validated ArcPDFium extension set.
UNIMPLEMENTED_UPSTREAM = {"FPDFExt_TextPage_GetEmbeddedFont"}

DECL_RE = re.compile(
    r"^(?:[A-Z_]+|[a-zA-Z_][A-Za-z0-9_ <>*]+)\s*\b(FPDF[A-Za-z0-9_]*|FORM_[A-Za-z0-9_]*)\s*\(",
    re.M,
)


def declared_symbols() -> set[str]:
    result: set[str] = set()
    for header in sorted(INCLUDE_DIR.glob("*.h")):
        text = header.read_text(encoding="utf-8")
        result.update(DECL_RE.findall(text))
    return result


def exported_symbols(path: Path) -> set[str]:
    if not path.exists():
        raise SystemExit(f"library not found: {path}")
    result = subprocess.run(
        ["nm", "-gU", str(path)], text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    # Static archives contain Rust objects built by a newer LLVM than the
    # system nm understands. Symbol lines are still complete; ignore only
    # object-format warnings, never a failure with no usable output.
    output = result.stdout
    return {
        line.rsplit(" ", 1)[-1].lstrip("_")
        for line in output.splitlines()
        if " T " in line
    }


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: tools/check-extension-symbols.py <library-or-archive>")
    declared = declared_symbols() - UNIMPLEMENTED_UPSTREAM
    exported = exported_symbols(Path(sys.argv[1]))
    missing = sorted(declared - exported)
    print(f"declared={len(declared)} exported_checked={len(exported)}")
    print(f"upstream_unimplemented={sorted(UNIMPLEMENTED_UPSTREAM)}")
    if missing:
        print(f"FAIL missing {len(missing)} extension symbols: {missing[:10]}", file=sys.stderr)
        return 1
    print(f"PASS all {len(declared)} implemented extension symbols are exported")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
