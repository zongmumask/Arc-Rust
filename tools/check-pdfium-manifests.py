#!/usr/bin/env python3
"""Verify a set of PDFium artifact manifests and require one shared revision.

This is the workflow-level gate used by pdfium-refresh.yml and ci.yml. It walks
the implemented targets in pdfium/pdfium-revision.toml (or the targets passed
with repeated --target), verifies each artifact with check-pdfium-manifest.py,
and optionally requires that every artifact was built from the same revision.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHECKER_PATH = ROOT / "tools" / "check-pdfium-manifest.py"

# Loading the checker via importlib would otherwise leave a .pyc in tools/,
# which the refresh workflow's allowed-path check would reject.
sys.dont_write_bytecode = True


def load_checker():
    spec = importlib.util.spec_from_file_location("check_pdfium_manifest", CHECKER_PATH)
    if spec is None or spec.loader is None:
        raise RuntimeError(f"cannot load {CHECKER_PATH}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def manifest_revision(root: Path, target: str, manifest_name: str) -> str:
    path = root / target / manifest_name
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise RuntimeError(f"cannot read revision from {path}: {exc}") from exc
    try:
        return str(data["pdfium"]["revision"])
    except (KeyError, TypeError) as exc:
        raise RuntimeError(f"missing pdfium.revision in {path}") from exc


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target",
        action="append",
        help="target to verify (repeatable); default: every implemented target",
    )
    parser.add_argument(
        "--root",
        default="prebuilt/pdfium",
        help="artifact root relative to the repository (default: prebuilt/pdfium)",
    )
    parser.add_argument(
        "--expect-same-revision",
        action="store_true",
        help="require every artifact to have the same pdfium.revision",
    )
    parser.add_argument(
        "--expect-revision",
        help="require every artifact to have this exact revision",
    )
    args = parser.parse_args()

    checker = load_checker()
    try:
        config = checker.load_revision_manifest()
        root = (ROOT / args.root).resolve()
        artifact_cfg = config.get("artifacts", {})
        manifest_name = artifact_cfg.get("manifest", "manifest.json")
        if args.target:
            targets = list(args.target)
        else:
            targets = [
                name for name, cfg in config.get("targets", {}).items()
                if cfg.get("status") == "implemented"
            ]
        if not targets:
            raise checker.CheckError("no targets selected")

        revisions: dict[str, str] = {}
        for target in targets:
            print(f"CHECK {target}")
            for line in checker.check_target(config, target, root):
                print(line)
            revisions[target] = manifest_revision(root, target, manifest_name)
            print(f"  revision {revisions[target]}")
            print(f"PASS  {target}")

        unique = sorted(set(revisions.values()))
        if args.expect_same_revision and len(unique) != 1:
            raise checker.CheckError(
                f"targets do not share one PDFium revision: {revisions}"
            )
        if args.expect_revision:
            for target, revision in revisions.items():
                if revision != args.expect_revision:
                    raise checker.CheckError(
                        f"{target}: revision {revision} != expected {args.expect_revision}"
                    )
    except (checker.CheckError, RuntimeError) as exc:
        print(f"FAIL  {exc}", file=sys.stderr)
        return 1

    print(f"PASS  {len(targets)} target(s) verified; revision(s): {', '.join(unique)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
